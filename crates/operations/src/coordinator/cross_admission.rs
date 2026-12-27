//! New verified copy/retire transactions and legacy same-volume replay.
use super::*;

/// Relocations are optional success metadata, not a complete forward capture.
/// Prove replay from the action roles and captured parents instead. The normal
/// history preflight still verifies actual paths/identities on the worker.
pub(super) fn redo(transaction: Option<&Transaction>) -> io::Result<()> {
    let Some(tx)=transaction.filter(|tx|matches!(tx.command,FileCommand::Transfer(OperationKind::Move))) else{return Ok(());};
    if !tx.cross_moves.is_empty() { return verified_redo(tx); }
    prove_same_volume(tx).map_err(|reason|error(format!("Cross-volume MOVE disabled: entire legacy Redo transaction refused before admission; same-volume provenance unproven: {reason}; Undo remains available for recovery")))
}

struct Rename<'a> {id:FileId,source:&'a Path,destination:&'a Path,pending:bool}
fn prove_same_volume(tx:&Transaction)->Result<(),&'static str> {
    use std::collections::BTreeMap;
    if tx.inverse.is_empty()||tx.inverse.len().saturating_add(tx.completed.len())>DIRECTORY_OPERATION_LIMIT*2 {
        return Err("missing or oversized inverse evidence");
    }
    let mut renames=BTreeMap::new();
    let mut parents=BTreeMap::new();
    let mut volume=None;
    let mut observe=|id:FileId|->Result<(),&'static str>{
        if volume.is_some_and(|v|v!=id.volume){return Err("captured authority or inverse endpoints span volumes");}
        volume=Some(id.volume);Ok(())
    };
    let mut parent=|p:&LocatedFile|->Result<(),&'static str>{
        if !p.path.is_absolute(){return Err("relative parent receipt");}
        let key=path_key(&p.path);
        if parents.insert(key,p.id).is_some_and(|old|old!=p.id){return Err("conflicting parent identities");}
        Ok(())
    };
    for p in &tx.authority {observe(p.id)?;parent(p)?;}
    for (pending,actions) in [(true,&tx.inverse),(false,&tx.completed)] {
        for action in actions {
            match action {
                Inverse::MoveBack{file,original,parent:p,..}|Inverse::MoveBackIdentity{file,original,parent:p}=>{
                    observe(file.id)?;observe(p.id)?;parent(p)?;
                    if !file.path.is_absolute()||!original.is_absolute()||original.parent().is_none_or(|v|path_key(v)!=path_key(&p.path)) {
                        return Err("rename destination does not bind to its parent receipt");
                    }
                    let (source,destination)=if pending{(file.path.as_path(),original.as_path())}else{(original.as_path(),file.path.as_path())};
                    let rename=Rename{id:file.id,source,destination,pending};
                    if renames.insert((file.id.volume,file.id.object),rename).is_some(){return Err("ambiguous repeated rename identity");}
                }
                Inverse::Remove{file,..}=>{
                    observe(file.id)?;
                    if !pending{return Err("completed copy/restore action has no identity-preserving MOVE provenance");}
                }
                Inverse::Restore(saved)=>{
                    observe(saved.shell.file.id)?;observe(saved.parent.id)?;parent(&saved.parent)?;
                    if pending{return Err("pending copy/restore action has no identity-preserving MOVE provenance");}
                    if saved.original.parent().is_none_or(|p|path_key(p)!=path_key(&saved.parent.path))
                        ||saved.shell.parsing.is_empty()
                        ||!saved.shell.file.path.components().any(|c|c.as_os_str().to_string_lossy().eq_ignore_ascii_case("$RECYCLE.BIN")) {
                        return Err("unbound recycled conflict receipt");
                    }
                }
                Inverse::RestoreDirect { .. } | Inverse::RecycleIdentity { .. } => return Err("standalone recycle receipt cannot authorize a MOVE"),
            }
        }
    }
    drop(parent);
    if renames.is_empty(){return Err("no identity-preserving rename receipt; a single observed volume is insufficient");}
    let captured:BTreeMap<_,_>=tx.authority.iter().map(|p|(path_key(&p.path),p.id)).collect();
    let mut destinations=BTreeMap::new();let mut sources=BTreeSet::new();
    for rename in renames.values() {
        let source=path_key(rename.source);let destination=path_key(rename.destination);
        if !sources.insert(source)||destinations.insert(destination,rename).is_some(){return Err("overlapping logical MOVE endpoints");}
        for path in [rename.source,rename.destination] {
            let Some(p)=path.parent() else{return Err("MOVE endpoint lacks parent");};
            if !captured.is_empty()&&!captured.contains_key(&path_key(p)) {
                return Err("captured authority does not cover both rename endpoints");
            }
        }
    }
    if sources.iter().any(|source|destinations.contains_key(source)){return Err("ambiguous chained MOVE endpoints");}
    // A backup may only remove the occupied destination before its rename, or
    // be the reciprocal receipt of such an already-completed removal. Never
    // interpret a pending Restore/completed Remove as an ordinary MOVE.
    let mut backups=BTreeSet::new();
    for (pending,actions) in [(true,&tx.inverse),(false,&tx.completed)] {
        for action in actions {
            let (file,path,p)=match action {
                Inverse::Remove{file,..}=>(file,file.path.as_path(),None),
                Inverse::Restore(s)=>(&s.shell.file,s.original.as_path(),Some(&s.parent)),
                Inverse::MoveBack{..}|Inverse::MoveBackIdentity{..}=>continue,
                Inverse::RestoreDirect { .. } | Inverse::RecycleIdentity { .. } => return Err("standalone recycle receipt cannot authorize a MOVE"),
            };
            let key=path_key(path);
            let Some(rename)=destinations.get(&key) else{return Err("artifact is not a bound rename conflict backup");};
            if file.id==rename.id||pending&&!rename.pending||!backups.insert(key){return Err("ambiguous conflict backup provenance");}
            let Some(dir)=path.parent() else{return Err("conflict destination lacks parent");};
            let Some(parent_id)=parents.get(&path_key(dir)) else{return Err("conflict destination has no parent identity proof");};
            observe(*parent_id)?;
            if p.is_some_and(|p|p.id!=*parent_id){return Err("conflict parent identity differs");}
            if !captured.is_empty()&&captured.get(&path_key(dir))!=Some(parent_id) {
                return Err("conflict destination escaped captured authority");
            }
        }
    }
    // Every relocation supplied by an old checkpoint must agree with an actual
    // rename receipt. Missing entries can never certify copy/retire artifacts.
    for r in &tx.relocations {
        observe(r.source.id)?;observe(r.destination.id)?;
        let Some(rename)=renames.get(&(r.source.id.volume,r.source.id.object)) else{return Err("relocation lacks a matching rename receipt");};
        if r.source.id!=r.destination.id||path_key(&r.source.path)!=path_key(rename.source)||path_key(&r.destination.path)!=path_key(rename.destination) {
            return Err("relocation and rename provenance differ");
        }
    }
    Ok(())
}

// Reconstruct forward order even if Redo stopped between the two actions
// of a copy/retire pair. No extra recycle actions may hitch a ride on a
// matching relocation. No disk I/O from snapshot/can_redo.
fn verified_redo(tx: &Transaction) -> io::Result<()> {
    let invalid = || error(cross_move::HISTORY);
    if tx.batch
        || tx.inverse.is_empty()
        || tx.relocations.is_empty()
        || tx.relocations.len() > DIRECTORY_OPERATION_LIMIT
    {
        return Err(invalid());
    }
    let mut actions = tx
        .completed
        .iter()
        .map(|v| (false, v))
        .chain(tx.inverse.iter().rev().map(|v| (true, v)))
        .peekable();
    let mut proofs = tx.cross_moves.iter();
    let mut ids = std::collections::HashSet::new();
    let mut endpoints = BTreeSet::new();
    let parent = |file: &LocatedFile| {
        file.path.is_absolute()
            && file.path.parent().is_some_and(|dir| {
                tx.authority.is_empty()
                    || tx.authority.iter().any(|p| {
                        p.id.volume == file.id.volume && path_key(&p.path) == path_key(dir)
                    })
            })
    };
    let saved = |s: &Saved, file: &LocatedFile| {
        s.shell.file.id == file.id
            && s.original == file.path
            && s.original.parent() == Some(s.parent.path.as_path())
            && s.parent.id.volume == file.id.volume
            && (tx.authority.is_empty() || tx.authority.contains(&s.parent))
            && !s.shell.parsing.is_empty()
    };
    for r in &tx.relocations {
        let (a, b) = (&r.source, &r.destination);
        if !parent(a)
            || !parent(b)
            || !endpoints.insert(path_key(&a.path))
            || !endpoints.insert(path_key(&b.path))
            || !ids.insert(a.id)
        {
            return Err(invalid());
        }
        // A replacement can first move an unrelated occupant out of the way.
        let replacement = match actions.peek().copied() {
            Some((true, Inverse::Remove { file, .. })) if file.path == b.path => Some(file.id),
            Some((false, Inverse::Restore(s)))
                if s.original == b.path
                    && saved(
                        s,
                        &LocatedFile {
                            id: s.shell.file.id,
                            path: b.path.clone(),
                        },
                    ) =>
            {
                Some(s.shell.file.id)
            }
            _ => None,
        };
        if let Some(id) = replacement {
            if id == b.id || id.volume != b.id.volume || !ids.insert(id) {
                return Err(invalid());
            }
            actions.next();
        }
        let next = actions.next().ok_or_else(invalid)?;
        if a.id == b.id {
            match next {
                (
                    pending,
                    Inverse::MoveBack {
                        file,
                        original,
                        parent,
                        ..
                    }
                    | Inverse::MoveBackIdentity {
                        file,
                        original,
                        parent,
                    },
                ) => {
                    let (from, to) = if pending { (a, b) } else { (b, a) };
                    if file != from
                        || original != &to.path
                        || original.parent() != Some(parent.path.as_path())
                        || parent.id.volume != file.id.volume
                        || (!tx.authority.is_empty() && !tx.authority.contains(parent))
                    {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            }
        } else {
            if !ids.insert(b.id)
                || proofs
                    .next()
                    .is_none_or(|p| p.source != a.id || p.destination != b.id)
            {
                return Err(invalid());
            }
            let copy = match next {
                (true, Inverse::Restore(s)) if saved(s, b) => &s.stamp,
                (false, Inverse::Remove { file, stamp }) if file == b => stamp,
                _ => return Err(invalid()),
            };
            let original = match actions.next() {
                Some((true, Inverse::Remove { file, stamp })) if file == a => stamp,
                Some((false, Inverse::Restore(s))) if saved(s, a) => &s.stamp,
                _ => return Err(invalid()),
            };
            if original.is_empty() || !same_tree(original, copy, false) {
                return Err(invalid());
            }
        }
    }
    if actions.next().is_some() || proofs.next().is_some() {
        return Err(invalid());
    }
    Ok(())
}
