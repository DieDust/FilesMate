//! Locale projection for application-owned validation/transport errors only.
//! Query text, file names and arbitrary user content must never enter this API.
use super::{Language, catalogs, format_at, lookup, text};

const WRAPPERS: &[(&str, &str)] = &[
    ("Invalid filter/sort settings: {e}", "e"),
    ("Unknown or duplicate sort item: {id}", "id"),
    ("Category {id} is referenced by search history", "id"),
    ("Filter/sort settings not queued: {e}", "e"),
    ("筛选或搜索未完成：{details}", "details"),
];

pub fn validation_error(source: &str) -> String {
    validation_error_at(super::current(), source)
}

pub fn validation_error_at(language: Language, source: &str) -> String {
    if source.is_empty() { return String::new(); }
    if let Some(translated) = lookup(language, source) { return translated.to_owned(); }
    // A retained failure may have been generated before the language changed.
    for catalog in catalogs() {
        if let Some((key, _)) = catalog.iter().find(|(_, value)| value.as_str() == source) {
            if let Some(translated) = lookup(language, key) { return translated.to_owned(); }
        }
    }
    for &(key, argument) in WRAPPERS {
        let token = format!("{{{argument}}}");
        for previous in Language::ALL {
            let template = text(previous, key);
            if let Some((prefix, suffix)) = template.split_once(&token) {
                if let Some(value) = source.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) {
                    return format_at(language, key, &[(argument, value.to_owned())]);
                }
            }
        }
    }
    // Unknown OS/backend diagnostics stay verbatim inside localized context.
    // Do not guess translations for paths, error codes or diagnostic parameters.
    format_at(language, "筛选或搜索未完成：{details}", &[("details", source.to_owned())])
}

#[cfg(test)] mod tests {
    use super::*;
    #[test] fn known_errors_follow_all_languages_and_retained_errors_relocalize() {
        for key in ["Unsupported filter/sort settings version", "Filter/sort settings are read-only", "扩展名后缀无效"] {
            let mut values = std::collections::BTreeSet::new();
            for language in Language::ALL {
                let rendered = validation_error_at(language, key);
                assert_eq!(rendered, lookup(language, key).unwrap());
                values.insert(rendered.clone());
                for next in Language::ALL {
                    assert_eq!(validation_error_at(next, &rendered), lookup(next, key).unwrap());
                }
            }
            assert_eq!(values.len(), 4);
        }
    }
    #[test] fn wrapper_parameters_and_unknown_diagnostics_remain_verbatim() {
        let details = r"Access denied (os error 5) C:\资料\{name}\alpha.txt";
        for language in Language::ALL {
            let rendered = validation_error_at(language, details);
            assert!(rendered.contains(details));
            assert_ne!(rendered, details);
            let queued = format!("Filter/sort settings not queued: {details}");
            let message = validation_error_at(language, &queued);
            assert!(message.contains(details));
            for next in Language::ALL {
                assert_eq!(validation_error_at(next, &message), format_at(next, "Filter/sort settings not queued: {e}", &[("e",details.into())]));
            }
        }
    }
}
