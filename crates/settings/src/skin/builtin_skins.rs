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
            document.light = palette([0xf0f4f9,0xfafcff,0xffffff,0xe7eef7,0x152b44,0x405975,0x7b8ca0,0xbecde0,
                0xe6effb,0xd4e4fa,0xf7d995,0x225da8,0xffffff,0xa72d3b,0x8b6200]);
            document.dark = palette([0x172332,0x1d2c3f,0x25374e,0x14202f,0xe8f1ff,0xb1c2d9,0x7588a0,0x506982,
                0x263e5b,0x324f72,0x5a4b29,0x8bb8f0,0x102138,0xffb3bb,0xeacf8e]);
        }
        BuiltinSkinId::Paper => {
            document.name = "Paper".into();
            document.light = palette([0xf7f1e7,0xfffdf7,0xffffff,0xeee5d6,0x382a1e,0x66513c,0x9c8c7b,0xd5c3aa,
                0xf4e9d5,0xebd8b8,0xf7dc91,0x8a4c20,0xffffff,0xac3341,0x895d05]);
            document.dark = palette([0x2a231d,0x332b22,0x40352a,0x241e18,0xf7ecdd,0xcdbba2,0xa18c74,0x7e6b55,
                0x493b2c,0x5c4933,0x66552a,0xe5b37b,0x33200c,0xffb4bc,0xe7c686]);
        }
        BuiltinSkinId::Grove => {
            document.name = "Grove".into();
            document.light = palette([0xeef5ef,0xfafefa,0xffffff,0xe3eee5,0x193a2b,0x3d604b,0x7f9687,0xbdd2c3,
                0xe5f1e8,0xd2e8d9,0xf3de9d,0x236447,0xffffff,0xa52f43,0x826506]);
            document.dark = palette([0x172a20,0x1e3428,0x294333,0x13251b,0xe5f5e9,0xafcbb8,0x73947e,0x50755d,
                0x294c38,0x365e46,0x5a542a,0x8ac5a4,0x0e2b1b,0xffb3c2,0xdccf84]);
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

pub fn explorer_active(preferences: &Preferences) -> bool {
    active(preferences) == Some(BuiltinSkinId::Explorer)
}

pub(crate) fn effective_document(prefs: &Preferences) -> Option<std::borrow::Cow<'_, SkinDocument>> {
    let current = prefs.custom_skin.as_ref()?;
    if let Some(factory) = explorer_factory(current, prefs).filter(|_| explorer_active(prefs)) {
        let mut effective = document(BuiltinSkinId::Explorer);
        copy_accent_edits(&mut effective, current, factory);
        return Some(std::borrow::Cow::Owned(effective));
    }
    Some(std::borrow::Cow::Borrowed(current))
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
