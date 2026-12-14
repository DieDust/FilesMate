//! UI adapter. Filesystem, tag writes and review leases belong to the worker.
mod worker;
mod render;
use crate::*;
pub(super) use fm_application::profile_compat as compat;
use worker::{Command, Event, Worker};
pub struct Display { pub summary:serde_json::Value, pub digest:String }
#[derive(Default)]
pub struct Host {
    pub state:Option<compat::State>, pub open:bool, pub parent:Option<String>,
    pub bookmark_offset:usize, pub tag_offset:usize, pub review:Option<Display>,
    pub busy:bool, pub error:String, pub notice:String,
    worker:Option<Worker>, epoch:u64, session:Option<u64>,
    seen:Option<serde_json::Value>, awaiting:Option<(u64,String,compat::State)>,
    picker:Option<Task<()>>, cancel:Cancel,
}
impl Drop for Host {fn drop(&mut self){self.cancel.cancel();if let Some(w)=&self.worker{let _=w.tx.try_send(Command::Cancel);}}}
impl Browser {
    fn compat_send(&mut self,command:Command,cx:&mut Context<Self>)->bool {
        if self.profile_compat.worker.is_none() {
            match Worker::start(fm_application::data_directory()) {
                Ok(w)=>self.profile_compat.worker=Some(w),Err(e)=>{self.profile_compat.error=e;cx.notify();return false;}
            }
        }
        match self.profile_compat.worker.as_ref().unwrap().tx.try_send(command) {
            Ok(())=>{self.profile_compat.busy=true;self.profile_compat.error.clear();cx.notify();true},
            Err(e)=>{self.profile_compat.error=fm_settings::localization::format("旧数据任务未排队：{e}", &[("e", e.to_string())]);cx.notify();false}
        }
    }
    pub(crate) fn open_compat_manager(&mut self,cx:&mut Context<Self>) {
        self.close_tag_page(cx);self.close_chrome_menu();self.close_file_context(cx);
        self.profile_compat.cancel.cancel();self.profile_compat.cancel=Cancel::default();
        self.accessibility_epoch+=1;self.profile_compat.open=true;self.profile_compat.epoch=next();
        self.profile_compat.session=Some(self.tabs[self.active].session.id);
        self.profile_compat.review=None;self.profile_compat.parent=None;self.profile_compat.bookmark_offset=0;self.profile_compat.tag_offset=0;
        let prefs=self.preferences.read(cx).prefs.clone();self.profile_compat.seen=prefs.extensions.get(compat::PREFERENCE_KEY).cloned();
        self.compat_send(Command::Load(prefs,self.profile_compat.epoch),cx);cx.notify();
    }
    pub(crate) fn close_compat_manager(&mut self,cx:&mut Context<Self>) {
        self.accessibility_epoch+=1;self.profile_compat.open=false;self.profile_compat.review=None;self.profile_compat.picker=None;
        self.profile_compat.cancel.cancel();self.profile_compat.epoch=next();self.profile_compat.session=None;
        if let Some(w)=&self.profile_compat.worker{let _=w.tx.try_send(Command::Cancel);}
        if self.profile_compat.awaiting.is_none(){self.profile_compat.busy=false;}
        cx.notify();
    }
    pub(crate) fn compat_cancel_review(&mut self,cx:&mut Context<Self>) {
        if self.profile_compat.awaiting.is_some(){return;}
        self.accessibility_epoch+=1;
        self.profile_compat.cancel.cancel();self.profile_compat.cancel=Cancel::default();
        self.profile_compat.review=None;self.profile_compat.epoch=next();self.profile_compat.busy=false;
        if let Some(w)=&self.profile_compat.worker{let _=w.tx.try_send(Command::Cancel);}
        self.profile_compat.notice=fm_settings::localization::tr("已取消确认，待确认记录保留").into();cx.notify();
    }
    pub(crate) fn compat_browse(&mut self,parent:Option<String>,cx:&mut Context<Self>) {
        self.compat_cancel_review(cx);self.profile_compat.parent=parent;self.profile_compat.bookmark_offset=0;cx.notify();
    }
    pub(crate) fn compat_page(&mut self,bookmarks:bool,delta:i32,cx:&mut Context<Self>) {
        let offset=if bookmarks{&mut self.profile_compat.bookmark_offset}else{&mut self.profile_compat.tag_offset};
        *offset=if delta<0{offset.saturating_sub(20)}else{offset.saturating_add(20)};cx.notify();
    }
    pub(crate) fn compat_group_toggle(&mut self,id:String,cx:&mut Context<Self>) {
        if self.profile_compat.busy{return;}
        let prefs=self.preferences.read(cx).prefs.clone();self.compat_send(Command::Group(prefs,id,self.profile_compat.epoch),cx);
    }
    pub(crate) fn compat_bookmark_action(&mut self,id:String,cx:&mut Context<Self>) {
        let Some(node)=self.profile_compat.state.as_ref().and_then(|s|s.bookmarks.iter().find(|b|b.legacy_id==id)).cloned() else{return;};
        if node.is_group() || node.needs_confirmation(){return;}
        if self.profile_compat.busy{return;}
        let prefs=self.preferences.read(cx).prefs.clone();self.compat_send(Command::Open(prefs,id,self.profile_compat.epoch),cx);
    }
    pub(crate) fn compat_choose_target(&mut self,subject:compat::Subject,cx:&mut Context<Self>) { self.compat_choose_target_kind(subject,false,cx); }
    pub(crate) fn compat_choose_folder_target(&mut self,subject:compat::Subject,cx:&mut Context<Self>) { self.compat_choose_target_kind(subject,true,cx); }
    fn compat_choose_target_kind(&mut self,subject:compat::Subject,folder:bool,cx:&mut Context<Self>) {
        if self.profile_compat.busy||self.profile_compat.picker.is_some(){return;}
        self.compat_cancel_review(cx);let epoch=self.profile_compat.epoch;
        let directory=match &subject {compat::Subject::Bookmark(id)=>self.profile_compat.state.as_ref().and_then(|s|s.bookmarks.iter().find(|b|b.legacy_id==*id)).map(|b|b.is_directory),_=>Some(folder)};
        let response=crate::file_dialog::prompt_for_paths(PathPromptOptions{files:directory!=Some(true),directories:directory!=Some(false),multiple:false,prompt:Some(fm_settings::localization::tr("明确选择旧记录要关联的当前文件或文件夹").into())}, cx);
        self.profile_compat.picker=Some(cx.spawn(async move|host,cx| {
            let response=response.await;
            let _=host.update(cx,|host,cx| {
                host.profile_compat.picker=None;
                if !host.profile_compat.open||host.profile_compat.epoch!=epoch{return;}
                match response {
                    Ok(Ok(Some(paths))) if paths.len()==1=>{
                        let prefs=host.preferences.read(cx).prefs.clone();
                        host.compat_send(Command::Begin(prefs,subject,paths[0].clone(),epoch),cx);
                    },
                    Ok(Ok(None))=>host.compat_cancel_review(cx),
                    _=>{host.profile_compat.error=fm_settings::localization::tr("未能选择单个目标，原记录保持待确认").into();cx.notify();}
                }
            });
        }));cx.notify();
    }
    pub(crate) fn compat_confirm(&mut self,digest:String,cx:&mut Context<Self>) {
        if self.profile_compat.busy||!self.profile_compat.open||self.profile_compat.review.as_ref().is_none_or(|r|r.digest!=digest){return;}
        let prefs=self.preferences.read(cx).prefs.clone();let epoch=self.profile_compat.epoch;
        self.profile_compat.review=None;
        self.compat_send(Command::Confirm(prefs,digest,epoch,self.profile_compat.cancel.clone()),cx);
    }
    pub(crate) fn poll_profile_compat(&mut self,cx:&mut Context<Self>) {
        if self.profile_compat.open&&self.profile_compat.session!=Some(self.tabs[self.active].session.id){self.close_compat_manager(cx);}
        if let Some((revision,key))=self.profile_compat.awaiting.as_ref().map(|(r,k,_)|(*r,k.clone())) {
            let shared=self.preferences.read(cx);
            if shared.compatibility_receipt.as_ref().is_some_and(|(saved,k)|*saved>=revision&&k==&key) {
                let (_,_,state)=self.profile_compat.awaiting.take().unwrap();
                self.profile_compat.state=Some(state);self.profile_compat.busy=false;self.profile_compat.notice=fm_settings::localization::tr("已确认并保存，重启后继续保留").into();
                self.profile_compat.seen=shared.prefs.extensions.get(compat::PREFERENCE_KEY).cloned();
                record(serde_json::json!({"event":"legacy_compat_saved","reference":key}));cx.notify();
            }else if shared.last_save_failure.as_ref().is_some_and(|(failed,_)|*failed>=revision) {
                self.profile_compat.awaiting=None;self.profile_compat.busy=false;
                self.profile_compat.error=fm_settings::localization::tr("设置保存未完成，原待确认记录保留；标签可能已追加，可重新明确确认").into();cx.notify();
            }
        }
        let current=self.preferences.read(cx).prefs.extensions.get(compat::PREFERENCE_KEY).cloned();
        if self.profile_compat.awaiting.is_none()&&current!=self.profile_compat.seen {
            self.profile_compat.seen=current.clone();self.profile_compat.review=None;
            if current.is_some(){let prefs=self.preferences.read(cx).prefs.clone();self.compat_send(Command::Load(prefs,self.profile_compat.epoch),cx);}else{self.profile_compat.state=None;}
        }
        loop {
            let event=self.profile_compat.worker.as_ref().and_then(|w|w.rx.try_recv().ok());let Some((epoch,event))=event else{break;};
            if epoch!=self.profile_compat.epoch {record(serde_json::json!({"event":"legacy_compat_stale_reply","epoch":epoch}));continue;}
            self.profile_compat.busy=false;
            match event {
                Ok(Event::Loaded(state))=>self.profile_compat.state=state,
                Ok(Event::Proposal(display))=>{self.accessibility_epoch+=1;record(serde_json::json!({"event":"legacy_compat_review","summary":display.summary}));self.profile_compat.review=Some(display);},
                Ok(Event::Prepared(prepared,state))=>{
                    let key=prepared.reference.key.clone();
                    match self.preferences.update(cx,|s,cx|s.queue_compatibility(&prepared,cx)) {
                        Ok(revision)=>{self.profile_compat.awaiting=Some((revision,key,state));self.profile_compat.busy=true;self.profile_compat.notice=fm_settings::localization::tr("正在保存确认结果").into();},
                        Err(e)=>self.profile_compat.error=e,
                    }
                },
                Ok(Event::Opened(witness))=>{
                    let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),origin:CommandOrigin::Sidebar,session:self.tabs[self.active].session.id,command:SystemCommand::Open,files:vec![witness.file]};
                    self.operations.update(cx,|h,cx|h.system(request,self.native_handle,cx));
                },
                Ok(Event::Expired)=>{self.accessibility_epoch+=1;self.profile_compat.review=None;self.profile_compat.notice=fm_settings::localization::tr("确认已到期，原记录保留；请重新选择目标").into();},
                Err(e)=>{self.profile_compat.review=None;self.profile_compat.error=e;}
            }cx.notify();
        }
    }
}
