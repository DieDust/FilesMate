use super::{Binding, Browser, Duration, EXTENSION_WAIT, Instant, MenuContext, Phase, mpsc};
use gpui::Context;
use std::collections::{BTreeMap, VecDeque};

const REGISTRATION_LIFETIME: Duration = Duration::from_secs(30);
const REGISTRATION_LIMIT: usize = 16;

type Verbs = BTreeMap<String, String>;

#[derive(Clone, PartialEq, Eq)]
struct RegistrationKey {
    extension: String,
    labels: Vec<String>,
}

/// The registry lookup describes unconditional verbs, not an executable menu
/// snapshot. Each invocation still requires Windows to admit the current selection.
#[derive(Default)]
pub(super) struct RegistryWarmth {
    pending: Option<(RegistrationKey, mpsc::Receiver<Verbs>)>,
    ready: VecDeque<(RegistrationKey, Instant, Verbs)>,
}

impl RegistryWarmth {
    pub(super) fn lookup(&mut self, extension: &str, labels: Vec<String>) -> Option<&Verbs> {
        if labels.is_empty() {
            return None;
        }
        self.poll();
        let key = RegistrationKey { extension: extension.to_ascii_lowercase(), labels };
        if let Some(index) = self.ready.iter().position(|(ready, _, _)| *ready == key) {
            return self.ready.get(index).map(|(_, _, verbs)| verbs);
        }
        if self.pending.is_some() {
            return None;
        }
        let (send, receive) = mpsc::sync_channel(1);
        let query = key.clone();
        if std::thread::Builder::new().name("fm-shell-pinned-registration".into()).spawn(move || {
            let verbs = fm_platform_windows::shell_inventory::static_file_commands(&query.extension, &query.labels);
            let _ = send.send(verbs);
        }).is_ok() {
            self.pending = Some((key, receive));
        }
        None
    }

    fn poll(&mut self) {
        let now = Instant::now();
        self.ready.retain(|(_, at, _)| now.duration_since(*at) < REGISTRATION_LIFETIME);
        let Some((_, job)) = &self.pending else { return; };
        match job.try_recv() {
            Ok(verbs) => {
                let (key, _) = self.pending.take().unwrap();
                if self.ready.len() == REGISTRATION_LIMIT {
                    self.ready.pop_front();
                }
                self.ready.push_back((key, now, verbs));
            }
            Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }
}

pub(super) struct Selection {
    binding: Binding,
    verb: String,
    deadline: Instant,
}

impl Browser {
    pub(super) fn prepare_registered_pins(&mut self) {
        let [file] = self.file_context.files.as_slice() else { return; };
        let Some((_, entry)) = self.tabs[self.active].view.as_ref()
            .and_then(|view| view.primary.as_ref()) else { return; };
        if entry.file != *file || entry.is_dir || entry.is_link {
            return;
        }
        let Some(extension) = file.path.extension().and_then(|value| value.to_str()) else {
            return;
        };
        let captions = self.file_context.pinned.saved_captions();
        if let Some(verbs) = self.file_context_warm.registry.lookup(extension, captions) {
            self.file_context.pinned.set_verified_layout(verbs);
        }
    }

    pub(super) fn select_registered_pin(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        if self.file_context.pinned.routes.contains_key(&id) {
            return false;
        }
        let Some(verb) = self.file_context.pinned.registered_verb(id) else { return false; };
        let Some(current) = self.file_context(cx) else { return true; };
        if !self.file_context_selection_matches(cx) || current.selected != 1
            || current.selection_pending || current.selected_unavailable || current.mutation_blocked
            || self.file_context.menu.is_none() || self.file_context.registered_pin_selection.is_some()
        {
            return true;
        }
        self.file_context.registered_pin_selection = Some(Selection {
            binding: current.binding,
            verb: verb.to_owned(),
            deadline: Instant::now() + EXTENSION_WAIT,
        });
        self.file_context.menu = None;
        self.file_context.model = None;
        cx.notify();
        true
    }

    pub(super) fn poll_registered_pin_selection(&mut self, current: MenuContext, cx: &mut Context<Self>) {
        let Some(selection) = &self.file_context.registered_pin_selection else { return; };
        if !super::lifecycle::same_selection(selection.binding, current.binding)
            || !self.file_context_selection_matches(cx)
            || current.selected != 1 || current.selection_pending || current.selected_unavailable
        {
            self.close_file_context(cx);
            return;
        }
        let controller = &self.operations.read(cx).shell.controller;
        let snapshot = controller.snapshot().filter(|_| controller.binding() == self.file_context.binding);
        let matched = snapshot.and_then(|snapshot| {
            let mut items = snapshot.items.iter().enumerate().filter(|(_, entry)| {
                entry.projected_command_enabled() && entry.canonical_verb.as_deref()
                    .is_some_and(|verb| verb.eq_ignore_ascii_case(&selection.verb))
            });
            let first = items.next()?;
            items.next().is_none().then_some(first.0 as u64)
        });
        if let Some(node) = matched {
            self.file_context.registered_pin_selection = None;
            self.invoke_file_context(super::extension_policy::PROJECTED_FIRST + node, cx);
        } else if snapshot.is_some() || self.file_context.native_error.is_some()
            || (controller.binding() == self.file_context.binding
                && matches!(controller.phase(), Phase::Failed(_)))
            || Instant::now() >= selection.deadline
        {
            self.close_file_context(cx);
            self.operation_error(fm_settings::localization::tr("context.compact.extension_failed").into(), cx);
        }
    }
}
