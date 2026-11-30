//! Pure operation-card copy. Receipts remain authoritative; no filesystem access.
use super::{HistoryEntry, HistoryDirection};
use fm_contracts::{FileCommand, OperationKind};
pub(super) struct Summary {pub name:String,pub destination:String,pub tooltip:String,pub transition:String}
pub(super) fn receipt_page(items:usize,requested:usize)->std::ops::Range<usize>{
    let page=requested.min(items.div_ceil(8).max(1)-1);
    let start=page*8;
    start..start.saturating_add(8).min(items)
}
pub(super) fn for_entry(entry:&HistoryEntry)->Summary {
    filtered(entry, |_| true)
}
pub(super) fn filtered(entry: &HistoryEntry, visible: impl Fn(usize) -> bool) -> Summary {
    let items = || entry.report.items.iter().enumerate().filter(|(index, _)| visible(*index)).map(|(_, item)| item);
    let item = items().rev().find(|item| item.destination.is_some() || item.source.is_some());
    let count = items().count();
    let recycled=matches!(entry.report.command,FileCommand::Recycle) || (entry.direction==Some(HistoryDirection::Undo) && item.and_then(|i|i.destination.as_ref()).is_some_and(|f|
        f.path.components().nth(2).is_some_and(|part|part.as_os_str().to_string_lossy().eq_ignore_ascii_case("$Recycle.Bin"))));
    let location=item.and_then(|i|if recycled {i.source.as_ref().or(i.destination.as_ref())}else{i.destination.as_ref().or(i.source.as_ref())});
    let name=location.and_then(|f|f.path.file_name()).map(|s|s.to_string_lossy().into_owned())
        .unwrap_or_else(||super::title(entry).to_owned());
    let name=if count > 1 {fm_settings::localization::format("history.card.more",&[("name",name),("count",count.to_string())])}else{name};
    let folder=item.and_then(|i|i.destination.as_ref()).and_then(|f|f.path.parent())
        .map(|p|p.file_name().map(|n|n.to_string_lossy().into_owned()).unwrap_or_else(||p.display().to_string()));
    let destination=if recycled {if entry.direction==Some(HistoryDirection::Undo) {fm_settings::localization::tr("history.card.undo_recycled").to_owned()} else {super::title(entry).to_owned()}}else if let Some(folder)=folder {
        let key=match entry.direction {
            Some(HistoryDirection::Undo)=>Some("history.card.undo_to"),
            Some(HistoryDirection::Redo)=>Some("history.card.redo_to"),
            None=>match entry.report.command {FileCommand::Transfer(OperationKind::Move)=>Some("history.card.move_to"),FileCommand::Transfer(OperationKind::Copy)=>Some("history.card.copy_to"),_=>None},
        };
        key.map(|key|fm_settings::localization::format(key,&[("folder",folder.clone())]))
            .unwrap_or_else(||format!("{} · {folder}",super::title(entry)))
    }else{super::title(entry).to_owned()};
    let mut paths=Vec::new();
    for item in items().take(16) {
        if let Some(source)=&item.source {paths.push(fm_settings::localization::format("history.card.source",&[("path",source.path.display().to_string())]));}
        if let Some(target)=&item.destination {paths.push(fm_settings::localization::format("history.card.destination",&[("path",target.path.display().to_string())]));}
    }
    let transition=if recycled{destination.clone()}else if let Some(item)=item{
        let folder=|file:&fm_contracts::LocatedFile|file.path.parent().map(|p|p.file_name().map(|v|v.to_string_lossy().into_owned()).unwrap_or_else(||p.display().to_string())).unwrap_or_default();
        match (&item.source,&item.destination){
            (Some(source),Some(target)) if matches!(item.state,fm_contracts::ItemState::Complete)=>{
                if matches!(entry.report.command,FileCommand::Rename{..}|FileCommand::BatchRename{..}){
                    format!("{} → {}",source.path.file_name().unwrap_or_default().to_string_lossy(),target.path.file_name().unwrap_or_default().to_string_lossy())
                }else{format!("{} → {}",folder(source),folder(target))}
            }
            (_,Some(target)) if !matches!(item.state,fm_contracts::ItemState::Complete)=>fm_settings::localization::format("history.card.target_unconfirmed",&[("folder",folder(target))]),
            (Some(source),_)=>folder(source),
            _=>destination.clone(),
        }
    }else{destination.clone()};
    Summary{name,destination,tooltip:paths.join("\n"),transition}
}
#[cfg(test)] mod tests {
    use super::*;use fm_contracts::{FileId,FileReport,ItemReceipt,ItemState,LocatedFile};
    fn entry()->HistoryEntry {HistoryEntry{direction:None,relocations:vec![],report:FileReport{operation:7,command:FileCommand::Transfer(OperationKind::Move),items:vec![ItemReceipt{item:0,source:Some(LocatedFile{id:FileId{volume:1,object:1},path:r"C:\source\Quarterly notes.txt".into()}),destination:Some(LocatedFile{id:FileId{volume:1,object:1},path:r"C:\Reviewed documents\Quarterly notes.txt".into()}),state:ItemState::Complete,source_removed:true,undoable:true}],undo_depth:1,changed:vec![]}}}
    #[test] fn receipt_details_cover_every_file_once_and_clamp_a_previous_operations_page(){
        assert_eq!(receipt_page(0,usize::MAX),0..0);
        assert_eq!(receipt_page(3,80),0..3);
        assert_eq!((0..3).flat_map(|page|receipt_page(17,page)).collect::<Vec<_>>(),(0..17).collect::<Vec<_>>());
        assert_eq!(receipt_page(17,usize::MAX),16..17);
    }
    #[test] fn filename_and_destination_replace_absolute_path_rows_but_hover_keeps_both_paths() {
        let s=for_entry(&entry());assert_eq!(s.name,"Quarterly notes.txt");assert!(s.destination.contains("Reviewed documents"));assert!(!s.destination.contains("C:"));assert!(s.tooltip.contains(r"C:\source\Quarterly notes.txt"));assert!(s.tooltip.contains(r"C:\Reviewed documents\Quarterly notes.txt"));
    }
    #[test] fn failed_source_only_receipt_does_not_claim_a_completed_destination() {
        let mut e=entry();e.report.items[0].destination=None;e.report.items[0].state=ItemState::Failed("denied".into());let s=for_entry(&e);assert_eq!(s.name,"Quarterly notes.txt");assert_eq!(s.destination,super::super::title(&e));
    }
    #[test] fn undo_of_a_created_item_keeps_its_name_instead_of_internal_recycle_storage() {
        let mut e=entry();e.direction=Some(HistoryDirection::Undo);
        e.report.items[0].source.as_mut().unwrap().path=r"C:\source\Quarterly notes.txt".into();
        e.report.items[0].destination.as_mut().unwrap().path=r"C:\$Recycle.Bin\S-1-5-21-owned\$ROWNED".into();
        let s=for_entry(&e);assert_eq!(s.name,"Quarterly notes.txt");assert!(!s.destination.contains("S-1-5"));assert!(!s.name.contains("$R"));assert!(s.tooltip.contains("$ROWNED"));
    }
    #[test] fn recycle_and_redo_show_original_name_not_storage_token() {
        for direction in [None,Some(HistoryDirection::Redo)] {
            let mut e=entry();e.direction=direction;e.report.command=FileCommand::Recycle;
            e.report.items[0].destination.as_mut().unwrap().path=r"C:\$Recycle.Bin\S-1-5-21-owned\$RA0IRHN".into();
            let summary=for_entry(&e);assert_eq!(summary.name,"Quarterly notes.txt");
            assert!(!summary.destination.contains("S-1-5"));assert!(!summary.transition.contains("$R"));
            assert!(summary.tooltip.contains("$RA0IRHN"));
        }
    }
    #[test] fn failed_recycle_keeps_original_name_and_authoritative_failure() {
        let mut e=entry();e.report.command=FileCommand::Recycle;
        e.report.items[0].state=ItemState::Failed("access denied".into());e.report.items[0].destination=None;
        assert_eq!(for_entry(&e).name,"Quarterly notes.txt");
        assert!(matches!(&e.report.items[0].state,ItemState::Failed(reason) if reason=="access denied"));
    }
    #[test] fn an_unconfirmed_destination_is_not_rendered_as_a_completed_move(){
        let mut e=entry();e.report.items[0].state=ItemState::OutcomeUnknown("pending".into());
        assert!(!for_entry(&e).transition.contains(" → "));
        e.report.items[0].state=ItemState::Failed("denied".into());assert!(!for_entry(&e).transition.contains(" → "));
        e.report.items[0].state=ItemState::Complete;assert!(for_entry(&e).transition.contains(" → "));
    }
    #[test] fn multiple_items_and_undo_keep_explicit_summary_and_paths() {
        let mut e=entry();e.direction=Some(HistoryDirection::Undo);e.report.items.push(e.report.items[0].clone());let s=for_entry(&e);assert!(s.name.contains("Quarterly notes.txt")&&s.name.contains('2'));assert!(s.destination.contains("Reviewed documents"));assert_eq!(s.tooltip.lines().count(),4);
    }
}
