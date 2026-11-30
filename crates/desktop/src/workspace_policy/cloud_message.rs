//! Keep diagnostic details in the trace; present actionable localized messages.
pub(super) fn display(error:&str)->String {
    let lower=error.to_ascii_lowercase();
    if lower.contains("identity changed") {fm_settings::localization::tr("目录已被移动或替换，请刷新后重新添加。").into()}
    else if lower.contains("list changed") {fm_settings::localization::tr("云盘列表已更新，请重新选择。").into()}
    else if lower.contains("cancel") {fm_settings::localization::tr("目录操作已取消。").into()}
    else if lower.contains("access is denied") || lower.contains("permission denied") {fm_settings::localization::tr("没有权限读取该目录，请检查访问权限。").into()}
    else if lower.contains("worker") {fm_settings::localization::tr("暂时无法读取本地同步目录，请稍后刷新。").into()}
    else if error.chars().any(|ch|ch.is_ascii_alphabetic()) {fm_settings::localization::tr("目录当前不可用，请确认目录存在且可访问后刷新。").into()}
    else {error.to_owned()}
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn identity_failure_has_actionable_chinese(){assert_eq!(display("目录不可用：Cloud folder identity changed; refresh the location list"),"目录已被移动或替换，请刷新后重新添加。");}
 #[test] fn native_details_stay_out_of_copy(){assert!(!display("Cloud folder worker unavailable: Access denied (os error 5)").contains("error"));}
 #[test] fn localized_duplicate_is_retained(){let text="该本地同步目录已在云盘列表中";assert_eq!(display(text),text);}
}
