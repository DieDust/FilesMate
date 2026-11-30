use super::*;
use crate::search_preferences::{HistoryPreference, SavedSearchPreference};

fn custom(draft: &mut Draft, id: &str) {
    draft
        .edit(Edit::AddCategory {
            id: id.into(),
            name: "摄影素材".into(),
            extensions: ".JPG　.PNG；jpg;RAW".into(),
        })
        .unwrap();
}
fn representation(draft: &Draft) -> Value {
    serde_json::json!({"categories":draft.categories(), "management":draft.management()})
}
#[test]
fn defaults_match_requested_order_and_extras_are_addable() {
    let management = Management::read(&Preferences::default()).unwrap();
    assert_eq!(management.visible_sort_order, DEFAULT_SORT_ORDER);
    assert_eq!(
        management
            .hidden_sort_items()
            .iter()
            .map(|s| s.id())
            .collect::<Vec<_>>(),
        EXTRA_SORT_ORDER
    );
    assert_eq!(management.extensions.len(), 63);
    assert_eq!(management.extensions.iter().collect::<std::collections::HashSet<_>>().len(), 63);
    for suffix in ["pdf", "docx", "txt", "md", "jpg", "png", "mp4", "zip", "rs", "woff2"] {
        assert!(management.extensions.iter().any(|value| value == suffix));
    }
    assert_eq!(EXTENSION_HELP, "多个扩展名用空格或分号分隔");
}
#[test]
fn extension_parser_handles_requested_separators_and_crud() {
    let mut draft = Draft::open(&Preferences::default()).unwrap();
    custom(&mut draft, "photos");
    assert_eq!(
        draft.categories().last().unwrap().extensions,
        ["jpg", "png", "raw"]
    );
    draft
        .edit(Edit::SetExtensions {
            category: None,
            input: ".JPG .PNG；jpg;PDF　raw".into(),
        })
        .unwrap();
    draft
        .edit(Edit::AddExtensions {
            category: None,
            input: ".WEBP；pdf".into(),
        })
        .unwrap();
    draft
        .edit(Edit::RenameExtension {
            category: None,
            old: ".pdf".into(),
            input: ".GIF".into(),
        })
        .unwrap();
    draft
        .edit(Edit::MoveExtension {
            category: None,
            extension: ".WEBP".into(),
            to: 0,
        })
        .unwrap();
    draft
        .edit(Edit::RemoveExtension {
            category: None,
            extension: "raw".into(),
        })
        .unwrap();
    assert_eq!(draft.management.extensions, ["webp", "jpg", "png", "gif"]);
    draft
        .edit(Edit::SetExtensions {
            category: None,
            input: "　 ".into(),
        })
        .unwrap();
    assert!(draft.management.extensions.is_empty());
}
#[test]
fn invalid_edits_leave_complete_draft_unchanged() {
    let mut draft = Draft::open(&Preferences::default()).unwrap();
    custom(&mut draft, "photos");
    for edit in [
        Edit::RenameCategory {
            id: "photos".into(),
            name: " ".into(),
        },
        Edit::AddCategory {
            id: "photos".into(),
            name: "重复".into(),
            extensions: "jpg".into(),
        },
        Edit::SetExtensions {
            category: Some("photos".into()),
            input: "".into(),
        },
        Edit::SetExtensions {
            category: None,
            input: "tar.gz".into(),
        },
        Edit::SetExtensions {
            category: None,
            input: vec!["jpg"; 65].join(" "),
        },
        Edit::MoveCategory {
            id: "photos".into(),
            to: usize::MAX,
        },
        Edit::SetSortVisible {
            id: "priority".into(),
            visible: true,
        },
    ] {
        let before = representation(&draft);
        assert!(draft.edit(edit).is_err());
        assert_eq!(representation(&draft), before);
    }
}
#[test]
fn custom_category_ids_survive_naming_visibility_and_reordering() {
    let preferences = Preferences::default();
    let mut draft = Draft::open(&preferences).unwrap();
    let id = draft.suggested_category_id();
    custom(&mut draft, &id);
    draft
        .edit(Edit::RenameCategory {
            id: id.clone(),
            name: "项目照片".into(),
        })
        .unwrap();
    draft
        .edit(Edit::MoveCategory {
            id: id.clone(),
            to: 1,
        })
        .unwrap();
    draft
        .edit(Edit::SetCategoryVisible {
            id: id.clone(),
            visible: false,
        })
        .unwrap();
    let category = &draft.categories()[1];
    assert_eq!(category.id, id);
    assert_eq!(category.name, "项目照片");
    assert!(!category.visible);
    assert_ne!(draft.suggested_category_id(), id);
    draft.edit(Edit::RemoveCategory(id)).unwrap();
    let applied = draft.apply_to(&preferences).unwrap();
    assert_eq!(
        serde_json::to_value(applied.search.categories).unwrap(),
        serde_json::to_value(preferences.search.categories).unwrap()
    );
}
#[test]
fn builtin_definitions_are_guarded_but_can_be_hidden_and_reordered() {
    let mut draft = Draft::open(&Preferences::default()).unwrap();
    for edit in [
        Edit::RemoveCategory("All".into()),
        Edit::RenameCategory {
            id: "Images".into(),
            name: "照片".into(),
        },
        Edit::SetExtensions {
            category: Some("Images".into()),
            input: "jpg".into(),
        },
    ] {
        assert!(draft.edit(edit).is_err());
    }
    draft
        .edit(Edit::SetCategoryVisible {
            id: "Apps".into(),
            visible: false,
        })
        .unwrap();
    draft
        .edit(Edit::MoveCategory {
            id: "Images".into(),
            to: 0,
        })
        .unwrap();
    assert_eq!(draft.categories()[0].id, "Images");
    let ids: Vec<_> = draft
        .categories()
        .iter()
        .filter(|c| c.visible)
        .map(|c| c.id.clone())
        .collect();
    for id in &ids[..ids.len() - 1] {
        draft
            .edit(Edit::SetCategoryVisible {
                id: id.clone(),
                visible: false,
            })
            .unwrap();
    }
    let before = representation(&draft);
    assert!(
        draft
            .edit(Edit::SetCategoryVisible {
                id: ids.last().unwrap().clone(),
                visible: false
            })
            .is_err()
    );
    assert_eq!(representation(&draft), before);
}
#[test]
fn category_extension_crud_rejects_empty_or_duplicate_rename() {
    let mut draft = Draft::open(&Preferences::default()).unwrap();
    custom(&mut draft, "photos");
    let target = Some("photos".to_owned());
    draft
        .edit(Edit::AddExtensions {
            category: target.clone(),
            input: "webp JPG".into(),
        })
        .unwrap();
    draft
        .edit(Edit::MoveExtension {
            category: target.clone(),
            extension: "webp".into(),
            to: 0,
        })
        .unwrap();
    assert!(
        draft
            .edit(Edit::RenameExtension {
                category: target.clone(),
                old: "jpg".into(),
                input: "png".into()
            })
            .is_err()
    );
    draft
        .edit(Edit::RenameExtension {
            category: target.clone(),
            old: "raw".into(),
            input: ".DNG".into(),
        })
        .unwrap();
    for ext in ["jpg", "png", "dng"] {
        draft
            .edit(Edit::RemoveExtension {
                category: target.clone(),
                extension: ext.into(),
            })
            .unwrap();
    }
    assert!(
        draft
            .edit(Edit::RemoveExtension {
                category: target,
                extension: "webp".into()
            })
            .is_err()
    );
    assert_eq!(draft.categories().last().unwrap().extensions, ["webp"]);
}
#[test]
fn visible_sort_items_can_be_hidden_added_and_reordered_without_affecting_active_sort() {
    let preferences = Preferences::default();
    let mut draft = Draft::open(&preferences).unwrap();
    draft
        .edit(Edit::SetSortVisible {
            id: "tags".into(),
            visible: false,
        })
        .unwrap();
    draft
        .edit(Edit::SetSortVisible {
            id: "extension".into(),
            visible: true,
        })
        .unwrap();
    draft
        .edit(Edit::SetSortVisible {
            id: "extension".into(),
            visible: true,
        })
        .unwrap();
    draft
        .edit(Edit::MoveSort {
            id: "extension".into(),
            to: 0,
        })
        .unwrap();
    let applied = draft.apply_to(&preferences).unwrap();
    assert_eq!(applied.search.sort, preferences.search.sort);
    assert_eq!(applied.descending, preferences.descending);
    assert_eq!(
        format!("{:?}", applied.sort),
        format!("{:?}", preferences.sort)
    );
    assert_eq!(draft.management.visible_sort_order[0], "extension");
    assert!(
        !draft
            .management
            .visible_sort_order
            .iter()
            .any(|s| s == "tags")
    );
    for id in draft.management.visible_sort_order.clone().iter().skip(1) {
        draft
            .edit(Edit::SetSortVisible {
                id: id.clone(),
                visible: false,
            })
            .unwrap();
    }
    assert!(
        draft
            .edit(Edit::SetSortVisible {
                id: "extension".into(),
                visible: false
            })
            .is_err()
    );
    draft.edit(Edit::ResetSortOrder).unwrap();
    assert_eq!(draft.management.visible_sort_order, DEFAULT_SORT_ORDER);
}
#[test]
fn stale_managed_edits_conflict_while_unrelated_edits_merge() {
    let preferences = Preferences::default();
    let mut first = Draft::open(&preferences).unwrap();
    let mut second = Draft::open(&preferences).unwrap();
    custom(&mut first, "photos");
    second
        .edit(Edit::SetExtensions {
            category: None,
            input: "pdf".into(),
        })
        .unwrap();
    let mut unrelated = preferences.clone();
    unrelated.font = "Other Font".into();
    unrelated.search.descending = !preferences.search.descending;
    unrelated
        .extensions
        .insert("another-owner".into(), serde_json::json!({"sentinel":1}));
    let applied = first.apply_to(&unrelated).unwrap();
    assert_eq!(applied.font, "Other Font");
    assert_eq!(applied.search.descending, unrelated.search.descending);
    assert_eq!(
        applied.extensions["another-owner"],
        unrelated.extensions["another-owner"]
    );
    assert!(
        second
            .apply_to(&applied)
            .unwrap_err()
            .contains("another editor")
    );
}
#[test]
fn history_added_after_open_blocks_category_deletion_without_rewriting_history() {
    let preferences = Preferences::default();
    let mut create = Draft::open(&preferences).unwrap();
    custom(&mut create, "photos");
    let mut current = create.apply_to(&preferences).unwrap();
    let mut draft = Draft::open(&current).unwrap();
    draft.edit(Edit::RemoveCategory("photos".into())).unwrap();
    current.search.history.push(HistoryPreference {
        search: SavedSearchPreference {
            category_id: "photos".into(),
            ..Default::default()
        },
        submitted_ms: 10,
    });
    let before = serde_json::to_value(&current).unwrap();
    assert!(
        draft
            .apply_to(&current)
            .unwrap_err()
            .contains("search history")
    );
    assert_eq!(serde_json::to_value(&current).unwrap(), before);
}
#[test]
fn unknown_versions_fields_or_malformed_namespace_are_never_reset() {
    for value in [
        serde_json::json!({"format":2,"extensions":[],"visible_sort_order":["name"]}),
        serde_json::json!({"format":1,"extensions":[],"visible_sort_order":["name"],"future":true}),
        serde_json::json!({"format":1,"extensions":["JPG"],"visible_sort_order":["name"]}),
        serde_json::json!({"format":1,"extensions":[],"visible_sort_order":["name","name"]}),
    ] {
        let mut preferences = Preferences::default();
        preferences
            .extensions
            .insert(PREFERENCE_KEY.into(), value.clone());
        assert!(Draft::open(&preferences).is_err());
        assert_eq!(preferences.extensions[PREFERENCE_KEY], value);
    }
}
#[test]
fn json_roundtrip_keeps_unknown_namespaces_and_does_not_materialize_defaults() {
    let mut preferences = Preferences::default();
    preferences.extensions.insert(
        "external-owner".into(),
        serde_json::json!({"value":[1,2,3]}),
    );
    let draft = Draft::open(&preferences).unwrap();
    assert!(!draft.is_dirty().unwrap());
    assert!(
        !draft
            .apply_to(&preferences)
            .unwrap()
            .extensions
            .contains_key(PREFERENCE_KEY)
    );
    let mut edited = draft;
    edited
        .edit(Edit::SetExtensions {
            category: None,
            input: "PDF；.TXT".into(),
        })
        .unwrap();
    let next = edited.apply_to(&preferences).unwrap();
    let roundtrip: Preferences =
        serde_json::from_slice(&serde_json::to_vec(&next).unwrap()).unwrap();
    assert_eq!(
        Management::read(&roundtrip).unwrap().extensions,
        ["pdf", "txt"]
    );
    assert_eq!(
        roundtrip.extensions["external-owner"],
        preferences.extensions["external-owner"]
    );
}

#[test]
fn missing_registry_uses_presets_without_dirtying_or_persisting_defaults() {
    let preferences = Preferences::default();
    let draft = Draft::open(&preferences).unwrap();
    assert!(!draft.is_dirty().unwrap());
    assert!(!draft.apply_to(&preferences).unwrap().extensions.contains_key(PREFERENCE_KEY));
    for id in ["Documents", "Images", "Media", "Executables"] {
        let category = preferences.search.category_values().unwrap().into_iter().find(|category| category.id == id).unwrap();
        let candidates = fm_query::filter_facets::extension_candidates(&category, &draft.management().extensions).unwrap();
        assert!(!candidates.is_empty(), "{id} must offer candidates on first use");
        if id == "Documents" { assert!(candidates.contains(&"pdf".into())); assert!(!candidates.contains(&"jpg".into())); }
        if id == "Images" { assert!(candidates.contains(&"png".into())); assert!(!candidates.contains(&"pdf".into())); }
    }
}

#[test]
fn saved_empty_and_custom_registries_are_not_overwritten_by_first_use_presets() {
    for extensions in [vec![], vec!["custom".into(), "pdf".into(), "png".into()]] {
        let mut preferences = Preferences::default();
        let saved = Management { extensions: extensions.clone(), ..Management::default() };
        let value = serde_json::to_value(&saved).unwrap();
        preferences.extensions.insert(PREFERENCE_KEY.into(), value.clone());
        let draft = Draft::open(&preferences).unwrap();
        assert_eq!(draft.management().extensions, extensions);
        assert!(!draft.is_dirty().unwrap());
        assert_eq!(draft.apply_to(&preferences).unwrap().extensions.get(PREFERENCE_KEY), Some(&value));
    }
}

#[test]
fn presets_follow_existing_category_toggle_and_unlimited_contracts() {
    use fm_query::{filter_facets, suggestions::SavedSearch};
    let preferences = Preferences::default();
    let catalog = preferences.search.category_values().unwrap();
    let category = catalog.iter().find(|category| category.id == "Documents").unwrap();
    let original = SavedSearch::default();
    let mut draft = original.clone();
    filter_facets::choose_category(&mut draft, category).unwrap();
    filter_facets::toggle_extension(&mut draft, "pdf", &catalog).unwrap();
    assert_eq!(draft.query.conditions.extensions, "pdf");
    filter_facets::toggle_extension(&mut draft, "pdf", &catalog).unwrap();
    assert!(draft.query.conditions.extensions.is_empty());
    filter_facets::toggle_extension(&mut draft, "txt", &catalog).unwrap();
    filter_facets::edit_extensions(&mut draft, "", &catalog).unwrap();
    assert_eq!(draft.category_id, "Documents");
    assert!(draft.query.conditions.extensions.is_empty());
}

fn legacy_empty_preferences() -> Preferences {
    let mut preferences = Preferences::default();
    preferences.extensions.insert(PREFERENCE_KEY.into(), serde_json::json!({
        "format": 1, "extensions": [], "visible_sort_order": ["size", "name", "modified", "type", "created", "tags"]
    }));
    preferences
}

#[test]
fn legacy_empty_requires_an_explicit_choice_and_never_guesses_or_dirties_on_open() {
    let original = legacy_empty_preferences();
    let mut draft = Draft::open(&original).unwrap();
    assert_eq!(draft.extension_intent(), ExtensionIntent::UnknownLegacy);
    assert!(!draft.is_dirty().unwrap());
    assert_eq!(serde_json::to_value(draft.apply_to(&original).unwrap()).unwrap(), serde_json::to_value(&original).unwrap());
    draft.edit(Edit::SetCategoryVisible { id: "Documents".into(), visible: false }).unwrap();
    let saved = draft.apply_to(&original).unwrap();
    assert!(Management::read(&saved).unwrap().extensions.is_empty());
    assert_eq!(extension_intent(&saved).unwrap(), ExtensionIntent::UnknownLegacy);
}

#[test]
fn explicit_legacy_choices_are_persistent_and_modern_empty_stays_empty() {
    let original = legacy_empty_preferences();
    for (edit, expected, count) in [
        (Edit::UseDefaultExtensions, ExtensionIntent::Managed, 63),
        (Edit::KeepEmptyExtensions, ExtensionIntent::ExplicitEmpty, 0),
    ] {
        let mut draft = Draft::open(&original).unwrap();
        draft.edit(edit).unwrap();
        assert!(draft.is_dirty().unwrap());
        let saved = draft.apply_to(&original).unwrap();
        assert_eq!(saved.extensions[EXTENSION_INTENT_KEY]["format"], 1);
        let reopened: Preferences = serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        let mut draft = Draft::open(&reopened).unwrap();
        assert_eq!(draft.extension_intent(), expected);
        assert_eq!(draft.management().extensions.len(), count);
        assert!(!draft.is_dirty().unwrap());
        draft.edit(Edit::SetExtensions { category: None, input: String::new() }).unwrap();
        let cleared = draft.apply_to(&reopened).unwrap();
        assert_eq!(extension_intent(&cleared).unwrap(), ExtensionIntent::ExplicitEmpty);
        assert!(Management::read(&cleared).unwrap().extensions.is_empty());
    }
}

#[test]
fn intent_marker_participates_in_conflict_detection_and_unknown_versions_are_preserved() {
    let original = legacy_empty_preferences();
    let mut first = Draft::open(&original).unwrap();
    let mut second = Draft::open(&original).unwrap();
    first.edit(Edit::KeepEmptyExtensions).unwrap();
    second.edit(Edit::UseDefaultExtensions).unwrap();
    let updated = first.apply_to(&original).unwrap();
    assert!(second.apply_to(&updated).unwrap_err().contains("another editor"));
    let mut future = original.clone();
    let marker = serde_json::json!({"format":2,"intent":"explicitEmpty"});
    future.extensions.insert(EXTENSION_INTENT_KEY.into(), marker.clone());
    assert!(Draft::open(&future).is_err());
    assert_eq!(future.extensions[EXTENSION_INTENT_KEY], marker);
}

#[test]
fn older_app_edits_preserve_custom_data_and_do_not_invent_empty_intent() {
    let mut preferences = legacy_empty_preferences();
    preferences.extensions.insert(EXTENSION_INTENT_KEY.into(), serde_json::json!({"format":1,"intent":"managed"}));
    assert_eq!(extension_intent(&preferences).unwrap(), ExtensionIntent::UnknownLegacy);
    preferences.extensions.get_mut(PREFERENCE_KEY).unwrap()["extensions"] = serde_json::json!(["custom", "pdf"]);
    preferences.extensions.get_mut(EXTENSION_INTENT_KEY).unwrap()["intent"] = serde_json::json!("explicitEmpty");
    let draft = Draft::open(&preferences).unwrap();
    assert_eq!(draft.management().extensions, ["custom", "pdf"]);
    assert_eq!(draft.extension_intent(), ExtensionIntent::Managed);
}

#[test]
fn legacy_migration_choices_reopen_the_real_store_and_preserve_user_empty() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let original = match std::env::var_os("R11_LEGACY_SETTINGS") {
        Some(path) => {
            let saved: crate::Snapshot = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            saved.preferences
        },
        None => legacy_empty_preferences(),
    };
    assert_eq!(extension_intent(&original).unwrap(), ExtensionIntent::UnknownLegacy);
    let root = std::env::temp_dir().join(format!("fm-r11-extension-migration-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    for (name, edit, intent, count) in [
        ("load-presets", Edit::UseDefaultExtensions, ExtensionIntent::Managed, 63),
        ("keep-empty", Edit::KeepEmptyExtensions, ExtensionIntent::ExplicitEmpty, 0),
    ] {
        let profile = root.join(name);
        let (mut store, loaded) = crate::Store::open(profile.clone(), None).unwrap();
        store.save(&crate::Snapshot { schema: crate::SCHEMA, revision: loaded.snapshot.revision + 1, preferences: original.clone() }).unwrap();
        drop(store);
        let (mut store, old) = crate::Store::open(profile.clone(), None).unwrap();
        assert_eq!(extension_intent(&old.snapshot.preferences).unwrap(), ExtensionIntent::UnknownLegacy);
        let mut draft = Draft::open(&old.snapshot.preferences).unwrap();
        draft.edit(edit).unwrap();
        let saved = draft.apply_to(&old.snapshot.preferences).unwrap();
        store.save(&crate::Snapshot { schema: crate::SCHEMA, revision: old.snapshot.revision + 1, preferences: saved }).unwrap();
        drop(store);
        let (_store, reopened) = crate::Store::open(profile.clone(), None).unwrap();
        let preferences = &reopened.snapshot.preferences;
        assert_eq!(extension_intent(preferences).unwrap(), intent);
        assert_eq!(Management::read(preferences).unwrap().extensions.len(), count);
        assert!(!Draft::open(preferences).unwrap().is_dirty().unwrap());
        assert_eq!(serde_json::to_value(&preferences.search.categories).unwrap(), serde_json::to_value(&original.search.categories).unwrap());
        assert_eq!(Management::read(preferences).unwrap().visible_sort_order, Management::read(&original).unwrap().visible_sort_order);
        println!("Preserved real legacy-migration fixture: {}", profile.display());
    }
}
