mod cancelled_readback;
mod live_readback;
mod large_view;
mod default_position;
mod initial_navigation;
pub(crate) use initial_navigation::InitialNavigation;
pub(crate) type CancelledFilterMemory = cancelled_readback::Readback<Ticket, (FileId, String), Stamp>;
mod scroll_restore;
pub use scroll_restore::ScrollRestore;
mod restore_scope;
pub(crate) use restore_scope::{Projection,RestoreIntent};
mod viewport_restore;
pub(super) use viewport_restore::{RestoredViewport,Confirmation as ViewportConfirmation};
mod anchor_policy;
pub(crate) use anchor_policy::restore_actor_anchor;
use crate::{Browser, Tab, TabKind, next, record, session_io};
use fm_contracts::*;
use gpui::*;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Stamp {
    pub ticket: Ticket,
    pub revision: Option<u64>,
    memory_revision: u64,
    top: usize,
    top_row: Option<RowId>,
    fraction: u32,
    options: ViewOptions,
    scope: fm_application::SearchScope,
}
impl PartialEq for Stamp {
    fn eq(&self, other: &Self) -> bool {
        self.ticket == other.ticket && self.memory_revision == other.memory_revision
            && (match (self.top_row,other.top_row) { (Some(a),Some(b))=>a==b,_=>self.top==other.top })
            && self.fraction == other.fraction
            && self.options == other.options && self.scope == other.scope
    }
}
#[derive(Clone, Copy, PartialEq)]
pub enum Stage {
    Capture,
    Save,
    SavePosition,
    Load,
    Restore,
}
pub struct Pending {
    pub ticket: Ticket,
    pub query_generation:u64,
    pub request: u64,
    pub stage: Stage,
    pub stamp: Option<Stamp>,
    pub cancelled_filter_readback: bool,
    pub live_readback: Option<live_readback::Budget>,
}
impl Pending {
    fn restore_intent(&self)->Option<RestoreIntent<Ticket>> {
        matches!(self.stage,Stage::Load|Stage::Restore).then_some(RestoreIntent{
            projection:Projection::new(self.ticket,self.query_generation),request:self.request,
        })
    }
    fn retire_restore(pending:&mut Option<Self>)->Option<RestoreIntent<Ticket>> {
        let intent=pending.as_ref().and_then(Self::restore_intent);
        if intent.is_some() {*pending=None;}
        intent
    }
}
impl Tab {
    fn initial_navigation_unpainted(&self)->bool {
        self.kind==TabKind::Directory && self.view.is_none() && self.cache.is_empty()
            && self.navigation_frame.is_none() && !self.relocating
            && self.memory_pending.is_none() && self.scroll_restore.is_none()
            && !self.restored_viewport_pending() && self.viewport_control.is_none()
            && self.memory_selection_queued.is_none() && self.anchor_retry.is_none()
            && self.primary.is_none() && self.anchor.is_none()
            && self.top==0 && self.top_row.is_none() && self.fractional_offset==0.
    }
    fn initial_navigation_binding_current(&self)->bool {
        self.initial_navigation_unpainted() && self.initial_navigation.as_ref().is_some_and(|p|
            p.matches(self.session.id,&self.session.directory,self.root_file.as_ref(),&self.view_reference,
                self.directory_ticket,self.query_generation,&self.options,self.search_scope))
    }
    fn initial_navigation_close_current(&self,saved_revision:u64)->bool {
        self.initial_navigation_binding_current() && self.initial_navigation.as_ref()
            .is_some_and(|p|p.published().is_some_and(|revision|revision<=saved_revision))
    }
    pub(crate) fn retire_initial_navigation(&mut self)->bool {
        if self.initial_navigation_binding_current() || !self.initial_navigation_unpainted() {return false;}
        if !self.initial_navigation.as_ref().is_some_and(|p|
            p.can_retire(self.session.id,&self.session.directory,self.root_file.as_ref(),&self.view_reference,
                &self.options,self.search_scope)) {return false;}
        self.session.cancel(Lane::Query);self.session.cancel(Lane::Directory);self.task.cancel();
        self.initial_navigation.as_mut().unwrap().retire(self.directory_ticket,self.query_generation,&self.options,self.search_scope);
        record(serde_json::json!({"event":"session_initial_navigation_retained","session":self.session.id,
            "ticket":self.directory_ticket,"query_generation":self.query_generation,
            "current_projection_verified":false,"view_captured":false,"settings_acknowledged":false}));
        true
    }
    /// The same view gate serves window, tab and embedded pane close paths.
    fn memory_view_close_ready(&self,saved_revision:u64)->bool {
        if self.unavailable || self.root_file.is_none()
            || (self.sleeping && self.directory_ticket.is_none()) {return true;}
        // A terminated folder query has no actor revision left to capture.
        // Keep the last committed reference. Pending writes and the settings
        // publication ACK still have to finish before either close path proceeds.
        if self.options.query.is_some() && matches!(self.session.state, LoadState::Failed(_) | LoadState::Cancelled)
            && (self.directory_ticket.is_none() || !self.directory_projection_current()) {
            return self.memory_pending.is_none();
        }
        self.memory_pending.is_none() && self.anchor_retry.is_none() && self.scroll_restore.is_none()
            && (self.initial_navigation_close_current(saved_revision) || self.committed_unpresented_restore()
                || (!self.restored_viewport_pending() && self.memory_loaded
                    && stamp(self).is_some() && stamp(self)==self.memory_seen))
    }
    /// An enqueued selection is an intent, never proof that the actor accepted it.
    pub(crate) fn note_memory_selection_queued(&mut self) {
        if self.directory_projection_current() && (!self.memory_loaded
            || self.memory_pending.as_ref().is_some_and(|p|matches!(p.stage,Stage::Load|Stage::Restore))
            || self.scroll_restore.is_some() || self.restored_viewport_pending()) {
            self.memory_selection_queued=self.memory_projection();
        }
    }
    fn cancelled_filter_user_anchor(&self)->bool {
        self.viewport_control.is_some() && self.viewport_control==self.memory_projection()
            && (!self.memory_loaded || self.scroll_restore.is_some()
                || self.cancelled_filter_restoring || self.cancelled_filter_live)
    }
    fn cancelled_filter_binding_current(&self) -> bool {
        if self.kind != TabKind::Directory || self.sleeping || self.unavailable || self.relocating
            || self.navigation_frame.is_some()
            || (self.anchor_retry.is_some() && !(self.cancelled_filter_user_anchor()
                && self.anchor_retry==self.directory_ticket)) {return false;}
        let Some(root)=self.root_file.as_ref() else {return false;};
        if self.view.as_ref().is_none_or(|view| Some(view.ticket)!=self.directory_ticket
            || view.query_generation!=self.query_generation || view.root_file.as_ref()!=Some(root)) {return false;}
        self.cancelled_filter_memory.as_ref().is_some_and(|permit|
            permit.matches(self.directory_ticket.as_ref(),self.query_generation,
                &(root.id,path_key(&root.path)),stamp(self).as_ref()))
    }
    fn cancelled_filter_restore_current(&self) -> bool {
        self.cancelled_filter_restoring && self.cancelled_filter_binding_current()
    }
    pub(crate) fn cancelled_filter_readback_current(&self) -> bool {
        if self.cancelled_filter_restoring || !self.memory_loaded || self.scroll_restore.is_some()
            || self.restored_viewport_pending()
            || (self.anchor_retry.is_some() && !self.cancelled_filter_live) {return false;}
        self.cancelled_filter_binding_current()
    }
    pub(crate) fn retain_cancelled_filter_memory(&mut self) {
        // Repeated incomplete edits keep the first binding after delivery is revoked.
        if self.cancelled_filter_readback_current() || self.cancelled_filter_restore_current() {return;}
        self.cancelled_filter_memory=None;
        self.cancelled_filter_restoring=false;
        self.cancelled_filter_live=false;
        // A verified projection may still own a genuine Load/Restore control exchange.
        // Keeping that control never admits ordinary results through Session::accepts.
        if !self.directory_projection_current() || (self.anchor_retry.is_some()
            && !(self.cancelled_filter_user_anchor() && self.anchor_retry==self.directory_ticket)) {return;}
        let (Some(root),Some(intent))=(self.root_file.as_ref(),stamp(self)) else {return;};
        if self.view.as_ref().is_none_or(|view|view.root_file.as_ref()!=Some(root)) {return;}
        self.cancelled_filter_restoring=!self.memory_loaded || self.scroll_restore.is_some()
            || self.restored_viewport_pending()
            || self.memory_pending.as_ref().is_some_and(|p|matches!(p.stage,Stage::Load|Stage::Restore));
        self.cancelled_filter_memory=Some(cancelled_readback::Readback::new(
            intent.ticket,self.query_generation,(root.id,path_key(&root.path)),intent));
    }
    /// Production cancellation entry; headless probes call this same method.
    /// The caller flushes the live anchor first. No I/O, timer, wait or result bypass.
    pub(crate) fn cancel_instant_filter_delivery(&mut self) {
        self.retain_cancelled_filter_memory();
        let keep_restore=self.cancelled_filter_restore_current() || (self.cancelled_filter_live && self.cancelled_filter_readback_current());
        self.session.cancel(Lane::Query);
        self.session.cancel(Lane::Directory);
        if !keep_restore {
            self.task.cancel();
            let permit=self.cancelled_filter_memory.take();
            self.revoke_memory_restore(false,"instant-filter-edited");
            self.cancelled_filter_memory=permit;
        }
        if !matches!(self.session.state,LoadState::Failed(_)) {self.session.state=LoadState::Cancelled;}
        self.retire_initial_navigation();
    }
    /// Only call on the still-matching control binding. A stale reply must not kill
    /// a newer tab.task. The old reference stays intact and no empty state is saved.
    fn fail_cancelled_filter_restore_control(&mut self) {
        if !(self.cancelled_filter_restore_current() || (self.cancelled_filter_live && self.cancelled_filter_binding_current())) {return;}
        self.task.cancel();
        self.cancelled_filter_restoring=false;
        self.cancelled_filter_live=false;
        self.memory_selection_queued=None;
        self.cancelled_filter_memory=None;
        self.memory_pending=None;
        self.scroll_restore=None;
        self.restored_viewport=None;
        self.memory_loaded=false;
        self.memory_seen=None;
    }
    fn discard_cancelled_filter_restore_control(&mut self) {
        if !self.cancelled_filter_restoring && !self.cancelled_filter_live {return;}
        // No cancel here: the current task may already belong to a replacement.
        self.cancelled_filter_restoring=false;
        self.cancelled_filter_live=false;
        self.memory_selection_queued=None;
        self.cancelled_filter_memory=None;
        Pending::retire_restore(&mut self.memory_pending);
        self.scroll_restore=None;
        self.restored_viewport=None;
        self.memory_loaded=false;
        self.memory_seen=None;
    }
    /// Keep the actual actor alive only until a FIFO Anchor/Capture acknowledgement.
    /// The captured selection is authoritative; a queued Select may have been rejected.
    fn begin_cancelled_filter_live_readback(&mut self)->Result<bool,String> {
        if !self.cancelled_filter_restore_current() {return Ok(false);}
        if !self.geometry.band_height.is_finite() || self.geometry.band_height<=0.
            || !self.fractional_offset.is_finite() {
            self.fail_cancelled_filter_restore_control();
            return Err(fm_settings::localization::tr("恢复视口尺寸尚未就绪；已保留上次保存状态").into());
        }
        self.memory_pending=None;
        self.scroll_restore=None;
        self.restored_viewport=None;
        self.memory_loaded=true;
        self.cancelled_filter_restoring=false;
        self.cancelled_filter_live=true;
        self.memory_seen=None;
        let (Some(root),Some(intent))=(self.root_file.as_ref(),stamp(self)) else {return Ok(false);};
        self.cancelled_filter_memory=Some(cancelled_readback::Readback::new(
            intent.ticket,self.query_generation,(root.id,path_key(&root.path)),intent));
        Ok(true)
    }
    fn live_memory_snapshot_current(&self,revision:u64,memory:&ViewMemory)->bool {
        let scope=self.options.query.as_ref().map(|_|match self.search_scope {
            fm_application::SearchScope::Directory=>0,
            fm_application::SearchScope::Subtree=>1,
            fm_application::SearchScope::Global=>2,
        });
        self.cancelled_filter_live && self.cancelled_filter_readback_current()
            && self.memory_pending.as_ref().is_some_and(|pending|
                pending.stage==Stage::Capture && self.memory_reply_current(pending)
                    && pending.live_readback.is_some_and(|budget|budget.revision()==revision))
            && self.root_file.as_ref()==Some(&memory.root) && self.options==memory.options
            && scope==memory.query_scope
    }
    fn accept_cancelled_filter_live_memory(&mut self,memory:&ViewMemory)->Result<(),String> {
        if !self.cancelled_filter_live || !self.cancelled_filter_readback_current() {
            return Err(fm_settings::localization::tr("实时会话读回绑定已变化；已保留上次保存状态").into());
        }
        let expected=self.top_row.and_then(|id|self.cache.values().find(|row|row.id==id))
            .map(|row|&row.entry.file);
        let anchor_matches=expected.map_or(memory.anchor_index==self.top,
            |file|memory.anchor.as_ref()==Some(file));
        let fraction=(self.fractional_offset/self.geometry.band_height).clamp(0.,0.999999);
        if !anchor_matches || memory.fractional_ratio.to_bits()!=fraction.to_bits() {
            return Err(fm_settings::localization::tr("用户视口锚点读回不一致；已保留上次保存状态").into());
        }
        self.task.cancel();
        self.cancelled_filter_live=false;
        self.memory_selection_queued=None;
        self.anchor_retry=None;
        Ok(())
    }
    /// A real Restore ACK completes old restore control, never the user's save.
    pub(crate) fn finish_cancelled_filter_restore_control(&mut self) -> Result<bool,String> {
        if !self.cancelled_filter_restore_current() || !self.memory_loaded
            || self.memory_pending.is_some() {return Ok(false);}
        let Some(projection)=self.memory_projection() else {return Ok(false);};
        if self.viewport_control==Some(projection) || self.memory_selection_queued==Some(projection) {
            return self.begin_cancelled_filter_live_readback();
        }
        let had_scroll=self.scroll_restore.is_some();
        let ratio=if had_scroll {
            let ratio=ScrollRestore::take_for(&mut self.scroll_restore,projection);
            if self.scroll_restore.is_some() {return Ok(false);}
            if ratio.is_none() {return self.begin_cancelled_filter_live_readback();}
            ratio
        } else if let Some(viewport)=self.restored_viewport.as_ref() {
            if self.view.as_ref().is_none_or(|view|!viewport.matches(view,
                self.cache.get(&viewport.index).map(|row|row.id))) {return Ok(false);}
            Some(viewport.ratio)
        } else {return Ok(false);};
        if let Some(ratio)=ratio {
            if !self.geometry.band_height.is_finite() || self.geometry.band_height<=0. {
                self.fail_cancelled_filter_restore_control();
                return Err(fm_settings::localization::tr("恢复视口尺寸尚未就绪；已保留上次保存状态").into());
            }
            self.fractional_offset=ratio*self.geometry.band_height;
        }
        self.scroll_restore=None;
        self.restored_viewport=None;
        self.task.cancel();
        self.cancelled_filter_restoring=false;
        self.memory_seen=None;
        let (Some(root),Some(intent))=(self.root_file.as_ref(),stamp(self)) else {return Ok(false);};
        self.cancelled_filter_memory=Some(cancelled_readback::Readback::new(
            intent.ticket,self.query_generation,(root.id,path_key(&root.path)),intent));
        Ok(true)
    }
    fn memory_reply_current(&self, pending: &Pending) -> bool {
        pending.query_generation==self.query_generation && stamp(self)==pending.stamp
            && (!pending.cancelled_filter_readback || self.cancelled_filter_readback_current())
    }
    pub(crate) fn memory_projection(&self)->Option<Projection<Ticket>> {
        self.directory_ticket.map(|ticket|Projection::new(ticket,self.query_generation))
    }
    pub(crate) fn revoke_memory_restore(&mut self,reload_saved:bool,reason:&'static str) {
        // Navigation/new query owns its actor token lifecycle. A stale control reply
        // never cancels whatever token the replacement has installed.
        self.cancelled_filter_restoring=false;
        self.cancelled_filter_live=false;
        self.memory_selection_queued=None;
        self.cancelled_filter_memory=None;
        if let Some(initial)=&mut self.initial_navigation {initial.reset();}
        let old=Pending::retire_restore(&mut self.memory_pending);
        let unfinished=old.is_some() || self.scroll_restore.is_some();
        self.scroll_restore=None;
        self.viewport_control=None;
        self.restored_viewport=None;
        if unfinished || !reload_saved {
            self.memory_loaded=!reload_saved || self.view_reference.as_ref().is_none_or(|r|r.key.is_none());
            self.memory_seen=None;
            self.memory_retry=Instant::now();
        }
        if let Some(old)=old {
            record(serde_json::json!({"event":"session_memory_restore_revoked","ticket":old.projection.ticket,
                "query_generation":old.projection.query_generation,"request":old.request,"reason":reason}));
        }
    }
    fn discard_stale_memory_restore(&mut self) {
        let current=self.memory_projection();
        let pending=self.memory_pending.as_ref().and_then(Pending::restore_intent)
            .filter(|intent|!intent.current(current));
        let scroll=self.scroll_restore.as_ref().map(ScrollRestore::owner).filter(|owner|Some(*owner)!=current);
        if let Some(old)=pending.map(|intent|intent.projection).or(scroll) {
            let reload_saved=current.is_some_and(|new|new.ticket!=old.ticket);
            self.revoke_memory_restore(reload_saved,"projection-replaced");
        } else if self.viewport_control.is_some_and(|owner|Some(owner)!=current) {
            self.viewport_control=None;
        }
    }
}
#[cfg(test)] mod p0_tests {
    use super::*;
    #[::core::prelude::v1::test] fn p0_scan_publication_does_not_dirty_session_memory() {
        let a=Stamp{ticket:Ticket{session:1,lane:Lane::Directory,generation:1},revision:Some(4),memory_revision:2,top:3,top_row:Some(RowId(9)),fraction:0,options:Default::default(),scope:fm_application::SearchScope::Directory};
        let mut b=a.clone();b.revision=Some(99);b.top=30;
        assert!(a==b,"same stable anchor and user state must not resave for scan progress");
        b.memory_revision+=1;assert!(a!=b);
        b=a.clone();b.top_row=Some(RowId(10));assert!(a!=b);
    }
    #[::core::prelude::v1::test] fn memory_generation_retires_query_aba_load_without_retiring_save() {
        let ticket=Ticket{session:1,lane:Lane::Directory,generation:3};
        let mut pending=Some(Pending{ticket,query_generation:10,request:41,stage:Stage::Load,stamp:None,cancelled_filter_readback:false,live_readback:None});
        let old=Pending::retire_restore(&mut pending).unwrap();
        assert!(pending.is_none(),"query replacement must release the pending Load gate");
        assert!(!old.accepts_reply(Some(Projection::new(ticket,12)),ticket,41));
        pending=Some(Pending{ticket,query_generation:12,request:42,stage:Stage::Load,stamp:None,cancelled_filter_readback:false,live_readback:None});
        let fresh=pending.as_ref().unwrap().restore_intent().unwrap();
        assert!(!fresh.accepts_reply(Some(Projection::new(ticket,12)),ticket,41));
        assert!(fresh.accepts_reply(Some(Projection::new(ticket,12)),ticket,42));
        for stage in [Stage::Capture,Stage::Save,Stage::SavePosition] {
            pending=Some(Pending{ticket,query_generation:10,request:43,stage,stamp:None,cancelled_filter_readback:false,live_readback:None});
            assert!(Pending::retire_restore(&mut pending).is_none());
            assert!(pending.as_ref().is_some_and(|p|p.stage==stage && p.request==43),
                "query cancellation must preserve outstanding persistence replies");
        }
    }
    #[::core::prelude::v1::test] fn memory_generation_refresh_releases_restore_before_relabelled_ack() {
        let old_ticket=Ticket{session:1,lane:Lane::Directory,generation:3};
        let current=Ticket{generation:4,..old_ticket};
        let mut pending=Some(Pending{ticket:old_ticket,query_generation:10,request:44,stage:Stage::Restore,stamp:None,cancelled_filter_readback:false,live_readback:None});
        let retired=Pending::retire_restore(&mut pending).unwrap();
        assert!(pending.is_none(),"refresh must release the old Restore close/tick gate without waiting for its ack");
        assert!(!retired.accepts_reply(Some(Projection::new(current,10)),current,44));
        pending=Some(Pending{ticket:current,query_generation:10,request:45,stage:Stage::Load,stamp:None,cancelled_filter_readback:false,live_readback:None});
        let fresh=pending.as_ref().unwrap().restore_intent().unwrap();
        assert!(!fresh.accepts_reply(Some(Projection::new(current,10)),current,44));
        assert!(fresh.accepts_reply(Some(Projection::new(current,10)),current,45));
    }
}
fn stamp(t: &Tab) -> Option<Stamp> {
    if t.navigation_frame.is_some() { return None; }
    let ticket = t.directory_ticket?;
    let revision = if t.sleeping {
        None
    } else {
        Some(t.view.as_ref()?.revision)
    };
    let live = t.live_anchor().filter(|_| t.memory_loaded && t.scroll_restore.is_none());
    Some(Stamp {
        ticket,
        revision,
        memory_revision: t.view.as_ref().map_or(0, |v|v.memory_revision),
        top: live.map_or(t.top, |anchor| anchor.top),
        top_row: live.map_or(t.top_row, |anchor| anchor.row
            .or_else(|| (anchor.top == t.top).then_some(t.top_row).flatten())),
        fraction: live.map_or(t.fractional_offset, |anchor| anchor.fractional_offset).to_bits(),
        options: t.options.clone(),
        scope: t.search_scope,
    })
}
impl Browser {
    fn memory_io(&mut self, cx: &Context<Self>) -> Result<&session_io::Client, String> {
        if self.session_io.is_none() {
            self.session_io = Some(session_io::Client::start(
                self.preferences.read(cx).sessions.clone(),
            )?);
        }
        Ok(self.session_io.as_ref().unwrap())
    }
    pub(super) fn install_view_reference(&mut self, index: usize, saved: &fm_settings::SavedTab) {
        let t = &mut self.tabs[index];
        t.cancelled_filter_memory=None;
        t.cancelled_filter_restoring=false;
        t.cancelled_filter_live=false;
        t.memory_selection_queued=None;
        t.view_reference = saved.view.clone();
        t.initial_navigation=if t.view.is_none() && t.navigation_frame.is_none() {
            InitialNavigation::new(t.session.id,&t.session.directory,saved)
        } else {None};
        t.memory_loaded = t.view_reference.as_ref().is_none_or(|r| r.key.is_none());
        t.restored_viewport = None;
        t.viewport_control = None;
        t.memory_notice = saved
            .unavailable
            .clone()
            .or_else(|| t.view_reference.as_ref().and_then(|r| r.notice.clone()))
            .unwrap_or_default();
        t.memory_pending = None;
        t.memory_seen = None;
        t.memory_retry = Instant::now();
    }
    pub(super) fn captured_memory(
        &mut self,
        ticket: Ticket,
        revision: u64,
        request: u64,
        result: Result<ViewMemory, String>,
        cx: &mut Context<Self>,
    ) {
        if self.main_filter_captured(ticket,request,&result,cx) {return;}
        self.flush_memory_anchors(cx);
        let Some(i) = self.tabs.iter().position(|t| {
            t.memory_pending.as_ref().is_some_and(|p| {
                p.ticket == ticket && p.request == request && p.stage == Stage::Capture
            })
        }) else {
            return;
        };
        let valid = self.owns_directory_ticket(ticket,cx)
            && self.tabs[i].memory_pending.as_ref().is_some_and(|pending|
                self.tabs[i].memory_reply_current(pending));
        if !valid {
            self.tabs[i].memory_pending = None;
            return;
        }
        let (memory, save_stage) = match result {
            Ok(v) => (v, Stage::Save),
            Err(e) if view_memory_over_capacity(&e) => {
                let Some(position) = self.tabs[i].position_after_limit(ticket, revision) else {
                    self.memory_failed(i, e);
                    return;
                };
                record(serde_json::json!({"event":"session_position_only",
                    "ticket":ticket,"revision":revision,"request":request,
                    "selected":self.tabs[i].view.as_ref().map(|v|v.selected)}));
                (position, Stage::SavePosition)
            }
            Err(e) => {
                let budget=self.tabs[i].memory_pending.as_ref().and_then(|p|p.live_readback);
                if let Some(mut budget)=budget {
                    if budget.retry(revision) {
                        let request=next();
                        let t=&self.tabs[i];
                        let fraction=(t.fractional_offset/t.geometry.band_height).clamp(0.,0.999999);
                        let sent=self.send_directory_command(crate::DirectoryCommand::Anchor {
                            ticket,row:t.top_row,index:t.top,
                        },cx).and_then(|_|self.send_directory_command(crate::DirectoryCommand::CaptureMemory {
                            ticket,revision:Some(budget.revision()),request,fractional_ratio:fraction,
                            reply:self.directories.reply.clone(),
                        },cx));
                        if let Err(error)=sent {self.memory_failed(i,error);return;}
                        let pending=self.tabs[i].memory_pending.as_mut().unwrap();
                        pending.request=request;pending.live_readback=Some(budget);
                        record(serde_json::json!({"event":"session_memory_live_retry","ticket":ticket,
                            "request":request,"revision":revision,"remaining":budget.remaining()}));
                        return;
                    }
                }
                self.memory_failed(i, e);
                return;
            }
        };
        let t = &self.tabs[i];
        if t.root_file.as_ref().is_none_or(|r| {
            r.id != memory.root.id || path_key(&r.path) != path_key(&memory.root.path)
        }) || t.options != memory.options
        {
            self.memory_failed(i, fm_settings::localization::tr("会话捕获根/条件已变化，旧状态未保存").into());
            return;
        }
        if self.tabs[i].cancelled_filter_live {
            if !self.tabs[i].live_memory_snapshot_current(revision,&memory) {
                self.memory_failed(i,fm_settings::localization::tr("实时会话快照修订/范围已变化；旧状态未保存").into());
                return;
            }
            if let Err(error)=self.tabs[i].accept_cancelled_filter_live_memory(&memory) {
                self.memory_failed(i,error);return;
            }
            record(serde_json::json!({"event":"session_memory_live_captured","ticket":ticket,
                "request":request,"revision":revision,"selected":memory.selected.len(),
                "anchor":memory.anchor,"anchor_index":memory.anchor_index,"fraction":memory.fractional_ratio,
                "saved":false}));
        }
        match self.memory_io(cx).and_then(|io| {
            io.send(session_io::Request::Save {
                ticket,
                request,
                memory,
            })
        }) {
            Ok(()) => self.tabs[i].memory_pending.as_mut().unwrap().stage = save_stage,
            Err(e) => self.memory_failed(i, e),
        }
    }
    fn memory_failed(&mut self, i: usize, e: String) {
        if self.tabs[i].cancelled_filter_live {self.tabs[i].fail_cancelled_filter_restore_control();}
        self.tabs[i].memory_notice = fm_settings::localization::format("会话视图尚未保存：{e}", &[("e", format!("{}", e))]);
        self.tabs[i].memory_pending = None;
        self.tabs[i].scroll_restore = None;
        self.tabs[i].restored_viewport = None;
        self.tabs[i].memory_retry = Instant::now() + Duration::from_millis(500);
        record(
            serde_json::json!({"event":"session_memory_unsaved","session":self.tabs[i].session.id,"reason":e}),
        );
    }
    pub(super) fn restored_memory(
        &mut self,
        ticket: Ticket,
        request: u64,
        result: Result<MemoryRestoreSummary, String>,
        cx: &mut Context<Self>,
    ) {
        if self.main_filter_restored(ticket,request,&result) {return;}
        let Some(i) = self.tabs.iter().position(|t| {
            t.memory_pending.as_ref().is_some_and(|p| {
                p.stage == Stage::Restore && p.restore_intent().is_some_and(|intent|
                    intent.accepts_reply(t.memory_projection(),ticket,request))
            })
        }) else {
            return;
        };
        let controlled=self.tabs[i].cancelled_filter_restoring;
        if controlled && (!self.owns_directory_ticket(ticket,cx)
            || !self.tabs[i].cancelled_filter_restore_current()) {
            self.tabs[i].discard_cancelled_filter_restore_control();
            return;
        }
        let t=&mut self.tabs[i];
        let user_cancelled=controlled && t.memory_selection_queued==t.memory_projection()
            && t.memory_selection_queued.is_some() && result.as_ref().is_err_and(|e|
                e=="会话恢复被更新的用户命令或根变更取消" || e=="查询恢复被更新的用户命令或根变更取消");
        let succeeded=result.is_ok();
        if result.is_ok() {
            let projection=Projection::new(ticket,t.query_generation);
            if let Some(scroll) = &mut t.scroll_restore { scroll.acknowledge(projection, request); }
        } else { t.scroll_restore = None; }
        t.memory_pending = None;
        t.memory_loaded = true;
        t.memory_seen = None;
        let problem;
        t.memory_notice = match result {
            Ok(s) => {
                // Every actor snapshot includes its root. Additional expansions identify
                // an older recursive session without consulting a partial viewport cache.
                if t.recursive.is_none() { t.recursive = Some(s.expanded > 1); }
                problem = s.selected != s.wanted_selected || s.expanded != s.wanted_expanded;
                record(
                    serde_json::json!({"event":"session_memory_restored","ticket":ticket,"selected":s.selected,"wanted_selected":s.wanted_selected,"expanded":s.expanded,"wanted_expanded":s.wanted_expanded,"notice":s.notice}),
                );
                s.notice
            }
            Err(e) => {
                problem = true;
                record(
                    serde_json::json!({"event":"session_memory_restore_failed","ticket":ticket,"reason":e}),
                );
                fm_settings::localization::format("会话视图未恢复：{e}", &[("e", format!("{}", e))])
            }
        };
        if problem {
            if let Some(r) = &mut t.view_reference {
                r.notice = Some(t.memory_notice.clone());
            }
        }
        if controlled {
            if succeeded {
                match t.finish_cancelled_filter_restore_control() {
                    Ok(true)=>record(serde_json::json!({"event":"session_memory_restore_control_completed",
                        "ticket":ticket,"query_generation":t.query_generation,"request":request,
                        "rendered":false,"saved":false})),
                    Ok(false)=>{},
                    Err(error)=>{
                        t.memory_notice=error.clone();
                        if let Some(reference)=&mut t.view_reference {reference.notice=Some(error.clone());}
                        record(serde_json::json!({"event":"session_memory_restore_control_failed",
                            "ticket":ticket,"request":request,"reason":error}));
                    }
                }
            } else if user_cancelled {
                // Preserve the real Restore error. Capture, not this reason, proves state.
                if let Err(error)=t.begin_cancelled_filter_live_readback() {
                    t.memory_notice=error;
                }
            } else {t.fail_cancelled_filter_restore_control();}
        }
    }
    pub(super) fn tab_close_ready(&self, index: usize, cx: &App) -> bool {
        let t = &self.tabs[index];
        if !crate::workspace_host::session_memory_enabled(self) || t.kind == TabKind::Search { return t.memory_pending.is_none(); }
        self.session_leases.iter().all(|(_,revision)| revision.is_some())
            && crate::workspace_host::pane_memory_ready(self,cx)
            && t.memory_view_close_ready(self.preferences.read(cx).saved)
            && self.preferences.read(cx).saved >= self.preferences.read(cx).revision
    }
    pub(crate) fn prepare_navigation_only_close_at(&mut self,index:usize,cx:&mut Context<Self>) {
        self.tabs[index].retire_initial_navigation();
        let peers=self.tabs[index].panes.model.peers.iter().cloned().collect::<Vec<_>>();
        for peer in peers {
            peer.update(cx,|peer,cx| {
                for i in 0..peer.tabs.len() {peer.prepare_navigation_only_close_at(i,cx);}
            });
        }
    }
    pub(crate) fn navigation_close_publication_pending(&self)->bool {
        self.tabs.iter().any(|t|t.initial_navigation_binding_current()
            && t.initial_navigation.as_ref().is_some_and(|p|p.published().is_none()))
    }
    /// Bind only to navigation actually present in the outer preferences snapshot.
    /// saved>=revision remains a separate durable writer ACK requirement.
    pub(crate) fn bind_initial_navigation_publications(&mut self,cx:&mut Context<Self>) {
        if self.workspace.is_some() {return;}
        let preferences=self.preferences.read(cx);
        let revision=preferences.revision;
        let nav = if self.is_primary { &preferences.prefs.navigation } else { &preferences.prefs.search_navigation };
        let mut published_index=0usize;
        let mut peers=Vec::new();
        for i in 0..self.tabs.len() {
            if !matches!(self.tabs[i].kind,TabKind::Directory|TabKind::Search) {continue;}
            let published=nav.tabs.get(published_index);published_index+=1;
            if self.saved_tab(i).as_ref()!=published {continue;}
            let tab=&mut self.tabs[i];
            if tab.initial_navigation_binding_current() {
                tab.initial_navigation.as_mut().unwrap().publish(revision);
            }
            if let Some(panes)=published.and_then(|p|p.panes.as_ref()) {
                for (peer,point) in tab.panes.model.peers.iter().zip(&panes.peers) {
                    peers.push((peer.clone(),point.clone()));
                }
            }
        }
        for (peer,point) in peers {
            peer.update(cx,|peer,cx| {
                let i=peer.active;
                if peer.saved_tab(i).as_ref().map(fm_settings::SavedTab::point)==Some(point)
                    && peer.tabs[i].initial_navigation_binding_current() {
                    peer.tabs[i].initial_navigation.as_mut().unwrap().publish(revision);cx.notify();
                }
            });
        }
    }

    pub(super) fn memory_tick(&mut self, cx: &mut Context<Self>) {
        self.poll_main_filter_transition(cx);
        if !crate::workspace_host::session_memory_enabled(self) { return; }
        for index in 0..self.tabs.len() {
            let owns=self.owns_directory_session_or_ticket(self.tabs[index].session.id,self.tabs[index].directory_ticket,cx);
            let tab=&mut self.tabs[index];
            tab.discard_stale_memory_restore();
            if (tab.cancelled_filter_restoring && !tab.cancelled_filter_restore_current())
                || (tab.cancelled_filter_live && !tab.cancelled_filter_readback_current()) {
                tab.discard_cancelled_filter_restore_control();
            }
            if tab.cancelled_filter_restoring && owns
                && tab.memory_loaded && tab.memory_pending.is_none() {
                if let Err(error)=tab.finish_cancelled_filter_restore_control() {
                    tab.memory_notice=error.clone();
                    if let Some(reference)=&mut tab.view_reference {reference.notice=Some(error);}
                }
            }
        }
        self.flush_memory_anchors(cx);
        let replies = self
            .session_io
            .as_ref()
            .map(|io| io.rx.try_iter().take(4).collect::<Vec<_>>())
            .unwrap_or_default();
        let mut changed = !replies.is_empty();
        for reply in replies {
            match reply {
                session_io::Reply::Saved {
                    ticket,
                    request,
                    result,
                } => {
                    let found = self.tabs.iter().position(|t| {
                        t.memory_pending.as_ref().is_some_and(|p| {
                            p.ticket == ticket && p.request == request && matches!(p.stage, Stage::Save | Stage::SavePosition)
                        })
                    });
                    let Some(i) = found else {
                        self.preferences.read(cx).sessions.release(request);
                        continue;
                    };
                    if !self.owns_directory_ticket(ticket,cx)
                        || !self.tabs[i].memory_pending.as_ref().is_some_and(|pending|
                            self.tabs[i].memory_reply_current(pending))
                    {
                        self.tabs[i].memory_pending = None;
                        self.preferences.read(cx).sessions.release(request);
                        continue;
                    }
                    match result {
                        Ok(mut reference) => {
                            let pending = self.tabs[i].memory_pending.take().unwrap();
                            reference.notice = if pending.stage == Stage::SavePosition {
                                Some(fm_settings::localization::tr(large_view::LIMIT_NOTICE).into())
                            } else {
                                self.tabs[i].view_reference.as_ref()
                                    .and_then(|r| r.notice.clone())
                                    .filter(|s| !fm_settings::localization::has_prefix("会话视图尚未保存：", s)
                                        && !fm_settings::localization::is_text(large_view::LIMIT_NOTICE, s))
                            };
                            self.tabs[i].memory_seen = pending.stamp;
                            self.tabs[i].view_reference = Some(reference.clone());
                            self.tabs[i].memory_notice = reference
                                .notice
                                .as_ref()
                                .map(|e| fm_settings::localization::format("会话视图已保存；{e}", &[("e", format!("{}", e))]))
                                .unwrap_or_else(|| fm_settings::localization::tr("会话视图已保存").into());
                            // Keep the snapshot pinned until its owner has published
                            // the reference and that preferences revision is on disk.
                            self.session_leases.push((request, None));
                            self.persist_workspace(cx);
                            if self.workspace.is_none() {
                                let revision = self.preferences.read(cx).revision;
                                if let Some((_,commit)) = self.session_leases.iter_mut().find(|(id,_)|*id==request) { *commit=Some(revision); }
                            }
                            let revision = self.session_leases.iter().find(|(id,_)|*id==request).and_then(|(_,revision)|*revision);
                            record(
                                serde_json::json!({"event":"session_memory_saved","ticket":ticket,"request":request,"reference":reference,"settings_revision":revision}),
                            );
                        }
                        Err(e) => self.memory_failed(i, e),
                    }
                }
                session_io::Reply::Loaded {
                    ticket,
                    request,
                    result,
                } => {
                    let Some(i) = self.tabs.iter().position(|t| {
                        t.memory_pending.as_ref().is_some_and(|p| {
                            p.stage == Stage::Load && p.restore_intent().is_some_and(|intent|
                                intent.accepts_reply(t.memory_projection(),ticket,request))
                        })
                    }) else {
                        continue;
                    };
                    let controlled=self.tabs[i].cancelled_filter_restoring;
                    if controlled && (!self.owns_directory_ticket(ticket,cx)
                        || !self.tabs[i].cancelled_filter_restore_current()) {
                        self.tabs[i].discard_cancelled_filter_restore_control();
                        continue;
                    }
                    self.tabs[i].memory_pending = None;
                    if self.tabs[i].directory_ticket != Some(ticket) {
                        continue;
                    }
                    match result {
                        Ok(mut memory) => {
                            let t = &self.tabs[i];
                            if t.root_file.as_ref().is_none_or(|f| {
                                f.id != memory.root.id
                                    || path_key(&f.path) != path_key(&memory.root.path)
                            }) || t.options != memory.options
                            {
                                self.tabs[i].memory_loaded = true;
                                self.tabs[i].memory_notice =
                                    fm_settings::localization::tr("会话根/查询条件已变化，保存选择未应用").into();
                                let reason = self.tabs[i].memory_notice.clone();
                                if let Some(r) = &mut self.tabs[i].view_reference {
                                    r.notice = Some(reason.clone());
                                }
                                if controlled {self.tabs[i].fail_cancelled_filter_restore_control();}
                                record(
                                    serde_json::json!({"event":"session_memory_restore_failed","ticket":ticket,"reason":reason}),
                                );
                                continue;
                            }
                            // A current user selection supersedes the old Load snapshot.
                            // Its successful enqueue is not acceptance: capture the actor as-is.
                            if controlled && t.memory_selection_queued==t.memory_projection()
                                && t.memory_selection_queued.is_some() {
                                if let Err(error)=self.tabs[i].begin_cancelled_filter_live_readback() {
                                    self.memory_failed(i,error);
                                }
                                continue;
                            }
                            // Keep a newly enumerated view that is already at the saved
                            // default. Any actual restore still verifies every saved parent.
                            let already_current = !controlled && self.owns_directory_ticket(ticket, cx)
                                && t.at_saved_default(&memory);
                            if fm_contracts::directory_timing::enabled() {
                                fm_contracts::directory_timing::emit("ui_session_restore_decision", &t.session.directory,
                                    serde_json::json!({
                                        "ticket": ticket, "already_current": already_current,
                                        "controlled": controlled, "sibling": t.sibling_restore.is_some(),
                                        "saved_selection": memory.selected.len(), "saved_expanded": memory.expanded.len(),
                                        "saved_while_loading": matches!(memory.state, LoadState::Loading),
                                        "first_matches": t.cache.get(&0).is_some_and(|r| Some(&r.entry.file) == memory.anchor.as_ref()),
                                        "top_matches": t.top_row.is_none_or(|id| t.cache.get(&0).is_some_and(|r| r.id == id)),
                                        "retry_anchor": t.anchor_retry.is_some(), "user_viewport": t.viewport_control.is_some(),
                                        "recursive": t.recursive, "memory_revision": t.view.as_ref().map(|v| v.memory_revision),
                                        "selection_revision": t.view.as_ref().map(|v| v.selection_revision)
                                    }));
                            }
                            if already_current {
                                let tab = &mut self.tabs[i];
                                tab.memory_loaded = true;
                                tab.recursive.get_or_insert(false);
                                tab.memory_notice.clear();
                                tab.memory_seen = if matches!(memory.state, LoadState::Loading) { None } else { stamp(tab) };
                                record(serde_json::json!({"event":"session_memory_already_current","ticket":ticket}));
                                continue;
                            }
                            // Returning to a child supersedes the saved selection while
                            // retaining that folder's expansion and viewport.
                            if let Some((_, selected)) = t.sibling_restore.as_ref().filter(|(owner, _)| *owner == ticket) {
                                memory.selected = vec![selected.clone()];
                                memory.primary = Some(selected.clone());
                            }
                            let ratio = memory.fractional_ratio;
                            let projection=Projection::new(ticket,t.query_generation);
                            let request = next();
                            match self.send_directory_command(
                                crate::DirectoryCommand::RestoreMemory {
                                    ticket,
                                    request,
                                    memory,
                                },cx) {
                                Ok(()) => {
                                    // Loading frames may still paint the old anchor. Keep
                                    // the saved fraction separate until restore is acknowledged.
                                    self.tabs[i].scroll_restore = Some(ScrollRestore::new(projection, request, ratio,
                                        self.tabs[i].viewport_control));
                                    self.tabs[i].defer_restored_media = true;
                                    self.tabs[i].memory_pending = Some(Pending {
                                        ticket,
                                        query_generation:projection.query_generation,
                                        request,
                                        stage: Stage::Restore,
                                        stamp: None,
                            cancelled_filter_readback: false,
                            live_readback: None,
                                    });
                                }
                                Err(e) => {
                                    self.tabs[i].memory_loaded = true;
                                    self.tabs[i].memory_notice = fm_settings::localization::format("会话视图未恢复：{e}", &[("e", format!("{}", e))]);
                                    if controlled {
                                        let t=&mut self.tabs[i];
                                        let reason=t.memory_notice.clone();
                                        t.fail_cancelled_filter_restore_control();
                                        if let Some(reference)=&mut t.view_reference {reference.notice=Some(reason);}
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            self.tabs[i].memory_loaded = true;
                            self.tabs[i].memory_notice =
                                fm_settings::localization::format("保存视图不可用，目录仍按真实读取显示：{e}", &[("e", format!("{}", e))]);
                            let reason = self.tabs[i].memory_notice.clone();
                            if let Some(r) = &mut self.tabs[i].view_reference {
                                r.notice = Some(reason.clone());
                            }
                            if controlled {self.tabs[i].fail_cancelled_filter_restore_control();}
                            record(
                                serde_json::json!({"event":"session_memory_restore_failed","ticket":ticket,"reason":reason}),
                            );
                        }
                    }
                }
            }
        }
        if self.navigation_close_publication_pending() {self.persist_workspace(cx);}
        self.resume_instant_main_filter(cx);
        let saved = self.preferences.read(cx).saved;
        let repo = self.preferences.read(cx).sessions.clone();
        self.session_leases.retain(|(request, revision)| {
            if revision.is_some_and(|revision| revision <= saved) {
                repo.release(*request);
                false
            } else {
                true
            }
        });
        if self.workspace.is_some() && self.session_leases.iter().any(|(_,revision)| revision.is_none()) { self.persist_workspace(cx); }
        for i in 0..self.tabs.len() {
            if self.tabs[i].kind != TabKind::Directory
                || self.tabs[i].memory_pending.is_some()
                || self.tabs[i].scroll_restore.is_some()
                || Instant::now() < self.tabs[i].memory_retry
            {
                continue;
            }
            let t = &self.tabs[i];
            if t.navigation_frame.is_some() || t.unavailable || t.root_file.is_none() || t.directory_ticket.is_none() {
                continue;
            }
            if !t.memory_loaded {
                let controlled=t.cancelled_filter_restore_current()
                    && self.owns_directory_session_or_ticket(t.session.id,t.directory_ticket,cx);
                if t.sleeping || (!t.directory_projection_current() && !controlled)
                    || t.view.as_ref().is_none_or(|v| {
                        matches!(
                            v.state,
                            LoadState::Failed(_) | LoadState::Unknown
                        ) || (!controlled && matches!(v.state,LoadState::Loading))
                    })
                {
                    continue;
                }
                let ticket = t.directory_ticket.unwrap();
                let Some(reference) = t.view_reference.clone().filter(|r|r.key.is_some()) else {
                    if controlled {
                        self.tabs[i].memory_notice=fm_settings::localization::tr("保存视图引用不可用；已保留上次保存状态").into();
                        self.tabs[i].fail_cancelled_filter_restore_control();
                    }
                    continue;
                };
                let request = next();
                changed = true;
                match self.memory_io(cx).and_then(|io| {
                    io.send(session_io::Request::Load {
                        ticket,
                        request,
                        reference,
                    })
                }) {
                    Ok(()) => {
                        self.tabs[i].memory_pending = Some(Pending {
                            ticket,
                            query_generation:self.tabs[i].query_generation,
                            request,
                            stage: Stage::Load,
                            stamp: None,
                            cancelled_filter_readback: false,
                            live_readback: None,
                        });
                        self.tabs[i].memory_notice = fm_settings::localization::tr("正在恢复会话身份状态").into();
                    }
                    Err(e) => {
                        if controlled {self.tabs[i].fail_cancelled_filter_restore_control();}
                        self.memory_failed(i, e);
                    }
                }
                continue;
            }
            let Some(stamp) = stamp(t) else {
                continue;
            };
            if t.memory_seen.as_ref() == Some(&stamp) {
                continue;
            }
            // A fresh capture must follow the live anchor on the same Client FIFO.
            // Existing Capture/Save replies and explicit Load/Restore keep their paths.
            let cancelled_readback = !t.sleeping && !t.directory_projection_current()
                && t.cancelled_filter_readback_current();
            if t.restored_viewport_pending() || (t.anchor_retry.is_some() && !t.cancelled_filter_live)
                || !self.owns_directory_ticket(stamp.ticket,cx)
                || (!t.sleeping && !t.directory_projection_current() && !cancelled_readback) { continue; }
            let fraction = (t.fractional_offset / t.geometry.band_height).clamp(0., 0.999999);
            // Read-only admission is permanent for this loaded repository. Keep
            // the unsaved close gate, but do not enqueue a futile Save every 500ms.
            if !self.preferences.read(cx).sidebar_writable() {
                let reason=fm_settings::localization::tr("源配置不可写，会话快照未保存").to_string();
                if self.tabs[i].memory_notice!=reason {
                    self.tabs[i].memory_notice=reason;
                    record(serde_json::json!({"event":"session_memory_read_only","session":self.tabs[i].session.id,"retry_suppressed":true}));
                    changed=true;
                }
                continue;
            }
            let live=t.cancelled_filter_live;
            let live_readback=if live {stamp.revision.map(live_readback::Budget::new)} else {None};
            if live && live_readback.is_none() {continue;}
            let request = next();
            if live {
                if let Err(error)=self.send_directory_command(crate::DirectoryCommand::Anchor {
                    ticket:stamp.ticket,row:stamp.top_row,index:stamp.top,
                },cx) {self.memory_failed(i,error);continue;}
            }
            let result = self.send_directory_command(crate::DirectoryCommand::CaptureMemory {
                    ticket: stamp.ticket,
                    revision: if cancelled_readback && !live {None} else {stamp.revision},
                    request,
                    fractional_ratio: fraction,
                    reply: self.directories.reply.clone(),
                },cx);
            match result {
                Ok(()) => {
                    record(serde_json::json!({"event":"session_memory_capture_requested",
                        "hwnd":self.native_handle,"ticket":stamp.ticket,"request":request,
                        "top":stamp.top,"top_row":stamp.top_row,"fraction":fraction,
                        "query_generation":self.tabs[i].query_generation,"cancelled_filter_readback":cancelled_readback}));
                    self.tabs[i].memory_pending = Some(Pending {
                        ticket: stamp.ticket,
                        query_generation:self.tabs[i].query_generation,
                        request,
                        stage: Stage::Capture,
                        stamp: Some(stamp),
                        cancelled_filter_readback: cancelled_readback,
                        live_readback,
                    });
                    self.tabs[i].memory_notice = fm_settings::localization::tr("正在保存会话视图").into();
                }
                Err(e) => self.memory_failed(i, e),
            }
        }
        if let Some((session, deadline)) = self.pending_tab_close {
            if let Some(index) = self.tabs.iter().position(|t| t.session.id == session) {
                if self.tab_close_ready(index, cx) {
                    self.pending_tab_close = None;
                    self.failed_tab_close = None;
                    record(
                        serde_json::json!({"event":"session_tab_close_saved","session":session,"reference":self.tabs[index].view_reference}),
                    );
                    self.close_tab_at(index, cx);
                    changed = true;
                } else if Instant::now() >= deadline {
                    self.pending_tab_close = None;
                    self.failed_tab_close = Some(session);
                    self.tabs[index].memory_notice =
                        fm_settings::localization::tr("标签最新视图未保存；再次关闭可退出该标签并保留上次提交").into();
                    record(
                        serde_json::json!({"event":"session_tab_close_unsaved","session":session}),
                    );
                    changed = true;
                }
            } else {
                self.pending_tab_close = None;
            }
        }
        if let Some(deadline) = self.session_closing {
            let complete = self.tabs.iter().filter(|t|t.kind==TabKind::Directory)
                .all(|t|t.memory_view_close_ready(self.preferences.read(cx).saved));
            if complete
                && crate::workspace_host::pane_memory_ready(self,cx)
                && !self.operations.read(cx).busy
                && self.operations.read(cx).system_pending == 0
                && self.operations.read(cx).shell.controller.is_stopped()
                && self.pending_operations.is_empty()
                && self.native_drag.is_none()
                && self.preferences.read(cx).saved >= self.preferences.read(cx).revision
            {
                self.session_close_ready = true;
                self.session_closing = None;
                if let Some(handle) = self.session_window.and_then(|h| h.downcast::<Browser>()) {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |s,window,cx| {
                            #[cfg(all(test,windows,feature="experimental-compact-index"))]
                            session_close_defer_tests::observe_defer();
                            // The exit coordinator alone removes compact windows after real Drained.
                            // Recheck here: global exit may have begun after this defer was queued.
                            if crate::app_lifecycle::compact_owns_window_close(cx) {return;}
                            let hub=s.operations.read(cx);
                            if hub.busy || hub.system_pending>0 || !hub.shell.controller.is_stopped() || !s.pending_operations.is_empty() || s.native_drag.is_some() || !crate::workspace_host::panes_close_idle(s,cx) || !crate::workspace_host::pane_memory_ready(s,cx) {
                                s.session_close_ready=false;s.session_closing=None;
                                s.show_after_incomplete_close();
                                record(serde_json::json!({"event":"shutdown_deferred_late_operation","hwnd":s.native_handle}));
                                cx.notify();
                            } else {window.remove_window();}
                        });
                    });
                }
            } else if Instant::now() >= deadline {
                self.session_closing = None;
                self.session_close_failed = true;
                self.show_after_incomplete_close();
                changed = true;
                self.tabs[self.active].memory_notice =
                    fm_settings::localization::tr("会话保存尚未完成；再次关闭可退出，保留上次已保存状态").into();
                record(
                    serde_json::json!({"event":"session_close_unsaved","hwnd":self.native_handle}),
                );
            }
        }
        if changed {
            cx.notify();
        }
    }
    pub(super) fn prepare_session_close(&mut self, cx: &mut Context<Self>) -> bool {
        if !crate::workspace_host::panes_close_idle(self,cx) {return false;}
        self.close_file_context(cx);
        let hub = self.operations.read(cx);
        if hub.busy || hub.system_pending > 0 || !self.pending_operations.is_empty() {
            record(
                serde_json::json!({"event":"shutdown_deferred_busy","file_operation":hub.busy,"system_commands":hub.system_pending,"captures":self.pending_operations.len()}),
            );
            self.operation_error(
                "A captured operation is active; wait for its terminal result before closing"
                    .into(),
                cx,
            );
            return false;
        }

        self.cancel_tab_transfer(cx);
        if let Some(drag) = &self.native_drag {
            drag.cancel();
        }
        self.pending_operations
            .retain(|_, a| !matches!(a, crate::CapturedAction::NativeDrag(_)));
        if self.session_close_ready && !crate::workspace_host::pane_memory_ready(self,cx) { self.session_close_ready=false; }
        if self.session_close_ready || self.session_close_failed {
            return true;
        }
        #[cfg(windows)]
        if self.is_primary && !self.session_close_hidden && self.session_closing.is_none()
            && let Some(placement)=fm_platform_windows::window_placement::capture(self.native_handle)
            && let Ok(value)=serde_json::to_value(placement) {
            let key=fm_platform_windows::window_placement::KEY;
            if self.preferences.read(cx).prefs.extensions.get(key)!=Some(&value) {
                self.preferences.update(cx,|state,cx|state.change(|prefs|{
                    prefs.extensions.insert(key.into(),value);
                },cx));
            }
        }
        for i in 0..self.tabs.len() {self.prepare_navigation_only_close_at(i,cx);}
        self.persist_workspace(cx);
        if self.session_closing.is_none() {
            self.session_closing = Some(Instant::now() + Duration::from_secs(4));
        }
        self.memory_tick(cx);
        false
    }
}

#[cfg(all(test,windows,feature="experimental-compact-index"))]
#[path="session_close_defer_tests.rs"]
mod session_close_defer_tests;
