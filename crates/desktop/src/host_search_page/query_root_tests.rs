//! Source-candidate tests only. NOT_RUN: no Rust compilation/execution is authorized.
//! These exercise the production PreparedQuery seam, not a Browser/GUI simulation.
use super::*;
use fm_contracts::{FileId, LocatedFile};

fn context() -> LocatedFile {
    LocatedFile {
        id: FileId { volume: 1, object: 92 },
        path: std::path::PathBuf::from(r"C:\private-fixture\资料\旧目录"),
    }
}

#[test]
fn same_context_local_to_global_releases_both_incidental_root_guards() {
    let mut saved = SavedSearch {
        scope_id: "subtree".into(),
        directory: context().path.to_string_lossy().into_owned(),
        ..Default::default()
    };
    saved.query.text = "报告".into();
    let prefs = SearchPreferences::default();
    let file = context();
    let mut root_file = Some(file.clone());
    let mut navigation_expected = Some(file.id);
    let local = PreparedQuery::new(&saved, &prefs).unwrap();
    local.release_global_context_root(&mut root_file, &mut navigation_expected);
    assert_eq!(root_file, Some(file.clone()));
    assert_eq!(navigation_expected, Some(file.id));

    let old_directory = saved.directory.clone();
    saved.scope_id = "global".into();
    let global = PreparedQuery::new(&saved, &prefs).unwrap();
    global.release_global_context_root(&mut root_file, &mut navigation_expected);
    assert_eq!(saved.directory, old_directory, "the editor context is not rewritten");
    assert_eq!(root_file, None);
    assert_eq!(navigation_expected, None);
    assert_eq!(global.page_options(&saved, &ViewOptions::default()).query.as_deref(), Some("报告"));
}

#[test]
fn restored_global_query_releases_legacy_saved_root_identity() {
    let file = context();
    let mut saved = fm_settings::SavedTab::from_point(fm_settings::NavigationPoint {
        directory: fm_contracts::SavedRoot { id: Some(file.id), path: file.path.clone() },
        options: ViewOptions {
            query: Some("报告".into()),
            search: Some(fm_contracts::SearchSnapshot::default()),
            ..Default::default()
        },
        scope: SearchScope::Global,
        depth: 1,
        recursive: Some(false),
        sleeping: false,
        view: None,
        unavailable: None,
    });
    saved.page_kind = fm_settings::SavedPageKind::Search;
    let search = restored_search(&saved).unwrap();
    let prepared = PreparedQuery::new(&search, &SearchPreferences::default()).unwrap();
    // Same captured fields installed by navigation.rs::install_saved.
    let mut root = saved.directory.located();
    let mut expected = saved.directory.id;
    prepared.release_global_context_root(&mut root, &mut expected);
    assert!(root.is_none() && expected.is_none());
    assert_eq!(saved.directory.id, Some(file.id), "the persisted input is not mutated");
}

#[test]
fn directory_and_subtree_keep_exact_captured_identity_and_path() {
    for scope in ["directory", "subtree"] {
        let file = context();
        let saved = SavedSearch {
            scope_id: scope.into(),
            directory: file.path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let prepared = PreparedQuery::new(&saved, &SearchPreferences::default()).unwrap();
        let mut root = Some(file.clone());
        let mut expected = Some(file.id);
        prepared.release_global_context_root(&mut root, &mut expected);
        assert_eq!(root, Some(file));
        assert_eq!(expected, Some(context().id));
    }
}

#[test]
fn releasing_an_already_rootless_global_context_is_idempotent() {
    let saved = SavedSearch { scope_id: "global".into(), ..Default::default() };
    let prepared = PreparedQuery::new(&saved, &SearchPreferences::default()).unwrap();
    let (mut root, mut expected) = (None, None);
    for _ in 0..2 {
        prepared.release_global_context_root(&mut root, &mut expected);
        assert!(root.is_none() && expected.is_none());
    }
}
