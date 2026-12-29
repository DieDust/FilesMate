use crate::{Browser, DirectoryCommand, Tab, TabKind};
use fm_application::FileFocus;
use fm_contracts::{Cancel, FileCommand, FileRequest, LocatedFile, Ticket, path_key};
use gpui::Context;
use std::path::PathBuf;

pub(super) struct OperationFocus {
    operation: u64,
    ticket: Ticket,
    query_generation: u64,
    root: LocatedFile,
    path: PathBuf,
    selection: Cancel,
    rename_from: Option<LocatedFile>,
    focus_sent: bool,
}

impl OperationFocus {
    pub(super) fn capture(tab: &Tab, request: &FileRequest, name: &str) -> Option<Self> {
        if !tab.directory_projection_current() || !ordinary(tab) {
            return None;
        }
        Some(Self {
            operation: request.captured.id,
            ticket: tab.directory_ticket?,
            query_generation: tab.query_generation,
            root: tab.root_file.clone()?,
            path: request.captured.target.path.join(name),
            selection: tab.source_intent.clone(),
            rename_from: match (&request.command, request.captured.sources.as_slice()) {
                (FileCommand::Rename { .. }, [source]) => Some(source.clone()),
                _ => None,
            },
            focus_sent: false,
        })
    }
}

pub(super) fn ordinary(tab: &Tab) -> bool {
    // Sorting, grouping and toggling hidden files also advance the query lane.
    // The options identify a search. The generation only identifies its projection.
    tab.kind == TabKind::Directory && tab.options.query.is_none() && tab.options.search.is_none()
}

impl Browser {
    /// Only the painted label changes. File actions still require a current
    /// directory entry and the original identity checks.
    pub(super) fn submitted_rename(&self, file: &LocatedFile, cx: &gpui::App) -> Option<&str> {
        let pending = self.workspace_policy.pending_operation_focus.as_ref()?;
        let tab = &self.tabs[self.active];
        if pending.rename_from.as_ref() != Some(file) || tab.directory_ticket != Some(pending.ticket)
            || tab.query_generation != pending.query_generation
            || pending.selection.is_cancelled() || !tab.directory_projection_current() {
            return None;
        }
        let hub = self.operations.read(cx);
        if hub.conflict.is_some() || hub.resync_required { return None; }
        let active = hub.active_file_request.as_ref().is_some_and(|r| r.captured.id == pending.operation);
        let confirmed = hub.operation_completions.back().is_some_and(|receipt|
            receipt.operation == pending.operation && receipt.destination.as_ref().is_some_and(|f| f.path == pending.path));
        if !active && !confirmed { return None; }
        pending.path.file_name()?.to_str()
    }

    pub(super) fn poll_operation_focus(&mut self, cx: &mut Context<Self>) {
        let Some(mut pending) = self.workspace_policy.pending_operation_focus.take() else { return; };
        let tab = &self.tabs[self.active];
        if pending.selection.is_cancelled() || tab.directory_ticket != Some(pending.ticket)
            || tab.query_generation != pending.query_generation
            || tab.root_file.as_ref() != Some(&pending.root) || !ordinary(tab) {
            return;
        }
        if pending.focus_sent {
            if tab.pending_file_reveal.as_ref().is_some_and(|(ticket, focus)|
                *ticket == pending.ticket && focus.file.path == pending.path && focus.is_live())
            {
                self.workspace_policy.pending_operation_focus = Some(pending);
            }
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
        // Keep the submitted label until the directory publishes the new row,
        // without sending another focus command on each wake.
        pending.focus_sent = self.queue_file_focus(pending.ticket, file.clone(), pending.selection.clone(), cx);
        if !pending.focus_sent || pending.rename_from.is_some() {
            self.workspace_policy.pending_operation_focus = Some(pending);
        }
    }

    pub(super) fn queue_file_focus(&mut self, ticket: Ticket, file: LocatedFile, selection: Cancel,
        cx: &mut Context<Self>) -> bool
    {
        let focus = FileFocus::new(file, selection, None).for_projection(self.tabs[self.active].query_generation);
        self.queue_directory_focus(ticket, focus, cx)
    }

    pub(super) fn queue_directory_focus(&mut self, ticket: Ticket, focus: FileFocus,
        cx: &mut Context<Self>) -> bool
    {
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
        if !focus.accepts_projection(tab.query_generation) || tab.directory_ticket != Some(*ticket) || !ordinary(tab) {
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
