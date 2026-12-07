//! OperationHub-owned pages and receipts. No window, theme or parallel navigation registry.
use super::empty_motion::{EmptyFeedback, TickResult};
use fm_contracts::{Cancel, OperationProgress};
use fm_recycle_bin::*;
use std::collections::BTreeMap;
use std::time::Instant;

pub const MAX_PAGES: usize = 16;
pub const PUMP_BUDGET: usize = 8;
struct Page {
    host: RecycleBinHost,
    parent: Cancel,
    attached: bool,
    selection: Vec<RecycleIdentity>,
    emptying: bool,
    listing: bool,
    list_cancel_requested: bool,
    pub refresh_required: bool,
    empty_initial_items: u64,
    empty_initial_bytes: u64,
    empty_partial: bool,
    empty_feedback: Option<EmptyFeedback>,
}
#[derive(Default)]
pub struct Completion {
    pub ticket: Option<RecycleTicket>,
    pub items: Vec<RestoreItemReport>,
    pub errors: Vec<Failure>,
}
#[derive(Default)]
pub struct Pump {
    pub changed: bool,
    pub budget_exhausted: bool,
    pub terminal: bool,
    pub restore_terminal: bool,
    pub empty_terminal: bool,
    pub empty_receipt: Option<(u64, Option<Failure>)>,
    pub errors: Vec<Failure>,
    pub progress: Option<OperationProgress>,
    pub directories: Vec<std::path::PathBuf>,
    pub outcome_unknown: bool,
}
pub struct Coordinator {
    service: RecycleService,
    pages: BTreeMap<u64, Page>,
    revision: u64,
    pub completion: Completion,
}
impl Coordinator {
    pub fn new(service: RecycleService) -> Self {
        Self { service, pages: BTreeMap::new(), revision: 1, completion: Completion::default() }
    }
    pub fn revision(&self) -> u64 { self.revision }
    fn changed(&mut self) { self.revision = self.revision.checked_add(1).expect("Recycle UI revision exhausted"); }
    pub fn is_busy(&self) -> bool { self.service.is_busy() || self.pages.values().any(|p| p.host.is_busy()) }
    pub fn is_listing(&self) -> bool { self.pages.values().any(|page| page.listing) }
    pub fn page(&self, session: u64) -> Option<&RecyclePageState> {
        self.pages.get(&session).filter(|p| p.attached).map(|p| p.host.page())
    }
    pub fn invalidate(&mut self) {
        self.invalidate_except(None);
    }
    fn invalidate_except(&mut self, skip_session: Option<u64>) {
        let mut changed = false;
        for (&id, page) in self
            .pages
            .iter_mut()
            .filter(|(id, page)| page.attached && Some(**id) != skip_session)
        {
            changed |= !page.refresh_required;
            page.refresh_required = true;
            if page
                .empty_feedback
                .as_ref()
                .is_some_and(EmptyFeedback::is_completed)
            {
                page.empty_feedback = None;
                changed = true;
            }
        }
        if changed {
            self.changed();
        }
    }
    pub fn emptying(&self,session:u64)->bool{self.pages.get(&session).is_some_and(|p|p.emptying)}
    pub fn empty_feedback(&self, session: u64) -> Option<&EmptyFeedback> {
        self.pages
            .get(&session)
            .filter(|p| p.attached)
            .and_then(|p| p.empty_feedback.as_ref())
    }
    pub fn record_empty_cancel_confirmation(&mut self, session: u64) {
        if let Some(page) = self.pages.get_mut(&session).filter(|p| p.attached) {
            page.empty_feedback = Some(EmptyFeedback::ConfirmationCancelled {
                at: Instant::now(),
            });
            self.changed();
        }
    }
    pub fn dismiss_empty_feedback(&mut self, session: u64) {
        if let Some(page) = self.pages.get_mut(&session).filter(|p| p.attached) {
            if page.empty_feedback.as_ref().is_some_and(|f| !f.is_emptying()) {
                page.empty_feedback = None;
                self.changed();
            }
        }
    }
    pub fn clear_empty_feedback_on_manual_refresh(&mut self, session: u64) {
        self.dismiss_empty_feedback(session);
    }
    pub fn tick_empty_feedback(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for page in self.pages.values_mut().filter(|p| p.attached) {
            if let Some(feedback) = &mut page.empty_feedback {
                match feedback.tick(now) {
                    TickResult::Unchanged => {}
                    TickResult::Updated => {
                        changed = true;
                    }
                    TickResult::Expired => {
                        page.empty_feedback = None;
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.changed();
        }
        changed
    }
    pub fn refresh_required(&self, session: u64) -> bool {
        self.pages.get(&session).is_some_and(|p| p.refresh_required)
    }
    pub fn open(&mut self, session: u64) -> Result<(), Failure> {
        if let Some(page) = self.pages.get_mut(&session) {
            if !page.attached { return Err(Failure::new(ErrorKind::Busy, "Closed recycle session is still draining")); }
            return Ok(());
        }
        if self.pages.len() >= MAX_PAGES { return Err(Failure::new(ErrorKind::Limit, "Recycle page capacity reached")); }
        let parent = Cancel::default();
        self.pages.insert(session, Page { host: RecycleBinHost::new(self.service.clone(),session,&parent),
            parent, attached: true, selection: vec![], emptying: false, listing: false, list_cancel_requested: false, refresh_required: false,
            empty_initial_items: 0, empty_initial_bytes: 0, empty_partial: false, empty_feedback: None });
        self.changed();
        Ok(())
    }
    /// Keep cancelled jobs in the hub until their terminal/restore receipts arrive.
    pub fn close(&mut self, session: u64) {
        if let Some(page) = self.pages.get_mut(&session) {
            page.attached = false;
            page.parent.cancel();
            page.host.reset_session(u64::MAX, &Cancel::default());
        }
        self.pages.retain(|_,p| p.attached || p.host.is_busy());
        self.changed();
    }
    fn available(&self, hub_busy: bool, session: u64) -> Result<(), Failure> {
        if crate::app_lifecycle::exiting() {return Err(Failure::new(ErrorKind::Busy,"Application is exiting"));}
        if hub_busy || self.is_busy() { return Err(Failure::new(ErrorKind::Busy, "A shared operation is still running")); }
        if self.page(session).is_none() { return Err(Failure::new(ErrorKind::StaleIdentity, "Recycle page has closed")); }
        Ok(())
    }
    pub fn list(&mut self, session: u64, hub_busy: bool, operation: u64) -> Result<RecycleTicket, Failure> {
        self.available(hub_busy,session)?;
        let page=self.pages.get_mut(&session).unwrap();
        let result=page.host.start_list(false,operation,MAX_ENTRIES);
        if result.is_ok() {
            page.refresh_required=false; page.listing=true; page.list_cancel_requested=false;
            if page.empty_feedback.as_ref().is_some_and(|f| f.is_completed() || f.is_confirmation_cancelled()) {
                page.empty_feedback = None;
            }
        }
        self.changed();
        result
    }
    pub fn restore(&mut self, session: u64, hub_busy: bool, operation: u64) -> Result<RecycleTicket, Failure> {
        self.available(hub_busy,session)?;
        let page=self.pages.get_mut(&session).unwrap();
        if page.refresh_required { return Err(Failure::new(ErrorKind::StaleIdentity,"Refresh the recycle page before another restore")); }
        let selection=page.host.page().restore_request()?.selected;
        let result=page.host.start_restore(false,operation,None);
        if result.is_ok() {
            page.listing=false;page.list_cancel_requested=false;
            page.selection=selection;
            page.empty_feedback = None;
            self.completion=Completion::default();
        }
        self.changed();
        result
    }
    pub fn empty(&mut self,session:u64,expected:RecycleTicket,hub_busy:bool,operation:u64,confirmation:EmptyConfirmation)->Result<RecycleTicket,Failure> {
        self.available(hub_busy,session)?;
        let page=self.pages.get_mut(&session).unwrap();
        if page.refresh_required || page.host.page().ticket!=Some(expected)
            || !matches!(page.host.page().load,fm_contracts::LoadState::Complete|fm_contracts::LoadState::Partial(_))
            || (page.host.page().entries.is_empty()&&!matches!(page.host.page().load,fm_contracts::LoadState::Partial(_))) {
            return Err(Failure::new(ErrorKind::StaleIdentity,"Refresh the recycle page before emptying"));
        }
        let initial_items = page.host.page().entries.len() as u64;
        let initial_bytes: u64 = page
            .host
            .page()
            .entries
            .iter()
            .filter_map(|entry| entry.size)
            .fold(0u64, u64::saturating_add);
        let partial = matches!(page.host.page().load, fm_contracts::LoadState::Partial(_));
        let ticket=page.host.start_empty(false,operation,confirmation)?;
        page.listing=false;page.list_cancel_requested=false;
        page.emptying=true;page.selection.clear();
        page.empty_initial_items = initial_items;
        page.empty_initial_bytes = initial_bytes;
        page.empty_partial = partial;
        page.empty_feedback = Some(EmptyFeedback::Emptying {
            operation: ticket.operation,
            started_at: Instant::now(),
            initial_items,
            initial_bytes,
            partial,
            progress: None,
            last_elapsed_sec: 0,
        });
        self.completion=Completion::default();self.changed();Ok(ticket)
    }
    pub fn cancellable_list(&self, session:u64)->bool {
        self.pages.get(&session).is_some_and(|page|page.attached && page.listing && !page.list_cancel_requested)
    }
    /// Cancellation never releases the shared gate or discards the mailbox.
    /// A hidden list stays dirty for its next activation, after the real terminal.
    pub fn cancel_hidden_list(&mut self, session:u64)->bool {
        if !self.cancellable_list(session) {return false;}
        let page=self.pages.get_mut(&session).unwrap();
        page.list_cancel_requested=true;page.refresh_required=true;page.host.cancel();
        self.changed();true
    }
    pub fn cancel(&self, session: u64) {
        if let Some(page)=self.pages.get(&session) { page.host.cancel(); }
    }
    pub fn cancel_running(&self) {
        for page in self.pages.values() { page.host.cancel(); }
    }
    pub fn select(&mut self, session: u64, ticket: RecycleTicket, identity: &RecycleIdentity, selected: bool) -> bool {
        let Some(page)=self.pages.get_mut(&session).filter(|p|p.attached) else {return false};
        if page.host.page().ticket != Some(ticket) || page.host.page().running { return false; }
        if selected && !page.host.page().is_selected(identity) && page.host.page().selected_count() >= MAX_SELECTION { return false; }
        let changed=page.host.select(identity,selected);
        if changed { self.changed(); }
        changed
    }
    pub fn replace_selection(&mut self, session: u64, ticket: RecycleTicket, identities: &[RecycleIdentity]) -> bool {
        let Some(page)=self.pages.get_mut(&session).filter(|p|p.attached) else {return false};
        if page.host.page().ticket != Some(ticket) { return false; }
        let changed=page.host.replace_selection(identities);
        if changed { self.changed(); }
        changed
    }
    pub fn pump(&mut self) -> Pump {
        let mut output=Pump::default();
        let mut budget=PUMP_BUDGET;
        let mut invalidate_all=false;
        let mut settled_empty: Option<u64> = None;
        for (&session, page) in self.pages.iter_mut() {
            if budget==0 { output.budget_exhausted=true; break; }
            let batch=page.host.pump(budget);
            budget=budget.saturating_sub(batch.applied);
            output.changed |= batch.applied>0;
            output.budget_exhausted |= batch.budget_exhausted;
            if let Some(progress)=batch.progress {
                if page.emptying {
                    if let Some(parsed) = EmptyProgress::from_operation_progress(&progress) {
                        if let Some(EmptyFeedback::Emptying { progress: slot, .. }) = &mut page.empty_feedback {
                            *slot = Some(parsed);
                        }
                    }
                }
                output.progress=Some(progress);
            }
            let mut settled_this_empty = false;
            if let Some(ticket)=batch.terminal {
                page.listing=false;page.list_cancel_requested=false;
                output.terminal=true;
                if page.emptying {
                    let failure = batch.errors.first().cloned();
                    output.empty_terminal = true;
                    output.empty_receipt = Some((ticket.operation, failure.clone()));
                    page.emptying = false;
                    if let Some(err) = failure {
                        page.empty_feedback = Some(EmptyFeedback::Failed {
                            operation: ticket.operation,
                            failure: err,
                        });
                    } else if page.attached
                        && matches!(page.host.page().load, fm_contracts::LoadState::Empty)
                        && page.host.page().entries.is_empty()
                        && page.host.page().error.is_none()
                    {
                        settled_this_empty = true;
                        settled_empty = Some(session);
                        page.empty_feedback = Some(EmptyFeedback::Completed {
                            operation: ticket.operation,
                            finished_at: Instant::now(),
                            removed_items: page.empty_initial_items,
                            removed_bytes: page.empty_initial_bytes,
                            partial: page.empty_partial,
                        });
                    } else {
                        page.empty_feedback = None;
                    }
                }
                if !page.selection.is_empty() {
                    output.restore_terminal=true;
                    let items=if !batch.item_reports.is_empty() { batch.item_reports } else {
                        let mut results = batch.results.into_iter();
                        page.selection.iter().cloned().map(|identity| RestoreItemReport {
                            identity,
                            result: results.next().unwrap_or_else(|| fm_contracts::OperationResult::OutcomeUnknown {
                                message: "Recycle service did not return this item".into(),
                            }),
                            error: batch.errors.first().cloned(),
                        }).collect()
                    };
                    self.completion=Completion {ticket:Some(ticket),items,errors:batch.errors.clone()};
                    page.selection.clear();
                } else if let Some(error)=&page.host.page().error {
                    output.errors.push(error.clone());
                }
            }
            output.errors.extend(batch.errors);
            if batch.refresh.recycle_bin && !settled_this_empty {
                invalidate_all = true;
            }
            output.outcome_unknown |= batch.refresh.outcome_unknown;
            for directory in batch.refresh.directories {
                if !output.directories.contains(&directory) {output.directories.push(directory);}
            }
        }
        if invalidate_all {
            self.invalidate();
        } else if let Some(session) = settled_empty {
            self.invalidate_except(Some(session));
        }
        self.pages.retain(|_,p|p.attached || p.host.is_busy());
        if output.changed { self.changed(); }
        output
    }
}

#[cfg(test)] mod automatic_refresh_tests {
 use super::*;
 use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 use std::time::{Duration,Instant};
 struct Mock {calls:Arc<AtomicUsize>,fail:bool}
 impl Provider for Mock {
  fn enumerate(&mut self,_:&Cancel,_:&mut dyn FnMut(RecycleEntry)->bool)->Result<(),Failure>{self.calls.fetch_add(1,Ordering::SeqCst);if self.fail{Err(Failure::new(ErrorKind::Busy,"mock enumeration failed"))}else{Ok(())}}
  fn restore(&mut self,_:&RecycleIdentity,_:&Cancel,_:&mut dyn FnMut())->RestoreItemReport{panic!("read-only fixture must never restore")}
  fn empty_confirmed(&mut self,_:EmptyScope,_:&Cancel)->Result<(),Failure>{panic!("read-only fixture must never empty")}
 }
 fn fixture(fail:bool)->(Coordinator,Arc<AtomicUsize>){let calls=Arc::new(AtomicUsize::new(0));let provider=calls.clone();(Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock{calls:provider.clone(),fail})),||{})),calls)}
 fn drain(c:&mut Coordinator){let deadline=Instant::now()+Duration::from_secs(5);loop{c.pump();if !c.is_busy(){break;}assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(1));}}
 #[test] fn repeated_invalidation_coalesces_without_starting_hidden_reads(){let(mut c,calls)=fixture(false);c.open(1).unwrap();let before=c.revision();c.invalidate();let dirty=c.revision();assert!(dirty>before);for _ in 0..20{c.invalidate();}assert_eq!(c.revision(),dirty);assert!(c.refresh_required(1));assert_eq!(calls.load(Ordering::SeqCst),0);c.close(1);c.invalidate();assert!(!c.refresh_required(1));}
 #[test] fn list_does_not_interrupt_inflight_and_late_invalidation_survives(){let(mut c,calls)=fixture(false);c.open(1).unwrap();c.invalidate();c.list(1,false,1).unwrap();assert!(!c.refresh_required(1));c.invalidate();assert!(c.list(1,false,2).is_err());drain(&mut c);assert!(c.refresh_required(1));assert_eq!(calls.load(Ordering::SeqCst),1);c.list(1,false,3).unwrap();drain(&mut c);assert!(!c.refresh_required(1));assert_eq!(calls.load(Ordering::SeqCst),2);}
 #[test] fn blocked_list_retains_dirty_and_failed_list_is_not_an_infinite_retry(){let(mut c,calls)=fixture(true);c.open(1).unwrap();c.invalidate();assert!(c.list(1,true,1).is_err());assert!(c.refresh_required(1));c.list(1,false,2).unwrap();drain(&mut c);assert!(c.page(1).unwrap().error.is_some());assert!(!c.refresh_required(1));assert_eq!(calls.load(Ordering::SeqCst),1);}
}

/// Only identities owned by this Browser are candidates; a different window's
/// active recycle page must never be inferred from the process-wide coordinator.
pub fn hidden_list_sessions(owned:impl IntoIterator<Item=(u64,bool)>,active:Option<u64>)->Vec<u64> {
 owned.into_iter().filter_map(|(session,recycle)|(recycle && Some(session)!=active).then_some(session)).collect()
}

#[cfg(test)] mod hidden_listing_tests {
 use super::*;
 use fm_contracts::{FileId,OperationResult};
 use std::sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}};
 use std::time::{Duration,Instant};
 #[derive(Clone,Copy,PartialEq)] enum Mode{List,Restore,Empty}
 struct Probe{mode:Mode,entered:AtomicBool,release:AtomicBool,cancel_seen:AtomicBool,calls:AtomicUsize}
 struct Mock(Arc<Probe>);
 fn identity()->RecycleIdentity{RecycleIdentity{parsing_name:vec![65],file_id:FileId{volume:1,object:10},deleted_filetime:1,original_path:r"C:\owned-mock\file.txt".into()}}
 fn wait(mut ready:impl FnMut()->bool){let until=Instant::now()+Duration::from_secs(5);while !ready(){assert!(Instant::now()<until,"mock worker timeout");std::thread::sleep(Duration::from_millis(1));}}
 fn gate(probe:&Probe,cancel:&Cancel){probe.entered.store(true,Ordering::SeqCst);wait(||{if cancel.is_cancelled(){probe.cancel_seen.store(true,Ordering::SeqCst);}probe.release.load(Ordering::SeqCst)});}
 impl Provider for Mock {
  fn enumerate(&mut self,cancel:&Cancel,emit:&mut dyn FnMut(RecycleEntry)->bool)->Result<(),Failure>{
   let call=self.0.calls.fetch_add(1,Ordering::SeqCst);
   if self.0.mode==Mode::List && call==0 {
    self.0.entered.store(true,Ordering::SeqCst);wait(||cancel.is_cancelled());self.0.cancel_seen.store(true,Ordering::SeqCst);
    wait(||self.0.release.load(Ordering::SeqCst));return Err(Failure::new(ErrorKind::Cancelled,"mock delayed list terminal"));
   }
   let id=identity();emit(RecycleEntry{identity:Some(id.clone()),name:"file.txt".into(),original_path:Some(id.original_path),deleted_filetime:Some(1),size:Some(4),directory:Some(false),errors:vec![]});Ok(())
  }
  fn restore(&mut self,id:&RecycleIdentity,cancel:&Cancel,_:&mut dyn FnMut())->RestoreItemReport{assert!(self.0.mode==Mode::Restore);gate(&self.0,cancel);RestoreItemReport{identity:id.clone(),result:OperationResult::Complete{destination:id.original_path.clone(),source_removed:true},error:None}}
  fn empty_confirmed(&mut self,_:EmptyScope,cancel:&Cancel)->Result<(),Failure>{assert!(self.0.mode==Mode::Empty);gate(&self.0,cancel);Ok(())}
 }
 fn fixture(mode:Mode)->(Coordinator,Arc<Probe>){let p=Arc::new(Probe{mode,entered:AtomicBool::new(false),release:AtomicBool::new(false),cancel_seen:AtomicBool::new(false),calls:AtomicUsize::new(0)});let source=p.clone();(Coordinator::new(RecycleService::with_provider(move||Ok(Box::new(Mock(source.clone()))),||{})),p)}
 fn drain(c:&mut Coordinator){wait(||{c.pump();!c.is_busy()});}
 #[test] fn visibility_scope_excludes_active_and_other_window_pages(){assert_eq!(hidden_list_sessions([(1,true),(2,false),(3,true)],Some(1)),vec![3]);assert!(hidden_list_sessions([(1,true),(2,false)],Some(1)).is_empty());assert_eq!(hidden_list_sessions([(1,true),(2,false)],None),vec![1]);}
 #[test] fn leaving_cancels_once_but_retains_gate_until_late_terminal(){
  let(mut c,p)=fixture(Mode::List);c.open(1).unwrap();c.open(2).unwrap();c.list(1,false,1).unwrap();wait(||p.entered.load(Ordering::SeqCst));
  assert!(!c.cancel_hidden_list(2));assert!(c.cancel_hidden_list(1));let revision=c.revision();assert!(!c.cancel_hidden_list(1));assert_eq!(c.revision(),revision);
  wait(||p.cancel_seen.load(Ordering::SeqCst));assert!(c.is_busy());assert!(!c.pump().terminal);assert!(c.list(2,false,2).is_err());
  // Returning before the late terminal cannot replace the cancelled mailbox/job.
  assert!(c.list(1,false,3).is_err());assert!(c.refresh_required(1));p.release.store(true,Ordering::SeqCst);drain(&mut c);
  assert!(c.refresh_required(1));assert_eq!(p.calls.load(Ordering::SeqCst),1);for _ in 0..4{c.pump();}assert_eq!(p.calls.load(Ordering::SeqCst),1);
  c.list(1,false,4).unwrap();drain(&mut c);assert!(!c.refresh_required(1));assert_eq!(p.calls.load(Ordering::SeqCst),2);
 }
 #[test] fn close_keeps_worker_gate_and_mailbox_until_terminal(){let(mut c,p)=fixture(Mode::List);c.open(1).unwrap();c.list(1,false,1).unwrap();wait(||p.entered.load(Ordering::SeqCst));c.close(1);wait(||p.cancel_seen.load(Ordering::SeqCst));assert!(c.is_busy());assert!(c.page(1).is_none());assert!(!c.cancel_hidden_list(1));assert!(!c.pump().terminal);p.release.store(true,Ordering::SeqCst);drain(&mut c);assert!(!c.pages.contains_key(&1));c.open(1).unwrap();c.list(1,false,2).unwrap();drain(&mut c);assert_eq!(p.calls.load(Ordering::SeqCst),2);}
 #[test] fn hidden_restore_is_not_cancelled(){let(mut c,p)=fixture(Mode::Restore);c.open(1).unwrap();let ticket=c.list(1,false,1).unwrap();drain(&mut c);assert!(c.select(1,ticket,&identity(),true));c.restore(1,false,2).unwrap();wait(||p.entered.load(Ordering::SeqCst));assert!(!c.cancel_hidden_list(1));assert!(c.is_busy());assert!(!p.cancel_seen.load(Ordering::SeqCst));p.release.store(true,Ordering::SeqCst);drain(&mut c);assert!(!p.cancel_seen.load(Ordering::SeqCst));assert!(matches!(c.completion.items[0].result,OperationResult::Complete{..}));}
 #[test] fn hidden_mock_empty_is_not_cancelled(){let(mut c,p)=fixture(Mode::Empty);c.open(1).unwrap();let ticket=c.list(1,false,1).unwrap();drain(&mut c);let confirm=EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();c.empty(1,ticket,false,2,confirm).unwrap();wait(||p.entered.load(Ordering::SeqCst));assert!(!c.cancel_hidden_list(1));assert!(c.is_busy());p.release.store(true,Ordering::SeqCst);drain(&mut c);assert!(!p.cancel_seen.load(Ordering::SeqCst));}
 #[test]
 fn clearing_display_selection_during_restore_preserves_the_captured_result() {
    let (mut coordinator, probe) = fixture(Mode::Restore);
    coordinator.open(1).unwrap();
    let listed = coordinator.list(1, false, 1).unwrap();
    drain(&mut coordinator);
    assert!(coordinator.select(1, listed, &identity(), true));
    let restoring = coordinator.restore(1, false, 2).unwrap();
    wait(|| probe.entered.load(Ordering::SeqCst));
    assert!(!coordinator.replace_selection(1, listed, &[]));
    assert!(coordinator.replace_selection(1, restoring, &[]));
    assert!(!coordinator.replace_selection(1, restoring, &[identity()]));
    assert_eq!(coordinator.page(1).unwrap().selected_count(), 0);
    probe.release.store(true, Ordering::SeqCst);
    drain(&mut coordinator);
    assert_eq!(coordinator.completion.items[0].identity, identity());
    assert!(matches!(coordinator.completion.items[0].result, OperationResult::Complete { .. }));
 }
}

#[cfg(test)]
#[path="empty_feedback_tests.rs"] mod empty_feedback_tests;
