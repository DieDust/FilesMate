//! One controller per originating panel/menu. COM and HWNDs remain in the helper.
use crate::context_menu::{Binding, ShellBridge, Unavailable};
use fm_platform_windows::shell_menu::{self, Event, InvocationOutcome, Request, Session, Snapshot};
use std::{
    path::Path,
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant},
};
static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Closed,
    Constructing,
    Ready,
    Showing,
    AwaitingAuthorization,
    Invoking,
    Closing,
    Submitted,
    Failed(String),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExternalEffects {
    /// Refresh all affected panels/index state; never manufacture an internal undo receipt.
    pub files_may_have_changed: bool,
    pub outcome_unknown: bool,
}
#[derive(Clone,Debug,Default)]
pub struct ProjectedBranch {pub items:Vec<(u32,shell_menu::Item)>,pub truncated:bool,pub error:bool}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PartialInventory {
    Packages,
    Classic,
}

pub struct Controller {
    branches:std::collections::BTreeMap<u32,ProjectedBranch>,
    expanding:std::collections::BTreeSet<u32>,
    session: Option<Session>,
    started_at: Option<Instant>,
    binding: Option<Binding>,
    token: u64,
    phase: Phase,
    snapshot: Option<Snapshot>,
    partial: Option<PartialInventory>,
    // Static package branches came with the inventory. Only an explicit
    // dynamic expansion has initialized third-party Shell state.
    dynamic_expansion: bool,
    selected: Option<u32>,
    selected_new_folder: bool,
    host_action: Option<shell_menu::HostAction>,
    effects: ExternalEffects,
}
impl Default for Controller {
    fn default() -> Self {
        Self {
            branches:Default::default(),expanding:Default::default(),
            session: None,
            started_at: None,
            binding: None,
            token: 0,
            phase: Phase::Closed,
            snapshot: None,
            partial: None,
            dynamic_expansion: false,
            selected: None,
            selected_new_folder: false,
            host_action: None,
            effects: ExternalEffects::default(),
        }
    }
}
impl Controller {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }
    pub fn inventory_pending(&self) -> bool {
        self.partial.is_some() || self.phase == Phase::Constructing
    }
    pub fn package_preview(&self) -> bool {
        self.partial == Some(PartialInventory::Packages)
    }
    pub fn branches(&self)->&std::collections::BTreeMap<u32,ProjectedBranch>{&self.branches}
    pub fn expansion_pending(&self) -> bool { !self.expanding.is_empty() }
    pub fn projected_item(&self,node:u32)->Option<&shell_menu::Item>{
        if node<128{return self.snapshot.as_ref()?.items.get(node as usize);}
        self.branches.values().flat_map(|b|b.items.iter()).find(|(id,_)|*id==node).map(|(_,item)|item)
    }
    pub fn expand(&mut self,current:Binding,node:u32)->Result<(),String>{
        self.require_binding(current)?;
        if self.phase!=Phase::Ready{return Err("Projection is not ready".into());}
        if self.branches.contains_key(&node)||self.expanding.contains(&node){return Ok(());}
        let item=self.projected_item(node).ok_or("Unknown projected entry")?;
        if !item.enabled||!item.submenu{return Err("Unavailable submenu".into());}
        self.session.as_ref().ok_or("Missing session")?.expand(node)?;self.dynamic_expansion = true;
        self.expanding.insert(node);Ok(())
    }
    pub fn choose_projected(&mut self,current:Binding,node:u32)->Result<(),String>{
        self.require_binding(current)?;
        if self.phase!=Phase::Ready{return Err("Projection is not ready".into());}
        let item=self.projected_item(node).ok_or("Unknown projected entry")?;
        if !item.projected_command_enabled(){return Err("Unavailable projected command".into());}
        self.session.as_ref().ok_or("Missing session")?.choose_node(node)?;self.phase=Phase::Showing;Ok(())
    }
    pub fn effects(&self) -> ExternalEffects {
        self.session.as_ref().and_then(Session::outcome).map_or(self.effects, |outcome| {
            ExternalEffects {
                files_may_have_changed: outcome != InvocationOutcome::NotSent,
                outcome_unknown: outcome == InvocationOutcome::MayHaveRun,
            }
        })
    }
    pub fn selected_host_action(&self) -> Option<shell_menu::HostAction> {
        if self.phase == Phase::AwaitingAuthorization { self.host_action } else { None }
    }
    pub fn selected_is_new_folder(&self) -> bool {
        self.selected_new_folder
    }
    pub fn binding(&self) -> Option<Binding> {
        self.binding
    }
    /// Keep an untouched projected menu briefly after dismissal. This drops
    /// the popup's authority until a new exact selection capture adopts it.
    pub fn park_for_reopen(&mut self, binding: Binding) -> Option<Instant> {
        if self.binding != Some(binding) || binding.menu_generation == 0
            || !matches!(self.phase, Phase::Constructing | Phase::Ready)
            || self.selected.is_some() || self.dynamic_expansion || !self.expanding.is_empty()
            || self.effects.files_may_have_changed
            || self.session.as_ref().is_none_or(|session| !session.is_interactive() || session.is_stopped())
        {
            return None;
        }
        let now = Instant::now();
        let expires = (self.started_at? + Duration::from_secs(12)).min(now + Duration::from_secs(4));
        if expires <= now {
            return None;
        }
        self.binding = Some(Binding { menu_generation: 0, ..binding });
        Some(expires)
    }
    /// The host has compared the complete actor-captured selection with the
    /// inventory target. Only an untouched inventory may enter the live menu.
    pub fn adopt_prepared(&mut self, current: Binding) -> bool {
        let Some(prepared) = self.binding else { return false; };
        if prepared.menu_generation != 0 || current.menu_generation == 0
            || !matches!(self.phase, Phase::Constructing | Phase::Ready)
            || prepared.owner != current.owner || prepared.ticket != current.ticket
            || prepared.query_generation != current.query_generation || prepared.revision > current.revision
            || self.selected.is_some() || self.dynamic_expansion
        {
            return false;
        }
        self.binding = Some(current);
        true
    }
    pub fn capability(&self) -> ShellBridge {
        match self.phase {
            Phase::Ready | Phase::Showing | Phase::AwaitingAuthorization => ShellBridge::NativeMenu,
            Phase::Constructing | Phase::Invoking | Phase::Closing => {
                ShellBridge::Unavailable(Unavailable::Busy)
            }
            Phase::Failed(_) => ShellBridge::Unavailable(Unavailable::QueryFailed),
            _ => ShellBridge::Unavailable(Unavailable::QueryRequired),
        }
    }
    pub fn open(
        &mut self,
        helper: &Path,
        binding: Binding,
        request: Request,
    ) -> Result<(), String> {
        self.open_notifying(helper, binding, request, Arc::new(|| {}))
    }

    pub fn open_notifying(
        &mut self,
        helper: &Path,
        binding: Binding,
        mut request: Request,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<(), String> {
        if self
            .session
            .as_ref()
            .is_some_and(|session| !session.is_stopped())
        {
            return Err("Previous menu cleanup is still pending".into());
        }
        let token = NEXT_TOKEN
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1))
            .map_err(|_| "Native menu identity space exhausted")?;
        request.token = token;
        let session = shell_menu::start_notifying(helper, request, wake)?;
        self.session = Some(session);
        self.started_at = Some(Instant::now());
        self.binding = Some(binding);
        self.token = token;
        self.phase = Phase::Constructing;
        self.branches.clear();self.expanding.clear();
        self.snapshot = None;
        self.partial = None;
        self.dynamic_expansion = false;
        self.selected = None;
        self.selected_new_folder = false;
        self.host_action = None;
        self.effects = ExternalEffects::default();
        Ok(())
    }
    pub fn show(&mut self, current: Binding, x: i32, y: i32) -> Result<(), String> {
        self.show_with_paste(current, x, y, None)
    }
    pub fn show_with_paste(&mut self, current: Binding, x: i32, y: i32, paste_label: Option<String>) -> Result<(), String> {
        self.require_binding(current)?;
        if self.phase != Phase::Ready {
            return Err("Native menu construction is not ready".into());
        }
        self.session
            .as_ref()
            .ok_or("Missing native session")?
            .show_with_paste(x, y, paste_label)?;
        self.phase = Phase::Showing;
        Ok(())
    }
    /// The host rendered this exact snapshot entry and received explicit input.
    pub fn choose(&mut self,current:Binding,index:u32,x:i32,y:i32)->Result<(),String>{
        self.require_binding(current)?;
        if self.phase!=Phase::Ready {return Err("Native entry is not ready".into())}
        let item=self.snapshot.as_ref().and_then(|s|s.items.get(index as usize)).ok_or("Unknown Shell entry")?;
        if !item.enabled||item.separator||item.label.trim().is_empty(){return Err("Shell entry is unavailable".into())}
        self.session.as_ref().ok_or("Missing native session")?.choose(index,x,y)?;
        self.phase=Phase::Showing;Ok(())
    }
    /// Only after the UI input selected a native item, current context revalidation,
    /// and the shared operation/history hub admitted an external operation. Before
    /// calling, the integrator must mark that external action pending in the hub.
    pub fn authorize(
        &mut self,
        current: Binding,
        external_operation_admitted: bool,
    ) -> Result<(), String> {
        self.require_binding(current)?;
        if self.phase != Phase::AwaitingAuthorization || !external_operation_admitted {
            return Err("Native invocation requires a current selected item and external-operation admission".into());
        }
        let offset = self.selected.ok_or("Missing selected offset")?;
        self.session
            .as_ref()
            .ok_or("Missing native session")?
            .authorize_selected(offset)?;
        self.effects.files_may_have_changed = true;
        self.effects.outcome_unknown = true;
        self.phase = Phase::Invoking;
        Ok(())
    }
    /// Only after the host recaptured the entire selection from the directory actor
    /// and proved identical LocatedFile identities and paths at the new revision.
    /// A read-pause can change display revision without changing the captured command.
    pub fn rebind_recaptured(&mut self, original: Binding, current: Binding) -> Result<(), String> {
        self.require_binding(original)?;
        let mut expected=original;expected.revision=current.revision;
        if self.phase!=Phase::AwaitingAuthorization || expected!=current || current.revision<original.revision {
            self.close();return Err("Recaptured native context changed owner/panel/query/selection/menu".into());
        }
        self.binding=Some(current);Ok(())
    }
    fn require_binding(&mut self, current: Binding) -> Result<(), String> {
        if self.binding != Some(current) {
            self.close();
            return Err("Native menu belongs to a stale panel/selection/query".into());
        }
        Ok(())
    }
    pub fn close(&mut self) {
        if let Some(session) = &self.session {
            session.close();
        }
        self.branches.clear();self.expanding.clear();
        self.snapshot = None;
        self.partial = None;
        self.dynamic_expansion = false;
        self.selected = None;
        self.selected_new_folder = false;
        self.host_action = None;
        if !matches!(
            self.phase,
            Phase::Closed | Phase::Submitted | Phase::Failed(_)
        ) {
            self.phase = Phase::Closing;
        }
    }
    pub fn is_stopped(&self) -> bool {
        self.session
            .as_ref()
            .is_none_or(|session| session.is_stopped())
    }
    /// Poll from the existing UI wake/timer while this controller has a session.
    /// Effects are retained even if the user navigated away after authorizing a verb.
    pub fn poll(&mut self, current: Binding) -> Vec<Event> {
        if self.binding != Some(current) {
            self.close();
        }
        // The supervisor publishes any cleanup failure before setting the outcome.
        // Observe the outcome first, then drain all events covered by that receipt.
        let stopped = self.session.as_ref().and_then(Session::outcome);
        let mut received = Vec::new();
        loop {
            let event = match self.session.as_ref().map(|session| session.try_event()) {
                Some(Ok(event)) => event,
                _ => break,
            };
            if event.token() != self.token {
                continue;
            }
            self.accept(&event);
            received.push(event);
        }
        if let Some(outcome) = stopped {
            self.finish_session(outcome);
        }
        received
    }

    fn finish_session(&mut self, outcome: InvocationOutcome) {
        if outcome == InvocationOutcome::Submitted {
            self.phase = Phase::Submitted;
        } else if self.phase == Phase::Closing {
            // A native Paste is a FilesMate operation. Do not offer it to the
            // operation hub until the helper has relinquished its session.
            self.phase = if outcome == InvocationOutcome::NotSent
                && matches!(self.host_action, Some(shell_menu::HostAction::Paste { .. }))
            {
                Phase::AwaitingAuthorization
            } else {
                Phase::Closed
            };
        } else if self.phase == Phase::Invoking && outcome == InvocationOutcome::NotSent {
            self.phase = Phase::Closed;
        }
    }
    fn reject_inventory(&mut self) {
        self.close();
        self.phase = Phase::Failed("Windows changed the menu during inventory".into());
    }
    fn accept(&mut self, event: &Event) {
        if event.token() != self.token {
            return;
        }
        match event {
            Event::PackagedReady(snapshot, groups)
                if self.phase == Phase::Constructing
                    || self.package_preview() && matches!(self.phase, Phase::Ready | Phase::Showing) =>
            {
                // The client admitted an append-only preview. Preserve a
                // pending choice and the keys of every already visible row.
                if let Some(old) = &self.snapshot
                    && (!snapshot.items.starts_with(&old.items)
                        || snapshot.items.len() <= old.items.len()
                        || self.branches.len() > groups.len()
                        || !self.branches.iter().zip(groups).all(|((root, branch), group)| {
                            *root == group.root && branch.items == group.items
                        }))
                {
                    self.reject_inventory();
                    return;
                }
                for branch in groups {
                    self.branches.entry(branch.root).or_insert_with(|| ProjectedBranch {
                        items: branch.items.clone(),
                        ..Default::default()
                    });
                }
                self.partial = Some(PartialInventory::Packages);
                self.snapshot = Some(snapshot.clone());
                if self.phase == Phase::Constructing {
                    self.phase = Phase::Ready;
                }
            }
            Event::ClassicReady(snapshot) | Event::Ready(snapshot)
                if self.phase == Phase::Constructing
                    || self.partial.is_some() && matches!(self.phase, Phase::Ready | Phase::Showing) =>
            {
                let valid = match self.partial {
                    None => true,
                    Some(PartialInventory::Packages) => self.snapshot.as_ref()
                        .is_some_and(|base| snapshot.binds_package_preview(base)),
                    Some(PartialInventory::Classic) => matches!(event, Event::Ready(_))
                        && self.snapshot.as_ref().is_some_and(|base| {
                            snapshot.items.starts_with(&base.items)
                                && snapshot.allocated_commands >= base.allocated_commands
                        }),
                };
                if !valid {
                    self.reject_inventory();
                    return;
                }
                self.partial = matches!(event, Event::ClassicReady(_)).then_some(PartialInventory::Classic);
                self.snapshot = Some(snapshot.clone());
                if self.phase == Phase::Constructing {
                    self.phase = Phase::Ready;
                }
            }
            Event::Expanded {node,items,truncated,..} if self.phase==Phase::Ready && items.iter().all(|(id,_)|self.projected_item(*id).is_none()) && self.expanding.remove(node) => {
                self.branches.insert(*node,ProjectedBranch{items:items.clone(),truncated:*truncated,error:false});
            }
            Event::ExpansionFailed {node,..} if self.phase==Phase::Ready && self.expanding.remove(node) => {
                self.branches.insert(*node,ProjectedBranch{items:Vec::new(),truncated:false,error:true});
            }
            Event::HostSelected { action, .. } if self.phase == Phase::Showing && !self.package_preview() => {
                self.host_action = Some(*action);
                if matches!(action, shell_menu::HostAction::Paste { .. }) {
                    // Only the worker is closing. Controller::close cancels the
                    // pending choice too, e.g. on navigation or dismissal.
                    if let Some(session) = &self.session {
                        session.close();
                    }
                    self.phase = Phase::Closing;
                } else {
                    self.phase = Phase::AwaitingAuthorization;
                }
            }
            Event::Selected {
                offset,
                native_new_folder,
                ..
            } if self.phase == Phase::Showing && !self.package_preview() => {
                self.selected = Some(*offset);
                self.selected_new_folder = *native_new_folder;
                self.phase = Phase::AwaitingAuthorization;
            }
            Event::InvokeStarted { .. } => {
                self.effects.files_may_have_changed = true;
                self.effects.outcome_unknown = true;
            }
            Event::Submitted { .. } => {
                self.effects.files_may_have_changed = true;
                self.effects.outcome_unknown = false;
                self.phase = Phase::Submitted;
            }
            Event::Failed {
                message,
                invocation_may_have_started,
                ..
            } => {
                self.host_action = None;
                self.effects.files_may_have_changed |= *invocation_may_have_started;
                self.effects.outcome_unknown |= *invocation_may_have_started;
                self.phase = Phase::Failed(message.clone());
            }
            Event::Closed { .. } => self.phase = Phase::Closing,
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn binding() -> Binding {
        Binding {
            owner: 1,
            ticket: fm_contracts::Ticket {
                session: 2,
                lane: fm_contracts::Lane::Directory,
                generation: 3,
            },
            revision: 4,
            query_generation: 5,
            selection_epoch: 6,
            menu_generation: 7,
        }
    }
    fn controller() -> Controller {
        Controller {
            binding: Some(binding()),
            token: 11,
            phase: Phase::Constructing,
            ..Default::default()
        }
    }
    fn ready() -> Event {
        Event::Ready(Snapshot {
            application_names: Default::default(),
            registered_verbs: Default::default(),
            token: 11,
            items: Vec::new(),
            total_top_level: 0,
            truncated: false,
            allocated_commands: 5,
            context_menu2: true,
            context_menu3: true,
            native_required: true,
        })
    }
    fn package_frame() -> Event {
        let Event::Ready(mut snapshot) = ready() else { unreachable!() };
        snapshot.allocated_commands = 0;
        snapshot.context_menu2 = false;
        snapshot.context_menu3 = false;
        let mut row = shell_menu::Item {
            id: 0, label: "Extension".into(), enabled: true, checked: false, separator: false,
            owner_drawn: false, owner_drawn_text: false, package_class: None, canonical_verb: Some(format!("packaged:{:032x}", 1)),
            icon: None, submenu: true,
        };
        snapshot.items.push(row.clone());
        snapshot.total_top_level = 1;
        row.label = "Compress".into();
        row.canonical_verb = None;
        row.submenu = false;
        Event::PackagedReady(snapshot, vec![shell_menu::PackageBranch { root: 0, items: vec![(128, row)] }])
    }

    #[test]
    fn foreground_host_selection_cannot_authorize_a_shell_offset_or_survive_dismissal() {
        for action in [shell_menu::HostAction::Paste { sequence: 109 }, shell_menu::HostAction::Properties] {
            let mut live = controller();
            live.accept(&ready());
            live.phase = Phase::Showing;
            live.accept(&Event::HostSelected { token: 11, action });
            if matches!(action, shell_menu::HostAction::Paste { .. }) {
                assert_eq!(live.phase(), &Phase::Closing);
                assert_eq!(live.selected_host_action(), None);
                live.accept(&Event::Closed { token: 11 });
                assert_eq!(live.selected_host_action(), None);
                live.finish_session(InvocationOutcome::NotSent);
            }
            assert_eq!(live.selected_host_action(), Some(action));
            assert!(!live.selected_is_new_folder());
            assert!(live.selected.is_none());
            assert!(live.authorize(binding(), true).is_err());
            live.close();
            assert_eq!(live.selected_host_action(), None);
            assert!(live.host_action.is_none());
        }
    }

    #[test]
    fn closing_paste_cannot_escape_cancellation_failure_or_unknown_dispatch() {
        let pending = || {
            let mut c = controller();
            c.accept(&ready());
            c.phase = Phase::Showing;
            c.accept(&Event::HostSelected {
                token: 11, action: shell_menu::HostAction::Paste { sequence: 42 },
            });
            c
        };
        let mut cancelled = pending();
        cancelled.close();
        cancelled.finish_session(InvocationOutcome::NotSent);
        assert_eq!(cancelled.selected_host_action(), None);
        let mut failed = pending();
        failed.accept(&Event::Failed {
            token: 11, message: "cleanup failed".into(), invocation_may_have_started: false,
        });
        failed.accept(&Event::Closed { token: 11 });
        failed.finish_session(InvocationOutcome::NotSent);
        assert_eq!(failed.selected_host_action(), None);
        for outcome in [InvocationOutcome::MayHaveRun, InvocationOutcome::Submitted] {
            let mut uncertain = pending();
            uncertain.finish_session(outcome);
            assert_eq!(uncertain.selected_host_action(), None);
        }
        let mut normal = pending();
        normal.finish_session(InvocationOutcome::NotSent);
        assert_eq!(normal.selected_host_action(), Some(shell_menu::HostAction::Paste { sequence: 42 }));
        normal.close();
        normal.finish_session(InvocationOutcome::NotSent);
        assert_eq!(normal.selected_host_action(), None);
    }

    #[test]
    fn static_package_branches_are_ready_while_native_discovery_runs() {
        let mut live = controller();
        let preview = package_frame();
        live.accept(&preview);
        assert!(live.inventory_pending() && live.package_preview());
        assert_eq!(live.phase(), &Phase::Ready);
        assert_eq!(live.projected_item(128).unwrap().label, "Compress");
        assert!(live.expand(binding(), 0).is_ok());
        assert!(!live.dynamic_expansion);
        let Event::PackagedReady(mut next, groups) = preview else { unreachable!() };
        let mut second = next.items[0].clone();
        second.canonical_verb = Some(format!("packaged:{:032x}", 2));
        next.items.push(second);
        next.total_top_level = 2;
        live.phase = Phase::Showing;
        live.accept(&Event::PackagedReady(next.clone(), groups));
        live.accept(&Event::Selected { token: 11, offset: 7, native_new_folder: false });
        assert_eq!(live.phase(), &Phase::Showing);
        assert!(live.selected.is_none());
        next.allocated_commands = 12;
        next.items[0].id = 28;
        live.accept(&Event::ClassicReady(next.clone()));
        assert!(live.inventory_pending() && !live.package_preview());
        live.accept(&Event::Ready(next));
        assert!(!live.inventory_pending());
        assert_eq!(live.phase(), &Phase::Showing);
        assert_eq!(live.projected_item(128).unwrap().label, "Compress");
        live.accept(&Event::Selected { token: 11, offset: 7, native_new_folder: false });
        assert_eq!(live.phase(), &Phase::AwaitingAuthorization);
        assert_eq!(live.selected, Some(7));
        assert_eq!(live.effects(), ExternalEffects::default());
    }

    #[test]
    fn later_batches_preserve_the_pending_choice_and_all_earlier_submenus() {
        for tamper in [false, true] {
            let Event::PackagedReady(mut snapshot, mut groups) = package_frame() else {
                unreachable!()
            };
            let mut live = controller();
            live.accept(&package_frame());
            live.phase = Phase::Showing;
            for i in 1..=2u32 {
                let mut root = snapshot.items[0].clone();
                root.label = format!("Extension {i}");
                root.canonical_verb = Some(format!("packaged:{:032x}", 1 + i));
                snapshot.items.push(root);
                snapshot.total_top_level += 1;
                let mut row = groups[0].items[0].1.clone();
                row.label = format!("Compress {i}");
                groups.push(shell_menu::PackageBranch {
                    root: i,
                    items: vec![(128 + i, row)],
                });
                if i == 2 && tamper {
                    groups[1].items[0].1.enabled = false;
                }
                live.accept(&Event::PackagedReady(snapshot.clone(), groups.clone()));
            }
            if tamper {
                assert!(matches!(live.phase(), Phase::Failed(_)));
                assert!(live.branches().is_empty() && live.snapshot().is_none());
            } else {
                assert_eq!(live.phase(), &Phase::Showing);
                assert!(live.package_preview() && live.inventory_pending());
                snapshot.allocated_commands = 10;
                live.accept(&Event::Ready(snapshot));
                assert_eq!(live.phase(), &Phase::Showing);
                assert!(!live.inventory_pending());
                for (key, name) in [(128, "Compress"), (129, "Compress 1"), (130, "Compress 2")] {
                    assert_eq!(live.projected_item(key).unwrap().label, name);
                }
                live.accept(&Event::Selected {
                    token: 11,
                    offset: 7,
                    native_new_folder: false,
                });
                assert_eq!(live.phase(), &Phase::AwaitingAuthorization);
                assert_eq!(live.selected, Some(7));
            }
            assert_eq!(live.effects(), ExternalEffects::default());
        }
    }

    #[test]
    fn early_package_cannot_be_replaced_or_rebound_on_completion() {
        for what in 0..4 {
            let mut live = controller();
            live.accept(&package_frame());
            let Event::PackagedReady(mut full, mut groups) = package_frame() else { unreachable!() };
            if what == 3 {
                let mut second = full.items[0].clone();
                second.label.push('2');
                full.items.push(second);
                full.total_top_level += 1;
                groups[0].items[0].0 = 129;
                live.accept(&Event::PackagedReady(full, groups));
            } else {
                match what {
                    0 => full.items[0].label.push('x'),
                    1 => full.items[0].enabled = false,
                    _ => full.items[0].canonical_verb = Some(format!("packaged:{:032x}", 2)),
                }
                live.accept(&Event::Ready(full));
            }
            assert!(matches!(live.phase(), Phase::Failed(_)));
            assert!(live.snapshot().is_none());
            assert!(live.branches().is_empty());
            assert_eq!(live.effects(), ExternalEffects::default());
        }
    }

    #[test]
    fn only_pristine_inventories_can_be_adopted_for_the_verified_target() {
        let mut live = controller();
        live.accept(&package_frame());
        live.binding = Some(Binding { menu_generation: 0, ..binding() });
        live.dynamic_expansion = true;
        assert!(!live.adopt_prepared(binding()));
        live.dynamic_expansion = false;
        assert!(live.adopt_prepared(binding()));
        live.close();
        assert!(!live.inventory_pending());
        assert!(live.branches().is_empty());
    }

    #[test]
    fn packaged_inventory_extends_the_live_classic_ids() {
        let Event::Ready(mut original) = ready() else { unreachable!() };
        let item = |id, label: &str| shell_menu::Item {
            id, label: label.into(), enabled: true, checked: false, separator: false,
            owner_drawn: false, owner_drawn_text: false, package_class: None, canonical_verb: None,
            icon: None, submenu: false,
        };
        original.items.push(item(1, "Classic"));
        original.total_top_level = 1;
        let mut valid = original.clone();
        valid.items.push(item(6, "Packaged"));
        valid.total_top_level += 1;
        valid.allocated_commands += 1;

        let mut live = controller();
        live.accept(&Event::ClassicReady(original.clone()));
        assert_eq!(live.phase(), &Phase::Ready);
        assert!(live.inventory_pending());
        live.accept(&Event::Ready(valid.clone()));
        assert!(!live.inventory_pending());
        assert_eq!(live.projected_item(0), original.items.first());
        assert_eq!(live.projected_item(1), valid.items.last());

        let mut changed = controller();
        changed.accept(&Event::ClassicReady(original));
        valid.items.swap(0, 1);
        changed.accept(&Event::Ready(valid));
        assert!(matches!(changed.phase(), Phase::Failed(_)));
        assert!(changed.snapshot().is_none());
    }
    #[test]
    fn native_shell_menu_recapture_changes_only_revision_after_native_selection() {
        let original=binding();let mut current=original;current.revision+=1;
        let mut c=controller();
        assert!(c.rebind_recaptured(original,current).is_err());
        let mut c=controller();c.phase=Phase::AwaitingAuthorization;
        c.rebind_recaptured(original,current).unwrap();
        assert_eq!(c.binding(),Some(current));assert!(!c.effects.files_may_have_changed);
        for kind in 0..6 {
            let mut changed=current;
            match kind {
                0=>changed.owner+=1,1=>changed.ticket.generation+=1,
                2=>changed.query_generation+=1,3=>changed.selection_epoch+=1,
                4=>changed.menu_generation+=1,_=>changed.revision=original.revision-1,
            }
            let mut c=controller();c.phase=Phase::AwaitingAuthorization;
            assert!(c.rebind_recaptured(original,changed).is_err());
            assert!(!c.effects.files_may_have_changed);
        }
    }
    #[test]
    fn native_shell_menu_ready_requires_real_matching_session_receipt() {
        let mut c = controller();
        assert!(matches!(c.capability(), ShellBridge::Unavailable(_)));
        c.accept(&Event::Selected {
            token: 11,
            offset: 0,
            native_new_folder: false,
        });
        assert_eq!(c.phase, Phase::Constructing);
        let Event::Ready(mut wrong) = ready() else {
            unreachable!()
        };
        wrong.token = 12;
        c.accept(&Event::Ready(wrong));
        assert_eq!(c.phase, Phase::Constructing);
        c.accept(&ready());
        assert_eq!(c.capability(), ShellBridge::NativeMenu);
        c.close();
        c.accept(&ready());
        assert_eq!(c.phase, Phase::Closing);
    }
    #[test]
    fn native_shell_menu_stale_queries_and_missing_hub_admission_block_invocation() {
        let mut c = controller();
        c.accept(&ready());
        c.phase = Phase::Showing;
        c.accept(&Event::Selected {
            token: 11,
            offset: 0,
            native_new_folder: false,
        });
        assert_eq!(c.phase, Phase::AwaitingAuthorization);
        assert!(c.authorize(binding(), false).is_err());
        assert!(!c.effects.files_may_have_changed);
        let mut changed = binding();
        changed.query_generation += 1;
        assert!(c.authorize(changed, true).is_err());
        assert_eq!(c.phase, Phase::Closing);
        assert!(!c.effects.files_may_have_changed);
    }
    #[test]
    fn native_shell_menu_unknown_external_outcome_survives_close_and_navigation() {
        let mut c = controller();
        c.accept(&Event::InvokeStarted { token: 11 });
        c.close();
        c.accept(&Event::Failed {
            token: 11,
            message: "helper timeout".into(),
            invocation_may_have_started: true,
        });
        assert!(c.effects.files_may_have_changed && c.effects.outcome_unknown);
        let mut c = controller();
        c.accept(&Event::Submitted { token: 11 });
        assert!(c.effects.files_may_have_changed);
        assert!(!c.effects.outcome_unknown);
        assert_eq!(c.phase, Phase::Submitted);
    }
}
