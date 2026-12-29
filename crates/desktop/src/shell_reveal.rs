//! Associate the Shell's asynchronous selection with the exact accepted
//! directory. Nothing here opens an item or initiates another navigation.
use crate::{Browser, Tab, directory_focus};
use fm_application::FileFocus;
use fm_contracts::{LocatedFile, Ticket};
use gpui::Context;
use std::time::{Duration, Instant};

fn target_ticket(tab: &Tab) -> Option<Ticket> {
    #[cfg(feature = "experimental-compact-index")]
    if let Some(ticket) = tab.experimental.as_ref().and_then(|r| r.proposed_ticket()) {
        return Some(ticket);
    }
    tab.directory_ticket
}

/// Start receiving the Shell's follow-up while the folder is being opened.
/// Only the owner of the accepted launch may consume it. Nothing from the
/// Shell is opened or resolved until the UI has accepted the same directory.
pub(crate) struct PendingSelection {
    folder: LocatedFile,
    listener: fm_platform_windows::shell_reveal::Listener,
    paths: async_channel::Receiver<Vec<std::path::PathBuf>>,
}

impl PendingSelection {
    pub(crate) fn begin(target: &fm_application::input_path::Target) -> Option<Self> {
        if target.selected.is_some() {
            return None;
        }
        let folder = target.directory.clone();
        let (tx, paths) = async_channel::bounded(1);
        let listener =
            fm_platform_windows::shell_reveal::listen(folder.path.clone(), move |items| {
                let _ = tx.try_send(items);
            })?;
        Some(Self {
            folder,
            listener,
            paths,
        })
    }
}

impl Browser {
    pub(crate) fn focus_external_file(
        &mut self,
        folder: &LocatedFile,
        file: &LocatedFile,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = &self.tabs[self.active];
        let Some(ticket) = tab.directory_ticket else {
            return false;
        };
        if !directory_focus::ordinary(tab)
            || !tab.directory_projection_current()
            || !tab.options.filter.is_empty()
            || tab.root_file.as_ref() != Some(folder)
            || target_ticket(tab) != Some(ticket)
            || !tab.memory_loaded
            || tab.memory_pending.is_some()
            || tab.scroll_restore.is_some()
        {
            return false;
        }
        let cancel = tab.source_intent.clone();
        if !self.queue_file_focus(ticket, file.clone(), cancel, cx) {
            return false;
        }
        self.restore_list_focus = true;
        cx.notify();
        true
    }

    pub(crate) fn listen_for_shell_selection(
        &mut self,
        folder: LocatedFile,
        pending: Option<PendingSelection>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = pending else { return };
        if pending.folder != folder || !self.operations.read(cx).user_operations {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if !directory_focus::ordinary(tab) || tab.session.directory != folder.path {
            return;
        }
        let session = tab.session.id;
        let ticket = target_ticket(tab);
        let selection = tab.source_intent.clone();
        let expected = folder.clone();
        let executor = cx.background_executor().clone();
        self.workspace_policy.shell_reveal = Some(cx.spawn(async move |owner, cx| {
            let _listener = pending.listener;
            let Ok(items) = pending.paths.recv().await else {
                return;
            };
            // A selection may have arrived before the first window. Recheck
            // the directory identity and every child after accepting the tab.
            let Some(files) = executor
                .spawn(
                    async move { fm_application::input_path::shell_selection(&expected, &items) },
                )
                .await
            else {
                return;
            };
            let mut files = files.into_iter();
            let Some(primary) = files.next() else {
                return;
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut pending = Some((primary, files.collect::<Vec<_>>()));
            // A cold pane may still be attaching its actor or restoring its
            // saved view. Only a real selection ever enters this short wait.
            loop {
                let wait = owner
                    .update(cx, |this, cx| {
                        let Some(tab) = this.tabs.get(this.active) else {
                            return false;
                        };
                        if tab.session.id != session
                            || tab.session.directory != folder.path
                            || !directory_focus::ordinary(tab)
                            || selection.is_cancelled()
                            || ticket.is_some_and(|t| target_ticket(tab) != Some(t))
                            || tab.sleeping
                            || tab.unavailable
                            || tab.click_intent.is_some()
                        {
                            return false;
                        }
                        if !tab.directory_projection_current()
                            || !tab.memory_loaded
                            || tab.memory_pending.is_some()
                            || tab.scroll_restore.is_some()
                        {
                            return true;
                        }
                        let Some(ticket) = tab.directory_ticket else {
                            return false;
                        };
                        if tab.root_file.as_ref() != Some(&folder) {
                            return false;
                        }
                        let Some((file, siblings)) = pending.take() else {
                            return false;
                        };
                        let Some(focus) = FileFocus::new(file, tab.source_intent.clone(), None)
                            .for_projection(tab.query_generation)
                            .with_siblings(siblings)
                        else {
                            return false;
                        };
                        if this.queue_directory_focus(ticket, focus, cx) {
                            this.restore_list_focus = true;
                            cx.notify();
                        }
                        false
                    })
                    .unwrap_or(false);
                if !wait || Instant::now() >= deadline {
                    break;
                }
                gpui::Timer::after(Duration::from_millis(35)).await;
            }
        }));
    }
}
