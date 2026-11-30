//! Bounded complete native membership; all reconciliation remains in Catalog.
use super::*;

// Only the four stage loans can retain these rows. Large directories still use
// the streaming file stage, with no per-directory resident cache.
pub(super) const ROW_LIMIT: usize = 4096;
pub(super) const BYTE_LIMIT: usize = 2 * 1024 * 1024;
#[cfg(test)]static TEST_ENABLED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
pub(super)fn enabled()->bool{#[cfg(test)]{TEST_ENABLED.load(std::sync::atomic::Ordering::SeqCst)}#[cfg(not(test))]{true}}
#[cfg(test)]pub(super)struct TestMode(bool);
#[cfg(test)]impl Drop for TestMode{fn drop(&mut self){TEST_ENABLED.store(self.0,std::sync::atomic::Ordering::SeqCst);}}
#[cfg(test)]pub(super)fn test_mode(on:bool)->TestMode{TestMode(TEST_ENABLED.swap(on,std::sync::atomic::Ordering::SeqCst))}
pub(super) struct Payload {
    pub(super) rows: Vec<Entry>,
    pub(super) proof: crate::stage_pool::InlineProof,
    bytes: usize,
}

fn allocation_bytes(capacity: usize, extra: usize) -> Option<usize> {
    capacity
        .checked_mul(std::mem::size_of::<Entry>())?
        .checked_add(std::mem::size_of::<Payload>())?
        .checked_add(extra)
}

fn entry_bytes(entry: &Entry) -> Option<usize> {
    let extra = match &entry.details.verification {
        EntryVerification::Failed(text) => text.capacity(),
        _ => 0,
    };
    // PathBuf owns an OsString, whose capacity already counts encoded bytes.
    // The temporary native path representation used during import is separate.
    entry.file.path.capacity()
        .checked_add(entry.name.capacity())?
        .checked_add(extra)
}

fn held(rows: &Vec<Entry>, extra: usize) -> Option<usize> {
    rows.iter().try_fold(allocation_bytes(rows.capacity(), extra)?, |bytes, entry| {
        bytes.checked_add(entry_bytes(entry)?)
    })
}

pub(super) enum Collected {
    Complete(Vec<Entry>),
    Spill(Vec<Entry>),
}

pub(super) fn collect(
    mut next: impl FnMut() -> Result<Option<Entry>>,
    cancel: &Cancel,
    extra: usize,
) -> Result<Collected> {
    let mut rows = Vec::with_capacity(64);
    let mut variable = Some(extra);
    if allocation_bytes(rows.capacity(), extra).is_none_or(|bytes| bytes > BYTE_LIMIT) {
        return Ok(Collected::Spill(rows));
    }
    loop {
        if cancel.is_cancelled() {
            return Err("bounded native snapshot cancelled".into());
        }
        let Some(entry) = next()? else { return Ok(Collected::Complete(rows)); };
        let plain = matches!(entry.details.verification, EntryVerification::DirectorySnapshot);
        variable = variable.and_then(|bytes| bytes.checked_add(entry_bytes(&entry)?));
        if rows.len() == ROW_LIMIT {
            // Carry the overflow row to the streaming writer without doubling the Vec.
            rows.reserve_exact(1);
        }
        rows.push(entry);
        let bytes = variable.and_then(|bytes| allocation_bytes(rows.capacity(), bytes));
        if !plain || rows.len() > ROW_LIMIT || bytes.is_none_or(|bytes| bytes > BYTE_LIMIT) {
            return Ok(Collected::Spill(rows));
        }
    }
}

impl Payload {
    pub(super) fn held_bytes(&self) -> usize { self.bytes }

    pub(super) fn new(rows: Vec<Entry>, proof: crate::stage_pool::InlineProof) -> Result<Self> {
        let bytes = held(&rows, proof.held_bytes()).ok_or("inline stage capacity overflow")?;
        if rows.len() > ROW_LIMIT || bytes > BYTE_LIMIT {
            return Err("inline stage capacity exceeded".into());
        }
        Ok(Self { rows, proof, bytes })
    }

    fn validate_retention(&self) -> Result<()> {
        if self.rows.len() > ROW_LIMIT || self.bytes > BYTE_LIMIT
            || held(&self.rows, self.proof.held_bytes()) != Some(self.bytes)
        {
            return Err("inline stage retention changed".into());
        }
        Ok(())
    }

    pub(super) fn copy_into(&self, tx: &rusqlite::Transaction<'_>) -> Result<()> {
        self.validate_retention()?;
        tx.execute_batch("DELETE FROM stage; DELETE FROM bad;").map_err(err)?;
        let mut statement = tx.prepare("INSERT INTO stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?)").map_err(err)?;
        for entry in &self.rows {
            insert(&mut statement, entry)?;
        }
        Ok(())
    }
}

fn insert(statement: &mut rusqlite::Statement<'_>, entry: &Entry) -> Result<()> {
    let base = raw(Path::new(entry.file.path.file_name().ok_or("missing native filename")?));
    let kind = if entry.is_dir {
        String::new()
    } else {
        entry.file.path.extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_default()
    };
    let path = raw(&entry.file.path);
    let key = entry.name.to_lowercase();
    let volume = entry.file.id.volume as i64;
    let object = entry.file.id.object as i64;
    let size = entry.size.min(i64::MAX as u64) as i64;
    let modified = entry.modified_ms as i64;
    let details = serde_json::to_string(&entry.details).map_err(err)?;
    statement.execute(params![base, path, entry.name, key, kind, volume, object,
        entry.is_dir, entry.is_link, size, modified, details]).map_err(err)?;
    Ok(())
}
