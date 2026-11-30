use fm_contracts::Skin;
use fm_settings::{
    Preferences,
    skin::{
        SkinDocument,
        builtin_skins::{self, BuiltinSkinId, PaletteProvenance},
        theme_policy::{SystemAppearance, ThemePolicy},
    },
};

#[test]
fn builtins_retain_original_and_expose_complete_project_presets() {
    assert_eq!(
        builtin_skins::list().iter().map(|entry| entry.id).collect::<Vec<_>>(),
        [BuiltinSkinId::Original, BuiltinSkinId::Ocean, BuiltinSkinId::Paper,
         BuiltinSkinId::Grove, BuiltinSkinId::Windows11, BuiltinSkinId::Explorer]
    );
    let id = BuiltinSkinId::Original;
    let document = builtin_skins::document(id);
    document.validate().unwrap();
    let retained = SkinDocument::default();
    for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
        assert_eq!(document.palette(mode), retained.palette(mode));
    }
    assert_eq!(
        builtin_skins::provenance(id, Skin::Light),
        PaletteProvenance::ApprovedLightReference
    );
    assert_eq!(
        builtin_skins::provenance(id, Skin::Dark),
        PaletteProvenance::RetainedExisting
    );
    assert_eq!(
        builtin_skins::provenance(id, Skin::Forest),
        PaletteProvenance::LegacyCompatible
    );
    for entry in builtin_skins::list().iter().skip(1) {
        for mode in [Skin::Light, Skin::Dark, Skin::Forest] {
            assert_eq!(builtin_skins::provenance(entry.id, mode), PaletteProvenance::ProjectPreset);
        }
    }
}
#[test]
fn missing_system_appearance_preserves_existing_and_legacy_modes() {
    for retained in [Skin::Light, Skin::Dark, Skin::Forest] {
        assert_eq!(ThemePolicy::System.resolve(retained, None), retained);
        assert_eq!(
            ThemePolicy::System.resolve(retained, Some(SystemAppearance::Dark)),
            Skin::Dark
        );
        assert_eq!(
            ThemePolicy::Fixed(retained).resolve(Skin::Light, Some(SystemAppearance::Dark)),
            retained
        );
    }
}
#[test]
fn system_policy_keeps_both_custom_palettes_and_never_rewrites_preferences() {
    let mut prefs = Preferences::default();
    prefs.skin = Skin::Forest;
    let mut doc = SkinDocument::default();
    doc.dark.panel = fm_contracts::skin::Color::new(0x123456).unwrap();
    prefs.custom_skin = Some(doc);
    let before = serde_json::to_value(&prefs).unwrap();
    assert_eq!(
        ThemePolicy::System
            .theme(&prefs, Some(SystemAppearance::Dark), 12)
            .panel,
        0x123456
    );
    assert_eq!(
        ThemePolicy::System
            .theme(&prefs, Some(SystemAppearance::Light), 12)
            .skin,
        Skin::Light
    );
    assert_eq!(serde_json::to_value(&prefs).unwrap(), before);
}
