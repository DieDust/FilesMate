//! Original retains its reference palettes. Additional project presets define
//! complete light/dark semantic palettes, rather than renaming accent swatches.
use super::SkinDocument;
use crate::Preferences;
use fm_contracts::{Skin, skin::{AutoBase, Color, Palette}};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltinSkinId { Original, Ocean, Paper, Grove, Windows11, Explorer, Gray }
impl BuiltinSkinId {
    /// Stable catalog identity; display names and saved-user IDs are independent.
    pub const fn key(self) -> &'static str {
        match self { Self::Original => "original", Self::Ocean => "ocean", Self::Paper => "paper", Self::Grove => "grove", Self::Windows11 => "windows-11", Self::Explorer => "explorer", Self::Gray => "gray" }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteProvenance { ApprovedLightReference, RetainedExisting, LegacyCompatible, ProjectPreset }
#[derive(Clone, Copy, Debug)]
pub struct BuiltinSkin { pub id: BuiltinSkinId, pub name: &'static str }
const BUILTINS: [BuiltinSkin; 6] = [
    BuiltinSkin { id: BuiltinSkinId::Original, name: "\u{539f}\u{8272}" },
    BuiltinSkin { id: BuiltinSkinId::Ocean, name: "skin.preset.ocean" },
    BuiltinSkin { id: BuiltinSkinId::Paper, name: "skin.preset.paper" },
    BuiltinSkin { id: BuiltinSkinId::Grove, name: "skin.preset.grove" },
    BuiltinSkin { id: BuiltinSkinId::Gray, name: "skin.preset.gray" },
    BuiltinSkin { id: BuiltinSkinId::Explorer, name: "skin.preset.explorer" },
];
pub fn list() -> &'static [BuiltinSkin] { &BUILTINS }

fn palette(colors: [u32; 15]) -> Palette {
    let [window, panel, floating, sidebar, text, secondary, disabled, border,
        hover, selected, search_hit, accent, on_accent, danger, folder] = colors;
    let c = |value| Color::new(value).expect("built-in RGB is 24-bit");
    Palette {
        window: c(window), panel: c(panel), floating: c(floating), sidebar: Some(c(sidebar)),
        text: c(text), secondary_text: c(secondary), disabled_text: c(disabled), border: c(border),
        hover: c(hover), selected: c(selected), focus: c(accent), search_hit: c(search_hit), search_hit_text: c(text),
        accent: c(accent), on_accent: c(on_accent), danger: c(danger), folder: c(folder),
        // Keep the full preset as the reference for the existing accent linkage.
        auto_base: Some(AutoBase { accent: c(accent), panel: c(panel), hover: c(hover), selected: c(selected),
            search_hit: c(search_hit), on_accent: c(on_accent), extensions: BTreeMap::new() }),
        overrides: BTreeSet::new(), extensions: BTreeMap::new(),
    }
}
pub fn document(id: BuiltinSkinId) -> SkinDocument {
    let mut document = SkinDocument::default();
    match id {
        BuiltinSkinId::Original => { document.name = BUILTINS[0].name.into(); return document; }
        BuiltinSkinId::Ocean => {
            document.name = "Ocean".into();
            document.light = palette([0xeef3f8,0xfbfdff,0xffffff,0xe5edf6,0x13263d,0x455e78,0x798da2,0xcbd7e5,
                0xe6effa,0xd4e5fb,0xf7dc99,0x1f62b5,0xffffff,0xb1303f,0x8b6200]);
            document.dark = palette([0x131b26,0x182230,0x202e40,0x101721,0xeaf2fc,0xa5bad3,0x6e8299,0x33465c,
                0x223246,0x2a415e,0x5a4c28,0x75b6ff,0x0c1b2e,0xffadb6,0xeacf8e]);
        }
        BuiltinSkinId::Paper => {
            document.name = "Paper".into();
            document.light = palette([0xf6f0e6,0xfffdf8,0xffffff,0xede4d5,0x33251a,0x65503e,0x998979,0xdad0be,
                0xf3e9d8,0xead9be,0xf7dc91,0x944e20,0xffffff,0xb13342,0x895d05]);
            document.dark = palette([0x1c1815,0x231e1a,0x2d2721,0x171411,0xf5ece0,0xc6b59f,0x94826d,0x4c4034,
                0x312a23,0x42362a,0x615026,0xe4b278,0x261809,0xffb4bc,0xe7c686]);
        }
        BuiltinSkinId::Grove => {
            document.name = "Grove".into();
            document.light = palette([0xedf4ee,0xfbfefb,0xffffff,0xe3ede5,0x163325,0x3e5e4d,0x7c9485,0xc6d7ca,
                0xe4f0e7,0xd1e7d8,0xf3de9d,0x1f6b4b,0xffffff,0xad3145,0x826506]);
            document.dark = palette([0x121e18,0x18261f,0x203229,0x0f1914,0xe6f4ea,0xa4c3af,0x6c8c77,0x334e3e,
                0x21362b,0x2b4838,0x585228,0x78cfa1,0x0b2416,0xffb3c2,0xdccf84]);
        }
        BuiltinSkinId::Windows11 => {
            document.name = "Windows 11".into();
            // Neutral Explorer-like chrome and brighter content, without a compositor/material dependency.
            document.light = palette([
                0xf3f3f3, 0xffffff, 0xfafafa, 0xf6f6f6, 0x1a1a1a, 0x5d5d5d, 0x808080, 0xd8d8d8,
                0xf0f0f0, 0xd3e8fa, 0xffe396, 0x005fb8, 0xffffff, 0xb3281c, 0x876000,
            ]);
            document.dark = palette([
                0x202020, 0x191919, 0x2c2c2c, 0x242424, 0xf5f5f5, 0xc4c4c4, 0x888888, 0x424242,
                0x303030, 0x2c4458, 0x584923, 0x60cdff, 0x002638, 0xff99a4, 0xffd574,
            ]);
        }
        BuiltinSkinId::Explorer => return windows_palette(false),
        BuiltinSkinId::Gray => return gray_palette(),
    }
    // Forest remains a supported retained mode; new presets use their dark tokens there.
    document.forest = document.dark.clone();
    document.resolve_auto();
    document
}

// Previous releases persisted this optional preset as a complete document (no ID field).
// Keep both factory documents in memory so that old accent controls and named entries can
// still be distinguished without updating a user's profile.
fn windows_palette(previous: bool) -> SkinDocument {
    let (light, dark) = if previous {
        ([
        0xe8edf2, 0xffffff, 0xfafbfc, 0xf0f4f8, 0x17212b, 0x4a5867, 0x77818b, 0xcbd3db,
        0xe9eff4, 0xc7e2f7, 0xffe7a0, 0x005a9e, 0xffffff, 0xad3027, 0x876000,
        ], [
        0x20262d, 0x292e34, 0x343b43, 0x1c2229, 0xf1f4f7, 0xb7c1cb, 0x87939e, 0x48515b,
        0x343e48, 0x314f69, 0x584b2d, 0x8bc4ff, 0x10283c, 0xffa298, 0xffd574,
        ])
    } else {
        ([
        0xe8e8e8, 0xffffff, 0xf8f8f8, 0xffffff, 0x1a1a1a, 0x505050, 0x737373, 0xc8c8c8,
        0xf3f3f3, 0xcce8ff, 0xffe7a0, 0x005fb8, 0xffffff, 0xad3027, 0x876000,
        ], [
        0x202020, 0x191919, 0x2c2c2c, 0x202020, 0xf5f5f5, 0xc4c4c4, 0x888888, 0x535253,
        0x292929, 0x333232, 0x584b2d, 0x8bc4ff, 0x10283c, 0xffa298, 0xffd574,
        ])
    };
    let dark = palette(dark);
    let mut doc = SkinDocument {
        name: "File Explorer".into(),
        light: palette(light),
        forest: dark.clone(),
        dark,
        ..SkinDocument::default()
    };
    doc.resolve_auto();
    doc
}

fn explorer_references() -> &'static (SkinDocument, SkinDocument) {
    static DOCS: std::sync::OnceLock<(SkinDocument, SkinDocument)> = std::sync::OnceLock::new();
    DOCS.get_or_init(|| (windows_palette(false), windows_palette(true)))
}

pub const fn gray_accent(mode: Skin) -> u32 {
    match mode { Skin::Light => 0x616161, Skin::Dark | Skin::Forest => 0xa9a9a9 }
}

fn gray_palette() -> SkinDocument {
    let light = palette([
        0xe9e9e9, 0xffffff, 0xf8f8f8, 0xf5f5f5, 0x1a1a1a, 0x565656, 0x737373, 0xc9c9c9,
        0xf0f0f0, 0xe1e1e1, 0xd4d4d4, gray_accent(Skin::Light), 0xffffff, 0xad3027, 0x876000,
    ]);
    let dark = palette([
        0x202020, 0x191919, 0x2d2d2d, 0x191919, 0xf5f5f5, 0xc7c7c7, 0x919191, 0x3c3c3c,
        0x292929, 0x333333, 0x454545, gray_accent(Skin::Dark), 0x181818, 0xffa298, 0xffd574,
    ]);
    let mut doc = SkinDocument {
        name: "Gray".into(), light, forest: dark.clone(), dark, ..SkinDocument::default()
    };
    doc.resolve_auto();
    doc
}

/// Exact documents only: edited/imported user skins must never become presets
/// because they happen to share a name or accent color.
pub fn identify_document(document: &SkinDocument) -> Option<BuiltinSkinId> {
    let (old, previous) = explorer_references();
    if document == old || document == previous
        || document.name == "Windows 11" && document == &self::document(BuiltinSkinId::Windows11) {
        return Some(BuiltinSkinId::Explorer);
    }
    list().iter().find(|entry| self::document(entry.id) == *document).map(|entry| entry.id)
}
/// Classify historical documents by what the ordinary accent control could have produced.
/// Leave named library entries selected as before. The store has no separate origin ID.
fn factory_or_accent_edit(current: &SkinDocument, factory: &SkinDocument, prefs: &Preferences) -> bool {
    if current == factory { return true; }
    if current.light.auto_base != factory.light.auto_base
        || current.dark.auto_base != factory.dark.auto_base
        || prefs.skin_library.entries.iter().any(|saved| saved.document == *current) {
        return false;
    }
    let mut expected = factory.clone();
    copy_accent_edits(&mut expected, current, factory);
    expected == *current
}

fn copy_accent_edits(target: &mut SkinDocument, current: &SkinDocument, factory: &SkinDocument) {
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
        let accent = current.palette(mode).accent;
        if accent != factory.palette(mode).accent {
            target.set_accent(mode, accent);
        }
    }
}

fn explorer_factory(current: &SkinDocument, preferences: &Preferences) -> Option<&'static SkinDocument> {
    let (reference, previous) = explorer_references();
    static STYLE: std::sync::OnceLock<SkinDocument> = std::sync::OnceLock::new();
    match current.name.as_str() {
        "File Explorer" => [reference, previous].into_iter()
            .find(|factory| factory_or_accent_edit(current, factory, preferences)),
        "Windows 11" => {
            let factory = STYLE.get_or_init(|| document(BuiltinSkinId::Windows11));
            factory_or_accent_edit(current, factory, preferences).then_some(factory)
        }
        _ => None,
    }
}

fn active_explorer_factory(prefs: &Preferences) -> Option<&'static SkinDocument> {
    let current = prefs.custom_skin.as_ref()?;
    explorer_factory(current, prefs)
        .filter(|_| !prefs.skin_library.entries.iter().any(|saved| saved.document == *current))
}

pub fn explorer_active(preferences: &Preferences) -> bool {
    active_explorer_factory(preferences).is_some()
}

impl Preferences {
    pub fn effective_system_file_icons(&self) -> bool {
        if explorer_active(self) {
            self.explorer_system_file_icons.unwrap_or(true)
        } else {
            self.use_system_file_icons
        }
    }

    pub fn set_system_file_icons(&mut self, enabled: bool) {
        if explorer_active(self) {
            // The absence of an override also survives import from older profiles.
            self.explorer_system_file_icons = (!enabled).then_some(false);
        } else {
            self.use_system_file_icons = enabled;
        }
    }
}

pub(crate) fn resolved_document(prefs: &Preferences) -> Option<(std::borrow::Cow<'_, SkinDocument>, bool)> {
    let current = prefs.custom_skin.as_ref()?;
    if let Some(factory) = active_explorer_factory(prefs) {
        let mut effective = document(BuiltinSkinId::Explorer);
        copy_accent_edits(&mut effective, current, factory);
        return Some((std::borrow::Cow::Owned(effective), true));
    }
    Some((std::borrow::Cow::Borrowed(current), false))
}

pub(crate) fn effective_document(prefs: &Preferences) -> Option<std::borrow::Cow<'_, SkinDocument>> {
    resolved_document(prefs).map(|(document, _)| document)
}

pub fn active(preferences: &Preferences) -> Option<BuiltinSkinId> {
    let Some(current) = preferences.custom_skin.as_ref() else { return Some(BuiltinSkinId::Original); };
    if preferences.skin_library.entries.iter().any(|entry| &entry.document == current) {
        return None;
    }
    if explorer_factory(current, preferences).is_some() { return Some(BuiltinSkinId::Explorer); }
    if current.name == "Gray" && factory_or_accent_edit(current, &gray_palette(), preferences) {
        return Some(BuiltinSkinId::Gray);
    }
    identify_document(current)
}

#[cfg(test)]
mod palette_tests {
    use super::*;
    #[test]
    fn explorer_icon_choice_is_independent_across_profiles_and_modes() {
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        assert!(!prefs.effective_system_file_icons());
        for doc in [windows_palette(true), windows_palette(false), document(BuiltinSkinId::Windows11)] {
            prefs.custom_skin = Some(doc);
            assert!(prefs.effective_system_file_icons());
            for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
                assert!(prefs.theme_for_mode(mode, 1).explorer);
            }
        }
        prefs.set_system_file_icons(false);
        let mut prefs: Preferences = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        let mut explorer = prefs.export_skin();
        explorer.set_accent(Skin::Dark, Color::new(0x86cde7).unwrap());
        prefs.custom_skin = Some(document(BuiltinSkinId::Ocean));
        assert!(!prefs.effective_system_file_icons());
        prefs.set_system_file_icons(true);
        prefs.custom_skin = Some(explorer);
        assert!(prefs.theme_for_mode(Skin::Dark, 2).explorer);
        assert!(!prefs.effective_system_file_icons());
        prefs.set_system_file_icons(true);
        assert!(prefs.effective_system_file_icons());
        prefs.custom_skin = None;
        assert!(prefs.effective_system_file_icons());
        assert!(!prefs.theme(3).explorer);
    }

    #[test]
    fn named_and_modified_skins_do_not_inherit_explorer_controls_or_icons() {
        let mut prefs = Preferences::default();
        let doc = document(BuiltinSkinId::Explorer);
        prefs.custom_skin = Some(doc.clone());
        prefs.custom_skin.as_mut().unwrap().dark.text = Color::new(0xf3f3f3).unwrap();
        assert!(!prefs.theme(1).explorer);
        assert!(!prefs.effective_system_file_icons());
        prefs.skin_library.add_new(doc.clone()).unwrap();
        prefs.custom_skin = Some(doc);
        assert!(!prefs.theme(2).explorer);
        assert!(!prefs.effective_system_file_icons());
    }

    #[test]
    fn gray_and_windows_are_separate_presets_and_legacy_windows_recovers_its_palette() {
        assert!(!list().iter().any(|entry| entry.id == BuiltinSkinId::Windows11));
        let gray = Preferences { custom_skin: Some(document(BuiltinSkinId::Gray)), ..Default::default() };
        assert_eq!(active(&gray), Some(BuiltinSkinId::Gray));
        assert_eq!(effective_document(&gray).unwrap().light.accent.rgb(), gray_accent(Skin::Light));
        for legacy in [document(BuiltinSkinId::Windows11), windows_palette(false), windows_palette(true)] {
            let prefs = Preferences { custom_skin: Some(legacy), ..Default::default() };
            assert_eq!(active(&prefs), Some(BuiltinSkinId::Explorer));
            let effective = effective_document(&prefs).unwrap();
            assert_eq!(effective.light.accent.rgb(), 0x005fb8);
            assert_eq!(effective.dark.selected.rgb(), 0x333232);
        }
    }
}
pub fn provenance(id: BuiltinSkinId, mode: Skin) -> PaletteProvenance {
    match (id, mode) {
        (BuiltinSkinId::Original, Skin::Light) => PaletteProvenance::ApprovedLightReference,
        (BuiltinSkinId::Original, Skin::Dark) => PaletteProvenance::RetainedExisting,
        (BuiltinSkinId::Original, Skin::Forest) => PaletteProvenance::LegacyCompatible,
        _ => PaletteProvenance::ProjectPreset,
    }
}
