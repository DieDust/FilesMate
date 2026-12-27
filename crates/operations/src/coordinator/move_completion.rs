//! Worker-produced live proof. Disk history cannot deserialize a native success receipt.
use super::*;

#[derive(Clone,Debug)]
pub struct MoveProof {
    operation:u64,
    target:LocatedFile,
    sources:Vec<LocatedFile>,
    destinations:Vec<LocatedFile>,
}
impl MoveProof {
    pub fn matches(&self,intent:&OperationIntent,report:&FileReport)->bool {
        intent.kind==OperationKind::Move && self.operation==intent.id && report.operation==intent.id
            && intent.target==self.target && intent.sources==self.sources && report.items.len()==self.sources.len()
            && matches!(report.command,FileCommand::Transfer(OperationKind::Move))
            && report.items.iter().zip(self.sources.iter().zip(&self.destinations)).all(|(r,(s,d))|
                r.source.as_ref()==Some(s) && r.destination.as_ref()==Some(d) && matches!(r.state,ItemState::Complete)
                    && r.source_removed && r.undoable)
    }
}
impl Coordinator {
    pub(super) fn checked_move_proof(&self,request:&FileRequest,report:&FileReport,cancel:&Cancel)->io::Result<Option<MoveProof>> {
        let intent=&request.captured;
        if !matches!(request.command,FileCommand::Transfer(OperationKind::Move)) || self.uncertain
            || report.items.len()!=intent.sources.len() || intent.sources.is_empty()
            || report.items.iter().any(|r|!matches!(r.state,ItemState::Complete)||!r.source_removed||!r.undoable) {
            return Ok(None);
        }
        check(cancel)?;
        let tx=self.undo.iter().find(|t|t.id==intent.id&&!t.blocked&&t.completed.is_empty())
            .ok_or_else(||error("completed move has no active inverse transaction"))?;
        platform::verify(&intent.target)?;
        let mut destinations=Vec::new();
        for (source,item) in intent.sources.iter().zip(&report.items) {
            let destination=item.destination.as_ref().ok_or_else(||error("move destination omitted"))?;
            if item.source.as_ref()!=Some(source) || !recycle_observation::known_retirement(&tx.inverse,source)
                || destination.path.parent().and_then(|p|platform::locate(p).ok()).is_none_or(|p|p.id!=intent.target.id)
                || !tx.relocations.iter().any(|r|r.source==*source&&r.destination==*destination) {
                return Err(error("move source/destination/retirement pairing differs"));
            }
            if !self.across(source,&intent.target) {
                let by_identity=tx.inverse.iter().any(|a|matches!(a,
                    Inverse::MoveBackIdentity{file,original,..} if file==destination&&original==&source.path));
                let intact=if by_identity {platform::verify(destination).is_ok()} else {
                    let current=manifest(destination,cancel)?;
                    tx.inverse.iter().any(|a|matches!(a, Inverse::MoveBack{file,stamp,original,..}
                        if file==destination&&original==&source.path&&same_tree(stamp,&current,true)))
                };
                if destination.id!=source.id || !intact {
                    return Err(error("same-volume move terminal content or identity differs"));
                }
            } else {
                let current=manifest(destination,cancel)?;
                let published=tx.inverse.iter().find_map(|a|match a {Inverse::Remove{file,stamp} if file==destination=>Some(stamp),_=>None})
                    .ok_or_else(||error("cross-volume publication proof missing"))?;
                let saved=tx.inverse.iter().find_map(|a|match a {Inverse::Restore(s) if s.original==source.path&&s.shell.file.id==source.id=>Some(s),_=>None})
                    .ok_or_else(||error("cross-volume source recovery receipt missing"))?;
                let proof = cross_move::Receipt::find(tx, source.id)
                    .filter(|proof| proof.destination == destination.id).ok_or_else(|| error(cross_move::VERIFY))?;
                proof.check_metadata(source.id, &saved.stamp, true, cancel)?;
                proof.verify(destination.id, &current, cancel)?;
                if destination.id.volume!=intent.target.id.volume || !same_tree(published,&current,true)
                    || !same_tree(&saved.stamp,&manifest(&saved.shell.file,cancel)?,true)
                    || !same_copied_tree(&saved.stamp, &current, &intent.target.path)
                    || platform::locate(Path::new(&saved.shell.parsing))?.id!=source.id {
                    return Err(error("cross-volume terminal integrity or recovery receipt differs"));
                }
            }
            destinations.push(destination.clone());
        }
        Ok(Some(MoveProof {operation:intent.id,target:intent.target.clone(),sources:intent.sources.clone(),destinations}))
    }
}
