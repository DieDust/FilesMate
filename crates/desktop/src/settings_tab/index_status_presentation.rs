//! Presentation only: never changes source state or enables backend actions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StateKind { Unknown, Loading, Complete, Empty, Partial, Failed, Cancelled }
pub(super) struct Copy { pub title: &'static str, pub next: &'static str }
// Versioned backend phase only; never infer a phase from free-form English diagnostics.
pub(super) fn phase(reason: &str) -> Option<(&str, &str)> {
    let (_, tail) = reason.split_once("[filesmate-phase:v1:")?;
    let (code, tail) = tail.split_once(']')?;
    if !matches!(code, "dirty"|"stopped"|"paused"|"suspended"|"resuming"|"parked"|"scan"|"requested"|"idle") { return None; }
    let (text, _) = tail.split_once("[/filesmate-phase]")?;
    if text.is_empty() || text.len() > 2048 || text.chars().any(char::is_control) || text.contains("[filesmate-phase:") { return None; }
    Some((code, text))
}
pub(super) fn present(kind: StateKind, paused: bool, pending: bool, state_reason: &str, root_reason: &str) -> Copy {
    if let Some((code,_)) = phase(root_reason) {
        let copy = match code {
            "dirty" => Some(Copy { title: "需要重建", next: "请核对下面的后台阶段，再确认“重建选中索引”；源文件不会删除。" }),
            "stopped" => Some(Copy { title: "后台已停止", next: "请展开诊断核对原因，并刷新状态后选择可用的恢复操作。" }),
            "suspended" => Some(Copy { title: "等待自动重试", next: "后台正在退避等待，之后会重新校验并完整扫描；当前不是正在构建，也不是用户手动暂停。" }),
            "resuming" => Some(Copy { title: "正在恢复校验", next: "后台正在校验来源和存储身份，尚不能据此判断实际扫描进度。" }),
            "parked" => Some(Copy { title: "资源已释放，等待恢复", next: "请查看后台阶段，等待重新准入或使用可用的恢复操作。" }),
            _ => None,
        };
        if let Some(copy) = copy { return copy; }
    }
    let rebuild = state_reason.contains("NeedExplicitRebuild") || root_reason.contains("NeedExplicitRebuild");
    if rebuild && matches!(kind, StateKind::Failed | StateKind::Partial | StateKind::Cancelled) {
        return Copy { title: "需要重建", next: "现有索引无法继续使用。选中此位置后查看并确认“重建选中索引”；不会删除源文件。" };
    }
    let reason = format!("{state_reason}; {root_reason}").to_ascii_lowercase();
    if paused && (reason.contains("storage is released") || reason.trim_end().ends_with("; released") || reason.contains("released=true")) {
        return Copy { title: "资源已释放，等待恢复", next: "后台资源已释放，当前无法确认处理进度。可按可用的“恢复构建”操作重新开始；详细原因保留在诊断中。" };
    }
    if paused && (reason.contains("release requested") || reason.contains("releasing")) {
        return Copy { title: "正在释放资源", next: "请等待释放结束后刷新状态，再按可用操作恢复；这不表示用户手动暂停。" };
    }
    if paused { return Copy { title: "已暂停 / 等待恢复", next: "后台报告暂停或资源释放状态，原因尚需核对。可按可用的“恢复构建”操作处理；不会判断为用户手动暂停。" }; }
    match kind {
        StateKind::Cancelled => Copy { title: "构建已中断", next: "尚未确认中断原因。请先刷新状态并展开诊断，再按可用操作恢复或重建。" },
        StateKind::Failed => Copy { title: "索引暂不可用", next: "本次构建或读取未完成。请展开诊断查看原因，先刷新状态；不要删除源文件。" },
        StateKind::Partial => Copy { title: "部分结果可用", next: "索引尚不完整，搜索可能漏项。请查看诊断原因及当前可用的恢复操作。" },
        StateKind::Loading => Copy { title: "正在处理", next: "当前处理进度未知，可能处于请求、准备或维护阶段。已发布记录不是实时扫描数。" },
        StateKind::Unknown if pending => Copy { title: "等待处理 / 状态待刷新", next: "后台尚未确认可用索引，请稍候并刷新状态。" },
        StateKind::Unknown => Copy { title: "尚未确认可用", next: "请刷新状态，核对后台是否已打开此位置。" },
        StateKind::Complete if pending => Copy { title: "已有索引，仍有待处理任务", next: "已提交记录可用；后台仍有请求或维护任务，实际扫描进度未知。" },
        StateKind::Empty if pending => Copy { title: "等待更新", next: "当前没有已登记记录，但任务尚未结束。" },
        StateKind::Complete => Copy { title: "索引可用", next: "当前已提交的索引可用于搜索。" },
        StateKind::Empty => Copy { title: "暂无已登记记录", next: "当前索引没有条目；请核对范围和排除规则。" },
    }
}
pub(super) fn diagnostic(state_reason: &str, root_reason: &str) -> String {
    match (state_reason.is_empty(), root_reason.is_empty(), state_reason == root_reason) {
        (true, true, _) => fm_settings::localization::tr("后台未提供额外原因。").into(),
        (false, _, true) | (false, true, _) => state_reason.into(),
        (true, false, _) => root_reason.into(),
        _ => fm_settings::localization::format("状态原因：\n{state_reason}\n\n后台说明：\n{root_reason}", &[("state_reason", state_reason.to_string()), ("root_reason", root_reason.to_string())]),
    }
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn versioned_phase_ignores_technical_suffix() {let r="opaque; [filesmate-phase:v1:parked]存储已安全释放[/filesmate-phase]; automatic_retry_remaining=2; last_stop_class=changed";assert_eq!(phase(r),Some(("parked","存储已安全释放")));assert_eq!(present(StateKind::Cancelled,true,false,"",r).title,"资源已释放，等待恢复");}
    #[test] fn malformed_or_future_phase_is_not_guessed() {for r in ["released=true", "[filesmate-phase:v2:scan]x[/filesmate-phase]", "[filesmate-phase:v1:scan]missing end", "[filesmate-phase:v1:unknown]x[/filesmate-phase]"] {assert!(phase(r).is_none());}}
    #[test] fn loading_retains_exact_authoritative_scan_phase() {let r="[filesmate-phase:v1:scan]普通枚举正在进行；不是扫描进度[/filesmate-phase]";assert_eq!(phase(r).unwrap().1,"普通枚举正在进行；不是扫描进度");assert_eq!(present(StateKind::Loading,false,true,"",r).title,"正在处理");}
    #[test] fn cancelled_is_not_invented_user_pause() { let p=present(StateKind::Cancelled,false,false,"", "cancelled by opaque owner");assert_eq!(p.title,"构建已中断");assert!(!p.next.contains("用户")); }
    #[test] fn actual_paused_has_resume_guidance() {let p=present(StateKind::Partial,true,false,"", "");assert_eq!(p.title,"已暂停 / 等待恢复");assert!(p.next.contains("恢复构建"));}
    #[test] fn explicit_rebuild_code_is_actionable_without_mutation() {let p=present(StateKind::Failed,false,false,"open: NeedExplicitRebuild(Dirty)", "");assert_eq!(p.title,"需要重建");assert!(p.next.contains("确认"));}
    #[test] fn unknown_error_not_automatically_rebuild() {let p=present(StateKind::Failed,false,false,"opaque error", "");assert_eq!(p.title,"索引暂不可用");assert!(!p.next.contains("确认“重建"));}
    #[test] fn full_diagnostic_preserves_both_originals() {let a="technical line\n0xdead";let b="NeedExplicitRebuild(Dirty)";let d=diagnostic(a,b);assert!(d.contains(a)&&d.contains(b));assert_eq!(diagnostic(a,a),a);}
    #[test] fn released_is_not_manual_pause() {let p=present(StateKind::Cancelled,true,false,"", "Storage is released; no byte sample available");assert_eq!(p.title,"资源已释放，等待恢复");}
    #[test] fn false_release_flag_not_promoted() {let p=present(StateKind::Cancelled,true,false,"", "released=false");assert_eq!(p.title,"已暂停 / 等待恢复");}
    #[test] fn loading_zero_and_pending_empty_do_not_claim_complete() {assert_eq!(present(StateKind::Loading,false,true,"", "").title,"正在处理");assert_eq!(present(StateKind::Empty,false,true,"", "").title,"等待更新");}
}

// Actual accepted batches only. No percentage, throughput, scan-attempt, or searchability claim.
pub(super) fn scan_progress_copy(progress: Option<(usize, Option<u64>)>, now_ms: Option<u64>, language: fm_settings::localization::Language) -> String {
    let Some((accepted, last_ms)) = progress else { return fm_settings::localization::text(language, "本轮扫描进展：未知（后台尚未提供扫描快照）").into(); };
    let last = match (last_ms, now_ms) {
        (None, _) => fm_settings::localization::text(language, "尚无实际接收批次时间").to_owned(),
        (Some(last), Some(now)) if now >= last => {
            let seconds = (now - last) / 1000;
            if seconds < 1 { fm_settings::localization::text(language, "不足 1 秒前").into() }
            else if seconds < 60 { fm_settings::localization::format_at(language, "{seconds} 秒前", &[("seconds", seconds.to_string())]) }
            else if seconds < 3600 { fm_settings::localization::format_at(language, "{} 分 {} 秒前", &[("0", (seconds / 60).to_string()), ("1", (seconds % 60).to_string())]) }
            else { fm_settings::localization::format_at(language, "{} 小时 {} 分前", &[("0", (seconds / 3600).to_string()), ("1", ((seconds % 3600) / 60).to_string())]) }
        }
        _ => fm_settings::localization::text(language, "时间待核对（系统时钟不可用或发生变化）").into(),
    };
    fm_settings::localization::format_at(language, "本轮扫描已接收 {accepted} 项 · 最近实际进展：{last}\n仅统计当前扫描写入器接受的记录，不含跳过或无法读取的项目；不代表已发布、全部扫描尝试或扫描完成。", &[("accepted", accepted.to_string()), ("last", last.to_string())])
}
#[cfg(test)] mod scan_tests {
    fn scan_progress_copy(progress: Option<(usize, Option<u64>)>, now: Option<u64>) -> String {
        super::scan_progress_copy(progress, now, fm_settings::localization::Language::ZhCn)
    }
    #[test] fn absent_snapshot_is_unknown_not_zero() { let s=scan_progress_copy(None,Some(1));assert!(s.contains("未知"));assert!(!s.contains("0 项")); }
    #[test] fn explicit_zero_does_not_invent_progress_time() {let s=scan_progress_copy(Some((0,None)),Some(2));assert!(s.contains("已接收 0 项"));assert!(s.contains("尚无实际"));}
    #[test] fn accepted_is_distinct_from_publication_and_attempts() {let s=scan_progress_copy(Some((120,Some(1000))),Some(62000));assert!(s.contains("120 项"));assert!(s.contains("1 分 1 秒前"));assert!(s.contains("不代表已发布"));assert!(s.contains("全部扫描尝试"));}
    #[test] fn backward_clock_is_not_zero_age() {let s=scan_progress_copy(Some((1,Some(5))),Some(4));assert!(s.contains("时间待核对"));assert!(!s.contains("不足 1 秒"));}
}

#[cfg(test)]mod backoff_copy_tests{
 use super::*;
 #[test]fn backoff_is_not_active_build_or_manual_pause(){let c=present(StateKind::Partial,true,false,"","[filesmate-phase:v1:suspended]正在退避等待[/filesmate-phase]");assert_eq!(c.title,"等待自动重试");assert!(c.next.contains("不是正在构建"));assert!(c.next.contains("不是用户手动暂停"));}
}
