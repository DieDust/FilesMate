use super::{ViewMode, ViewPreferences};
#[test]
fn type_cards_can_close_to_the_previous_layout_after_restart() {
    for previous in [ViewMode::Details, ViewMode::List, ViewMode::Icons] {
        let mut preferences = ViewPreferences { mode: previous, ..Default::default() };
        preferences.set_type_cards(true);
        assert_eq!(preferences.mode, ViewMode::TypeCards);
        let mut restored: ViewPreferences = serde_json::from_str(&serde_json::to_string(&preferences).unwrap()).unwrap();
        restored.set_type_cards(false);
        assert_eq!(restored.mode, previous);
    }
}
#[test]
fn legacy_type_cards_without_a_return_layout_can_turn_off() {
    let mut restored: ViewPreferences = serde_json::from_str(r#"{"mode":"TypeCards"}"#).unwrap();
    restored.set_type_cards(false);
    assert_eq!(restored.mode, ViewMode::Details);
    assert_eq!(restored.type_cards_return, None);
}
