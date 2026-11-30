//! Exercises production title formatting/dedup seams, not an HWND or rendered product.
use super::*;
use fm_settings::localization::tr;
use std::path::Path;

#[test]
fn page_labels_match_home_settings_recycle_search_and_verbatim_directory() {
    for (kind, expected) in [(TabKind::Home,tr("主页")), (TabKind::Settings,tr("设置")),
        (TabKind::Recycle,tr("回收站"))] {
        assert_eq!(page_label(kind, Path::new("irrelevant"), Some("stale search")), expected);
    }
    assert_eq!(page_label(TabKind::Search, Path::new("irrelevant"), Some("Search · 文档 {name}")), "Search · 文档 {name}");
    assert_eq!(page_label(TabKind::Search, Path::new("irrelevant"), None), tr("搜索"));
    assert_eq!(page_label(TabKind::Directory, Path::new("parent/FilesMate Rust {name} 文档"), None), "FilesMate Rust {name} 文档");
    let root = Path::new("/");
    assert_eq!(page_label(TabKind::Directory, root, None), root.display().to_string());
}

#[test]
fn native_title_format_keeps_user_text_and_brand_fallback() {
    assert_eq!(format_title("资料 {name} 😀"), "资料 {name} 😀 — FilesMate");
    assert_eq!(format_title(""), "FilesMate");
}

#[test]
fn existing_render_notifications_only_publish_changed_titles() {
    let mut state = State::default();
    assert_eq!(state.changed("Home — FilesMate".into()), Some("Home — FilesMate"));
    for _ in 0..100 {
        assert_eq!(state.changed("Home — FilesMate".into()), None);
    }
    assert_eq!(state.changed("Search — FilesMate".into()), Some("Search — FilesMate"));
    assert_eq!(state.changed("Home — FilesMate".into()), Some("Home — FilesMate"));
}

#[test]
fn different_window_owners_never_share_title_dedup_state() {
    let mut first = State::default();
    let mut second = State::default();
    assert!(first.changed("资料 — FilesMate".into()).is_some());
    assert!(second.changed("资料 — FilesMate".into()).is_some());
    assert!(first.changed("Settings — FilesMate".into()).is_some());
    assert!(second.changed("资料 — FilesMate".into()).is_none());
}

#[test]
fn full_page_overrides_follow_render_priority_but_modal_cards_keep_origin() {
    assert_eq!(visible_page_label(true, Some("标签 · 财务 {tag}"), "Documents"), tr("书签与标签迁移管理"));
    assert_eq!(visible_page_label(false, Some("标签 · 财务 {tag}"), "Documents"), "标签 · 财务 {tag}");
    assert_eq!(visible_page_label(false, Some(tr("管理标签")), "Documents"), tr("管理标签"));
    assert_eq!(visible_page_label(false, None, "Documents"), "Documents");
}
