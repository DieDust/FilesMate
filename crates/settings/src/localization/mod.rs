//! Application-owned UI text only. Never pass file names, paths or user labels to `tr`.
//! Locale is persisted by Preferences and published by the existing shared UI state.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Language {
    #[default]
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "ja-JP")]
    Ja,
    #[serde(rename = "en-US")]
    En,
}
impl Language {
    pub const ALL: [Self; 4] = [Self::ZhCn, Self::ZhTw, Self::Ja, Self::En];
    pub const fn tag(self) -> &'static str {
        match self { Self::ZhCn => "zh-CN", Self::ZhTw => "zh-TW", Self::Ja => "ja-JP", Self::En => "en-US" }
    }
    /// Autonyms stay recognizable even after an accidental language selection.
    pub const fn native_name(self) -> &'static str {
        match self { Self::ZhCn => "简体中文", Self::ZhTw => "繁體中文", Self::Ja => "日本語", Self::En => "English" }
    }

    pub fn system() -> Self {
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn GetUserDefaultUILanguage() -> u16;
            }
            // This Win32 API takes no arguments and returns a LANGID.
            return Self::from_windows_ui_language(unsafe { GetUserDefaultUILanguage() });
        }
        #[cfg(not(windows))]
        Self::En
    }

    #[cfg(any(windows, test))]
    fn from_windows_ui_language(id: u16) -> Self {
        match id {
            0x0404 | 0x0c04 | 0x1404 | 0x7c04 => Self::ZhTw,
            _ => match id & 0x03ff {
                0x04 => Self::ZhCn,
                0x11 => Self::Ja,
                _ => Self::En,
            },
        }
    }

    pub fn choice_label(choice: Option<Self>) -> &'static str {
        choice.map(Self::native_name).unwrap_or_else(|| tr("跟随系统"))
    }
}
static CURRENT: AtomicU8 = AtomicU8::new(u8::MAX);
pub fn current() -> Language {
    Language::ALL.get(CURRENT.load(Ordering::Relaxed) as usize).copied().unwrap_or_else(Language::system)
}
/// Call only after a valid preference snapshot is adopted by the UI owner.
pub fn set_current(language: Language) { CURRENT.store(language as u8, Ordering::Relaxed); }

pub fn apply_preference(choice: Option<Language>) {
    set_current(choice.unwrap_or_else(Language::system));
}

mod slots;
include!(concat!(env!("OUT_DIR"), "/catalogs.rs"));

pub fn lookup(language: Language, source: &str) -> Option<&'static str> {
    let mut at = slots::first(source, SLOTS.len());
    while SLOTS[at] != 0 {
        let index = usize::from(SLOTS[at] - 1);
        if KEYS[index] == source { return Some(TRANSLATIONS[language as usize][index]); }
        at = (at + 1) & (SLOTS.len() - 1);
    }
    None
}
/// The source-language text is a stable key and an explicit fallback for gaps.
pub fn text(language: Language, source: &'static str) -> &'static str {
    lookup(language, source).unwrap_or(source)
}
pub fn tr(source: &'static str) -> &'static str { text(current(), source) }
/// Legacy message classification must also recognize messages cached before a switch.
pub fn is_text(source: &'static str, value: &str) -> bool {
    Language::ALL.into_iter().any(|language| text(language, source) == value)
}
pub fn has_prefix(source: &'static str, value: &str) -> bool {
    Language::ALL.into_iter().any(|language| value.starts_with(text(language, source)))
}
/// Only for retained application-owned placeholders. This does not translate input values.
pub fn placeholder(source: &str) -> String { lookup(current(), source).unwrap_or(source).to_owned() }

/// Builtin identity is validated by the query model. Custom names are never translated.
pub fn category_name(category: &fm_query::categories::Category) -> &str {
    match category.builtin {
        Some(fm_query::categories::Builtin::Applications) => tr("应用程序"),
        Some(builtin) => tr(builtin.label()),
        None => &category.name,
    }
}
/// Localized names are display-only copies. Query and saved category values stay canonical.
pub fn suggestions(text: &str, history: &fm_query::suggestions::History, categories: &[fm_query::categories::Category]) -> Vec<fm_query::suggestions::Suggestion> {
    let display: Vec<_> = categories.iter().map(|category| {
        let mut display = category.clone();
        display.name = category_name(category).to_owned();
        display
    }).collect();
    fm_query::suggestions::suggest(text, history, &display).into_iter().map(|suggestion| {
        match suggestion {
            fm_query::suggestions::Suggestion::Condition { label, token } => fm_query::suggestions::Suggestion::Condition { label: tr(label), token },
            other => other,
        }
    }).collect()
}

/// Arguments are formatted at the call site using Rust's original format specifier.
/// Substitution is a single pass; braces in user paths/labels are never interpreted.
pub fn format_at(language: Language, source: &'static str, values: &[(&str, String)]) -> String {
    let template = text(language, source);
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    let mut positional = 0;
    while let Some(at) = rest.find(['{', '}']) {
        result.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            result.push(rest.as_bytes()[0] as char);
            rest = &rest[2..];
            continue;
        }
        if rest.starts_with('{') {
            if let Some(end) = rest.find('}') {
                let token = &rest[1..end];
                let key = if token.is_empty() || token.starts_with(':') {
                    let key = format!("{positional}{token}"); positional += 1; key
                } else { token.to_owned() };
                if let Some((_, value)) = values.iter().find(|(name, _)| *name == key) {
                    result.push_str(value);
                } else { result.push_str(&rest[..=end]); }
                rest = &rest[end+1..];
                continue;
            }
        }
        result.push(rest.as_bytes()[0] as char);
        rest = &rest[1..];
    }
    result.push_str(rest);
    result
}
pub fn format(source: &'static str, values: &[(&str, String)]) -> String {
    format_at(current(), source, values)
}

/// Render cached application messages with the current language. Verbatim content
/// never goes through a catalog lookup, even when it equals a registered key.
pub fn render(value: &fm_contracts::UiText) -> String { render_at(current(), value) }
pub fn render_at(language: Language, value: &fm_contracts::UiText) -> String {
    use fm_contracts::UiText;
    match value {
        UiText::Verbatim(text) => text.clone(),
        UiText::Message { key, args } => format_at(language, key,
            &args.iter().map(|(name,value)| (*name,render_at(language,value))).collect::<Vec<_>>()),
        UiText::Sequence(parts) => parts.iter().map(|part| render_at(language,part)).collect(),
    }
}
mod validation;
pub use validation::{validation_error, validation_error_at};
mod index_text;
pub use index_text::index_text;


#[cfg(test)]
mod pdf_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_ui_language_resolves_to_one_of_the_supported_locales() {
        for (id, expected) in [
            (0x0804, Language::ZhCn), (0x1004, Language::ZhCn),
            (0x0404, Language::ZhTw), (0x0c04, Language::ZhTw),
            (0x1404, Language::ZhTw), (0x0411, Language::Ja),
            (0x0809, Language::En), (0x040c, Language::En),
        ] {
            assert_eq!(Language::from_windows_ui_language(id), expected);
        }
    }
    #[test]
    fn cached_messages_relocalize_without_touching_verbatim_content() {
        use fm_contracts::UiText;
        let path = r"C:\資料\{name}\普通枚举.png";
        let notice = UiText::message("排除规则已读取");
        let preview = UiText::format("preview.image", &[("width","40".into()),("height","20".into()),("path",path.into())]);
        let saved = preview.clone();
        let raw = UiText::from("普通枚举\npreview.image\n{name} 中文😀");
        for language in Language::ALL {
            assert_eq!(render_at(language,&notice), text(language,"排除规则已读取"));
            let displayed = render_at(language,&preview);
            assert!(displayed.contains(path));
            assert!(displayed.contains("40 × 20"));
            assert!(!displayed.contains("preview.image"));
            assert_eq!(render_at(language,&raw),"普通枚举\npreview.image\n{name} 中文😀");
            let nested = UiText::with("预览不可用：{e}", &[("e",raw.clone())]);
            assert!(render_at(language,&nested).ends_with("普通枚举\npreview.image\n{name} 中文😀"));
        }
        assert_eq!(preview,saved);
        assert_ne!(render_at(Language::En,&preview),render_at(Language::Ja,&preview));
    }
    #[test]
    fn index_descriptions_preserve_unknown_errors_and_parameters() {
        let diagnostic = r"拒绝访问 (os error 5) C:\資料\{reason}";
        let source = format!("NTFS只读后端不可用：{diagnostic}；未改变权限，安全枚举回退");
        for language in Language::ALL {
            let value=render_at(language,&index_text(&source));
            assert!(value.contains(diagnostic));
            assert_eq!(render_at(language,&index_text(diagnostic)),diagnostic);
            assert_eq!(render_at(language,&index_text("未知第三方错误 {e}")),"未知第三方错误 {e}");
            assert_eq!(render_at(language,&index_text("普通枚举")),text(language,"普通枚举"));
            assert!(render_at(language,&index_text("exFAT卷采用普通枚举")).contains("exFAT"));
        }
    }
    fn placeholders(s: &str) -> Vec<String> {
        let mut out=Vec::new(); let mut tail=s; let mut ordinal=0;
        while let Some(start)=tail.find('{') {
            tail=&tail[start+1..];
            if tail.starts_with('{') { tail=&tail[1..]; continue; }
            let end=tail.find('}').expect("closed placeholder");
            let token=&tail[..end];
            out.push(if token.is_empty() || token.starts_with(':') {
                let key=format!("{ordinal}{token}"); ordinal+=1; key
            } else {token.to_owned()});
            tail=&tail[end+1..];
        }
        out.sort(); out
    }
    #[test]
    fn extension_filters_localize_both_search_and_folder_prompts() {
        for language in Language::ALL {
            for key in [
                fm_query::filter_facets::EXTENSION_INPUT_HINT,
                "搜索扩展名",
                "没有匹配的扩展名，可在高级条件直接填写",
                "搜索或输入扩展名",
                "没有匹配的扩展名，按 Enter 应用输入",
            ] {
                let value = lookup(language, key)
                    .unwrap_or_else(|| panic!("Missing extension prompt in {}: {key}", language.tag()));
                assert!(!value.trim().is_empty());
                if language != Language::ZhCn {
                    assert_ne!(value, key, "Untranslated prompt in {}", language.tag());
                }
            }
        }
    }

    #[test]
    fn dialog_companion_settings_have_translations() {
        let labels_and_details = [
            "系统文件对话框助手",
            "在其他软件（如浏览器、办公软件）打开或保存文件时联动 FilesMate，使用完整的文件浏览器视图或快捷跳转辅助栏。",
            "自动切换 FilesMate 文件选择器",
            "开启后，第三方软件弹出系统打开/保存框时自动切换为 FilesMate 文件选择器（右上角可随时切回系统框）；关闭后仅在系统对话框边缘停靠快捷跳转栏。",
        ];
        for language in Language::ALL {
            for source in labels_and_details {
                let translation = lookup(language, source)
                    .unwrap_or_else(|| panic!("Missing dialog companion setting in {}: {source}", language.tag()));
                if language != Language::ZhCn {
                    assert_ne!(translation, source, "{} falls back to Simplified Chinese", language.tag());
                }
            }
        }
    }

    #[test]
    fn four_catalogs_have_identical_keys_and_format_arguments() {
        assert!(KEYS.len() > 500);
        assert!(SLOTS.len().is_power_of_two() && SLOTS.contains(&0));
        for missing in ["", "unknown translation", "保留原始文件名📁", "フォルダー🗂"] {
            assert_eq!(lookup(Language::ZhCn, missing), None);
        }
        for language in Language::ALL {
            // Verify the compiled table against the original files, including locale order.
            let raw = match language {
                Language::ZhCn => include_str!("zh-CN.json"),
                Language::ZhTw => include_str!("zh-TW.json"),
                Language::Ja => include_str!("ja-JP.json"),
                Language::En => include_str!("en-US.json"),
            };
            let original: std::collections::BTreeMap<String, String> = serde_json::from_str(raw).unwrap();
            assert_eq!(KEYS.len(), original.len());
            for (key, value) in &original {
                assert_eq!(lookup(language, key), Some(value.as_str()), "{}: {key}", language.tag());
                assert!(!value.is_empty(), "{}: {key}", language.tag());
                assert!(!value.contains('\u{fffd}'), "{}: {key}", language.tag());
                assert_eq!(placeholders(lookup(Language::ZhCn, key).unwrap()), placeholders(value), "{}: {key}", language.tag());
            }
        }
    }
    #[test]
    fn locale_tags_roundtrip_and_unknown_values_do_not_overwrite_preferences() {
        for language in Language::ALL {
            let encoded=serde_json::to_string(&language).unwrap();
            assert_eq!(encoded,format!("\"{}\"",language.tag()));
            assert_eq!(serde_json::from_str::<Language>(&encoded).unwrap(),language);
        }
        assert!(serde_json::from_str::<Language>("\"fr-FR\"").is_err());
        assert!(serde_json::from_str::<Language>("null").is_err());
    }
    #[test]
    fn named_positional_arguments_and_user_braces_are_preserved() {
        assert_eq!(format_at(Language::En,"启动文件夹：{}",&[("0",r"C:\资料\{name}".into())]),r"Startup folder: C:\资料\{name}");
        assert_eq!(format_at(Language::Ja,"{depth} 层",&[("depth","3".into())]),"3 階層");
        assert_eq!(format_at(Language::En,"强调色 #{color:06X}",&[("color:06X","00ABCD".into())]),"Accent #00ABCD");
        assert_eq!(text(Language::En,"unregistered source"),"unregistered source");
    }
    #[test]
    fn toolbar_default_custom_and_hidden_labels_survive_all_languages() {
        use crate::toolbar_layout::Item;
        for label in [None, Some("复制 / My tool / マイツール".to_owned()), Some(String::new())] {
            let item=Item {key:"toolbar-copy".into(),show_text:true,label:label.clone(),..Default::default()};
            item.validate().unwrap();
            let restored:Item=serde_json::from_slice(&serde_json::to_vec(&item).unwrap()).unwrap();
            assert_eq!(restored.label,label);
            for language in Language::ALL {
                let default=text(language,"复制");
                assert_eq!(restored.resolved_label(default),label.as_deref().unwrap_or(default));
                assert_eq!(restored.text_visible(),label.as_deref()!=Some(""));
                assert!(!restored.accessible_label(default).is_empty());
            }
        }
        assert!(Item{key:"toolbar-copy".into(),label:Some("  ".into()),..Default::default()}.validate().is_err());
    }
    #[test]
    fn builtin_category_resources_exist_and_custom_names_stay_verbatim() {
        use fm_query::categories::{Builtin, Category};
        for builtin in Builtin::ALL {
            for language in Language::ALL { assert!(lookup(language,builtin.label()).is_some()); }
        }
        let apps=Category::defaults().into_iter().find(|c|c.builtin==Some(Builtin::Applications)).unwrap();
        assert_eq!(category_name(&apps),tr("应用程序"));
        assert_eq!(text(Language::En,"应用程序"),"Applications");
        assert_eq!(text(Language::En,"应用"),"Apply");
        let custom=Category::custom("custom-docs","文档","pdf").unwrap();
        assert_eq!(category_name(&custom),"文档");
        assert_eq!(custom.name,"文档");
    }
    #[test]
    fn schema13_migrates_without_rewriting_source_and_language_survives_writer_restart() {
        use crate::{Preferences, Snapshot, Store, SCHEMA};
        use std::{fs,time::Duration};
        let dir=std::env::temp_dir().join(format!("fm-localization-migration-{}",std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut old=serde_json::to_value(Snapshot{schema:13,revision:7,preferences:Preferences::default()}).unwrap();
        old["preferences"].as_object_mut().unwrap().remove("language");
        old["preferences"]["future_field"]=serde_json::json!({"keep":"unchanged"});
        let bytes=serde_json::to_vec_pretty(&old).unwrap();
        fs::write(dir.join("settings.json"),&bytes).unwrap();
        let (store,loaded)=Store::open(dir.clone(),None).unwrap();
        assert!(loaded.writable); assert_eq!(loaded.snapshot.preferences.language,None);
        assert_eq!(fs::read(dir.join("schema13-original.json")).unwrap(),bytes);
        let mut snapshot=loaded.snapshot; let (tx,rx)=store.writer();
        for language in Language::ALL {
            snapshot.schema=SCHEMA; snapshot.revision+=1; snapshot.preferences.language=Some(language);
            tx.send(snapshot.clone()).unwrap();
            let (revision,result)=rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(revision,snapshot.revision); result.unwrap();
            let saved:Snapshot=serde_json::from_slice(&fs::read(dir.join("settings.json")).unwrap()).unwrap();
            assert_eq!(saved.preferences.language,Some(language));
            assert_eq!(saved.preferences.extensions["future_field"],serde_json::json!({"keep":"unchanged"}));
        }
        drop(tx);
        // Writer owns the store lock. Wait for its channel to disconnect before reopening.
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_err());
        let (_store,restarted)=Store::open(dir.clone(),None).unwrap();
        assert_eq!(restarted.snapshot.preferences.language,Some(Language::En));
        assert_eq!(fs::read(dir.join("schema13-original.json")).unwrap(),bytes);
        // Keep this isolated fixture as test evidence; no user profile is opened.
    }
}

#[cfg(test)]mod migration_notice_tests{
 use super::*;
 #[test]fn migration_notice_uses_chinese_and_has_all_locale_entries(){
  let normal="设置已加载，迁移前的原始数据已保留";
  let blocked="设置已只读加载；为保留原始数据，已阻止不受支持的迁移写入：{e}";
  assert_eq!(text(Language::ZhCn,normal),normal);
  for lang in Language::ALL{assert!(lookup(lang,normal).is_some());assert!(lookup(lang,blocked).is_some());assert!(format_at(lang,blocked,&[("e","test-reason".into())]).contains("test-reason"));}
 }
}
