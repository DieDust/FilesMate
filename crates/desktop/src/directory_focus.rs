use crate::{Browser, DirectoryCommand, Tab, TabKind};
use fm_application::FileFocus;
use fm_contracts::{Cancel, LocatedFile, Ticket, path_key};
use gpui::Context;
use std::path::PathBuf;

pub(super) struct OperationFocus {
    operation: u64,
    ticket: Ticket,
    root: LocatedFile,
    path: PathBuf,
    selection: Cancel,
}

impl OperationFocus {
    pub(super) fn capture(tab: &Tab, operation: u64, path: PathBuf) -> Option<Self> {
        if !tab.directory_projection_current() || !ordinary(tab) {
            return None;
        }
        Some(Self {
            operation,
            ticket: tab.directory_ticket?,
            root: tab.root_file.clone()?,
            path,
            selection: tab.source_intent.clone(),
        })
    }
}

pub(super) fn ordinary(tab: &Tab) -> bool {
    tab.kind == TabKind::Directory && tab.query_generation == 0
        && tab.options.query.is_none() && tab.options.search.is_none()
}

impl Browser {
    pub(super) fn poll_operation_focus(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.workspace_policy.pending_operation_focus.take() else { return; };
        let tab = &self.tabs[self.active];
        if pending.selection.is_cancelled() || tab.directory_ticket != Some(pending.ticket)
            || tab.root_file.as_ref() != Some(&pending.root) || !ordinary(tab) {
            return;
        }
        let hub = self.operations.read(cx);
        let Some(receipt) = hub.operation_completions.iter().find(|receipt| receipt.operation == pending.operation) else {
            if hub.busy {
                self.workspace_policy.pending_operation_focus = Some(pending);
            }
            return;
        };
        let Some(file) = receipt.destination.as_ref().filter(|file| path_key(&file.path) == path_key(&pending.path)) else {
            return;
        };
        if !self.queue_file_focus(pending.ticket, file.clone(), pending.selection.clone(), cx) {
            self.workspace_policy.pending_operation_focus = Some(pending);
        }
    }

    pub(super) fn queue_file_focus(&mut self, ticket: Ticket, file: LocatedFile, selection: Cancel,
        cx: &mut Context<Self>) -> bool
    {
        let focus = FileFocus::new(file, selection, None);
        if self.send_directory_command(DirectoryCommand::FocusFile { ticket, focus: focus.clone() }, cx).is_err() {
            return false;
        }
        let tab = &mut self.tabs[self.active];
        tab.pending_file_reveal = Some((ticket, focus));
        tab.sibling_restore = None;
        tab.sibling_reveal = None;
        true
    }

    // Called after updating this pane's geometry, before constructing any rows.
    pub(super) fn reveal_focused_file(&mut self) {
        let tab = &mut self.tabs[self.active];
        let Some((ticket, focus)) = tab.pending_file_reveal.as_ref() else { return; };
        if !focus.is_live() || tab.directory_ticket != Some(*ticket) || !ordinary(tab) {
            tab.pending_file_reveal = None;
            return;
        }
        let Some(view) = tab.view.as_ref().filter(|view| tab.directory_projection_current()
            && view.primary.as_ref().is_some_and(|(_, entry)| entry.file == focus.file)) else { return; };
        let Some(index) = view.primary_index else { return; };
        if !tab.cache.get(&index).is_some_and(|row| row.available && row.selected && row.entry.file == focus.file) {
            return;
        }
        tab.pending_file_reveal = None;
        tab.selection_fresh.insert(index);
        if fm_contracts::directory_timing::enabled() {
            fm_contracts::directory_timing::emit("ui_file_focus_committed", &tab.session.directory,
                serde_json::json!({ "ticket": view.ticket, "revision": view.revision, "index": index }));
        }
        self.reveal_view_source(index);
    }
}
