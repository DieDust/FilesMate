//! Compact feedback policy only. The shared hub retains execution, reports and history.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Kind {Idle,Active,Completion,Prepared,Notice}
pub(crate) struct Feedback {pub kind:Kind,pub label:String,pub details:Option<String>}
pub(crate) fn feedback(message:&str,terminal:Option<&str>,active:bool,show_progress:bool,recent:&str)->Feedback {
    let kind=if active {Kind::Active} else if message.is_empty()||fm_settings::localization::has_prefix("专用样本", message)||fm_settings::localization::has_prefix("已就绪", message)||fm_settings::localization::has_prefix("隔离测试", message) {Kind::Idle}
        else if is_clipboard_prepared(message)
            || fm_settings::localization::is_text("正在核对选择，尚未移到回收站", message)
            || fm_settings::localization::is_text("lock.recycle.released", message)
            || fm_settings::localization::is_text("drive.eject.working", message)
            || fm_settings::localization::is_text("drive.eject.done", message)
            || fm_settings::localization::is_text("operation.permanent_delete_cancelled", message) {Kind::Prepared}
        else if terminal==Some(message) {Kind::Completion} else {Kind::Notice};
    let label=match kind {
        Kind::Idle|Kind::Completion=>recent.to_owned(),
        Kind::Active if !show_progress || is_clipboard_prepared(message)=>fm_settings::localization::tr("操作进行中").into(),
        Kind::Active|Kind::Prepared|Kind::Notice=>message.split_whitespace().collect::<Vec<_>>().join(" "),
    };
    Feedback {kind,label,details:(kind==Kind::Notice).then(||message.to_owned())}
}
// Localize only the exact system error for display. Keep raw diagnostics for
// authorization checks, and preserve paths and context in other messages.
pub(crate) fn display_file_errors(errors: &str) -> std::borrow::Cow<'_, str> {
    if let Some(message) = cross_move_message(errors) {
        return std::borrow::Cow::Borrowed(message);
    }
    if !cfg!(windows) || !errors.contains("(os error 5)") && !errors.contains("cross_move.")
        && !errors.contains(fm_platform_windows::mutations::FILE_ACCESS_DENIED) {
        return std::borrow::Cow::Borrowed(errors);
    }
    let denied = std::io::Error::from_raw_os_error(5).to_string();
    let translated = fm_settings::localization::tr("operation.windows_access_denied");
    std::borrow::Cow::Owned(errors.split(" · ")
        .map(|part| if part == denied { translated } else { cross_move_message(part).unwrap_or(part) })
        .collect::<Vec<_>>().join(" · "))
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn completion_uses_one_recent_summary_and_keeps_statistics_in_existing_history() {
        let terminal="完成 2 / 2 · 跳过 0 · 取消 0 · 可撤销 1";
        let result=feedback(terminal,Some(terminal),false,true,"最近操作：复制 2 项 · 已完成");
        assert_eq!(result.kind,Kind::Completion);assert_eq!(result.label,"最近操作：复制 2 项 · 已完成");
        assert!(result.details.is_none());assert!(!result.label.contains("跳过 0"));
    }
    #[test]
    fn cancelling_permanent_delete_is_not_an_error_notice() {
        for lang in fm_settings::localization::Language::ALL {
            let text = fm_settings::localization::lookup(lang, "operation.permanent_delete_cancelled").unwrap();
            let result = feedback(text, None, false, true, "older result");
            assert_eq!(result.kind, Kind::Prepared);
            assert_eq!(result.label, text);
            assert!(result.details.is_none());
        }
    }

    #[test] fn new_failure_after_completion_keeps_exact_full_details() {
        let error=r"目标身份已变化
E:\目标\报告.txt";
        let result=feedback(error,Some("完成 2 / 2"),false,true,"旧记录");
        assert_eq!(result.kind,Kind::Notice);assert_eq!(result.details.as_deref(),Some(error));
        assert!(!result.label.contains('\n'));assert!(result.label.contains("目标身份已变化"));
    }
    #[test] fn activity_overrides_old_terminal_and_honors_hidden_progress_preference() {
        let result=feedback("128 / 512 B",Some("128 / 512 B"),true,true,"旧记录");
        assert_eq!(result.kind,Kind::Active);assert_eq!(result.label,"128 / 512 B");
        assert_eq!(feedback("128 / 512 B",None,true,false,"旧记录").label,"操作进行中");
    }
    #[test] fn default_notice_does_not_reserve_an_extra_feedback_surface() {
        let result=feedback("专用样本 · 搜索、预览、文件操作与撤销",None,false,true,"最近操作");
        assert_eq!(result.kind,Kind::Idle);assert_eq!(result.label,"最近操作");assert!(result.details.is_none());
    }
    #[test] fn successful_navigation_leaves_no_operation_notice_or_red_detail() {
        let result=feedback("",None,false,true,"最近操作");
        assert_eq!(result.kind,Kind::Idle);
        assert!(result.details.is_none());
        assert_eq!(result.label,"最近操作");
    }
    #[cfg(windows)]
    #[test]
    fn access_denied_is_localized_without_rewriting_other_diagnostics() {
        let raw = std::io::Error::from_raw_os_error(5).to_string();
        let translated = fm_settings::localization::tr("operation.windows_access_denied");
        assert_ne!(translated, "operation.windows_access_denied");
        assert_eq!(display_file_errors(&raw), translated);
        let context = format!("file.txt: {raw} · (os error 32)");
        assert_eq!(display_file_errors(&format!("{raw} · {context}")), format!("{translated} · {context}"));
        assert_eq!(display_file_errors(&context), context);
    }
    #[test] fn real_access_failure_remains_visible_after_navigation_diagnostics_are_removed() {
        let denied="打开 · Access is denied. (os error 5)";
        let result=feedback(denied,None,false,true,"最近操作");
        assert_eq!(result.kind,Kind::Notice);
        assert_eq!(result.details.as_deref(),Some(denied));
    }
    #[test] fn ready_modes_are_idle_and_archival_notice_keeps_full_details() {
        for ready in ["已就绪 · 操作仅针对您选择并确认的文件和目标", "隔离测试 · 仅允许显式样本根内操作"] {
            assert_eq!(feedback(ready,None,false,true,"最近操作").kind,Kind::Idle);
        }
        let message="较早的撤销/重做记录已归档；原文件、回收站对象和备份未删除。";
        let result=feedback(message,None,false,false,"最近操作：复制 · 已完成");
        assert_eq!(result.kind,Kind::Notice);assert_eq!(result.details.as_deref(),Some(message));
    }
}

// These are reference acknowledgements, not transfer receipts. Keep their
// full text in history, including after a language switch. Never match a
// prefix: an error with extra details must still stand out.
pub(crate) fn collection_confirmation(added: bool) -> &'static str {
    if added { "已加入收纳引用；原文件保持原位" } else { "所选项目已在收纳中" }
}

pub(crate) fn is_collection_confirmation(message: &str) -> bool {
    [true, false].into_iter().any(|added| {
        fm_settings::localization::is_text(collection_confirmation(added), message)
    })
}

#[test]
fn collection_feedback_distinguishes_confirmation_from_failure_in_all_languages() {
    use fm_settings::localization::{Language, text};
    for language in Language::ALL {
        for added in [true, false] {
            let message = text(language, collection_confirmation(added));
            assert!(is_collection_confirmation(message));
            assert!(!is_collection_confirmation(&format!("{message} (os error 5)")));
            assert_eq!(feedback(message, None, false, true, "").details.as_deref(), Some(message));
        }
    }
    assert!(!is_collection_confirmation("Access denied (os error 5)"));
}

// Clipboard publication acknowledges readiness only; Paste starts the transfer.
fn clipboard_template(cut: bool) -> &'static str {
    if cut { "已准备剪切 {count} 项 · 粘贴后移动" } else { "已准备复制 {count} 项 · 粘贴后传输" }
}

pub(crate) fn clipboard_prepared(count: usize, cut: bool) -> String {
    fm_settings::localization::format(clipboard_template(cut), &[("count", count.to_string())])
}

fn is_clipboard_prepared(message: &str) -> bool {
    use fm_settings::localization::{Language, text};
    // A notice can outlive the language in which it was generated.
    Language::ALL.into_iter().any(|language| {
        [false, true].into_iter().any(|cut| {
            let template = text(language, clipboard_template(cut));
            let Some((prefix, suffix)) = template.split_once("{count}") else { return false };
            message.strip_prefix(prefix).and_then(|rest| rest.strip_suffix(suffix))
                .is_some_and(|count| count.bytes().all(|b| b.is_ascii_digit())
                    && count.parse::<usize>().is_ok_and(|n| n > 0))
        })
    })
}

#[cfg(test)] mod clipboard_tests {
    use super::*;

    #[test]
    fn localized_clipboard_notices_survive_language_changes_without_hiding_errors() {
        use fm_settings::localization::{Language, format_at, lookup};
        for language in Language::ALL {
            for cut in [false, true] {
                let key = clipboard_template(cut);
                assert!(lookup(language, key).is_some());
                let actual = format_at(language, key, &[("count", "37".into())]);
                assert!(actual.contains("37") && !actual.contains("{count}"));
                assert!(is_clipboard_prepared(&actual));
                assert!(!is_clipboard_prepared(&format!("{actual}: Access denied")));
                assert!(!is_clipboard_prepared(&actual.replace("37", "0")));
            }
        }
    }

    #[test] fn clipboard_preparation_is_visible_but_not_a_file_receipt_or_error() {
        for cut in [false,true] {
            let message=clipboard_prepared(23,cut);
            let f=feedback(&message,None,false,true,"recent transfer");
            assert_eq!(f.kind,Kind::Prepared);assert_eq!(f.label,message);assert!(f.details.is_none());
            let active=feedback(&message,None,true,true,"old");
            assert_eq!(active.kind,Kind::Active);
            assert_ne!(active.label,message,"clipboard preparation must not replace active transfer feedback");
        }
    }
    #[test] fn errors_after_preparation_are_never_hidden() {
        let error=format!("{}: Access denied",clipboard_prepared(1,false));
        let f=feedback(&error,None,false,true,"recent");
        assert_eq!(f.kind,Kind::Notice);assert_eq!(f.details.as_deref(),Some(error.as_str()));
    }
}

// The backend still rejects named streams before invoking Shell. Match only its
// exact diagnosed refusal and only proven non-removal; no authorization comes
// from displayed text. Unknown outcomes stay unknown and are never retried.
const STREAM_REFUSAL: &str =
    "alternate data streams require stream-aware copy/undo; original retained";
const RECYCLE_HISTORY_REFUSAL: &str =
    "complete Recycle/Undo lifecycle exceeds durable history reservation; no recycling";

// Old checkpoints keep their exact error text. Localize known preflight
// failures on display only, never inferring a retry from the displayed text.
const TREE_LIMIT: &str = "tree exceeds 65536-entry safety budget; nothing silently truncated";
const TREE_PATH_LIMIT: &str = "tree path/metadata budget reached; original retained, no truncation";
const TREE_RECEIPT_LIMIT: &str = "tree receipt exceeds 2 MiB metadata budget; original retained";

pub(crate) fn recycle_stage(progress: &fm_contracts::FileOperationProgress) -> Option<&'static str> {
    use fm_operations::coordinator::{RECYCLE_CHECK, RECYCLE_VERIFY};
    if progress.kind != fm_contracts::FileOperationKind::Recycle
        || progress.status != fm_contracts::FileProgressStatus::Running
    {
        return None;
    }
    Some(fm_settings::localization::tr(match progress.phase.as_str() {
        RECYCLE_CHECK => "operation.recycle.checking",
        RECYCLE_VERIFY => "operation.recycle.verifying",
        _ => return None,
    }))
}

/// Selection capture has already rejected the whole batch. Translate only
/// its exact size errors, without changing the selection or retrying a prefix.
pub(crate) fn recycle_capture_error(error: String) -> String {
    let limit = fm_contracts::DIRECTORY_OPERATION_LIMIT;
    if error == "captured sources exceed bounded message; no partial execution" {
        return fm_settings::localization::tr("operation.recycle.path_limit").into();
    }
    let marker = format!("operation limit {limit}; no partial execution");
    if error == marker || error.split_once(" selected; ").is_some_and(|(count, rest)| {
        rest == marker && count.parse::<usize>().is_ok_and(|n| n > limit)
    }) {
        return fm_settings::localization::format(
            "operation.recycle.selection_limit", &[("limit", limit.to_string())],
        );
    }
    error
}

fn retained_key(error: &str) -> Option<&'static str> {
    Some(match error {
        TREE_LIMIT => "operation.history.tree_limit",
        TREE_PATH_LIMIT | TREE_RECEIPT_LIMIT => "operation.history.tree_size",
        RECYCLE_HISTORY_REFUSAL
        | "complete Recycle/Undo recovery reservation exhausted; no recycling"
        | "complete Recycle/Undo independent recovery reservation unavailable; no recycling"
            => "operation.recycle.history_capacity",
        fm_platform_windows::mutations::RECYCLE_IN_USE => "文件正被占用",
        fm_platform_windows::mutations::RECYCLE_FAILED => "operation.recycle.native_refusal",
        fm_platform_windows::mutations::RECYCLE_REMOVABLE => "operation.recycle.removable_retained",
        fm_platform_windows::mutations::RECYCLE_ACCESS_DENIED => "operation.recycle.access_denied",
        fm_platform_windows::mutations::FILE_ACCESS_DENIED => "operation.permission.denied",
        fm_operations::coordinator::permission_history::RETRY_RETAINED => "operation.permission.retained",
        fm_platform_windows::direct_recycle::OVER_CAPACITY => "operation.recycle.too_large",
        fm_platform_windows::direct_recycle::INSUFFICIENT_SPACE => "operation.recycle.no_space",
        "encrypted files need security-preserving transfer receipts; original retained" => "operation.history.encrypted",
        "Reparse paths and ancestors require a separate transfer policy" | "Captured ancestor became a reparse point"
            | "reparse source/target rejected" => "operation.history.link_path",
        "unsupported recycle link or volume mount" | "recycle link requires same-volume placement"
            | "reparse points and special files require a separate explicit policy" => "operation.history.special_link",
        _ => return None,
    })
}

/// Stable failure IDs stay in the journal. Translate them at display time
/// so a language switch also updates old operation cards.
pub(crate) fn cross_move_message(raw: &str) -> Option<&'static str> {
    if raw == fm_platform_windows::mutations::FILE_ACCESS_DENIED {
        return Some(fm_settings::localization::tr("operation.permission.denied"));
    }
    let raw=raw.strip_prefix("request rejected before admission; no file mutation: ").unwrap_or(raw);
    if raw.starts_with("Move terminal verification failed: cross_move.")
        && raw.ends_with("; recovery receipts retained")
    {
        return Some(fm_settings::localization::tr("cross_move.history"));
    }
    if raw.starts_with("cross_move.") {
        return fm_settings::localization::lookup(fm_settings::localization::current(), raw);
    }
    let key=match raw {
        _ if raw.starts_with("Cross-volume MOVE disabled: entire legacy Redo") => "cross_move.history",
        _ if raw.starts_with("Cross-volume MOVE disabled: complete-tree ")
            || raw.starts_with("Cross-volume MOVE disabled until complete-tree ") => "cross_move.legacy",
        _ => return None,
    };
    Some(fm_settings::localization::tr(key))
}

// Older clients paused on this precise Shell diagnostic. Translate it for
// display only. Never treat a historical or unresolved error as a verified refusal.
pub(crate) fn unconfirmed_recycle_message(message: &str) -> Option<&'static str> {
    if message == fm_operations::coordinator::permission_history::RETRY_UNKNOWN {
        return Some(fm_settings::localization::tr("operation.permission.unconfirmed"));
    }
    let raw = message.strip_prefix("Shell aggregate outcome: ")?;
    let (code, _) = raw.split_once(
        "; Shell omitted the per-item receipt; frozen recovery observation retained: resolved=None, raw=None,"
    )?;
    // windows::core::Error can include a localized message before the HRESULT.
    // Parse only the aggregate status, never the file name or recovery details.
    let code = code.strip_suffix(')').and_then(|s| s.rsplit_once(" ("))
        .map_or(code, |(_, hr)| hr);
    Some(fm_settings::localization::tr(match code {
        "0x80004005" => "结果未确认，请先检查原位置和回收站。",
        "0x80270002" | "0x80270021" | "0x80270022" | "0x80070005" | "0x800702E4" => "operation.recycle.access_unconfirmed",
        "0x80270027" | "0x80070020" => "operation.recycle.in_use_unconfirmed",
        _ => return None,
    }))
}

pub(crate) fn file_failure(item:&fm_contracts::ItemReceipt) -> Option<&str> {
    use fm_contracts::ItemState;
    match &item.state {
        ItemState::Failed(_) if item.undoable && recycle_native_refusal(item)
            && matches!((&item.source, &item.destination), (Some(s), Some(d)) if s.id.volume != d.id.volume)
            => Some(fm_settings::localization::tr("cross_move.retained")),
        ItemState::Failed(message) => Some(cross_move_message(message)
            .or_else(||retained_message(item)).unwrap_or(message)),
        ItemState::OutcomeUnknown(message) => Some(unconfirmed_recycle_message(message).unwrap_or(message)),
        _ => None,
    }
}

pub(crate) fn retained_message(item: &fm_contracts::ItemReceipt) -> Option<&'static str> {
    let fm_contracts::ItemState::Failed(error) = &item.state else { return None };
    if item.source_removed || item.destination.is_some() { return None; }
    retained_key(error).map(fm_settings::localization::tr)
}

pub(crate) fn recycle_in_use(item: &fm_contracts::ItemReceipt) -> bool {
    !item.source_removed && item.destination.is_none() && !item.undoable
        && matches!(&item.state, fm_contracts::ItemState::Failed(e)
            if e == fm_platform_windows::mutations::RECYCLE_IN_USE)
}

pub(crate) fn recycle_native_refusal(item: &fm_contracts::ItemReceipt) -> bool {
    !item.source_removed && matches!(&item.state, fm_contracts::ItemState::Failed(error) if matches!(
        error.as_str(), fm_platform_windows::mutations::RECYCLE_UNAVAILABLE | fm_platform_windows::mutations::RECYCLE_ABORTED | fm_platform_windows::mutations::RECYCLE_FAILED
    ))
}

pub(crate) fn recycle_failure(
    item: &fm_contracts::ItemReceipt,
) -> Option<fm_application::operation_policy::RecycleFailure> {
    use fm_application::operation_policy::RecycleFailure;
    use fm_platform_windows::direct_recycle::{INSUFFICIENT_SPACE, OVER_CAPACITY};
    let fm_contracts::ItemState::Failed(error) = &item.state else { return None };
    if item.source_removed || item.destination.is_some() || item.undoable {
        return None;
    }
    match error.as_str() {
        OVER_CAPACITY => Some(RecycleFailure::TooLarge),
        INSUFFICIENT_SPACE => Some(RecycleFailure::InsufficientSpace),
        fm_platform_windows::mutations::RECYCLE_UNAVAILABLE => Some(RecycleFailure::Unavailable),
        fm_platform_windows::mutations::RECYCLE_REMOVABLE => Some(RecycleFailure::RemovableBin),
        _ => None,
    }
}

pub(crate) fn capacity_check(item: &fm_contracts::ItemReceipt) -> bool {
    use fm_application::operation_policy::RecycleFailure;
    matches!(recycle_failure(item), Some(RecycleFailure::TooLarge | RecycleFailure::InsufficientSpace))
}

pub(crate) fn permanent_delete_alternative(
    request: &fm_contracts::FileRequest,
    report: &fm_contracts::FileReport,
) -> Option<(fm_contracts::FileRequest, fm_application::operation_policy::RecycleFailure)> {
    use fm_application::operation_policy::RecycleFailure;
    use fm_contracts::{FileCommand, ItemState};
    if !matches!(request.command, FileCommand::Recycle)
        || !matches!(report.command, FileCommand::Recycle)
        || report.operation != request.captured.id
        || report.items.len() != request.captured.sources.len()
    {
        return None;
    }
    let mut reason = None;
    let mut retry = request.clone();
    retry.command = FileCommand::DeletePermanent;
    retry.captured.sources.clear();
    for (index, (item, captured)) in report.items.iter().zip(&request.captured.sources).enumerate() {
        if item.item != index || item.source.as_ref() != Some(captured)
            || matches!(item.state, ItemState::OutcomeUnknown(_) | ItemState::Cancelled)
            || matches!(item.state, ItemState::Complete) != item.source_removed
        {
            return None;
        }
        if let Some(failure) = recycle_failure(item) {
            if captured.id.volume == 0 || captured.id.object == 0 {
                return None;
            }
            reason = Some(match reason {
                Some(previous) if previous != failure => RecycleFailure::Unavailable,
                _ => failure,
            });
            retry.captured.sources.push(captured.clone());
        }
    }
    Some((retry, reason?))
}

pub(crate) fn recycle_cancelled_cleanly(report: &fm_contracts::FileReport) -> bool {
    use fm_contracts::{FileCommand, ItemState};
    matches!(report.command, FileCommand::Recycle)
        && report.items.iter().any(|item| matches!(item.state, ItemState::Cancelled))
        && report.items.iter().all(|item| match item.state {
            ItemState::Complete => item.source_removed,
            ItemState::Cancelled | ItemState::Skipped => !item.source_removed && item.destination.is_none(),
            _ => capacity_check(item),
        })
}

pub(crate) fn recycle_error_details(report: &fm_contracts::FileReport) -> Vec<String> {
    use fm_contracts::ItemState;
    if recycle_cancelled_cleanly(report) { return Vec::new(); }
    let mut details = Vec::new();
    let mut streams = 0usize;
    for item in &report.items {
        if recycle_native_refusal(item) {
            let message = fm_settings::localization::tr("operation.recycle.native_refusal").to_owned();
            if !details.contains(&message) && details.len() < 3 {
                details.push(message);
            }
            continue;
        }
        if let Some(message) = retained_message(item) {
            let message = message.to_owned();
            if !details.contains(&message) && details.len() < 3 {
                details.push(message);
            }
            continue;
        }
        let message = match &item.state {
            ItemState::Failed(error) if !item.source_removed && error == STREAM_REFUSAL => {
                streams += 1;
                continue;
            }
            ItemState::Failed(error) => error.as_str(),
            ItemState::OutcomeUnknown(error) => unconfirmed_recycle_message(error).unwrap_or(error),
            _ => continue,
        };
        if details.len() < 3 && !details.iter().any(|s| s == message) {
            details.push(message.to_owned());
        }
    }
    if streams > 0 {
        details.insert(0, fm_settings::localization::format(
            "{count} 项含 NTFS 附加数据，未移到回收站，原文件已保留",
            &[("count", streams.to_string())],
        ));
    }
    details.truncate(3);
    details
}

/// Only drop the second, raw copy of the exact ADS refusal when every
/// receipt containing that refusal proves retention; mixed or unknown
/// outcomes keep their untranslated diagnostic.
pub(crate) fn recycle_attention_is_localized(report:&fm_contracts::FileReport, notice:&str)->bool {
    use fm_contracts::{FileCommand,ItemState};
    if !matches!(report.command, FileCommand::Recycle) {
        return false;
    }
    if matches!(notice, fm_platform_windows::mutations::RECYCLE_UNAVAILABLE | fm_platform_windows::mutations::RECYCLE_ABORTED | fm_platform_windows::mutations::RECYCLE_FAILED) {
        return report.items.iter().any(recycle_native_refusal);
    }
    if unconfirmed_recycle_message(notice).is_some() {
        return report.items.iter().any(|i| matches!(&i.state, ItemState::OutcomeUnknown(e) if e == notice));
    }
    if notice != STREAM_REFUSAL && retained_key(notice).is_none() { return false; }
    let mut has_proven_retained=false;
    for item in &report.items {
        match &item.state {
            ItemState::Failed(error) if error==notice && !item.source_removed && item.destination.is_none() => {
                has_proven_retained=true;
            }
            ItemState::Failed(error) | ItemState::OutcomeUnknown(error) if error==notice => {
                return false;
            }
            _=>{}
        }
    }
    has_proven_retained
}

#[cfg(test)]
mod recycle_feedback_tests {
    use super::*;
    use fm_contracts::{FileCommand, FileReport, ItemReceipt, ItemState};
    fn item(state:ItemState,source_removed:bool)->ItemReceipt {
        ItemReceipt { item:0, source:None, destination:None, state, source_removed, undoable:false }
    }
    fn report(items:Vec<ItemReceipt>)->FileReport {
        FileReport { operation:1, command:FileCommand::Recycle, items, undo_depth:0, changed:vec![] }
    }
    #[test]
    fn recycle_access_oversized_selections_are_localized_before_dispatch() {
        use fm_settings::localization::{Language, format_at, lookup, tr};
        let limit = fm_contracts::DIRECTORY_OPERATION_LIMIT;
        let key = "operation.recycle.selection_limit";
        for language in Language::ALL {
            assert!(lookup(language, "operation.recycle.path_limit").is_some());
            assert!(lookup(language, key).is_some());
            let rendered = format_at(language, key, &[("limit", limit.to_string())]);
            assert!(rendered.contains(&limit.to_string()) && !rendered.contains("{limit}"));
        }
        let error = format!("operation limit {limit}; no partial execution");
        assert!(recycle_capture_error(format!("{} selected; {error}", limit + 1)).contains(&limit.to_string()));
        assert_eq!(recycle_capture_error(format!("{} selected; {error}", limit + 1)), recycle_capture_error(error.clone()));
        assert_eq!(recycle_capture_error("captured sources exceed bounded message; no partial execution".into()),
            tr("operation.recycle.path_limit"));
        for raw in [format!("1 selected; {error}"), format!("1025 selected; {error} (other)")] {
            assert_eq!(recycle_capture_error(raw.clone()), raw);
        }
    }

    #[test]
    fn recycle_access_history_limit_is_not_a_full_bin_or_permission_request() {
        use fm_settings::localization::{Language, lookup, tr};
        let key = "operation.recycle.history_capacity";
        for language in Language::ALL {
            assert!(lookup(language, key).is_some_and(|text| !text.is_empty()));
        }
        for error in [
            RECYCLE_HISTORY_REFUSAL,
            "complete Recycle/Undo recovery reservation exhausted; no recycling",
            "complete Recycle/Undo independent recovery reservation unavailable; no recycling",
        ] {
            let failed = item(ItemState::Failed(error.into()), false);
            let mut items = vec![item(ItemState::Complete, true); 18];
            items.resize(72, failed.clone());
            let partial = report(items);
            assert_eq!(recycle_error_details(&partial), [tr(key)]);
            assert_eq!(file_failure(&failed), Some(tr(key)));
            assert!(recycle_attention_is_localized(&partial, error));
            assert!(!capacity_check(&failed) && recycle_failure(&failed).is_none());
            assert!(retained_message(&item(ItemState::OutcomeUnknown(error.into()), false)).is_none());
            assert!(retained_message(&item(ItemState::Failed(error.into()), true)).is_none());
        }
    }

    #[test]
    fn recycle_access_sharing_is_localized_without_reclassifying_an_old_unknown_outcome() {
        use fm_platform_windows::mutations::RECYCLE_IN_USE;
        use fm_settings::localization::{Language, lookup, tr};
        for lang in Language::ALL {
            for key in ["文件正被占用", "operation.recycle.in_use_unconfirmed", "lock.recycle.title",
                "lock.recycle.question", "lock.recycle.release", "lock.recycle.retry", "lock.recycle.unavailable", "lock.recycle.released",
                "文件或文件夹被占用。请关闭正在使用它的程序后重试。", "取消"]
            {
                assert!(lookup(lang, key).is_some(), "{lang:?} {key}");
            }
        }
        let verified = item(ItemState::Failed(RECYCLE_IN_USE.into()), false);
        assert_eq!(file_failure(&verified), Some(tr("文件正被占用")));
        assert!(!recycle_native_refusal(&verified) && recycle_failure(&verified).is_none());
        for code in ["0x80270027", "0x80070020"] {
            let stale = format!("Shell aggregate outcome: {code}; Shell omitted the per-item receipt; frozen recovery observation retained: resolved=None, raw=None, intended=old.jar; no retry");
            let unknown = item(ItemState::OutcomeUnknown(stale.clone()), false);
            assert!(!recycle_in_use(&unknown));
            assert_eq!(file_failure(&unknown), Some(tr("operation.recycle.in_use_unconfirmed")));
            let r = report(vec![verified.clone(), unknown]);
            assert_eq!(recycle_error_details(&r), [tr("文件正被占用"), tr("operation.recycle.in_use_unconfirmed")]);
            assert!(recycle_attention_is_localized(&r, RECYCLE_IN_USE));
            assert!(recycle_attention_is_localized(&r, &stale));
            assert!(!recycle_attention_is_localized(&r, code));
            assert!(unconfirmed_recycle_message(&stale.replace(code, "0x80270028")).is_none());
        }
    }

    #[test]
    fn recycle_access_unspecified_never_offers_retry_or_promotes_old_unknown_outcomes() {
        use fm_platform_windows::mutations::RECYCLE_FAILED;
        use fm_settings::localization::{Language, lookup, tr};
        for lang in Language::ALL {
            for key in ["operation.recycle.native_refusal", "结果未确认，请先检查原位置和回收站。"] {
                assert!(lookup(lang, key).is_some(), "{lang:?} {key}");
            }
        }
        let retained = item(ItemState::Failed(RECYCLE_FAILED.into()), false);
        assert!(recycle_native_refusal(&retained));
        assert!(recycle_failure(&retained).is_none());
        assert!(!recycle_in_use(&retained));
        assert_eq!(file_failure(&retained), Some(tr("operation.recycle.native_refusal")));
        let stale = r#"Shell aggregate outcome: 未指定的错误 (0x80004005); Shell omitted the per-item receipt; frozen recovery observation retained: resolved=None, raw=None, intended="H:\\Recordings"; no retry"#;
        let unknown = item(ItemState::OutcomeUnknown(stale.into()), false);
        assert_eq!(file_failure(&unknown), Some(tr("结果未确认，请先检查原位置和回收站。")));
        assert!(!recycle_native_refusal(&unknown));
        assert!(retained_message(&unknown).is_none());
        let r = report(vec![retained, unknown]);
        assert!(recycle_attention_is_localized(&r, stale));
        assert!(recycle_attention_is_localized(&r, RECYCLE_FAILED));
        assert!(unconfirmed_recycle_message("H:/name (0x80004005)").is_none());
    }

    #[test]
    fn recycle_access_verified_and_unresolved_have_separate_messages() {
        use fm_platform_windows::mutations::RECYCLE_ACCESS_DENIED;
        use fm_settings::localization::{Language, lookup, tr};
        for lang in Language::ALL {
            for key in ["operation.recycle.access_denied", "operation.recycle.access_unconfirmed",
                "operation.recycle.retry_unconfirmed", "以管理员权限重试", "已取消管理员授权"]
            {
                assert!(lookup(lang, key).is_some(), "{lang:?} {key}");
            }
        }
        let verified = item(ItemState::Failed(RECYCLE_ACCESS_DENIED.into()), false);
        let stale = r#"Shell aggregate outcome: 0x80270021; Shell omitted the per-item receipt; frozen recovery observation retained: resolved=None, raw=None, intended="C:\\file"; no retry"#;
        let unknown = item(ItemState::OutcomeUnknown(stale.into()), false);
        let uncertain = tr("operation.recycle.access_unconfirmed");
        let retained = tr("operation.recycle.access_denied");
        assert_ne!(retained, uncertain);
        assert_eq!(file_failure(&verified), Some(retained));
        assert_eq!(file_failure(&unknown), Some(uncertain));
        assert!(retained_message(&unknown).is_none());
        assert!(recycle_failure(&verified).is_none());
        let r = report(vec![verified.clone(), verified, unknown]);
        assert_eq!(recycle_error_details(&r), [retained, uncertain]);
        assert!(recycle_attention_is_localized(&r, RECYCLE_ACCESS_DENIED));
        assert!(recycle_attention_is_localized(&r, stale));
        assert!(!recycle_attention_is_localized(&r, "0x80270021"));
    }
    #[test]
    fn queued_capture_is_a_prepared_label_not_a_notice_or_receipt() {
        let message=fm_settings::localization::tr("正在核对选择，尚未移到回收站");
        let result=feedback(message,None,false,true,"old");
        assert_eq!(result.kind,Kind::Prepared);
        assert!(result.details.is_none());
    }
    #[test]
    fn old_tree_limit_is_localized_only_for_retained_items() {
        let failed = item(ItemState::Failed(TREE_LIMIT.into()), false);
        let message = retained_message(&failed).unwrap();
        assert!(message.contains("65,536"));
        let report = report(vec![failed]);
        assert_eq!(recycle_error_details(&report), vec![message]);
        assert!(recycle_attention_is_localized(&report, TREE_LIMIT));
        assert!(retained_message(&item(ItemState::Failed(TREE_LIMIT.into()), true)).is_none());
        assert!(retained_message(&item(ItemState::OutcomeUnknown(TREE_LIMIT.into()), false)).is_none());
    }
    #[test]
    fn oversized_recycle_has_localized_retention_and_confirmation_messages() {
        use fm_platform_windows::direct_recycle::OVER_CAPACITY;
        use fm_settings::localization::{Language, lookup};
        for lang in Language::ALL {
            for key in [
                "operation.recycle.too_large", "operation.recycle.checking", "operation.recycle.verifying",
                "operation.recycle.no_space", "operation.recycle.confirm_one", "operation.recycle.confirm_many",
                "operation.recycle.too_large_warning", "operation.recycle.space_warning",
            ] {
                assert!(lookup(lang, key).is_some(), "{lang:?} {key}");
            }
        }
        let failed = item(ItemState::Failed(OVER_CAPACITY.into()), false);
        assert!(!recycle_native_refusal(&failed));
        let detail = retained_message(&failed).unwrap();
        assert_eq!(detail, fm_settings::localization::tr("operation.recycle.too_large"));
        let report = report(vec![failed]);
        assert_eq!(recycle_error_details(&report), vec![detail]);
        assert!(recycle_attention_is_localized(&report, OVER_CAPACITY));
        assert!(retained_message(&item(ItemState::Failed(OVER_CAPACITY.into()), true)).is_none());
        assert!(retained_message(&item(ItemState::OutcomeUnknown(OVER_CAPACITY.into()), false)).is_none());
    }
    #[test]
    fn permanent_alternative_only_lists_the_failed_captured_items() {
        use fm_application::operation_policy::RecycleFailure;
        use fm_contracts::{CommandOrigin, FileId, FileRequest, LocatedFile, OperationIntent, OperationKind};
        use fm_platform_windows::direct_recycle::{INSUFFICIENT_SPACE, OVER_CAPACITY};
        let source = |object| LocatedFile {
            id: FileId { volume: 1, object }, path: format!("C:/fixture/{object}").into(),
        };
        let request = FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA,
            captured: OperationIntent {
                id: 1, origin: CommandOrigin::Keyboard, kind: OperationKind::Copy,
                sources: vec![source(1), source(2), source(3)], target: source(4),
            },
            command: FileCommand::Recycle,
        };
        let mut result = report(vec![
            item(ItemState::Complete, true),
            item(ItemState::Failed(OVER_CAPACITY.into()), false),
            item(ItemState::Failed("access denied".into()), false),
        ]);
        for (i, row) in result.items.iter_mut().enumerate() {
            row.item = i;
            row.source = Some(request.captured.sources[i].clone());
        }
        let alternative = |r: &FileReport| permanent_delete_alternative(&request, r);
        let (retry, failure) = alternative(&result).unwrap();
        assert!(matches!(retry.command, FileCommand::DeletePermanent));
        assert_eq!(retry.captured.sources, [source(2)]);
        assert_eq!(failure, RecycleFailure::TooLarge);
        result.items[1].state = ItemState::Failed(INSUFFICIENT_SPACE.into());
        assert_eq!(alternative(&result).unwrap().1, RecycleFailure::InsufficientSpace);
        result.items[2].state = ItemState::Failed(OVER_CAPACITY.into());
        let (retry, failure) = alternative(&result).unwrap();
        assert_eq!(retry.captured.sources, [source(2), source(3)]);
        assert_eq!(failure, RecycleFailure::Unavailable);
        result.items[2].state = ItemState::Cancelled;
        assert!(alternative(&result).is_none());
        assert!(recycle_cancelled_cleanly(&result));
        assert!(recycle_error_details(&result).is_empty());
        result.items[2].state = ItemState::OutcomeUnknown(OVER_CAPACITY.into());
        assert!(alternative(&result).is_none());
        assert!(!recycle_cancelled_cleanly(&result));
        let removable = fm_platform_windows::mutations::RECYCLE_REMOVABLE;
        result.items[2].state = ItemState::Failed(removable.into());
        assert_eq!(alternative(&result).unwrap().1, RecycleFailure::Unavailable);
        assert_eq!(alternative(&result).unwrap().0.captured.sources, [source(2), source(3)]);
        result.items[1].state = ItemState::Failed("unrelated failure".into());
        let (retry, reason) = alternative(&result).unwrap();
        assert_eq!(reason, RecycleFailure::RemovableBin);
        assert_eq!(retry.captured.sources, [source(3)]);
        assert!(recycle_attention_is_localized(&result, removable));
        assert_eq!(file_failure(&result.items[2]), Some(fm_settings::localization::tr("operation.recycle.removable_retained")));
        assert!(!recycle_in_use(&result.items[2]));
        result.items[2].destination = Some(source(7));
        assert!(alternative(&result).is_none());
        result.items[2].destination = None;
        result.items[2].undoable = true;
        assert!(alternative(&result).is_none());
        result.items[2].undoable = false;
        result.items[1].state = ItemState::Failed(INSUFFICIENT_SPACE.into());
        let generic = fm_platform_windows::mutations::RECYCLE_FAILED;
        result.items[2].state = ItemState::Failed(generic.into());
        assert!(recycle_native_refusal(&result.items[2]));
        assert!(!recycle_in_use(&result.items[2]));
        assert!(recycle_failure(&result.items[2]).is_none());
        assert_eq!(alternative(&result).unwrap().0.captured.sources, [source(2)]);
        result.items[2].state = ItemState::Failed(fm_platform_windows::mutations::RECYCLE_ABORTED.into());
        result.items[1].destination = Some(source(5));
        assert!(alternative(&result).is_none());
        result.items[1].destination = None;
        result.items[1].source.as_mut().unwrap().id.object += 1;
        assert!(alternative(&result).is_none());
        result.items[1].source = Some(source(2));
        result.operation += 1;
        assert!(alternative(&result).is_none());
    }
    #[test]
    fn stream_failure_collapses_noisy_native_repetitions() {
        let value=report((0..3).map(|_|item(ItemState::Failed(STREAM_REFUSAL.into()),false)).collect());
        let details=recycle_error_details(&value);
        assert_eq!(details.len(),1);
        assert!(details[0].contains('3'));
        assert!(!details[0].contains(STREAM_REFUSAL));
    }
    #[test]
    fn only_proven_duplicate_ads_attention_is_suppressed() {
        let retained=||item(ItemState::Failed(STREAM_REFUSAL.into()),false);
        let proven=report(vec![retained(),retained()]);
        assert!(recycle_attention_is_localized(&proven,STREAM_REFUSAL));
        assert!(!recycle_attention_is_localized(&proven,"unrelated attention"));
        let mixed=report(vec![retained(),item(ItemState::OutcomeUnknown(STREAM_REFUSAL.into()),false)]);
        assert!(!recycle_attention_is_localized(&mixed,STREAM_REFUSAL));
        let removed=report(vec![retained(),item(ItemState::Failed(STREAM_REFUSAL.into()),true)]);
        assert!(!recycle_attention_is_localized(&removed,STREAM_REFUSAL));
        let unknown=report(vec![item(ItemState::OutcomeUnknown(STREAM_REFUSAL.into()),false)]);
        assert!(!recycle_attention_is_localized(&unknown,STREAM_REFUSAL));
        assert!(!recycle_attention_is_localized(&report(vec![]),STREAM_REFUSAL));
    }
    #[test]
    fn partial_and_uncertain_outcomes_never_count_as_retained_ads() {
        let value=report(vec![item(ItemState::Complete,true),
            item(ItemState::OutcomeUnknown(STREAM_REFUSAL.into()),false),
            item(ItemState::Failed(STREAM_REFUSAL.into()),true),
            item(ItemState::Failed("another error".into()),false)]);
        let details=recycle_error_details(&value);
        assert_eq!(details,vec![STREAM_REFUSAL.to_owned(),"another error".to_owned()]);
    }
}
