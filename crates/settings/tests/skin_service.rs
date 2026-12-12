use fm_contracts::{
    Skin,
    skin::{COLOR_ROLES, Color},
};
use fm_settings::{
    Preferences, SCHEMA, Snapshot, Store,
    skin::{SKIN_LIMIT, SkinDocument, SkinDraft, queue_skin},
};
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "fm-skin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn value() -> Value {
    serde_json::to_value(SkinDocument::default()).unwrap()
}

#[test]
fn complete_all_mode_document_round_trips_every_role() {
    let mut doc = SkinDocument::default();
    for (mode, base) in [
        (Skin::Light, 0x110000),
        (Skin::Dark, 0x220000),
        (Skin::Forest, 0x330000),
    ] {
        for i in 0..COLOR_ROLES.len() {
            doc.palette_mut(mode)
                .set_color(i, Color::new(base + i as u32).unwrap())
                .unwrap();
        }
    }
    let bytes = doc.to_json().unwrap();
    assert_eq!(SkinDocument::from_json(&bytes).unwrap(), doc);
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
        let mut prefs = Preferences::default();
        prefs.skin = mode;
        prefs.import_skin(&bytes).unwrap();
        let t = prefs.theme(81);
        let p = doc.palette(mode);
        assert_eq!(
            [
                t.canvas,
                t.panel,
                t.raised,
                t.text,
                t.muted,
                t.disabled,
                t.border,
                t.hover,
                t.selected,
                t.focus,
                t.search_hit,
                t.search_hit_text,
                t.accent,
                t.on_accent,
                t.danger,
                t.folder
            ],
            p.colors().map(Color::rgb)
        );
        assert_eq!(t.revision, 81);
        assert!(t.custom_colors);
    }
}
#[test]
fn malformed_missing_and_wrong_type_fields_never_replace_preferences() {
    let mut prefs = Preferences::default();
    prefs.custom_skin = Some(SkinDocument::default());
    let before = serde_json::to_vec(&prefs).unwrap();
    let mut cases = vec![
        b"{bad".to_vec(),
        b"null".to_vec(),
        b"[]".to_vec(),
        vec![b' '; SKIN_LIMIT + 1],
    ];
    for mode in ["light", "dark", "forest"] {
        let mut missing = value();
        missing.as_object_mut().unwrap().remove(mode);
        cases.push(serde_json::to_vec(&missing).unwrap());
        for role in COLOR_ROLES {
            let mut missing = value();
            missing[mode].as_object_mut().unwrap().remove(role);
            cases.push(serde_json::to_vec(&missing).unwrap());
            for bad in [
                json!(null),
                json!(123),
                json!("#123"),
                json!("#12345678"),
                json!("#GG1122"),
                json!(" #123456"),
                json!("#中文"),
            ] {
                let mut invalid = value();
                invalid[mode][role] = bad;
                cases.push(serde_json::to_vec(&invalid).unwrap());
            }
        }
    }
    for bytes in cases {
        assert!(prefs.import_skin(&bytes).is_err());
        assert_eq!(serde_json::to_vec(&prefs).unwrap(), before);
    }
}
#[test]
fn reject_future_version_bad_name_and_duplicate_known_fields() {
    for (key, bad) in [
        ("schema", json!(2)),
        ("schema", json!(0)),
        ("schema", json!("1")),
        ("format", json!("other")),
        ("name", json!("")),
        ("name", json!("a\n")),
        ("name", json!("x".repeat(81))),
    ] {
        let mut v = value();
        v[key] = bad;
        assert!(SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    let json = String::from_utf8(SkinDocument::default().to_json().unwrap()).unwrap();
    assert!(SkinDocument::from_json(json.replacen("{", "{\"schema\":1,", 1).as_bytes()).is_err());
    assert!(Color::new(0x1000000).is_err());
}
#[test]
fn unknown_extensions_survive_export_edit_and_restart() {
    let f = Fixture::new();
    let mut v = value();
    v["vendor"] = json!({"data":[1,2,3]});
    v["dark"]["future-token"] = json!("#112233");
    let mut doc = SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).unwrap();
    doc.set_accent(Skin::Light, Color::new(0x123456).unwrap());
    let (mut store, mut loaded) = Store::open(f.0.clone(), None).unwrap();
    loaded.snapshot.preferences.custom_skin = Some(doc.clone());
    loaded.snapshot.preferences.extensions.insert(
        "vendor_future_preference".into(),
        json!({"entries":["unmerged-format"]}),
    );
    store.save(&loaded.snapshot).unwrap();
    drop(store);
    let (_store, restarted) = Store::open(f.0.clone(), None).unwrap();
    assert_eq!(restarted.snapshot.preferences.export_skin(), doc);
    assert_eq!(
        restarted.snapshot.preferences.extensions["vendor_future_preference"]["entries"][0],
        "unmerged-format"
    );
    let exported: Value = serde_json::from_slice(&doc.to_json().unwrap()).unwrap();
    assert_eq!(exported["vendor"], v["vendor"]);
    assert_eq!(exported["dark"]["future-token"], v["dark"]["future-token"]);
}
#[test]
fn extension_collision_is_rejected_before_write() {
    let mut doc = SkinDocument::default();
    doc.extensions.insert("light".into(), json!({}));
    assert!(doc.to_json().is_err());
    let mut doc = SkinDocument::default();
    doc.dark
        .extensions
        .insert("accent".into(), json!("#123456"));
    assert!(doc.to_json().is_err());
}
#[test]
fn accent_updates_automatic_roles_but_preserves_explicit_overrides() {
    let original = SkinDocument::default();
    let mut doc = original.clone();
    doc.dark
        .set_color(8, Color::new(0xabcdef).unwrap())
        .unwrap();
    doc.set_accent(Skin::Dark, Color::new(0x112233).unwrap());
    assert_eq!(doc.light, original.light);
    assert_eq!(doc.forest, original.forest);
    assert_eq!(doc.dark.selected.rgb(), 0xabcdef);
    assert_eq!(doc.dark.focus.rgb(), 0x112233);
    assert_ne!(doc.dark.hover, original.dark.hover);
    assert_ne!(doc.dark.search_hit, original.dark.search_hit);
    assert_eq!(
        SkinDocument::from_json(&doc.to_json().unwrap()).unwrap(),
        doc
    );
    doc.dark.restore_auto();
    assert_ne!(doc.dark.selected.rgb(), 0xabcdef);
    doc.set_accent(Skin::Dark, original.dark.accent);
    assert_eq!(doc, original);
}
#[test]
fn reset_preserves_other_preferences_and_mode() {
    let mut prefs = Preferences::default();
    prefs.skin = Skin::Dark;
    prefs.name_size = 18.;
    prefs.background_opacity = 80;
    prefs
        .extensions
        .insert("new_file_catalog".into(), json!({"retained":true}));
    let before = serde_json::to_vec(&prefs).unwrap();
    prefs.custom_skin = Some(SkinDocument::default());
    prefs.reset_skin();
    assert_eq!(serde_json::to_vec(&prefs).unwrap(), before);
    assert!(!prefs.theme(1).custom_colors);
    let mut doc = SkinDocument::default();
    let light = doc.light.clone();
    doc.dark.accent = Color::new(0x010203).unwrap();
    doc.reset_mode(Skin::Dark);
    assert_eq!(doc.dark, SkinDocument::default().dark);
    assert_eq!(doc.light, light);
}
#[test]
fn all_old_profile_schemas_keep_exact_original_and_builtin_mode() {
    for schema in 1..=8 {
        let f = Fixture::new();
        let original=serde_json::to_vec(&json!({"schema":schema,"revision":9,
            "preferences":{"skin":"Forest","collection":{},"unmerged-new-file-field":{"keep":true}}})).unwrap();
        fs::write(f.0.join("settings.json"), &original).unwrap();
        let (mut store, mut loaded) = Store::open(f.0.clone(), None).unwrap();
        assert!(loaded.writable, "{}: {}", schema, loaded.notice);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(loaded.snapshot.preferences.skin, Skin::Forest);
        assert!(loaded.snapshot.preferences.custom_skin.is_none());
        assert_eq!(
            fs::read(f.0.join(format!("schema{schema}-original.json"))).unwrap(),
            original
        );
        loaded.snapshot.preferences.custom_skin = Some(SkinDocument::default());
        store.save(&loaded.snapshot).unwrap();
        drop(store);
        let (_store, restarted) = Store::open(f.0.clone(), None).unwrap();
        assert!(restarted.writable);
        assert!(
            restarted.snapshot.preferences.extensions["unmerged-new-file-field"]["keep"]
                .as_bool()
                .unwrap()
        );
        assert_eq!(
            fs::read(f.0.join(format!("schema{schema}-original.json"))).unwrap(),
            original
        );
    }
}
#[test]
fn invalid_profile_skin_blocks_saves_and_keeps_original_bytes() {
    let f = Fixture::new();
    let mut doc = value();
    doc["light"]["text"] = json!("broken");
    let original = serde_json::to_vec(
        &json!({"schema":SCHEMA,"revision":3,"preferences":{"custom_skin":doc}}),
    )
    .unwrap();
    fs::write(f.0.join("settings.json"), &original).unwrap();
    let (mut store, loaded) = Store::open(f.0.clone(), None).unwrap();
    assert!(!loaded.writable);
    assert!(store.save(&loaded.snapshot).is_err());
    assert_eq!(fs::read(f.0.join("settings.json")).unwrap(), original);
}
#[test]
fn failed_validation_does_not_replace_persisted_skin() {
    let f = Fixture::new();
    let (mut store, mut loaded) = Store::open(f.0.clone(), None).unwrap();
    let original = fs::read(f.0.join("settings.json")).unwrap();
    let mut doc = SkinDocument::default();
    doc.schema = 900;
    loaded.snapshot.preferences.custom_skin = Some(doc);
    assert!(store.save(&loaded.snapshot).is_err());
    assert_eq!(fs::read(f.0.join("settings.json")).unwrap(), original);
}
#[test]
fn queue_failure_and_overflow_do_not_change_preferences_or_revision() {
    let prefs = Preferences::default();
    let before = serde_json::to_vec(&prefs).unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let accepted = queue_skin(&prefs, 4, Some(SkinDocument::default()), &tx).unwrap();
    assert_eq!(accepted.revision, 5);
    assert!(queue_skin(&prefs, 4, None, &tx).is_err());
    assert_eq!(serde_json::to_vec(&prefs).unwrap(), before);
    drop(rx);
    assert!(queue_skin(&prefs, 4, None, &tx).is_err());
    assert!(queue_skin(&prefs, u64::MAX, None, &tx).is_err());
}
#[test]
fn draft_preview_is_temporary_and_rebases_unrelated_changes() {
    let mut prefs = Preferences::default();
    let original = serde_json::to_vec(&prefs).unwrap();
    let mut draft = SkinDraft::new(&prefs);
    draft.mode = Skin::Dark;
    draft.document.dark.text = Color::new(0x123456).unwrap();
    assert_eq!(draft.theme(&prefs, 1).text, 0x123456);
    assert_eq!(serde_json::to_vec(&prefs).unwrap(), original);
    prefs.name_size = 17.;
    prefs
        .extensions
        .insert("new_file_types".into(), json!(["txt"]));
    assert_eq!(draft.theme(&prefs, 2).font_size, 17.);
    let (tx, rx) = mpsc::sync_channel(1);
    let saved = draft.save(&prefs, 3, &tx).unwrap();
    assert_eq!(saved.preferences.name_size, 17.);
    assert_eq!(saved.preferences.skin, Skin::Light);
    assert_eq!(rx.recv().unwrap().revision, 4);
    assert_eq!(
        saved.preferences.extensions["new_file_types"],
        json!(["txt"])
    );
}
#[test]
fn concurrent_skin_commit_rejects_stale_draft() {
    let mut prefs = Preferences::default();
    let mut draft = SkinDraft::new(&prefs);
    prefs.custom_skin = Some(SkinDocument::default());
    let (tx, rx) = mpsc::sync_channel(1);
    assert!(draft.save(&prefs, 8, &tx).is_err());
    assert!(rx.try_recv().is_err());
}
#[test]
fn json_file_import_export_is_bounded_and_never_overwrites_destination() {
    let f = Fixture::new();
    let file = f.0.join("skin.json");
    let doc = SkinDocument::default();
    doc.export_new(&file).unwrap();
    assert_eq!(SkinDocument::read(&file).unwrap(), doc);
    let original = fs::read(&file).unwrap();
    assert!(doc.export_new(&file).is_err());
    assert_eq!(fs::read(&file).unwrap(), original);
    fs::write(f.0.join("large.json"), vec![b' '; SKIN_LIMIT + 1]).unwrap();
    assert!(SkinDocument::read(&f.0.join("large.json")).is_err());
    let mut bom = vec![239, 187, 191];
    bom.extend_from_slice(&original);
    assert_eq!(SkinDocument::from_json(&bom).unwrap(), doc);
}
#[test]
fn compact_snapshot_remains_within_existing_store_budget() {
    let mut prefs = Preferences::default();
    prefs.custom_skin = Some(SkinDocument::default());
    let snapshot = Snapshot {
        schema: SCHEMA,
        revision: 1,
        preferences: prefs,
    };
    assert!(serde_json::to_vec_pretty(&snapshot).unwrap().len() < fm_settings::LIMIT as usize);
}

#[test]
fn automatic_values_recompute_after_external_accent_edit_and_preserve_overrides() {
    let mut v = value();
    v["light"]["accent"] = json!("#FF5500");
    v["light"]["selected"] = json!("#123456");
    v["light"]["overrides"] = json!(["selected"]);
    let doc = SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(doc.light.focus.rgb(), 0xFF5500);
    assert_eq!(doc.light.selected.rgb(), 0x123456);
    assert_ne!(doc.light.hover, SkinDocument::default().light.hover);
    v["dark"]["overrides"] = json!(["typo"]);
    assert!(SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
    v["dark"]["overrides"] = json!(["focus", "focus"]);
    assert!(SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
    let mut v = value();
    v["dark"].as_object_mut().unwrap().remove("overrides");
    assert!(SkinDocument::from_json(&serde_json::to_vec(&v).unwrap()).is_err());
}

#[test]
fn accepted_compact_extension_document_remains_exportable_within_budget() {
    let mut doc = SkinDocument::default();
    doc.extensions
        .insert("values".into(), json!(vec![0; 15000]));
    let bytes = doc.to_json().unwrap();
    assert!(bytes.len() <= SKIN_LIMIT);
    assert_eq!(SkinDocument::from_json(&bytes).unwrap(), doc);
}

#[test]
fn queued_draft_preserves_collection_revision_and_references() {
    let mut prefs = Preferences::default();
    prefs.collection.revision = 11;
    prefs.collection.next_id = 3;
    prefs.collection.items.push(fm_settings::collection::Item {
        id: 2,
        file: fm_contracts::LocatedFile {
            id: fm_contracts::FileId {
                volume: 4,
                object: 7,
            },
            path: PathBuf::from("E:/fixture-only/report.txt"),
        },
        unavailable: None,
    });
    let before = prefs.collection.clone();
    let mut draft = SkinDraft::new(&prefs);
    let (tx, _rx) = mpsc::sync_channel(1);
    let saved = draft.save(&prefs, 20, &tx).unwrap();
    assert_eq!(saved.preferences.collection, before);
    assert_eq!(saved.revision, 21);
}

#[test]
fn approved_light_reference_is_the_shared_default_and_dark_base_is_retained() {
    let prefs = Preferences::default();
    let t = prefs.theme(1);
    let p = prefs.export_skin().light;
    assert_eq!(
        [
            t.canvas,
            t.panel,
            t.sidebar,
            t.raised,
            t.text,
            t.muted,
            t.disabled,
            t.border,
            t.accent,
            t.hover,
            t.selected,
            t.focus,
            t.search_hit
        ],
        [
            0xf5f6f8, 0xffffff, 0xf7f8fa, 0xffffff, 0x172033, 0x687386, 0x9ba4b3, 0xdce2e8,
            0x159a74, 0xf0f5f3, 0xe1f2ec, 0x159a74, 0xcdeedf
        ]
    );
    let custom = Preferences {
        custom_skin: Some(SkinDocument::default()),
        ..Default::default()
    }
    .theme(2);
    assert_eq!(custom.hover, t.hover);
    assert_eq!(custom.selected, t.selected);
    assert_eq!(custom.search_hit, t.search_hit);
    assert_eq!(p.sidebar_color().rgb(), 0xf7f8fa);
    assert!(p.overrides.is_empty());
    let dark = SkinDocument::default().dark;
    assert_eq!(
        [
            dark.window.rgb(),
            dark.panel.rgb(),
            dark.floating.rgb(),
            dark.text.rgb(),
            dark.secondary_text.rgb(),
            dark.accent.rgb(),
            dark.selected.rgb()
        ],
        [
            0x242424, 0x2d2d2d, 0x323232, 0xe8e8e8, 0xacacac, 0x96abc7, 0x414852
        ]
    );
}

#[test]
fn early_skin_json_without_sidebar_or_derivation_metadata_remains_readable() {
    let mut json = value();
    for mode in ["light", "dark", "forest"] {
        json[mode].as_object_mut().unwrap().remove("sidebar");
        json[mode].as_object_mut().unwrap().remove("auto_base");
    }
    let doc = SkinDocument::from_json(&serde_json::to_vec(&json).unwrap()).unwrap();
    assert_eq!(doc.light.sidebar_color(), doc.light.window);
    assert_eq!(
        doc.light.hover.rgb(),
        fm_contracts::skin::blend(doc.light.accent.rgb(), doc.light.panel.rgb(), 0.10)
    );
    assert_eq!(
        SkinDocument::from_json(&doc.to_json().unwrap()).unwrap(),
        doc
    );
}

#[test]
fn save_as_new_keeps_source_adds_stable_choice_and_is_idempotent() {
    let mut prefs = Preferences::default();
    let mut source = SkinDocument::default();
    source.name = "Source".into();
    prefs.custom_skin = Some(source.clone());
    let mut draft = SkinDraft::new(&prefs);
    draft.document.name = " New skin ".into();
    draft
        .document
        .light
        .set_color(0, Color::new(0x123456).unwrap())
        .unwrap();
    let (tx, rx) = mpsc::sync_channel(2);
    let (saved, id) = draft.save_as_new(&prefs, 3, &tx).unwrap();
    assert_eq!(saved.preferences.custom_skin, Some(source));
    assert_eq!(saved.preferences.skin_library.entries.len(), 1);
    assert_eq!(
        saved.preferences.skin_library.find(id).unwrap().name,
        "New skin"
    );
    assert_eq!(rx.recv().unwrap().revision, 4);
    let (same, id2) = draft.save_as_new(&saved.preferences, 4, &tx).unwrap();
    assert_eq!(id, id2);
    assert_eq!(same.revision, 4);
    assert!(rx.try_recv().is_err());
    draft.document.light.text = Color::new(0x456789).unwrap();
    assert!(draft.save_as_new(&saved.preferences, 4, &tx).is_err());
    assert_eq!(saved.preferences.skin_library.entries.len(), 1);
}

#[test]
fn named_library_survives_restart_and_preserves_both_modes() {
    let f = Fixture::new();
    let (mut store, loaded) = Store::open(f.0.clone(), None).unwrap();
    let mut draft = SkinDraft::new(&loaded.snapshot.preferences);
    draft.document.name = "Named".into();
    draft
        .document
        .dark
        .set_color(16, Color::new(0x123456).unwrap())
        .unwrap();
    let (tx, _rx) = mpsc::sync_channel(1);
    let (saved, id) = draft
        .save_as_new(&loaded.snapshot.preferences, loaded.snapshot.revision, &tx)
        .unwrap();
    store.save(&saved).unwrap();
    drop(store);
    let (_, restarted) = Store::open(f.0.clone(), None).unwrap();
    let doc = restarted
        .snapshot
        .preferences
        .skin_library
        .find(id)
        .unwrap();
    assert_eq!(doc.light, draft.document.light);
    assert_eq!(doc.dark.sidebar_color().rgb(), 0x123456);
    assert_eq!(restarted.snapshot.preferences.custom_skin, loaded.snapshot.preferences.custom_skin);
}

#[path = "../../desktop/src/skin_editor/layout.rs"]
mod editor_layout;
#[test]
fn responsive_editor_preserves_field_width_and_reference_columns() {
    let l = editor_layout::Layout::new(1488., 1174., 13.);
    assert!(l.columns && l.inline_header);
    assert_eq!(l.field_columns, 2);
    assert!((l.left - 651.84).abs() < 1.);
    assert!((l.right - 512.16).abs() < 1.);
    assert!(l.field_width >= 190.);
    for (viewport, content, font) in [
        (1360., 1040., 13.),
        (1119., 820., 13.),
        (800., 480., 13.),
        (600., 310., 18.),
    ] {
        let l = editor_layout::Layout::new(viewport, content, font);
        assert!(!l.inline_header);
        assert!(l.left <= content);
        if l.columns {
            assert!(l.left + l.gap + l.right <= content + 0.01);
            assert!(l.left >= 420. * l.scale && l.right >= 340. * l.scale);
        }
        assert!(l.field_columns == 1 || l.field_width >= 190. * l.scale);
    }
}
