//! Apply selection to a folder row only after its own drop has finished.
use crate::Browser;
use fm_contracts::{Cancel, Entry, LocatedFile, RowId, SelectionCommand, Ticket};
use gpui::Context;

pub(crate) struct Pending {
    operation: u64,
    ticket: Ticket,
    query: u64,
    entry: Entry,
    selection: Cancel,
}

impl Browser {
    pub(crate) fn capture_folder_drop(
        &self,
        operation: u64,
        row: Option<RowId>,
        target: &LocatedFile,
    ) -> Option<Pending> {
        let row = row?;
        let tab = &self.tabs[self.active];
        let view = tab
            .view
            .as_ref()
            .filter(|_| tab.directory_projection_current())?;
        let entry = tab.cache.values().find(|item| {
            item.id == row
                && item.available
                && item.entry.is_dir
                && !item.entry.is_link
                && item.entry.file == *target
        })?;
        Some(Pending {
            operation,
            ticket: view.ticket,
            query: view.query_generation,
            entry: entry.entry.clone(),
            selection: tab.source_intent.clone(),
        })
    }

    pub(super) fn poll_folder_drop_selection(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_folder_drop.take() else {
            return;
        };
        let tab = &self.tabs[self.active];
        if pending.selection.is_cancelled()
            || tab.directory_ticket != Some(pending.ticket)
            || tab.query_generation != pending.query
        {
            return;
        }
        let hub = self.operations.read(cx);
        match hub
            .operation_completions
            .iter()
            .find(|receipt| receipt.operation == pending.operation)
        {
            Some(receipt) if receipt.complete => {}
            None if hub.busy => {
                self.pending_folder_drop = Some(pending);
                return;
            }
            _ => return,
        }
        if !tab.directory_projection_current() {
            return;
        }
        if crate::directory_focus::ordinary(tab) {
            if !self.queue_file_focus(pending.ticket, pending.entry.file.clone(), pending.selection.clone(), cx) {
                self.pending_folder_drop = Some(pending);
            }
            return;
        }
        // Search supplies its own result rows and selection adapter.
        let current = tab.cache.values().find(|item| {
            item.available
                && item.entry.is_dir
                && !item.entry.is_link
                && item.entry.file == pending.entry.file
        });
        let Some(item) = current else { return; };
        let (row, entry) = (item.id, item.entry.clone());
        self.commit_row_selection(row, entry, SelectionCommand::One { row, toggle: false }, cx);
    }
}
