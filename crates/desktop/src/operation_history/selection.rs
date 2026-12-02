//! Exact receipt binding, independent of row position and undo transaction identity.
use fm_operations::coordinator::history::{HistoryDirection,HistoryEntry};
pub type Key=(u64,u8);
/// None selects the receipt card; a file index selects just that detail.
pub type Pick = (Key, Option<usize>);
pub(super) fn picked_content(rows: &[HistoryEntry], pick: Pick) -> Option<Vec<u8>> {
    let entry = unique(rows, pick.0)?;
    if let Some(index) = pick.1 {
        let mut writer = Limited(Vec::new());
        serde_json::to_writer(&mut writer, entry.report.items.get(index)?).ok()?;
        Some(writer.0)
    } else { content(entry) }
}
pub fn key(e:&HistoryEntry)->Key{(e.report.operation,match e.direction{None=>0,Some(HistoryDirection::Undo)=>1,Some(HistoryDirection::Redo)=>2})}
pub fn unique(rows:&[HistoryEntry],wanted:Key)->Option<&HistoryEntry>{
    let mut found=rows.iter().filter(|e|key(e)==wanted);let entry=found.next()?;
    if found.next().is_some(){None}else{Some(entry)}
}
struct Limited(Vec<u8>);
impl std::io::Write for Limited{
    fn write(&mut self,b:&[u8])->std::io::Result<usize>{
        if self.0.len().saturating_add(b.len())>8*1024*1024{return Err(std::io::Error::other("receipt exceeds display binding budget"));}
        self.0.extend_from_slice(b);Ok(b.len())
    }
    fn flush(&mut self)->std::io::Result<()>{Ok(())}
}
pub(super) fn content(e:&HistoryEntry)->Option<Vec<u8>>{let mut writer=Limited(Vec::new());serde_json::to_writer(&mut writer,e).ok()?;Some(writer.0)}
#[derive(Default)]
pub struct Selection{pub key:Option<Key>,content:Vec<u8>,pub revision:u64,pub snapshot_revision:u64}
impl Selection{
    pub fn toggle(&mut self,rows:&[HistoryEntry],wanted:Key)->bool{
        let Some(entry)=unique(rows,wanted)else{self.clear();return false;};
        if self.key==Some(wanted){self.clear();return true;}
        let Some(content)=content(entry)else{self.clear();return false;};
        self.key=Some(wanted);self.content=content;self.revision=self.revision.wrapping_add(1);true
    }
    pub fn clear(&mut self){self.key=None;self.content.clear();self.revision=self.revision.wrapping_add(1);}
    pub fn toggle_at(&mut self,rows:&[HistoryEntry],wanted:Key,snapshot_revision:u64)->bool{
        if self.snapshot_revision!=snapshot_revision{return false;}self.toggle(rows,wanted)
    }
    pub fn reconcile(&mut self,rows:&[HistoryEntry]){
        self.snapshot_revision=self.snapshot_revision.wrapping_add(1);
        if let Some(wanted)=self.key{
            if unique(rows,wanted).and_then(content).as_deref()!=Some(self.content.as_slice()){self.clear();}
        }
    }
    pub fn page_allowed(&self,key:Key,revision:u64)->bool{self.key==Some(key)&&self.revision==revision}
}
#[cfg(test)]mod tests{
    use super::*;use fm_contracts::{FileCommand,FileReport,ItemReceipt,ItemState,OperationKind};
    fn entry(id:u64)->HistoryEntry{HistoryEntry{direction:None,relocations:vec![],recorded_at_ms:None,report:FileReport{operation:id,command:FileCommand::Transfer(OperationKind::Copy),items:vec![ItemReceipt{item:0,source:None,destination:None,state:ItemState::Complete,source_removed:false,undoable:true}],undo_depth:1,changed:vec![]}}}
    #[test]fn repeated_toggle_and_refresh_preserve_collapsed_state(){let rows=vec![entry(1)];let mut s=Selection::default();s.reconcile(&rows);assert_eq!(s.key,None);assert!(s.toggle(&rows,(1,0)));assert!(s.toggle(&rows,(1,0)));s.reconcile(&rows);assert_eq!(s.key,None);}
    #[test]fn reorder_does_not_rebind_details(){let a=entry(1);let b=entry(2);let mut s=Selection::default();s.toggle(&[a.clone(),b.clone()],(1,0));let rev=s.revision;s.reconcile(&[b,a]);assert_eq!(s.key,Some((1,0)));assert_eq!(s.revision,rev);}
    #[test]fn changed_payload_or_removed_receipt_closes(){let a=entry(1);let mut s=Selection::default();s.toggle(&[a.clone()],(1,0));let mut replacement=a.clone();replacement.report.items[0].state=ItemState::Failed("real reason".into());s.reconcile(&[replacement]);assert_eq!(s.key,None);s.toggle(&[a],(1,0));s.reconcile(&[]);assert_eq!(s.key,None);}
    #[test]fn duplicate_identity_is_never_arbitrarily_selected(){let a=entry(1);let mut s=Selection::default();assert!(!s.toggle(&[a.clone(),a.clone()],(1,0)));s.toggle(&[a.clone()],(1,0));s.reconcile(&[a.clone(),a]);assert_eq!(s.key,None);}
    #[test]fn undo_redo_directions_and_stale_paging_are_isolated(){let a=entry(1);let mut undo=a.clone();undo.direction=Some(HistoryDirection::Undo);let rows=[a,undo];let mut s=Selection::default();s.toggle(&rows,(1,0));let rev=s.revision;s.toggle(&rows,(1,1));assert!(!s.page_allowed((1,0),rev));assert!(s.page_allowed((1,1),s.revision));s.clear();assert!(!s.page_allowed((1,1),s.revision));}
    #[test]fn stale_disclosure_cannot_bind_replacement_payload(){let a=entry(1);let mut s=Selection::default();s.reconcile(&[a.clone()]);let revision=s.snapshot_revision;let mut replacement=a;replacement.report.items[0].state=ItemState::Failed("replacement".into());s.reconcile(&[replacement.clone()]);assert!(!s.toggle_at(&[replacement.clone()],(1,0),revision));assert_eq!(s.key,None);assert!(s.toggle_at(&[replacement],(1,0),s.snapshot_revision));}

    #[test]fn hiding_content_binding_does_not_match_replaced_receipt(){
        let original=entry(7);let saved=content(&original).unwrap();let mut changed=original.clone();
        changed.report.items[0].state=ItemState::Failed("new result".into());
        assert_eq!(content(&original).as_deref(),Some(saved.as_slice()));
        assert_ne!(content(&changed).as_deref(),Some(saved.as_slice()));
        assert!(unique(&[original.clone(),original],(7,0)).is_none());
    }
}
