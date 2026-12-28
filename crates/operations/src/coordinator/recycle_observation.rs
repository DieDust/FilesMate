//! Keep every observed recovery location for Shell and direct NTFS recycling.
use super::*;
use super::pinned_file::PinnedFile;
use super::tree_manifest::Reader;

pub(super) struct Retired {
    pub saved: Saved,
    pub failure: Option<String>,
}
fn missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
}
impl Coordinator {
    pub(super) fn saved(&mut self, file: &LocatedFile, stamp: Vec<Stamp>, cancel: &Cancel) -> io::Result<Retired> {
        let reader = if tree_manifest::summarized(&stamp) { Reader::for_tree(file, &file.path) } else { Reader::default() };
        self.saved_with_proof(file, stamp, None, reader, cancel)
    }

    pub(super) fn saved_with_proof(&mut self, file: &LocatedFile, stamp: Vec<Stamp>,
        pinned: Option<&PinnedFile>, reader: Reader, cancel: &Cancel) -> io::Result<Retired> {
        self.retire_checked(file, stamp, pinned, reader, cancel, |_| Ok(()))
    }

    pub(super) fn saved_guarded(&mut self, file:&LocatedFile, stamp:Vec<Stamp>, cancel:&Cancel,
        mut guard:impl FnMut(&[Stamp])->io::Result<()>) -> io::Result<Retired> {
        if !stamp.first().is_some_and(|root| root.directory) {
            return self.retire_checked(file, stamp, None, Reader::default(), cancel, guard);
        }
        // The Shell can rewrite inherited permissions as soon as it recycles a
        // directory. Use the existing checked, same-volume NTFS pair when
        // possible. Revalidate both trees if Windows must take over.
        let parent = platform::locate(file.path.parent().ok_or_else(|| error("source parent missing"))?)?;
        let _parent = self.target(&parent)?;
        check(cancel)?;
        if !verify_receipt(file, &stamp, cancel, None)? {
            return Err(error(cross_move::VERIFY));
        }
        guard(&stamp)?;
        if let Some(candidate) = platform::direct_recycle::Candidate::prepare_move(file, cancel)?
            && let Some(pair) = self.place_direct(candidate, cancel)?
        {
            let shell = mutations::Recycled {
                file: pair.item.clone(),
                parsing: pair.item.path.to_str().expect("validated recycle path").to_owned(),
            };
            let stamp = relocate_manifest(&stamp, &shell.file);
            let pair = cross_move::Pair::bind(pair, &stamp).ok().map(Box::new);
            let verified = pair.is_some() && missing(&file.path)
                && verify_receipt(&shell.file, &stamp, &Cancel::default(), None).unwrap_or(false);
            return Ok(Retired {
                saved: Saved { pair, shell, stamp, original:file.path.clone(), parent },
                failure: (!verified).then(|| cross_move::VERIFY.to_owned()),
            });
        }
        self.retire_checked(file, stamp, None, Reader::default(), cancel, guard)
    }

    fn retire_checked(&mut self, file: &LocatedFile, stamp: Vec<Stamp>,
        pinned: Option<&PinnedFile>, reader: Reader, cancel: &Cancel,
        guard: impl FnOnce(&[Stamp]) -> io::Result<()>) -> io::Result<Retired> {
        let parent = platform::locate(file.path.parent().ok_or_else(|| error("source parent missing"))?)?;
        let _parent = self.target(&parent)?;
        check(cancel)?;
        let unchanged = match pinned {
            Some(pinned) => { platform::verify(file)?; pinned.unchanged()? }
            None => same_tree(&stamp, &reader.reread(file, cancel, None, &stamp)?, true),
        };
        if !unchanged {
            return Err(error("object changed immediately before recycling; no mutation performed"));
        }
        guard(&stamp)?;
        self.log_recycle_before(file, &stamp)?;
        let slot = self.reserve_recovery("recycle", file, &file.path, None, None, &stamp)?;
        let observation = mutations::recycle_observed(file, cancel);
        let observation = match observation {
            Ok(value) => value,
            Err(error) => {
                if !verify_receipt(file, &stamp, &Cancel::default(), None).unwrap_or(false) {
                    return Err(self.freeze_recovery(slot, error));
                }
                return Err(error);
            }
        };
        #[cfg(test)]
        let observation={
            let mut observation=observation;
            if self.shell_failure_after_receipt && observation.completed.is_some() {
                observation.failure=Some("controlled aggregate failure after real owned item receipt".into());
            }
            observation
        };
        let shell = self.settle_recycle_observation(slot, observation, file, &stamp, pinned, reader)?;
        let relocated = if let Some(pinned) = pinned {
            // Shell returned the same, still-leased NTFS object. Retain the
            // original content proof at its observed location.
            match pinned.unchanged() {
                Ok(true) => Ok(relocate_manifest(&stamp, &shell.file)),
                Ok(false) => Err(error("recycled content proof changed")),
                Err(error) => Err(error),
            }
        } else {
            reader.reread(&shell.file, &Cancel::default(), None, &stamp)
        };
        let recycled_stamp = match relocated {
            Ok(tree) => tree,
            Err(error) => return Err(self.freeze_recovery(slot, error)),
        };
        if shell.file.id!=file.id || !missing(&file.path) || !same_tree(&stamp,&recycled_stamp,true) {
            return Err(self.freeze_recovery(slot, "observed recycle identity/content or original-path state differs"));
        }
        self.recovery[slot].view.phase = "recycle identity and tree verified".into();
        let failure = self.recovery[slot].view.aggregate_failure.clone();
        self.log_recycled(file, &shell, &recycled_stamp, &failure)
            .map_err(|e| self.freeze_recovery(slot, e))?;
        Ok(Retired { saved:Saved {pair:None,shell,stamp:recycled_stamp,original:file.path.clone(),parent}, failure })
    }

    pub(super) fn settle_recycle_observation(&mut self, slot: usize, observation: mutations::ShellObservation,
        source: &LocatedFile, stamp: &[Stamp], pinned: Option<&PinnedFile>, reader: Reader,
    ) -> io::Result<mutations::Recycled> {
        let refusal = observation.recycle_refusal.filter(|kind| {
            // E_FAIL is only evidence of a failed call. Require a non-ambiguous
            // captured identity and a matching proof before testing retention.
            let identified = !matches!(kind, mutations::RecycleRefusal::Unspecified | mutations::RecycleRefusal::RemovableBin)
                || (source.id.volume != 0 && source.id.object != 0
                    && observation.failure.is_some()
                    && stamp.first().is_some_and(|root| root.file == *source));
            identified && observation.completed.is_none() && observation.observed.is_none()
        });
        self.own_observation(slot, observation);
        if let Some(refusal) = refusal {
            // The captured object and its content must still verify in place.
            let checked = match pinned {
                Some(pinned) => platform::verify(source).and_then(|_| pinned.unchanged()),
                None => reader.reread(source, &Cancel::default(), None, stamp)
                    .map(|now| same_tree(stamp, &now, true)),
            };
            match &checked {
                Ok(true) => mutations::recycle_diagnostics::original("intact", None),
                Ok(false) => mutations::recycle_diagnostics::original("changed", None),
                Err(e) => mutations::recycle_diagnostics::original("read_failed", e.raw_os_error()),
            }
            if matches!(checked, Ok(true)) {
                self.recovery[slot].view.phase = recovery_state::RETAINED.into();
                self.log_observation(slot)?;
                return Err(refusal.retained_error());
            }
        }
        self.log_observation(slot)?;
        self.recovery_shell(slot).map_err(|e| self.freeze_recovery(slot, e))
    }
    pub(super) fn restore_saved(&mut self, saved:&Saved, cancel:&Cancel) -> io::Result<(LocatedFile,Vec<Stamp>,Option<String>)> {
        if saved.shell.file.id.volume != saved.parent.id.volume {
            return Err(error("cross-volume restore disabled; original recycle receipt retained"));
        }
        // Shell restores to a unique intermediate name with collision-renaming
        // enabled. Publication to the original name uses the owned handle and
        // ReplaceIfExists=false. A vacancy precheck supplies no such guarantee.
        let mut name = std::ffi::OsString::from(format!(".fm-restore-{}-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos(),
            IDS.fetch_add(1,Ordering::Relaxed)));
        if let Some(extension) = saved.original.extension() { name.push("."); name.push(extension); }
        let stage = saved.parent.path.join(name);
        let slot = self.reserve_recovery("restore", &saved.shell.file, &saved.original, Some(&stage), Some(&saved.shell.parsing), &saved.stamp)?;
        #[cfg(test)]
        if let Some(probe)=self.restore_stage_probe.as_mut(){probe(&stage);}
        let observation = match mutations::restore_recycled_observed(&saved.shell,&stage,cancel) {
            Ok(value) => value,
            Err(e) => return Err(self.freeze_recovery(slot, e)),
        };
        self.own_observation(slot, observation);
        self.log_observation(slot)?;
        let completed = self.recovery_shell(slot).map_err(|e| self.freeze_recovery(slot, e))?;
        if completed.file.id != saved.shell.file.id || path_key(&completed.file.path) != path_key(&stage) || !missing(&saved.shell.file.path) {
            return Err(self.freeze_recovery(slot, "restore staging identity or path differs"));
        }
        if let Some(failure) = self.recovery[slot].view.aggregate_failure.clone() {
            return Err(self.freeze_recovery(slot, failure));
        }
        let lease = mutations::batch_lease(&completed.file.path).map_err(|e| self.freeze_recovery(slot,e))?;
        if !verify_receipt(&completed.file, &saved.stamp, &Cancel::default(), Some(&lease))
            .map_err(|e|self.freeze_recovery(slot,e))? {
            return Err(self.freeze_recovery(slot,"restore staging tree differs"));
        }
        self.log(serde_json::json!({"event":"before_restore_publication","source":completed.file,"destination":saved.original}))
            .map_err(|e|self.freeze_recovery(slot,e))?;
        #[cfg(test)]
        if let Some(probe)=self.restore_publish_probe.as_mut(){probe(&saved.original);}
        mutations::rename_leased(&lease,&saved.original).map_err(|e|self.freeze_recovery(slot,e))?;
        let restored=LocatedFile{id:completed.file.id,path:saved.original.clone()};
        // Own the final location immediately after rename, before verification I/O.
        self.recovery[slot].view.resolved=Some(restored.clone());
        self.recovery[slot].view.parsing=None; // the Shell staging parsing name is now stale
        self.recovery[slot].view.phase="published by no-replace handle rename; verification pending".into();
        self.record_recovery(slot,2,"restore_publication_observation")?;
        let stamp=relocate_manifest(&saved.stamp,&restored);
        if !verify_receipt(&restored, &stamp, &Cancel::default(), Some(&lease))
            .map_err(|e|self.freeze_recovery(slot,e))? {
            return Err(self.freeze_recovery(slot,"published restore tree differs"));
        }
        self.recovery[slot].view.phase="restore publication verified".into();
        Ok((restored,stamp,None))
    }
}

pub(super) fn known_retirement(actions:&[Inverse],source:&LocatedFile)->bool {
    missing(&source.path) && actions.iter().any(|action|match action {
        Inverse::Restore(saved)=>saved.original==source.path && saved.shell.file.id==source.id,
        Inverse::RestoreDirect { record, .. } => &record.source == source,
        Inverse::MoveBack{file,original,..}|Inverse::MoveBackIdentity{file,original,..}=>original==&source.path && file.id==source.id,
        _=>false,
    })
}
