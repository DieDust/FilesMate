use fm_settings::{Preferences, SCHEMA, Snapshot};

#[test]
fn legacy_profile_keeps_bundled_icons_and_preserves_unrelated_extension_data() {
    let preferences: Preferences =
        serde_json::from_str(r#"{"font":"Segoe UI","skin":"Forest","future_option":{"retain":true}}"#).unwrap();
    assert!(!preferences.use_system_file_icons);
    assert_eq!(preferences.extensions["future_option"]["retain"], true);
    preferences.validate().unwrap();
}

#[test]
fn saved_snapshot_restores_icon_choice_and_rejects_invalid_boolean() {
    let mut preferences = Preferences::default();
    preferences.use_system_file_icons = true;
    let snapshot = Snapshot {
        schema: SCHEMA,
        revision: 17,
        preferences,
    };
    let saved = serde_json::to_vec(&snapshot).unwrap();
    let restored: Snapshot = serde_json::from_slice(&saved).unwrap();
    assert_eq!(restored.schema, SCHEMA);
    assert_eq!(restored.revision, 17);
    assert!(restored.preferences.use_system_file_icons);
    restored.preferences.validate().unwrap();
    assert!(serde_json::from_str::<Preferences>(r#"{"use_system_file_icons":"true"}"#).is_err());
    assert!(serde_json::from_str::<Preferences>(r#"{"use_system_file_icons":null}"#).is_err());
}
