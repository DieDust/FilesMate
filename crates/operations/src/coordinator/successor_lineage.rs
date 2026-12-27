//! Finite explicit-Undo replay. A checksum is not transaction provenance.
use super::*;

fn exact<T:Serialize>(a:&T,b:&T)->io::Result<bool> {
    Ok(serde_json::to_vec(a).map_err(io::Error::other)?==serde_json::to_vec(b).map_err(io::Error::other)?)
}
fn denied()->io::Error {error("successor transaction lineage differs from source/legal explicit Undo receipts")}
fn reciprocal(action:&Inverse,receipt:&ItemReceipt,operation:u64,state:&DurableState)->io::Result<Inverse> {
    let (source,stamp)=current(action);
    let destination=receipt.destination.as_ref().ok_or_else(denied)?;
    if receipt.source.as_ref()!=Some(source)||destination.id!=source.id||receipt.undoable
        ||!matches!(receipt.state,ItemState::Complete|ItemState::Failed(_)) {return Err(denied());}
    match action {
        Inverse::MoveBack{original,..}=>{
            if destination.path!=*original||!receipt.source_removed{return Err(denied());}
            Ok(Inverse::MoveBack{file:destination.clone(),stamp:relocate_manifest(stamp,destination),
                original:source.path.clone(),parent:platform::locate(source.path.parent().ok_or_else(denied)?)?})
        },
        Inverse::MoveBackIdentity{original,..}=>{
            if destination.path!=*original||!receipt.source_removed{return Err(denied());}
            Ok(Inverse::MoveBackIdentity{file:destination.clone(),original:source.path.clone(),
                parent:platform::locate(source.path.parent().ok_or_else(denied)?)?})
        },
        Inverse::Restore(saved)=>{
            if destination.path!=saved.original||!receipt.source_removed{return Err(denied());}
            // Bind the actual Restore observation/publication, not only the final path.
            if !state.shell_recovery.iter().any(|e|e.view.operation==Some(operation)&&e.view.kind=="restore"
                &&e.view.source==*source&&e.view.intended==saved.original&&e.view.resolved.as_ref()==Some(destination)
                &&e.expected==*stamp) {return Err(denied());}
            Ok(Inverse::Remove{file:destination.clone(),stamp:relocate_manifest(stamp,destination)})
        },
        Inverse::RestoreDirect { record, parent } => {
            if destination != &record.source || !receipt.source_removed || !state.shell_recovery.iter().any(|e|
                e.view.operation == Some(operation) && e.view.kind == "direct_restore"
                && e.view.source == *source && e.view.resolved.as_ref() == Some(destination)
                && e.direct.as_ref() == Some(record)) {
                return Err(denied());
            }
            Ok(Inverse::RecycleIdentity { file: destination.clone(), parent: parent.clone() })
        }
        Inverse::RecycleIdentity { .. } => Err(denied()),
        Inverse::Remove{..}=>{
            if receipt.source_removed{return Err(denied());}
            let e=state.shell_recovery.iter().find(|e|e.view.operation==Some(operation)&&e.view.kind=="recycle"
                &&e.view.source==*source&&e.view.intended==source.path&&e.view.resolved.as_ref()==Some(destination)
                &&e.expected==*stamp).ok_or_else(denied)?;
            Ok(Inverse::Restore(Saved{pair:None,shell:mutations::Recycled{file:destination.clone(),parsing:e.view.parsing.clone().ok_or_else(denied)?},
                stamp:relocate_manifest(stamp,destination),original:source.path.clone(),parent:platform::locate(source.path.parent().ok_or_else(denied)?)?}))
        },
    }
}
fn commit(undo:&mut Vec<Transaction>,redo:&mut Vec<Transaction>) {
    if undo.last().is_some_and(|t|t.inverse.is_empty()) {
        let mut tx=undo.pop().unwrap();tx.inverse=std::mem::take(&mut tx.completed);redo.push(tx);
    }
}
/// Replay only receipt-producing history events, never filesystem mutations.
/// Source redo/preserved and all immutable transaction fields remain exact.
pub(super) fn validate(file:&File,origin:&DurableState,state:&DurableState)->io::Result<()> {
    let mut file=file.try_clone()?;file.seek(SeekFrom::Start(0))?;let mut bytes=Vec::new();
    std::io::Read::by_ref(&mut file).take(JOURNAL_LIMIT+1).read_to_end(&mut bytes)?;
    if bytes.len() as u64>JOURNAL_LIMIT{return Err(denied());}
    let mut undo=origin.undo.clone();let mut redo=origin.redo.clone();let mut seen=origin.seen.clone();
    let mut active=None;let mut commits=0;let mut touched=false;
    for line in bytes.split(|b|*b==b'\n').filter(|l|!l.is_empty()) {
        let row:serde_json::Value=serde_json::from_slice(line).map_err(io::Error::other)?;
        match row["event"].as_str() {
            Some("history_begin")=>{
                let request:FileRequest=serde_json::from_value(row["request"].clone()).map_err(io::Error::other)?;
                let id=request.captured.id;
                if commits==0||active.is_some()||row["direction"]!="Undo"||!matches!(request.command,FileCommand::Undo)
                    ||request.schema!=OPERATION_SCHEMA||!request.captured.sources.is_empty()||id<=seen.last().copied().unwrap_or(0)
                    ||seen.len()>=ENTRY_LIMIT {return Err(denied());}
                seen.insert(id);active=Some(id);touched=false;
            },
            Some("history_step")=>{
                let operation=active.ok_or_else(denied)?;
                if row["operation"].as_u64()!=Some(operation)||row["direction"]!="Undo" {return Err(denied());}
                let receipt:ItemReceipt=serde_json::from_value(row["receipt"].clone()).map_err(io::Error::other)?;
                let tx=undo.last_mut().ok_or_else(denied)?;
                if tx.batch||tx.blocked{return Err(denied());}
                let action=tx.inverse.pop().ok_or_else(denied)?;
                tx.completed.push(reciprocal(&action,&receipt,operation,state)?);touched=true;
            },
            Some("batch_undo_terminal")=>{
                let operation=active.ok_or_else(denied)?;
                let report:FileReport=serde_json::from_value(row["report"].clone()).map_err(io::Error::other)?;
                if report.operation!=operation||!matches!(report.command,FileCommand::Undo)||touched{return Err(denied());}
                if report.items.iter().all(|r|matches!(r.state,ItemState::Complete)) {
                    let mut tx=undo.pop().ok_or_else(denied)?;
                    if !tx.batch||!tx.completed.is_empty()||report.items.len()!=tx.inverse.len(){return Err(denied());}
                    let mut inverse=Vec::new();
                    for (a,r) in tx.inverse.iter().zip(&report.items) {
                        let mut back=reciprocal(a,r,operation,state)?;
                        // The real atomic batch consumer retains its same-parent lease.
                        match (&mut back,a) {(Inverse::MoveBack{parent,..},Inverse::MoveBack{parent:p,..})=>*parent=p.clone(),_=>return Err(denied())}
                        inverse.push(back);
                    }
                    tx.inverse=inverse;redo.push(tx);touched=true;
                }
            },
            Some("history_commit")=>{
                if active.is_some(){commit(&mut undo,&mut redo);}
                let candidate:DurableState=serde_json::from_value(row["state"].clone()).map_err(io::Error::other)?;
                if candidate.successor!=state.successor||!exact(&candidate.undo,&undo)?||!exact(&candidate.redo,&redo)?
                    ||!exact(&candidate.preserved,&origin.preserved)?||candidate.seen!=seen
                    ||candidate.retained!=origin.retained||candidate.archived_transactions!=origin.archived_transactions {
                    return Err(denied());
                }
                commits+=1;active=None;touched=false;
            },
            _=>(),
        }
    }
    if commits==0||active.is_some()||!exact(&state.undo,&undo)?||!exact(&state.redo,&redo)?||state.seen!=seen {return Err(denied());}
    Ok(())
}
