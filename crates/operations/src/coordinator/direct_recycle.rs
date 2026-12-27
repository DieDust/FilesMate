//! Apply the NTFS rename through the same transaction and report as Shell recycling.
use super::*;
use platform::direct_recycle::{self as native, Candidate, Receipt};
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};

static COMPATIBILITY: OnceLock<Mutex<BTreeMap<(u64, u64), bool>>> = OnceLock::new();

pub(super) struct Recycled {
    pub record: Receipt,
    pub parent: LocatedFile,
}

fn verify_shell(record: &Receipt) -> bool {
    let cache = COMPATIBILITY.get_or_init(|| Mutex::new(BTreeMap::new()));
    let key = (record.bin.id.volume, record.bin.id.object);
    let Ok(mut cache) = cache.lock() else {
        return false;
    };
    *cache.entry(key).or_insert_with(|| {
        record.original_dos_path().is_some_and(|original| {
            fm_recycle_bin::WindowsProvider::new()
                .and_then(|provider| {
                    provider.recognizes(&record.item, &original, record.deleted, &Cancel::default())
                })
                .unwrap_or(false)
        })
    })
}

fn rejected(bin: FileId) -> bool {
    COMPATIBILITY
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .map_or(true, |cache| {
            cache.get(&(bin.volume, bin.object)) == Some(&false)
        })
}

impl Coordinator {
    pub(super) fn recycle_direct(
        &mut self,
        request: &FileRequest,
        tx: &Transaction,
        file: &LocatedFile,
        cancel: &Cancel,
    ) -> io::Result<Option<Recycled>> {
        #[cfg(test)]
        if !self.direct_recycle_test_enabled {
            return Ok(None);
        }
        let parent = platform::locate(
            file.path
                .parent()
                .ok_or_else(|| error("source parent missing"))?,
        )?;
        let _parent = self.target(&parent)?;
        let Some(candidate) = Candidate::prepare(file, cancel)? else {
            return Ok(None);
        };
        if rejected(candidate.bin_id()) {
            #[cfg(test)]
            eprintln!("Shell did not previously confirm direct recycling on this drive");
            return Ok(None);
        }
        self.budget(candidate.size.saturating_add(tx.retained))?;
        let bound = (file.path.as_os_str().len() + parent.path.as_os_str().len())
            .saturating_mul(12)
            .saturating_add(4096);
        self.metadata_budget(tx, bound)?;
        self.recycle_lifecycle_budget(request, tx, bound)?;
        Ok(self
            .place_direct(candidate, cancel)?
            .map(|record| Recycled { record, parent }))
    }

    pub(super) fn place_direct(
        &mut self,
        candidate: Candidate,
        cancel: &Cancel,
    ) -> io::Result<Option<Receipt>> {
        if rejected(candidate.bin_id()) {
            #[cfg(test)]
            eprintln!("Shell did not previously confirm direct recycling on this drive");
            return Ok(None);
        }
        check(cancel)?;
        let mut created = candidate.create_record()?;
        let record = created.receipt.clone();
        let slot = self.reserve_direct(&record, false)?;
        check(cancel)?;
        // A crash here leaves either the original or the same object at the
        // recorded destination. The metadata is durable before the rename.
        created.retain();
        match mutations::rename_leased(&candidate.lease, &record.item.path) {
            Ok(()) => {}
            Err(e) => {
                if !native::handle_at(&candidate.lease, &record.source.path) {
                    return Err(self.freeze_recovery(slot, e));
                }
                created.remove()?;
                self.direct_outcome(
                    slot,
                    &record.source,
                    "original retained before Shell fallback",
                )?;
                return Ok(None);
            }
        }
        drop(created);
        if !native::handle_at(&candidate.lease, &record.item.path) {
            return Err(
                self.freeze_recovery(slot, "direct recycle destination could not be verified")
            );
        }
        // Shell namespace enumeration needs ordinary access to the live item.
        // Any rollback re-leases the exact pair and checks both identities.
        drop(candidate);
        native::notify(&record, false);
        if !verify_shell(&record) {
            #[cfg(test)]
            eprintln!("Shell declined recycle pair");
            let leases = record
                .leases(true)
                .map_err(|e| self.freeze_recovery(slot, e))?;
            if let Err(e) = mutations::rename_leased(&leases.item, &record.source.path) {
                return Err(self.freeze_recovery(slot, e));
            }
            if !native::handle_at(&leases.item, &record.source.path) {
                return Err(self.freeze_recovery(
                    slot,
                    "direct recycle rollback location could not be verified",
                ));
            }
            native::remove_info(&leases.info)?;
            drop(leases);
            native::notify(&record, true);
            self.direct_outcome(
                slot,
                &record.source,
                "Windows did not recognize direct placement; original restored",
            )?;
            return Ok(None);
        }
        self.direct_outcome(slot, &record.item, "direct recycle object verified")?;
        Ok(Some(record))
    }

    pub(super) fn restore_direct(
        &mut self,
        record: &Receipt,
        parent: &LocatedFile,
        cancel: &Cancel,
    ) -> io::Result<(LocatedFile, Inverse, Option<String>)> {
        let _parent = self.target(parent)?;
        let leases = record.leases(true)?;
        let slot = self.reserve_direct(record, true)?;
        check(cancel)?;
        if let Err(e) = mutations::rename_leased(&leases.item, &record.source.path) {
            if !native::handle_at(&leases.item, &record.item.path) {
                return Err(self.freeze_recovery(slot, e));
            }
            return Err(e);
        }
        if !native::handle_at(&leases.item, &record.source.path) {
            return Err(
                self.freeze_recovery(slot, "direct restore destination could not be verified")
            );
        }
        self.direct_outcome(slot, &record.source, "direct restore object verified")?;
        let cleanup = native::remove_info(&leases.info);
        drop(leases);
        native::notify(record, true);
        let file = record.source.clone();
        let inverse = Inverse::RecycleIdentity {
            file: file.clone(),
            parent: parent.clone(),
        };
        Ok((
            file,
            inverse,
            cleanup
                .err()
                .map(|e| format!("Object restored. Recycle metadata cleanup failed: {e}")),
        ))
    }
}
