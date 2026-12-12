//! Full preset data/selection/persistence tests on generated settings only.
use fm_contracts::{Skin, skin::Color};
use fm_settings::{Preferences, Store, localization::{self, Language},
    skin::{SkinDocument, builtin_skins::{self, BuiltinSkinId}, queue_skin,
        theme_policy::{ThemePolicy, SystemAppearance}}};
use std::{collections::BTreeSet, fs, sync::mpsc::sync_channel, time::{SystemTime, UNIX_EPOCH}};

fn contrast(first: u32, second: u32) -> f64 {
    let luminance = |rgb: u32| {
        let channel = |shift: u32| { let value = ((rgb >> shift) & 255u32) as f64 / 255.;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) } };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    };
    let (a, b) = (luminance(first), luminance(second)); (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn r34_preset_ids_localized_labels_and_full_documents_are_unique() {
    let mut ids = BTreeSet::new(); let mut documents = BTreeSet::new();
    for entry in builtin_skins::list() {
        assert!(ids.insert(entry.id.key()));
        for language in Language::ALL {
            let label = localization::text(language, entry.name);
            assert!(!label.trim().is_empty()); assert!(!label.starts_with("skin.preset."));
        }
        let document = builtin_skins::document(entry.id); document.validate().unwrap();
        assert_eq!(builtin_skins::identify_document(&document), Some(entry.id));
        let encoded = document.to_json().unwrap(); let decoded = SkinDocument::from_json(&encoded).unwrap();
        assert_eq!(document, decoded); assert!(documents.insert(encoded));
        let mut edited = document.clone(); edited.name.push_str(" owned edit");
        assert_eq!(builtin_skins::identify_document(&edited), None);
        let mut edited_color = document.clone(); edited_color.light.panel = Color::new(0x010203).unwrap();
        assert_eq!(builtin_skins::identify_document(&edited_color), None);
    }
    assert_eq!(builtin_skins::active(&Preferences::default()), Some(BuiltinSkinId::Original));
    let retained = SkinDocument::default(); let original = builtin_skins::document(BuiltinSkinId::Original);
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] { assert_eq!(retained.palette(mode), original.palette(mode)); }
}

#[test]
fn r34_preset_semantics_switch_entire_surfaces_with_readable_state_colors() {
    let mut light_surfaces = BTreeSet::new(); let mut dark_surfaces = BTreeSet::new();
    for entry in builtin_skins::list().iter().filter(|entry| entry.id != BuiltinSkinId::Original) {
        let document = builtin_skins::document(entry.id);
        assert_ne!(document.light.window, document.dark.window); assert_ne!(document.light.text, document.dark.text);
        for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
            let mut preferences = Preferences::default(); preferences.skin = mode;
            preferences.custom_skin = Some(document.clone());
            let theme = preferences.theme(7); let palette = document.palette(mode);
            assert!(theme.custom_colors);
            assert_eq!(theme.canvas, palette.window.rgb()); assert_eq!(theme.panel, palette.panel.rgb());
            assert_eq!(theme.raised, palette.floating.rgb()); assert_eq!(theme.sidebar, palette.sidebar_color().rgb());
            assert_eq!(theme.text, palette.text.rgb()); assert_eq!(theme.muted, palette.secondary_text.rgb());
            assert_eq!(theme.hover, palette.hover.rgb()); assert_eq!(theme.selected, palette.selected.rgb());
            assert_eq!(theme.focus, palette.focus.rgb()); assert_eq!(theme.search_hit, palette.search_hit.rgb());
            assert_eq!(theme.search_hit_text, palette.search_hit_text.rgb()); assert_eq!(theme.on_accent, palette.on_accent.rgb());
            assert_ne!(theme.hover, theme.panel); assert_ne!(theme.selected, theme.hover);
            for surface in [theme.canvas, theme.panel, theme.raised, theme.sidebar, theme.hover, theme.selected] {
                assert!(contrast(theme.text, surface) >= 4.5, "{} {mode:?} text on {surface:06x}", entry.id.key());
            }
            assert!(contrast(theme.muted, theme.panel) >= 4.5);
            assert!(contrast(theme.on_accent, theme.accent) >= 4.5);
            assert!(contrast(theme.search_hit_text, theme.search_hit) >= 4.5);
            assert!(contrast(theme.focus, theme.panel) >= 3.0);
            assert!(contrast(theme.danger, theme.panel) >= 3.0);
            println!("Preset {} {mode:?}: body {:.2}, hover {:.2}, selected {:.2}, on-accent {:.2}", entry.id.key(),
                contrast(theme.text, theme.panel), contrast(theme.text, theme.hover), contrast(theme.text, theme.selected), contrast(theme.on_accent, theme.accent));
            if mode == Skin::Light { assert!(light_surfaces.insert((theme.canvas,theme.panel,theme.sidebar,theme.text,theme.hover,theme.selected,theme.accent))); }
            if mode == Skin::Dark { assert!(dark_surfaces.insert((theme.canvas,theme.panel,theme.sidebar,theme.text,theme.hover,theme.selected,theme.accent))); }
        }
    }
}

#[test]
fn r34_presets_queue_and_restart_without_touching_saved_skins_or_explicit_opt_out() {
    let root = std::env::temp_dir().join(format!("fm-r34-skin-presets-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir_all(&root).unwrap();
    let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
    let mut snapshot = loaded.snapshot;
    snapshot.preferences.view.thumbnails.videos = false;
    snapshot.preferences.name_size = 16.; snapshot.preferences.set_theme_policy(ThemePolicy::System);
    let mut custom = SkinDocument::default(); custom.name = "Retained owned custom".into();
    custom.light.panel = Color::new(0xf6fafc).unwrap(); snapshot.preferences.skin_library.add_new(custom).unwrap();
    let library = snapshot.preferences.skin_library.clone();
    let (tx, rx) = sync_channel(1);
    // Return to Original last, exercising reset without reverting unrelated preferences.
    for id in [BuiltinSkinId::Ocean, BuiltinSkinId::Paper, BuiltinSkinId::Grove,
               BuiltinSkinId::Gray, BuiltinSkinId::Explorer, BuiltinSkinId::Windows11, BuiltinSkinId::Original] {
        let expected = if id == BuiltinSkinId::Windows11 { BuiltinSkinId::Explorer } else { id };
        let document = if id == BuiltinSkinId::Original { None } else { Some(builtin_skins::document(id)) };
        snapshot = queue_skin(&snapshot.preferences, snapshot.revision, document, &tx).unwrap();
        let queued = rx.recv().unwrap(); assert_eq!(queued.revision, snapshot.revision);
        assert_eq!(builtin_skins::active(&snapshot.preferences), Some(expected));
        assert!(!snapshot.preferences.view.thumbnails.videos); assert_eq!(snapshot.preferences.skin_library, library);
        store.save(&snapshot).unwrap();
        let bytes = fs::read(root.join("settings.json")).unwrap(); drop(store);
        let (next, loaded) = Store::open(root.clone(), None).unwrap(); store = next; snapshot = loaded.snapshot;
        assert_eq!(builtin_skins::active(&snapshot.preferences), Some(expected));
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), bytes);
        assert!(!snapshot.preferences.view.thumbnails.videos); assert_eq!(snapshot.preferences.name_size, 16.);
        assert_eq!(snapshot.preferences.skin_library, library); assert_eq!(snapshot.preferences.theme_policy(), ThemePolicy::System);
        let light = snapshot.preferences.theme_policy().theme(&snapshot.preferences, Some(SystemAppearance::Light), 1);
        let dark = snapshot.preferences.theme_policy().theme(&snapshot.preferences, Some(SystemAppearance::Dark), 2);
        assert_ne!(light.panel, dark.panel); assert_ne!(light.text, dark.text);
        if id != BuiltinSkinId::Original { assert!(light.custom_colors && dark.custom_colors); }
    }
    assert!(snapshot.preferences.custom_skin.is_none());
    println!("Retained owned preset settings fixture: {}", root.display());
}
