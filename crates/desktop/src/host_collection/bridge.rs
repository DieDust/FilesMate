//! Thin host boundary around the delivered collection model and existing operation contracts.
use fm_application::collection::{Captured, Collection, Controller};
use fm_contracts::*;
use fm_settings::{Preferences, Snapshot};
use std::sync::mpsc::SyncSender;
/// Shared by cloned payloads, including nested drop targets. Each gesture is admitted once.
#[derive(Clone,Default)]
pub struct DropClaim { taken:std::sync::Arc<std::sync::atomic::AtomicBool>, source:Option<(Cancel,Cancel)> }
impl DropClaim {
    pub fn bound(session:Cancel,intent:Cancel)->Self {Self{taken:Default::default(),source:Some((session,intent))}}
    pub fn valid(&self)->bool {self.source.as_ref().is_none_or(|(session,intent)| !session.is_cancelled() && !intent.is_cancelled())}
    pub(crate) fn available(&self)->bool {self.valid() && !self.taken.load(std::sync::atomic::Ordering::Acquire)}
    pub(crate) fn same_gesture(&self,other:&Self)->bool {std::sync::Arc::ptr_eq(&self.taken,&other.taken)}
    pub fn take(&self)->bool {self.valid() && !self.taken.swap(true,std::sync::atomic::Ordering::AcqRel)}
}
/// Adding references is an atomic settings operation, never a file operation, regardless
/// of the drag modifiers. Verify every captured identity before producing a candidate.
pub fn prepare_references(original:&Collection,files:Vec<LocatedFile>)->Result<Collection,String> {
    if files.is_empty() || files.len()>fm_settings::collection::ITEM_LIMIT {
        return Err(fm_settings::localization::tr("收纳每次最多接收 256 项；未添加部分引用").into());
    }
    for file in &files {fm_platform_windows::verify(file).map_err(|e|e.to_string())?;}
    let mut candidate=original.clone();
    candidate.command(original.revision,fm_settings::collection::Command::Add(files))?;
    Ok(candidate)
}

pub fn unchanged_capture(current:&Collection, captured:&Captured)->bool {
    current.revision==captured.revision && !captured.ids.is_empty()
        && captured.ids.len()==captured.files.len()
        && captured.ids.iter().zip(&captured.files).enumerate().all(|(index,(id,file))|
            !captured.ids[..index].contains(id) && current.items.iter()
                .any(|item|item.id==*id && item.file==*file && item.unavailable.is_none()))
}
pub fn prepare_transfer(collection:&Collection,captured:&Captured,target:&LocatedFile,
    kind:OperationKind,id:u64,origin:CommandOrigin)->Result<FileRequest,String> {
    Controller::new(collection.clone())?.verify_capture(captured)?;
    fm_platform_windows::verify(target).map_err(|e|e.to_string())?;
    let intent=fm_application::file_drop::capture(id,origin,kind,captured.files.clone(),&target.path,Some(target.id))?;
    Ok(intent.into())
}
/// Same shared writer as other settings; failed enqueue never changes the caller's in-memory state.
pub fn queue_snapshot(preferences:&Preferences,revision:u64,expected:u64,next:Collection,
    tx:&SyncSender<Snapshot>)->Result<Snapshot,String> {
    if preferences.collection.revision!=expected {return Err(fm_settings::localization::tr("Collection changed before persistence").into());}
    if next.revision<expected || (next.revision==expected && next!=preferences.collection) {
        return Err("Collection revision moved backwards or collided".into());
    }
    let mut candidate=preferences.clone();candidate.collection=next;candidate.validate()?;
    let snapshot=Snapshot {schema:fm_settings::SCHEMA,revision:revision.checked_add(1)
        .ok_or("Preferences revision exhausted")?,preferences:candidate};
    tx.try_send(snapshot.clone()).map_err(|e|format!("Collection references are not saved: {e}"))?;
    Ok(snapshot)
}
pub fn reconcile(collection:&Collection,changes:&[fm_application::LocationChange])->Result<Collection,String> {
    let mut next=collection.clone();
    for item in &collection.items {
        match fm_application::resolve_root(item.file.clone(),changes) {
            Ok(current) if current!=item.file => {
                next.command(next.revision,fm_settings::collection::Command::Rebind {
                    id:item.id,previous:item.file.clone(),current })?;
            }
            Ok(_) if item.unavailable.is_some() => {
                next.command(next.revision,fm_settings::collection::Command::Availability{id:item.id,reason:None})?;
            }
            Ok(_)=>{}
            Err(error)=>{
                let reason=error.chars().filter(|c|!c.is_control()).take(512).collect::<String>();
                if item.unavailable.as_ref()!=Some(&reason) {
                    next.command(next.revision,fm_settings::collection::Command::Availability {
                        id:item.id,reason:Some(reason) })?;
                }
            }
        }
    }
    Ok(next)
}

pub fn capture_directory(client:crate::pane_commands::CapturePort,ticket:Ticket,revision:u64,expected_selection_revision:u64,
    one:Option<RowId>,request:u64)->Result<Vec<LocatedFile>,String> {
    let (reply,rx)=std::sync::mpsc::sync_channel(1);
    client.send(fm_application::DirectoryCommand::CaptureSelection{ticket,revision,expected_selection_revision,one,request,reply})?;
    match rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|e|fm_settings::localization::format("收纳拖入捕获未完成：{e}", &[("e", format!("{}", e))]))? {
        DirectoryUpdate::Captured{ticket:actual,request:id,result} if actual==ticket && id==request=>result,
        _=>Err(fm_settings::localization::tr("收纳拖入捕获不匹配；未添加引用").into()),
    }
}

#[cfg(test)] mod selection_claim_tests {
 use super::*;
 #[test] fn new_intent_revokes_old_render_handler_and_cross_window_clone(){let session=Cancel::default();let intent=Cancel::default();let claim=DropClaim::bound(session,intent.clone());let target=claim.clone();intent.cancel();assert!(!claim.take());assert!(!target.valid());}
 #[test] fn capture_before_new_click_is_rejected_before_async_delivery(){let session=Cancel::default();let intent=Cancel::default();let claim=DropClaim::bound(session,intent.clone());assert!(claim.take());let delivered=claim.clone();intent.cancel();assert!(!delivered.valid());}
 #[test] fn source_session_a_intent_does_not_revoke_session_b(){let a=Cancel::default();let b=Cancel::default();let old_a=DropClaim::bound(Cancel::default(),a.clone());let live_b=DropClaim::bound(Cancel::default(),b);a.cancel();assert!(!old_a.valid());assert!(live_b.valid());assert!(live_b.take());}
 #[test] fn navigation_revokes_only_source_session_and_new_ack_gets_live_claim(){let session=Cancel::default();let old=DropClaim::bound(session.clone(),Cancel::default());session.cancel();assert!(!old.valid());let fresh=DropClaim::bound(Cancel::default(),Cancel::default());assert!(fresh.take());assert!(!fresh.take());assert!(fresh.valid());}
}
