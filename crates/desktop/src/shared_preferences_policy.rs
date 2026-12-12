use fm_contracts::ThemeSnapshot;
use fm_settings::Preferences;
// Keep the same serialized pair for comparison and field-level undo.
pub(super) fn preference_edit(a: &Preferences, b: &Preferences)
    -> serde_json::Result<Option<(serde_json::Value, serde_json::Value)>> {
    let before = serde_json::to_value(a)?;
    let after = serde_json::to_value(b)?;
    Ok((before != after).then_some((before, after)))
}
pub(crate) fn same_theme(a:&ThemeSnapshot,b:&ThemeSnapshot)->bool {
    let(mut a,mut b)=(a.clone(),b.clone());a.revision=0;b.revision=0;
    match(serde_json::to_value(a),serde_json::to_value(b)){(Ok(a),Ok(b))=>a==b,_=>false}
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn p0_navigation_save_does_not_publish_a_theme_change() {
        let a=Preferences::default();let mut b=a.clone();
        b.navigation.active=1;
        assert!(preference_edit(&a,&b).unwrap().is_some());
        assert!(same_theme(&a.theme(1),&b.theme(99)));
        assert!(preference_edit(&a,&a).unwrap().is_none());
    }
    #[test] fn p0_real_appearance_change_still_publishes() {
        let a=Preferences::default();let mut b=a.clone();b.name_size+=2.;
        assert!(!same_theme(&a.theme(1),&b.theme(1)));
        b=a.clone();b.reduce_motion=!b.reduce_motion;
        assert!(!same_theme(&a.theme(1),&b.theme(1)));
    }
    #[test] fn r34_same_mode_preset_changes_pass_the_theme_publication_gate() {
        use fm_settings::skin::builtin_skins::{self, BuiltinSkinId};
        for mode in [fm_contracts::Skin::Light, fm_contracts::Skin::Dark, fm_contracts::Skin::Forest] {
            let mut a=Preferences::default();a.skin=mode;
            a.custom_skin=Some(builtin_skins::document(BuiltinSkinId::Ocean));
            let mut b=a.clone();b.custom_skin=Some(builtin_skins::document(BuiltinSkinId::Paper));
            assert_eq!(a.theme(1).skin,b.theme(1).skin);
            assert!(!same_theme(&a.theme(1),&b.theme(1)));
            assert!(same_theme(&a.theme(1),&a.theme(99)));
        }
    }
}
