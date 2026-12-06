//! Prepare the Shell inventory for a confirmed selection or menu request.
use super::{Binding, Browser, Duration, Instant, mpsc};
use fm_application::native_shell_menu::{Controller, Phase};
use fm_contracts::{Cancel, ExecutionScope, LocatedFile, item_interaction::ItemKey};
use fm_platform_windows::shell_menu::{self, Mode, Request, Target};
use gpui::Context;
use std::path::{Component, Prefix};

const DWELL: Duration = Duration::from_millis(140);
const BUILD_BUDGET: Duration = Duration::from_millis(2500);
const INVENTORY_LIFETIME: Duration = Duration::from_secs(4);

type Roots = mpsc::Receiver<Result<Vec<LocatedFile>, String>>;

#[derive(Default)]
pub(crate) struct WarmMenu {
    pending: Option<Pending>,
    retained: Option<Retained>,
}

struct Pending {
    binding: Binding,
    files: Vec<LocatedFile>,
    owner_hwnd: i64,
    scope: ExecutionScope,
    due: Instant,
    started: Option<Instant>,
    ready_at: Option<Instant>,
    cancel: Cancel,
    roots: Option<Roots>,
    controller: Controller,
    exhausted: bool,
}

struct Retained {
    binding: Binding,
    files: Vec<LocatedFile>,
    expires: Instant,
    controller: Controller,
}

impl Retained {
    fn matches(&self, binding: Binding) -> bool {
        self.binding == (Binding { menu_generation: 0, ..binding })
            && Instant::now() < self.expires
    }
}

pub(super) enum Prepared {
    Roots(Roots, Cancel),
    Native { controller: Controller, reopened: bool },
}

impl WarmMenu {
    pub(super) fn inventory_pending(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.controller.inventory_pending())
            || self.retained.as_ref().is_some_and(|menu| menu.controller.inventory_pending())
    }

    fn stage(
        &mut self,
        binding: Binding,
        files: Vec<LocatedFile>,
        owner_hwnd: i64,
        scope: ExecutionScope,
    ) {
        if self.retained.as_ref().is_some_and(|menu| menu.matches(binding) && menu.files == files)
            || self.pending.as_ref().is_some_and(|last| {
            last.binding.ticket == binding.ticket
                && last.binding.query_generation == binding.query_generation
                && (files.len() == 1 || last.binding.selection_epoch == binding.selection_epoch)
                && last.files == files
                && last.scope == scope
        }) {
            return;
        }
        self.clear();
        self.pending = Some(Pending {
            binding,
            files,
            owner_hwnd,
            scope,
            due: Instant::now() + DWELL,
            started: None,
            ready_at: None,
            cancel: Cancel::default(),
            roots: None,
            controller: Controller::default(),
            exhausted: false,
        });
    }

    pub(super) fn clear(&mut self) {
        self.retained = None;
        if let Some(mut pending) = self.pending.take() {
            pending.cancel.cancel();
            pending.controller.close();
        }
    }

    pub(super) fn retain(&mut self, controller: Controller, files: Vec<LocatedFile>, expires: Instant) {
        let Some(binding) = controller.binding() else { return; };
        self.clear();
        self.retained = Some(Retained { binding, files, expires, controller });
    }

    pub(super) fn expedite(&mut self) {
        if let Some(pending) = &mut self.pending {
            pending.due = Instant::now();
        }
    }

    fn poll(&mut self, current: Option<Binding>, available: bool) {
        if let Some(menu) = &mut self.retained {
            menu.controller.poll(menu.binding);
            if !available || current.is_none_or(|binding| !menu.matches(binding))
                || !matches!(menu.controller.phase(), Phase::Constructing | Phase::Ready)
                || menu.controller.is_stopped()
            {
                self.retained = None;
            }
            return;
        }
        let Some(pending) = &mut self.pending else {
            return;
        };
        if !available
            || current.is_none_or(|binding| {
                binding.ticket != pending.binding.ticket
                    || binding.query_generation != pending.binding.query_generation
                    || (pending.files.len() > 1
                        && binding.selection_epoch != pending.binding.selection_epoch)
            })
        {
            self.clear();
            return;
        }
        if pending.exhausted {
            return;
        }
        pending.controller.poll(pending.binding);
        let now = Instant::now();
        if let Some(started) = pending.started {
            let expires = if pending.controller.phase() == &Phase::Ready
                && !pending.controller.inventory_pending()
            {
                *pending.ready_at.get_or_insert(now) + INVENTORY_LIFETIME
            } else {
                started + BUILD_BUDGET
            };
            if now >= expires
                || matches!(pending.controller.phase(), Phase::Failed(_))
            {
                pending.cancel.cancel();
                pending.controller.close();
                pending.roots = None;
                pending.exhausted = true;
                return;
            }
        } else if now >= pending.due {
            let (tx, rx) = mpsc::sync_channel(1);
            let (files, scope, cancel) = (
                pending.files.clone(),
                pending.scope.clone(),
                pending.cancel.clone(),
            );
            pending.started = Some(now);
            if std::thread::Builder::new()
                .name("fm-shell-menu-roots".into())
                .spawn(move || {
                    let _ = tx.send(shell_menu::capture_roots_scoped(&files, &scope, &cancel));
                })
                .is_ok()
            {
                pending.roots = Some(rx);
            }
        }
        let roots = pending.roots.as_ref().filter(|_| !shell_menu::helper_slot_busy()).and_then(|rx| match rx.try_recv() {
            Ok(roots) => Some(roots),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Shell root capture stopped".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        if let Some(roots) = roots {
            pending.roots = None;
            let result = roots.and_then(|roots| {
                pending.controller.open(
                    &super::helper_path()?,
                    pending.binding,
                    Request {
                        version: shell_menu::VERSION,
                        token: 1,
                        parent_pid: std::process::id(),
                        owner: pending.owner_hwnd,
                        mode: Mode::Interactive,
                        target: Target::Items,
                        files: pending.files.clone(),
                        roots,
                        extended: false,
                    },
                )
            });
            if result.is_err() {
                pending.exhausted = true;
            }
        }
    }

    pub(super) fn take(&mut self, binding: Binding, files: &[LocatedFile]) -> Option<Prepared> {
        if let Some(mut menu) = self.retained.take() {
            if menu.matches(binding) && menu.files == files {
                menu.controller.poll(menu.binding);
                if !menu.controller.is_stopped() && menu.controller.adopt_prepared(binding) {
                    return Some(Prepared::Native { controller: menu.controller, reopened: true });
                }
            }
        }
        let mut pending = self.pending.take()?;
        if pending.exhausted
            || pending.binding.owner != binding.owner
            || pending.binding.ticket != binding.ticket
            || pending.binding.query_generation != binding.query_generation
            || files != pending.files.as_slice()
            || (files.len() > 1 && binding.selection_epoch != pending.binding.selection_epoch)
        {
            pending.cancel.cancel();
            return None;
        }
        if pending.controller.adopt_prepared(binding) {
            return Some(Prepared::Native { controller: pending.controller, reopened: false });
        }
        pending
            .roots
            .map(|roots| Prepared::Roots(roots, pending.cancel))
    }
}

impl Drop for WarmMenu {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Browser {
    pub(crate) fn release_file_context_warmth(&mut self) {
        self.file_context_warm.clear();
    }

    fn reading_preview(&self) -> bool {
        self.quick_preview.borrow().is_some()
            || self.tabs.get(self.active).is_some_and(|tab|
                tab.preview_mode == crate::preview_window::PaneMode::Preview
                    && crate::workspace_host::inspector_visible(self))
    }

    pub(crate) fn prepare_file_context_for_selection(&mut self, cx: &Context<Self>) {
        let Some(view) = self.tabs.get(self.active).and_then(|tab| tab.view.as_ref()) else { return; };
        if view.selected == 0 {
            if !self.file_context_requested() { self.file_context_warm.clear(); }
            return;
        }
        let Some(index) = view.primary_index else { return; };
        if let Some(key) = self.interaction_key(index) {
            self.prepare_file_context_for_item(index, key, cx);
        }
    }

    pub(super) fn prepare_file_context_for_item(
        &mut self,
        index: usize,
        key: ItemKey,
        cx: &Context<Self>,
    ) {
        if self.file_context_requested() {
            return;
        }
        if self.reading_preview() {
            self.release_file_context_warmth();
            return;
        }
        if self.preferences.read(cx).prefs.context_menu.windows_native_menu {
            self.file_context_warm.clear();
            return;
        }
        let Some(row) = self
            .row(index)
            .filter(|row| row.available && !row.entry.is_link)
        else {
            return;
        };
        if self.interaction_key(index) != Some(key) {
            return;
        }
        let Some(mut binding) = self.file_context_binding(cx) else {
            return;
        };
        if row.selected && self.file_context_warm.retained.as_ref().is_some_and(|menu| menu.matches(binding)) {
            // The actor will compare every file before adopting the inventory.
            return;
        }
        let tab = &self.tabs[self.active];
        let Some(view) = &tab.view else {
            return;
        };
        let files = if row.selected && view.selected > 1 {
            // Only prime a batch if all of it is present in the accepted projection.
            if view.selected > 32 {
                self.file_context_warm.clear();
                return;
            }
            let mut selected = tab
                .cache
                .iter()
                .filter(|(index, row)| row.selected && row.available && !row.entry.is_link
                    && tab.selection_fresh.contains(index))
                .map(|(_, row)| (row.id, &row.entry.file))
                .collect::<Vec<_>>();
            if selected.len() != view.selected {
                self.file_context_warm.clear();
                return;
            }
            // Match the actor's catalog capture order as well as its members.
            selected.sort_by_key(|(id, _)| id.0);
            selected.into_iter().map(|(_, file)| file.clone()).collect()
        } else {
            vec![row.entry.file.clone()]
        };
        if files.iter().any(|file| !matches!(file.path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))))
            || files.iter().any(|file| file.path.parent() != files[0].path.parent())
        {
            self.file_context_warm.clear();
            return;
        }
        let hub = self.operations.read(cx);
        if !hub.shell_available()
            || !hub.shell.controller.is_stopped()
            || hub.shell.reservation.is_some()
        {
            self.file_context_warm.clear();
            return;
        }
        binding.menu_generation = 0;
        self.file_context_warm.stage(
            binding,
            files,
            self.native_handle as i64,
            hub.runtime.system_scope(hub.roots.clone()),
        );
    }

    pub(super) fn poll_file_context_warmth(&mut self, cx: &Context<Self>) {
        if self.file_context_warm.pending.is_none() && self.file_context_warm.retained.is_none() { return; }
        if self.reading_preview() {
            self.release_file_context_warmth();
            return;
        }
        let current = self.file_context_binding(cx);
        let hub = self.operations.read(cx);
        self.file_context_warm.poll(
            current,
            hub.shell_available()
                && hub.shell.reservation.is_none()
                && hub.shell.controller.is_stopped()
                && self.session_closing.is_none(),
        );
    }
}
