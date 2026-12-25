//! Pure presentation of explicit measurements. A failed/unfinished zero is unknown.
use fm_application::folder_sizes::{Failure, FailureKind, Measurement, Status};
use fm_settings::localization::tr;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DirectTarget { Current, Primary, Selected }
pub(super) fn direct_target(selected: usize, folders: usize, primary_folder: bool) -> DirectTarget {
    if selected == 1 && primary_folder { DirectTarget::Primary }
    else if selected > 1 && folders == selected { DirectTarget::Selected }
    else { DirectTarget::Current }
}

/// Manual work may requeue only for the same exact root and still-current intent.
/// `Some(true)` is presentation-only: sort/tree ticket refresh must not consume
/// the bounded retry budget reserved for real content churn.
pub(super) fn manual_rebind_kind(previous:fm_application::folder_sizes::Binding,
    next:Option<fm_application::folder_sizes::Binding>, expected:Option<&fm_contracts::LocatedFile>,
    current:&fm_contracts::LocatedFile,intent_current:bool)->Option<bool> {
    if !intent_current || expected!=Some(current) {return None;}
    if next.is_some_and(|n|n.ticket.session!=previous.ticket.session || n.ticket.lane!=previous.ticket.lane
        || n.ticket.generation<previous.ticket.generation) {return None;}
    Some(next.is_some_and(|n|n.revision==previous.revision && n.ticket.generation>=previous.ticket.generation))
}

// Keep diagnostics intact in logs. Localize the app-owned part of each
// failure at display time, never a path or the OS's native-language text.
fn reason(error: &Failure) -> String {
    use fm_settings::localization::{current, format, lookup};
    match (error.kind, error.os_code) {
        (FailureKind::NativeIo, Some(5)) => tr("Windows 拒绝访问（错误 5）").to_owned(),
        (FailureKind::NativeIo, Some(32)) => tr("Windows 共享冲突（错误 32）").to_owned(),
        (FailureKind::NativeIo, Some(code)) =>
            format("Windows 读取失败（错误 {code}）", &[("code", code.to_string())]),
        (FailureKind::NativeIo, None) => tr("读取失败").to_owned(),
        (FailureKind::Product, _) => {
            lookup(current(), &error.message).unwrap_or(tr("未完成")).to_owned()
        }
    }
}

pub(super) fn failure(error: &Failure) -> String {
    let mut text = format!("{} · {}", reason(error), tr(error.stage.label()));
    if let Some(path) = &error.path { text.push_str(" · "); text.push_str(&path.to_string_lossy()); }
    text
}

pub(super) fn measurement(value: &Measurement, format: impl Fn(u64) -> String) -> String {
    match &value.status {
        Status::Complete => format(value.bytes),
        Status::Partial if value.bytes > 0 => fm_settings::localization::format("已知 {}（未完整）", &[("0", (format(value.bytes)).to_string())]),
        Status::Partial => tr("大小未知（未完整）").into(),
        Status::Cancelled => tr("已取消统计").into(),
        Status::Failed(error) => fm_settings::localization::format("统计失败 · {error}", &[("error", failure(error))]),
    }
}

/// Numeric columns never turn an unfinished subtotal into a complete size.
pub(super) fn cell(value: Option<&Measurement>, format: impl Fn(u64)->String) -> String {
    match value.map(|m|(&m.status,m.bytes)) {
        Some((Status::Complete,bytes))=>format(bytes),
        Some((Status::Partial,bytes)) if bytes>0=>format!("{} · {}",tr("部分"),format(bytes)),
        Some((Status::Partial,_))=>tr("未完成").into(),
        Some((Status::Failed(_),_))=>tr("失败").into(),
        Some((Status::Cancelled,_))=>tr("已取消").into(),
        None=>"—".into(),
    }
}
// The footer has one short line. Counts, paths and stages remain available
// in the history tooltip and details panel.
pub(super) fn compact(values: &[Measurement], format: impl Fn(u64) -> String) -> String {
    match values {
        [] => tr("未统计").into(),
        [value] => match &value.status {
            Status::Failed(error) if error.kind == FailureKind::NativeIo => reason(error),
            Status::Failed(_) => tr("统计失败").into(),
            Status::Partial => tr("大小未完整统计").into(),
            _ => measurement(value, format),
        },
        _ if values.iter().all(|v| v.status == Status::Complete) => tr("统计完成").into(),
        _ => tr("大小未完整统计").into(),
    }
}
pub(super) fn summary(values: &[Measurement], format: impl Fn(u64) -> String) -> String {
    if values.is_empty() { return tr("未统计").into(); }
    let complete = values.iter().filter(|v| v.status == Status::Complete).count();
    let partial = values.iter().filter(|v| v.status == Status::Partial).count();
    let cancelled = values.iter().filter(|v| v.status == Status::Cancelled).count();
    let failed = values.len() - complete - partial - cancelled;
    let bytes = values.iter().filter_map(Measurement::known_bytes).map(u128::from).sum::<u128>();
    let mut parts = Vec::new();
    if complete == values.len() || bytes > 0 {
        let prefix = if complete == values.len() { tr("统计完成") } else { tr("已知部分") };
        parts.push(if bytes <= u64::MAX as u128 { format!("{prefix}：{}", format(bytes as u64)) }
            else { format!("{prefix}：{bytes} B") });
    } else { parts.push(tr("大小未知").into()); }
    parts.push(fm_settings::localization::format("完成 {complete}；未完整 {partial}；失败 {failed}；已取消 {cancelled}", &[("complete", complete.to_string()), ("partial", partial.to_string()), ("failed", failed.to_string()), ("cancelled", cancelled.to_string())]));
    let skipped = values.iter().map(|v| v.skipped_links as u128).sum::<u128>();
    if skipped > 0 { parts.push(fm_settings::localization::format("已跳过 {skipped} 个链接", &[("skipped", skipped.to_string())])); }
    if let Some(problem) = values.iter().find_map(|value| match &value.status {
        Status::Failed(error) => Some(error), _ => value.problems.first(),
    }) { parts.push(failure(problem)); }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::folder_sizes::Stage;
    use fm_contracts::{FileId, LocatedFile};
    fn measured(status: Status, bytes: u64) -> Measurement {
        Measurement { directory: LocatedFile { path: r"C:\owned\folder".into(),
            id: FileId { volume: 1, object: 2 } }, bytes, files: u64::from(bytes > 0),
            directories: 1, skipped_links: 0, issues: 0, problems: Vec::new(), status }
    }
    fn size(bytes: u64) -> String { format!("{bytes} B") }
    #[test]
    fn manual_requeue_requires_exact_root_identity_current_intent_and_nonobsolete_view() {
        use fm_contracts::{Lane,Ticket};
        use fm_application::folder_sizes::Binding;
        let old=Binding{ticket:Ticket{session:1,lane:Lane::Directory,generation:1},revision:7};
        let mut next=old;next.ticket.generation+=1;
        let root=measured(Status::Complete,1).directory;
        assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&root,true),Some(true));
        next.revision+=1;assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&root,true),Some(false));
        assert_eq!(manual_rebind_kind(old,None,Some(&root),&root,true),Some(false));
        assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&root,false),None);
        let mut other=root.clone();other.id.object+=1;
        assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&other,true),None);
        other=root.clone();other.path="C:/owned/elsewhere".into();
        assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&other,true),None);
        next.ticket.session+=1;assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&root,true),None);
        next=old;next.ticket.generation=0;assert_eq!(manual_rebind_kind(old,Some(next),Some(&root),&root,true),None);
    }
    #[test]
    fn numeric_cell_distinguishes_complete_partial_failed_cancelled_and_unknown() {
        assert_eq!(cell(None,size),"—");
        assert_eq!(cell(Some(&measured(Status::Complete,7)),size),"7 B");
        assert_eq!(cell(Some(&measured(Status::Complete,0)),size),"0 B");
        assert_eq!(cell(Some(&measured(Status::Partial,7)),size),format!("{} · 7 B",tr("部分")));
        assert_eq!(cell(Some(&measured(Status::Partial,0)),size),tr("未完成"));
        assert_eq!(cell(Some(&measured(Status::Cancelled,7)),size),tr("已取消"));
        assert_eq!(cell(Some(&measured(Status::Failed(Failure::product(Stage::Request,None,"fixture")),7)),size),tr("失败"));
    }
    #[test]
    fn main_click_routes_selected_folders_or_the_current_directory() {
        assert_eq!(direct_target(0, 0, false), DirectTarget::Current);
        assert_eq!(direct_target(1, 1, true), DirectTarget::Primary);
        assert_eq!(direct_target(4, 4, true), DirectTarget::Selected);
        assert_eq!(direct_target(4, 1, true), DirectTarget::Current);
        assert_eq!(direct_target(1, 0, false), DirectTarget::Current);
    }
    #[test]
    fn default_size_column_uses_compact_progress_labels() {
        use fm_settings::localization::{Language, lookup};
        // The default cell fits four full-width characters at normal UI scale.
        for lang in Language::ALL {
            for key in ["folder_size.cell.reading", "排队中", "失败"] {
                let label = lookup(lang, key).unwrap();
                let units: usize = label.chars().map(|ch| if ch.is_ascii() { 1 } else { 2 }).sum();
                assert!((1..=8).contains(&units), "{lang:?} {key}: {label}");
            }
        }
    }
    #[test]
    fn folder_size_messages_cover_all_languages_and_preserve_paths() {
        use fm_settings::localization::{Language, lookup, format_at};
        let path = r"C:\owned\测试 {code}\42";
        for lang in Language::ALL {
            for stage in [Stage::Request, Stage::Session, Stage::Queue, Stage::Worker,
                Stage::DirectoryLease, Stage::Identity, Stage::Inspect, Stage::Enumerate,
                Stage::EntryBudget, Stage::TimeBudget, Stage::DepthBudget, Stage::ByteOverflow, Stage::Response]
            {
                assert!(lookup(lang, stage.label()).is_some());
            }
            for key in ["排队中", "folder_size.cell.reading", "失败", "正在等待文件操作完成", "正在统计 {name}",
                "Windows 读取失败（错误 {code}）", "Windows 拒绝访问（错误 5）", "Windows 共享冲突（错误 32）",
                "约 {secs} 秒后自动重试，也可立即手动重试", "已保留上次结果，请手动重试", "上次结果仅供参考，正在等待重新统计"]
            {
                assert!(lookup(lang, key).is_some(), "{lang:?} {key}");
            }
            assert!(format_at(lang, "正在统计 {name}", &[("name", path.to_owned())]).contains(path));
        }
        let error = Failure::native(Stage::Enumerate, Some(path.as_ref()), std::io::Error::from_raw_os_error(123));
        let text = failure(&error);
        assert!(text.contains("123") && text.contains(path));
        let values = [measured(Status::Failed(error), 0)];
        let label = compact(&values, size);
        assert!(label.contains("123") && !label.contains(path));
        assert!(summary(&values, size).contains(path));
        assert_eq!(compact(&[measured(Status::Complete, 42)], size), "42 B");
        assert_eq!(compact(&[measured(Status::Partial, 42)], size), tr("大小未完整统计"));
    }
    #[test]
    fn completed_empty_directory_is_the_only_unqualified_zero() {
        let value = measured(Status::Complete, 0);
        assert_eq!(measurement(&value, size), "0 B");
        assert!(summary(&[value], size).contains("统计完成：0 B"));
    }
    #[test]
    fn partial_zero_cancelled_and_all_failed_do_not_claim_zero() {
        for status in [Status::Partial, Status::Cancelled,
            Status::Failed(Failure::product(Stage::Identity, None, "changed"))] {
            let value = measured(status, 0);
            assert!(!measurement(&value, size).contains("0 B"));
            assert!(!summary(&[value], size).contains("0 B"));
        }
    }
    #[test]
    fn mixed_results_report_a_known_subtotal_and_failure_details() {
        let failure = Failure::native(Stage::Enumerate, Some(std::path::Path::new(r"C:\owned\denied")),
            std::io::Error::from_raw_os_error(5));
        let values = [measured(Status::Complete, 12), measured(Status::Partial, 8),
            measured(Status::Failed(failure), 0)];
        let text = summary(&values, size);
        assert!(text.contains("已知部分：20 B"));
        assert!(text.contains("未完整 1；失败 1"));
        assert!(text.contains("错误 5"));
        assert!(text.contains(r"C:\owned\denied"));
    }
    #[test]
    fn a_completed_empty_folder_does_not_turn_an_unknown_batch_into_zero() {
        let text = summary(&[measured(Status::Complete, 0), measured(Status::Partial, 0)], size);
        assert!(text.starts_with("大小未知"));assert!(!text.contains("0 B"));
    }
    #[test]
    fn partial_positive_is_explicit_and_sums_never_wrap() {
        assert_eq!(measurement(&measured(Status::Partial, 7), size), "已知 7 B（未完整）");
        let text = summary(&[measured(Status::Complete, u64::MAX), measured(Status::Complete, 1)], size);
        assert!(text.contains("18446744073709551616 B"));
    }
}

/// An old measurement must not masquerade as feedback from another folder,
/// a replaced request in the same tab, or a newly completed file operation.
pub(super) struct NoticeOwner {
    session: u64,
    ticket: Option<fm_contracts::Ticket>,
    path: std::path::PathBuf,
    operation: Option<u64>,
    language: fm_settings::localization::Language,
}
impl NoticeOwner {
    fn operation(hub: &crate::OperationHub) -> Option<u64> {
        hub.history.as_ref()?.recent.last().map(|item| item.report.operation)
    }
    pub(super) fn new(tab: &crate::Tab, hub: &crate::OperationHub) -> Self {
        Self {
            session: tab.session.id,
            ticket: tab.directory_ticket,
            path: tab.session.directory.clone(),
            operation: Self::operation(hub),
            language: fm_settings::localization::current(),
        }
    }
    pub(super) fn matches(&self, tab: &crate::Tab, hub: &crate::OperationHub) -> bool {
        self.accepts(tab.session.id, tab.directory_ticket, &tab.session.directory,
            Self::operation(hub), fm_settings::localization::current())
    }
    fn accepts(&self, session: u64, ticket: Option<fm_contracts::Ticket>, path: &std::path::Path,
               operation: Option<u64>, language: fm_settings::localization::Language) -> bool {
        self.session == session && self.ticket == ticket && self.path == path
            && self.operation == operation && self.language == language
    }
}

#[test]
fn folder_notice_tracks_the_original_tab_query_and_last_operation() {
    use fm_contracts::{Lane, Ticket};
    let ticket = Ticket { session: 1, lane: Lane::Directory, generation: 5 };
    let lang = fm_settings::localization::current();
    let owner = NoticeOwner {
        session: 1, ticket: Some(ticket), path: "folder".into(), operation: Some(13), language: lang,
    };
    let same = |session, token, name: &str, op| owner.accepts(session, token, name.as_ref(), Some(op), lang);
    assert!(same(1, Some(ticket), "folder", 13));
    assert!(!same(2, Some(ticket), "folder", 13));
    assert!(!same(1, Some(ticket), "empty", 13));
    assert!(!same(1, Some(Ticket { generation: 6, ..ticket }), "folder", 13));
    assert!(!same(1, None, "folder", 13));
    assert!(!same(1, Some(ticket), "folder", 14));
}
