use fm_settings::{Column, Preferences};

fn round_trip(p: &Preferences) -> Preferences {
    serde_json::from_slice(&serde_json::to_vec(p).unwrap()).unwrap()
}

#[test]
fn old_profile_without_marker_gets_view_specific_defaults() {
    let mut legacy = serde_json::to_value(Preferences::default()).unwrap();
    legacy["view"].as_object_mut().unwrap().remove("column_order_customized");
    let p: Preferences = serde_json::from_value(legacy).unwrap();
    assert!(!p.view.column_order_customized);
    assert_eq!(p.directory_columns(false), &[Column::Name, Column::Type, Column::Size, Column::Modified, Column::Created, Column::Tags]);
    assert_eq!(&p.directory_columns(true)[..2], &[Column::Location, Column::Name]);
}

#[test]
fn existing_custom_order_widths_and_name_policy_survive_round_trip() {
    let mut p = Preferences::default();
    p.columns = vec![Column::Size, Column::Name, Column::Location];
    p.view.auto_name_width = false;
    p.view.set_width(Column::Name, 333.);
    p.view.set_width(Column::Location, 287.);
    let restored = round_trip(&p);
    for recursive in [false, true] { assert_eq!(restored.directory_columns(recursive), p.columns); }
    assert_eq!(restored.view, p.view);
    assert_eq!(restored.name_size, p.name_size);
    assert_eq!(restored.details_size, p.details_size);
}

#[test]
fn explicit_legacy_order_is_preserved_after_save() {
    let mut p = Preferences::default();
    let legacy = p.columns.clone();
    *p.customize_directory_columns() = legacy.clone();
    let restored = round_trip(&p);
    assert!(restored.view.column_order_customized);
    assert_eq!(restored.directory_columns(false), legacy);
    assert_eq!(restored.directory_columns(true), legacy);
}
