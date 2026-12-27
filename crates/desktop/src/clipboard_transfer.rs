//! Bind a quick Paste to the outstanding file clipboard write it followed.
use crate::{Browser, CapturedAction, DirectoryCommand, OperationHub, next};
use fm_contracts::{FileReport, ItemState, LocatedFile, Ticket};
use fm_platform_windows::file_clipboard;
use gpui::Context;
use fm_settings::localization::tr;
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

pub(super) enum PasteTarget {
    Local(LocatedFile, Ticket),
    Remote(u64),
}

pub(super) enum WaitingPaste {
    Publishing(Claim, PasteTarget),
    Reading(u64),
}

// A clipboard manager may own OpenClipboard briefly. Yield to the event loop,
// keep the captured sequence, and never retry a dispatched file operation.
fn retry_delay(error: &std::io::Error, attempt: usize) -> Option<Duration> {
    if error.raw_os_error() != Some(5) { return None; }
    [12, 28, 60, 100].get(attempt).copied().map(Duration::from_millis)
}

fn clipboard_error(e: std::io::Error) -> String {
    if e.raw_os_error() == Some(5) {
        format!("{} ({e})", tr("operation.clipboard_busy"))
    } else {
        let message = e.to_string();
        match message.as_str() {
            "剪贴板包含多种操作或不支持的链接；未粘贴。请重新选择复制或剪切后重试" => tr("operation.clipboard_effect_conflict").into(),
            "剪贴板操作信息不完整，未执行粘贴，请重新复制或剪切。" |
            "剪贴板操作信息暂时无法读取，未执行粘贴，请重新复制或剪切。" => tr("operation.clipboard_effect_missing").into(),
            _ => message,
        }
    }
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

/// Retain clipboard order for paste. Only index a cut, once per successful
/// publication, so a large selection doesn't need a scan for every visible row.
pub(super) struct Published {
    pub(super) sequence: u32,
    pub(super) files: Vec<LocatedFile>,
    cut: Option<std::collections::HashMap<fm_contracts::FileId, Vec<usize>>>,
}

impl Published {
    pub(super) fn new(sequence: u32, files: Vec<LocatedFile>, cut: bool) -> Self {
        let cut = cut.then(|| {
            let mut index = std::collections::HashMap::new();
            for (i, file) in files.iter().enumerate() {
                index.entry(file.id).or_insert_with(Vec::new).push(i);
            }
            index
        });
        Self { sequence, files, cut }
    }

    pub(super) fn is_cut(&self) -> bool {
        self.cut.is_some()
    }

    pub(super) fn marks(&self, file: &LocatedFile) -> bool {
        self.cut.as_ref().and_then(|rows| rows.get(&file.id)).is_some_and(|rows| {
            rows.iter().any(|&i| {
                let path = &self.files[i].path;
                path == &file.path || fm_contracts::path_key(path) == fm_contracts::path_key(&file.path)
            })
        })
    }
}

impl OperationHub {
    /// A confirmed retry can finish a previously partial cut. Never rewrite a
    /// new clipboard, or remove an unrelated source just because its name matches.
    pub(super) fn finish_permission_cut(&mut self, sequence: u32, owner: isize, sources: &[LocatedFile],
        receipt: &fm_platform_windows::elevation::ElevatedOutcome) {
        let Some(current) = self.clipboard.as_ref().filter(|p| p.is_cut() && p.sequence == sequence) else { return; };
        let Some(remaining) = after_permission_cut(&current.files, sources, receipt) else { return; };
        if remaining.is_empty() {
            let _ = file_clipboard::clear_if_sequence(owner, sequence);
            self.clipboard = None;
        } else if let Ok(next) = file_clipboard::write_if_sequence(owner, &remaining, true, sequence) {
            self.clipboard = Some(Published::new(next, remaining, true));
        }
    }

    pub(super) fn finish_cut_paste(&mut self, report: &FileReport) {
        let Some((_, sequence, owner)) = self.cut_paste.filter(|(request, _, _)| *request == report.operation) else {
            return;
        };
        self.cut_paste = None;
        if !report.items.is_empty() && report.items.iter().all(|item|
            matches!(item.state, ItemState::Complete) && item.source_removed)
        {
            let _ = file_clipboard::clear_if_sequence(owner, sequence);
            if self.clipboard.as_ref().is_some_and(|current| current.sequence == sequence) {
                self.clipboard = None;
            }
            return;
        }
        let Some(published) = self.clipboard.as_ref().filter(|c| c.sequence == sequence && c.is_cut()) else {
            return;
        };
        // Keep exact uncompleted paths retryable after a partial cut.
        let Some(remaining) = remaining_cut_files(&published.files, report) else { return; };
        if let Ok(sequence) = file_clipboard::write_if_sequence(owner, &remaining, true, sequence) {
            self.clipboard = Some(Published::new(sequence, remaining, true));
        }
    }
}

fn after_permission_cut(files: &[LocatedFile], sources: &[LocatedFile],
    receipt: &fm_platform_windows::elevation::ElevatedOutcome) -> Option<Vec<LocatedFile>> {
    if receipt.succeeded == 0 || receipt.succeeded.checked_add(receipt.failed.len())? != sources.len() {
        return None;
    }
    let mut failed: std::collections::HashSet<_> = receipt.failed.iter().map(String::as_str).collect();
    let mut moved = std::collections::HashSet::new();
    for source in sources {
        if !failed.remove(source.path.to_str()?) {
            moved.insert((source.id, &source.path));
        }
    }
    if !failed.is_empty() || moved.len() != receipt.succeeded { return None; }
    let kept: Vec<_> = files.iter().filter(|file| !moved.contains(&(file.id, &file.path))).cloned().collect();
    (kept.len() < files.len()).then_some(kept)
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
    pub(super) fn cancel_file_cut(&mut self, cx: &mut Context<Self>) -> bool {
        let hub = self.operations.read(cx);
        let Some(cut) = hub.clipboard.as_ref().filter(|c| c.is_cut()) else { return false; };
        let sequence = cut.sequence;
        // Esc may race another app replacing the clipboard. Only clear our
        // own publication and check its sequence while holding OpenClipboard.
        match file_clipboard::clear_if_sequence(self.native_handle, sequence) {
            Ok(cleared) => {
                self.operations.update(cx, |hub, cx| {
                    hub.clipboard = None;
                    if cleared { hub.message = tr("已取消").into(); }
                    cx.notify();
                });
                cleared
            }
            Err(error) => {
                self.operation_error(clipboard_error(error), cx);
                true
            }
        }
    }

    pub(super) fn capture_file_clipboard(&mut self, cut: bool, cx: &mut Context<Self>) {
        self.waiting_file_paste = None;
        let claim = Claim {
            request: next(), previous: file_clipboard::sequence(), deadline: Instant::now() + Duration::from_secs(5),
        };
        self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::ClipboardCapture(_)));
        self.operations.update(cx, |hub, _| hub.file_clipboard_transfer = State::Writing(claim));
        let sent = (|| -> Result<Option<LocatedFile>, String> {
            let tab = &self.tabs[self.active];
            let view = tab.view.as_ref().filter(|_| self.directory_projection_current())
                .ok_or_else(|| tr("当前目录尚未就绪"))?;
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
                ).ok_or_else(|| tr("operation.selection_pending"))?)
            } else {
                None
            };
            self.send_directory_command(
                self.directory_capture_command(view, claim.request, selected.map(|click| click.row)), cx,
            )?;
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
        self.write_file_clipboard(capture, result, 0, cx);
    }

    fn write_file_clipboard(
        &mut self, capture: Capture, result: Result<Vec<LocatedFile>, String>,
        attempt: usize, cx: &mut Context<Self>,
    ) {
        if !matches!(self.operations.read(cx).file_clipboard_transfer, State::Writing(claim) if claim == capture.claim) {
            return;
        }
        let result = match result {
            Err(error) => Err(error),
            Ok(_) if Instant::now() >= capture.claim.deadline => Err(tr("operation.clipboard_pending").into()),
            Ok(files) if capture.expected.as_ref().is_some_and(|f| files.as_slice() != std::slice::from_ref(f)) =>
                Err(tr("operation.selection_changed").into()),
            Ok(files) => match file_clipboard::write_if_sequence(
                self.native_handle, &files, capture.cut, capture.claim.previous,
            ) {
                Ok(sequence) => Ok((sequence, files)),
                Err(error) => {
                    if let Some(delay) = retry_delay(&error, attempt)
                        && file_clipboard::sequence() == capture.claim.previous
                    {
                        cx.spawn(async move |this, cx| {
                            gpui::Timer::after(delay).await;
                            let _ = this.update(cx, |s, cx| s.write_file_clipboard(capture, Ok(files), attempt+1, cx));
                        }).detach();
                        return;
                    }
                    Err(clipboard_error(error))
                }
            },
        };
        match result {
            Ok((sequence, files)) => self.operations.update(cx, |hub, cx| {
                hub.file_clipboard_transfer = State::Finished(capture.claim, Some(sequence));
                hub.message = crate::operation_feedback_model::clipboard_prepared(files.len(), capture.cut);
                hub.clipboard = Some(Published::new(sequence, files, capture.cut));
                cx.notify();
            }),
            Err(error) => {
                self.operations.update(cx, |hub, _| hub.file_clipboard_transfer = State::Finished(capture.claim, None));
                self.operation_error(error, cx);
            }
        }
    }

    pub(super) fn wait_for_file_clipboard(&mut self, target: PasteTarget, cx: &mut Context<Self>) -> bool {
        self.waiting_file_paste = None;
        let previous = file_clipboard::sequence();
        match self.operations.read(cx).file_clipboard_transfer {
            State::Writing(claim) if claim.previous == previous => {
                self.waiting_file_paste = Some(WaitingPaste::Publishing(claim, target));
                true
            }
            State::Finished(claim, None) if claim.previous == previous && Instant::now() < claim.deadline => {
                self.operation_error(tr("operation.clipboard_pending").into(), cx);
                true
            }
            _ => false,
        }
    }

    fn resume_paste(&mut self, target: PasteTarget, expected: Option<u32>, attempt: usize, cx: &mut Context<Self>) {
        match target {
            PasteTarget::Local(root, ticket) if self.ready_paste_target(cx) == Some((root.clone(), ticket)) =>
                self.paste_files_sequence(expected, attempt, cx),
            PasteTarget::Remote(request) if self.remote_paste_request() == Some(request) =>
                self.paste_remote_sequence(request, expected, attempt, cx),
            _ => self.operation_error(tr("operation.clipboard_changed").into(), cx),
        }
    }

    pub(super) fn retry_clipboard_read(&mut self, target: PasteTarget, expected: Option<u32>,
        sequence: u32, attempt: usize, error: std::io::Error, cx: &mut Context<Self>,
    ) {
        let Some(delay) = retry_delay(&error, attempt) else {
            self.operation_error(clipboard_error(error), cx);
            return;
        };
        let token = next();
        self.waiting_file_paste = Some(WaitingPaste::Reading(token));
        cx.spawn(async move |this, cx| {
            gpui::Timer::after(delay).await;
            let _ = this.update(cx, |s, cx| {
                if !matches!(s.waiting_file_paste, Some(WaitingPaste::Reading(id)) if id == token) { return; }
                s.waiting_file_paste = None;
                if file_clipboard::sequence() != sequence || expected.is_some_and(|seq| seq != sequence)
                    || matches!(s.operations.read(cx).file_clipboard_transfer, State::Writing(_)) {
                    s.operation_error(tr("operation.clipboard_changed").into(), cx);
                    return;
                }
                s.resume_paste(target, expected, attempt+1, cx);
            });
        }).detach();
    }

    pub(super) fn poll_waiting_file_paste(&mut self, cx: &mut Context<Self>) {
        let Some(WaitingPaste::Publishing(claim, _)) = &self.waiting_file_paste else { return; };
        let state = self.operations.read(cx).file_clipboard_transfer.route(*claim, file_clipboard::sequence(), Instant::now());
        if state == Paste::Wait { return; }
        let Some(WaitingPaste::Publishing(_, target)) = self.waiting_file_paste.take() else { return; };
        if let Paste::Ready(sequence) = state {
            self.resume_paste(target, Some(sequence), 0, cx);
        } else {
            self.operation_error(tr("operation.clipboard_changed").into(), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_retry_cut_keeps_failed_replaced_and_unrelated_files() {
        use fm_platform_windows::elevation::ElevatedOutcome;
        let a = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 13 }, path: r"D:\Docs\one.md".into() };
        let b = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 14 }, path: r"D:\Docs\two.md".into() };
        let other = LocatedFile { path: r"D:\Docs\link.md".into(), ..a.clone() };
        let replaced = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 15 }, ..a.clone() };
        let sources = [a.clone(), b.clone()];
        let files = [a.clone(), b.clone(), other.clone(), replaced.clone()];
        let mut receipt = ElevatedOutcome { succeeded: 1, failed: vec![b.path.display().to_string()] };
        assert_eq!(after_permission_cut(&files, &sources, &receipt), Some(vec![b, other, replaced]));
        receipt.failed[0] = "unknown".into();
        assert!(after_permission_cut(&files, &sources, &receipt).is_none());
        receipt.failed.clear();
        assert!(after_permission_cut(&files, &sources, &receipt).is_none());
    }

    #[test]
    fn cut_marks_only_the_selected_names_and_identities_until_replaced() {
        let first = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 13 }, path: r"D:\Docs\one.md".into() };
        let link = LocatedFile { path: r"D:\Docs\other.md".into(), ..first.clone() };
        let unselected = LocatedFile { path: r"D:\more\one.md".into(), ..first.clone() };
        let replaced = LocatedFile { id: fm_contracts::FileId { volume: 2, object: 14 }, ..first.clone() };
        let cut = Published::new(12, vec![first.clone(), link.clone()], true);
        assert!(cut.marks(&first) && cut.marks(&link));
        assert!(cut.marks(&LocatedFile { path: r"\\?\d:\docs\one.md".into(), ..first.clone() }));
        assert!(!cut.marks(&unselected) && !cut.marks(&replaced));
        let copy = Published::new(13, cut.files, false);
        assert!(!copy.marks(&first) && !copy.marks(&link));
    }

    #[test]
    fn clipboard_retries_only_transient_access_and_stops_within_a_short_budget() {
        let busy = std::io::Error::from_raw_os_error(5);
        assert_eq!((0..6).filter_map(|i| retry_delay(&busy, i)).sum::<Duration>(), Duration::from_millis(200));
        assert_eq!(retry_delay(&busy, 4), None);
        assert_eq!(retry_delay(&std::io::Error::from_raw_os_error(87), 0), None);
        assert_eq!(retry_delay(&std::io::Error::other("clipboard replaced"), 0), None);
    }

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
