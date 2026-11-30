//! Compatibility projection for application-owned descriptions already persisted by
//! the index backend. No database values are rewritten. Unknown diagnostics and
//! the parameter inside a recognized wrapper remain verbatim.
use fm_contracts::UiText;
pub fn index_text(source: &str) -> UiText {
    match source {
        "Global search is not a private-root capability" =>
            return UiText::message("search.scope.restricted_root"),
        "PROGRAM_CATALOG_LOADING" | "Program catalog loading; results are provisional" =>
            return UiText::message("search.program_catalog.loading"),
        "PROGRAM_CATALOG_INCOMPLETE" | "Program catalog incomplete; some sources are unavailable or exceed budget" =>
            return UiText::message("search.program_catalog.incomplete"),
        "PROGRAM_CATALOG_RETAINED" =>
            return UiText::message("search.program_catalog.retained"),
        "PROGRAM_CATALOG_EXPIRED_PARTIAL" =>
            return UiText::message("search.program_catalog.expired_partial"),
        _ => {}
    }
    const FIXED: &[&str] = &[
        "NTFS MFT+枚举补齐", "枚举+NTFS日志", "普通枚举", "USN游标恢复",
        "真实元数据和硬链接别名通过枚举补齐；游标在索引提交后保存",
        "根身份、卷和日志连续性已验证；变更元数据提交后推进游标",
        "USN结构/别名或预算需重新枚举，未截断", "USN日志已替换",
        "USN日志区间失效或不连续", "USN读取已取消", "USN游标未前进，需重新同步",
        "USN记录倒退，需重新同步", "USN本轮超过4096项预算，重新枚举而非截断",
        "USN读取期间日志失效",
    ];
    if let Some(key) = FIXED.iter().find(|key| **key == source) { return UiText::message(key); }
    const WRAPPERS: &[(&str,&str,&str,&str)] = &[
        ("NTFS只读后端不可用：", "；未改变权限，安全枚举回退", "NTFS只读后端不可用：{e}；未改变权限，安全枚举回退", "e"),
        ("卷能力不可用：", "；目录枚举回退", "卷能力不可用：{e}；目录枚举回退", "e"),
        ("查询目录身份失效：", "；拒绝同位置的新对象", "查询目录身份失效：{e}；拒绝同位置的新对象", "e"),
        ("通知异常：", "；需要重新同步", "通知异常：{e}；需要重新同步", "e"),
        ("USN失效/读取受限：", "；重新枚举", "USN失效/读取受限：{reason}；重新枚举", "reason"),
        ("USN游标未提交：", "", "USN游标未提交：{e}", "e"),
        ("索引收尾未提交：", "", "索引收尾未提交：{e}", "e"),
        ("索引位置回执未提交：", "", "索引位置回执未提交：{e}", "e"),
    ];
    for (prefix,suffix,key,name) in WRAPPERS {
        if let Some(value) = source.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) {
            return UiText::format(key, &[(name,value.to_owned())]);
        }
    }
    if let Some(filesystem) = source.strip_suffix("卷采用普通枚举") {
        if !filesystem.is_empty() && filesystem.chars().all(|c| c.is_ascii_alphanumeric()) {
            return UiText::format("{filesystem}卷采用普通枚举", &[("filesystem",filesystem.to_owned())]);
        }
    }
    if let Some(count) = source.strip_suffix(" 个路径无法读取或超过安全深度；未静默截断") {
        if count.parse::<u64>().is_ok() {
            return UiText::format("{count} 个路径无法读取或超过安全深度；未静默截断", &[("count",count.to_owned())]);
        }
    }
    source.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::{Language, render_at};
    #[test]
    fn program_catalog_codes_and_legacy_notices_localize_without_changing_diagnostics() {
        for (code, legacy) in [
            ("PROGRAM_CATALOG_LOADING", "Program catalog loading; results are provisional"),
            ("PROGRAM_CATALOG_INCOMPLETE", "Program catalog incomplete; some sources are unavailable or exceed budget"),
        ] {
            for language in Language::ALL {
                let text = render_at(language, &index_text(code));
                assert_eq!(text, render_at(language, &index_text(legacy)));
                assert_ne!(text, code);
                assert_ne!(text, legacy);
                assert!(!text.contains("search.program_catalog."));
            }
        }
        let diagnostic = r"Unknown provider error C:\資料\{reason}";
        for language in Language::ALL {
            assert_eq!(render_at(language, &index_text(diagnostic)), diagnostic);
        }
    }
}

#[cfg(test)]
mod snapshot_notice_tests {
    use super::*;
    use crate::localization::{Language,render_at};
    #[test]
    fn cached_snapshot_notice_localizes_in_every_language_without_translating_unknown_input() {
        for code in ["PROGRAM_CATALOG_RETAINED","PROGRAM_CATALOG_EXPIRED_PARTIAL"] {
            // Cache the UiText once; choose language only at render time.
            let cached=index_text(code);let mut distinct=std::collections::BTreeSet::new();
            for language in Language::ALL {
                let value=render_at(language,&cached);assert_ne!(value,code);assert!(!value.contains("search.program_catalog."));assert!(!value.is_empty());distinct.insert(value);
            }
            assert_eq!(distinct.len(),Language::ALL.len());
        }
        let unknown="Synthetic provider message with {braces}";
        for language in Language::ALL {assert_eq!(render_at(language,&index_text(unknown)),unknown);}
    }
    #[test]
    fn restricted_root_explains_the_available_scope_in_every_language() {
        let source="Global search is not a private-root capability";
        let translated=index_text(source);
        let mut distinct=std::collections::BTreeSet::new();
        for language in Language::ALL {
            let message=render_at(language,&translated);
            assert_ne!(message,source);
            assert!(!message.is_empty()&&!message.contains("search.scope."));
            distinct.insert(message);
        }
        assert_eq!(distinct.len(),Language::ALL.len());
        assert_eq!(render_at(Language::ZhCn,&translated),"当前模式仅支持文件夹搜索。请在文件夹标签页中搜索。");
        let different="Global search is not a private-root capability: custom path";
        assert_eq!(render_at(Language::ZhCn,&index_text(different)),different);
    }
    #[test]
    fn retained_notice_refers_to_previous_scan_list_not_previous_query_results() {
        let message=index_text("PROGRAM_CATALOG_RETAINED");
        let en=render_at(Language::En,&message);assert!(en.contains("previous scan's application list"));assert!(!en.contains("previous query"));
        let zh=render_at(Language::ZhCn,&message);assert!(zh.contains("上次扫描的应用列表"));assert!(!zh.contains("上次查询"));
        let expired=index_text("PROGRAM_CATALOG_EXPIRED_PARTIAL");assert!(render_at(Language::En,&expired).contains("partial application results from the latest available scan"));assert!(render_at(Language::ZhCn,&expired).contains("部分应用"));
    }
}
