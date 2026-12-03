//! Bind a quick Paste to the outstanding file clipboard write it followed.
use crate::{Browser, CapturedAction, DirectoryCommand, OperationHub, next};
use fm_contracts::{FileReport, ItemState, LocatedFile, Ticket};
use fm_platform_windows::file_clipboard;
use gpui::Context;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Claim {
    request: u64,
    previous: u32,
    deadline: Instant,
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Idle,
    Writing(Claim),
    Finished(Claim, Option<u32>),
}

pub(super) struct Capture {
    claim: Claim,
    cut: bool,
    expected: Option<LocatedFile>,
}

pub(super) struct WaitingPaste {
    claim: Claim,
    target: LocatedFile,
    ticket: Ticket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Paste {
    Wait,
    Ready(u32),
    Cancel,
}

impl State {
    fn route(&self, claim: Claim, sequence: u32, now: Instant) -> Paste {
        match self {
            Self::Writing(active) if *active == claim && sequence == claim.previous && now < claim.deadline => Paste::Wait,
            Self::Finished(active, Some(written)) if *active == claim && sequence == *written => Paste::Ready(*written),
            _ => Paste::Cancel,
        }
    }
}

impl OperationHub {
    pub(super) fn finish_cut_paste(&mut self, report: &FileReport) {
        let Some((_, sequence, owner)) = self.cut_paste.filter(|(request, _, _)| *request == report.operation) else {
            return;
        };
        self.cut_paste = None;
        if !report.items.is_empty() && report.items.iter().all(|item|
            matches!(item.state, ItemState::Complete) && item.source_removed)
        {
            let _ = file_clipboard::clear_if_sequence(owner, sequence);
            if self.clipboard.as_ref().is_some_and(|(current, _, _)| *current == sequence) {
                self.clipboard = None;
            }
            return;
        }
        let Some((_, files, _)) = self.clipboard.as_ref().filter(|(current, _, cut)| *current == sequence && *cut) else {
            return;
        };
        // Keep exact uncompleted paths retryable after a partial cut.
        let Some(remaining) = remaining_cut_files(files, report) else { return; };
        if let Ok(sequence) = file_clipboard::write_if_sequence(owner, &remaining, true, sequence) {
            self.clipboard = Some((sequence, remaining, true));
        }
    }
}

fn remaining_cut_files(files: &[LocatedFile], report: &FileReport) -> Option<Vec<LocatedFile>> {
    if report.items.iter().any(|item| matches!(item.state, ItemState::OutcomeUnknown(_))) {
        return None;
    }
    let moved: std::collections::HashSet<_> = report.items.iter().filter_map(|item| {
        (matches!(item.state, ItemState::Complete) && item.source_removed)
            .then_some(item.source.as_ref()).flatten()
    }).map(|file| (file.id, file.path.as_path())).collect();
    if moved.is_empty() {
        return None;
    }
    let remaining: Vec<_> = files.iter().filter(|file| !moved.contains(&(file.id, file.path.as_path()))).cloned().collect();
    (!remaining.is_empty() && remaining.len() < files.len()).then_some(remaining)
}

impl Browser {
    pub(super) fn capture_file_clipboard(&mut self, cut: bool, cx: &mut Context<Self>) {
        let claim = Claim {
            request: next(), previous: file_clipboard::sequence(), deadline: Instant::now() + Duration::from_secs(5),
        };
        self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::ClipboardCapture(_)));
        self.operations.update(cx, |hub, _| hub.file_clipboard_transfer = State::Writing(claim));
        let sent = (|| -> Result<Option<LocatedFile>, String> {
            let tab = &self.tabs[self.active];
            let view = tab.view.as_ref().filter(|_| self.directory_projection_current())
                .ok_or("文件列表尚未就绪，请重新复制或剪切")?;
            if self.pending_operations.len() >= 4 {
                return Err(fm_settings::localization::tr("选择捕获队列已满").into());
            }
            // A plain click has already captured the exact row, although its
            // selection receipt may still be in transit. Bind to that one row.
            // A different pending selection carries no single-row authority.
            let selected = if self.selection_intent_pending() {
                Some(tab.click_intent.as_ref().filter(|click|
                    click.matches(view)
                        && tab.primary.as_ref().is_some_and(|(id, file)| *id == click.row && *file == click.entry.file)
                ).ok_or("选择正在确认，请重新复制或剪切")?)
            } else {
                None
            };
            self.send_directory_command(DirectoryCommand::Capture {
                ticket: view.ticket, revision: view.revision, request: claim.request,
                one: selected.map(|click| click.row), reply: self.directories.reply.clone(),
            }, cx)?;
            Ok(selected.map(|click| click.entry.file.clone()))
        })();
        match sent {
            Ok(expected) => {
                crate::record(serde_json::json!({"event":"file_clipboard_capture_queued","request":claim.request,"cut":cut,"bound_row":expected.is_some()}));
                self.pending_operations.insert(claim.request, CapturedAction::ClipboardCapture(Capture { claim, cut, expected }));
            }
            Err(error) => self.finish_file_clipboard(Capture { claim, cut, expected: None }, Err(error), cx),
        }
    }

    pub(super) fn finish_file_clipboard(
        &mut self, capture: Capture, result: Result<Vec<LocatedFile>, String>, cx: &mut Context<Self>,
    ) {
        let active = matches!(self.operations.read(cx).file_clipboard_transfer, State::Writing(claim) if claim == capture.claim);
        if !active { return; }
        let result = result.and_then(|files| {
            if Instant::now() >= capture.claim.deadline
                || capture.expected.as_ref().is_some_and(|expected| files.as_slice() != std::slice::from_ref(expected))
            {
                return Err("选择已变化，请重新复制或剪切".into());
            }
            let sequence = file_clipboard::write_if_sequence(self.native_handle, &files, capture.cut, capture.claim.previous)
                .map_err(|error| error.to_string())?;
            Ok((sequence, files))
        });
        match result {
            Ok((sequence, files)) => self.operations.update(cx, |hub, cx| {
                hub.file_clipboard_transfer = State::Finished(capture.claim, Some(sequence));
                hub.message = crate::operation_feedback_model::clipboard_prepared(files.len(), capture.cut);
                hub.clipboard = Some((sequence, files, capture.cut));
                cx.notify();
            }),
            Err(error) => {
                self.operations.update(cx, |hub, _| hub.file_clipboard_transfer = State::Finished(capture.claim, None));
                self.operation_error(error, cx);
            }
        }
    }

    pub(super) fn wait_for_file_clipboard(
        &mut self, target: &LocatedFile, ticket: Ticket, cx: &mut Context<Self>,
    ) -> bool {
        let previous = file_clipboard::sequence();
        let now = Instant::now();
        match self.operations.read(cx).file_clipboard_transfer {
            State::Writing(claim) if claim.previous == previous && now < claim.deadline => {
                self.waiting_file_paste = Some(WaitingPaste { claim, target: target.clone(), ticket });
                crate::record(serde_json::json!({"event":"file_clipboard_paste_waiting","request":claim.request,"ticket":ticket}));
                true
            }
            State::Finished(claim, None) if claim.previous == previous && now < claim.deadline => {
                self.operation_error("复制或剪切未完成，请重试".into(), cx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn poll_waiting_file_paste(&mut self, cx: &mut Context<Self>) {
        let Some(paste) = self.waiting_file_paste.take() else { return; };
        let tab = &self.tabs[self.active];
        if !self.directory_projection_current()
            || tab.view.as_ref().is_none_or(|view| view.ticket != paste.ticket || view.root_file.as_ref() != Some(&paste.target))
        {
            return;
        }
        match self.operations.read(cx).file_clipboard_transfer.route(paste.claim, file_clipboard::sequence(), Instant::now()) {
            Paste::Wait => self.waiting_file_paste = Some(paste),
            Paste::Ready(sequence) => self.paste_files_sequence(Some(sequence), cx),
            Paste::Cancel => self.operation_error("剪贴板未完成写入或内容已变化，请重新粘贴".into(), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_paste_uses_only_the_exact_successful_clipboard_write() {
        let now = Instant::now();
        let claim = Claim { request: 10, previous: 14, deadline: now + Duration::from_secs(1) };
        let next = Claim { request: 11, ..claim };
        assert_eq!(State::Writing(claim).route(claim, 14, now), Paste::Wait);
        assert_eq!(State::Writing(next).route(claim, 14, now), Paste::Cancel);
        assert_eq!(State::Writing(claim).route(claim, 15, now), Paste::Cancel);
        assert_eq!(State::Writing(claim).route(claim, 14, claim.deadline), Paste::Cancel);
        assert_eq!(State::Finished(claim, None).route(claim, 14, now), Paste::Cancel);
        assert_eq!(State::Finished(claim, Some(15)).route(claim, 15, now), Paste::Ready(15));
        assert_eq!(State::Finished(claim, Some(15)).route(claim, 16, now), Paste::Cancel);
        assert_eq!(State::Finished(next, Some(15)).route(claim, 15, now), Paste::Cancel);
    }

    #[test]
    fn an_owned_cut_retries_only_unmoved_files_and_keeps_uncertain_receipts() {
        use fm_contracts::{FileCommand, FileId, ItemReceipt, OperationKind};
        let first = LocatedFile { path: r"C:\sample\one".into(), id: FileId { volume: 1, object: 2 } };
        let second = LocatedFile { path: r"C:\sample\two".into(), id: FileId { volume: 1, object: 3 } };
        let item = |index: usize, file: LocatedFile, state: ItemState, source_removed: bool| ItemReceipt {
            item: index, source: Some(file), destination: None, state, source_removed, undoable: false,
        };
        let mut report = FileReport {
            operation: 1, command: FileCommand::Transfer(OperationKind::Move), items: vec![
                item(0, first.clone(), ItemState::Complete, true),
                item(1, second.clone(), ItemState::Cancelled, false),
            ], undo_depth: 0, changed: Vec::new(),
        };
        let original = [first, second.clone()];
        assert_eq!(remaining_cut_files(&original, &report), Some(vec![second]));
        report.items[0].state = ItemState::OutcomeUnknown("unknown".into());
        assert_eq!(remaining_cut_files(&original, &report), None);
    }
}
