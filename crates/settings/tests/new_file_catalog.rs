// Compile the catalog independently while using production localization.
use fm_settings::localization;
#[path = "../src/new_file_types.rs"]
mod new_file_types;
use fm_contracts::NewFileFormat;
use new_file_types::*;

#[test]
fn defaults_enable_all_ten_and_build_correct_commands() {
    let catalog = NewFileCatalog::default();
    assert_eq!(catalog.entries().len(), 10);
    assert_eq!(catalog.enabled().collect::<Vec<_>>(), NewFileFormat::ALL);
    assert_eq!(catalog.available_to_add().count(), 0);
    for format in NewFileFormat::ALL {
        let name = format.default_name();
        assert!(catalog.command(format, name).is_ok());
    }
    assert!(
        catalog
            .command(NewFileFormat::Word, "fake.doc".into())
            .is_err()
    );
}

#[test]
fn custom_types_are_canonical_and_keep_their_selected_suffix() {
    let mut catalog = NewFileCatalog::default();
    catalog.add_custom(" .YaML ").unwrap();
    let format = catalog.enabled().last().unwrap();
    assert_eq!(format.extension(), Some("yaml"));
    let before = catalog.clone();
    for invalid in ["YAML", ".docx", "..yaml", "path/yml", "g:ini", "bad name", ""] {
        assert!(catalog.add_custom(invalid).is_err(), "{invalid}");
        assert_eq!(catalog, before);
    }
    assert!(catalog.command(format.clone(), "config.YAML".into()).is_ok());
    assert!(catalog.command(format.clone(), "config.yml".into()).is_err());
    catalog.apply(NewFileSettingsAction::SetEnabled(format.clone(), false)).unwrap();
    assert!(catalog.command(format, "config.yaml".into()).is_err());
    let duplicate_builtin: NewFileCatalog = serde_json::from_str(
        r#"{"entries":[{"format":{"custom":"DOCX"},"enabled":true}]}"#,
    ).unwrap();
    assert!(duplicate_builtin.validate().is_err());
}

#[test]
fn remove_disable_add_and_empty_catalog_survive_serialization() {
    let mut catalog = NewFileCatalog::default();
    catalog
        .apply(NewFileSettingsAction::Remove(NewFileFormat::Word))
        .unwrap();
    catalog
        .apply(NewFileSettingsAction::SetEnabled(
            NewFileFormat::Excel,
            false,
        ))
        .unwrap();
    let mut loaded: NewFileCatalog =
        serde_json::from_slice(&serde_json::to_vec(&catalog).unwrap()).unwrap();
    assert_eq!(loaded, catalog);
    assert!(
        loaded
            .command(NewFileFormat::Word, "a.docx".into())
            .is_err()
    );
    assert!(
        loaded
            .command(NewFileFormat::Excel, "a.xlsx".into())
            .is_err()
    );
    assert_eq!(
        loaded.available_to_add().collect::<Vec<_>>(),
        vec![NewFileFormat::Word]
    );
    loaded
        .apply(NewFileSettingsAction::Add(NewFileFormat::Word))
        .unwrap();
    assert!(loaded.command(NewFileFormat::Word, "a.docx".into()).is_ok());
    for format in NewFileFormat::ALL {
        loaded.apply(NewFileSettingsAction::Remove(format)).unwrap();
    }
    let empty: NewFileCatalog =
        serde_json::from_slice(&serde_json::to_vec(&loaded).unwrap()).unwrap();
    assert_eq!(empty.enabled().count(), 0);
    assert_eq!(empty.available_to_add().count(), 10);
}

#[test]
fn invalid_catalogs_and_actions_fail_without_changing_draft() {
    let mut catalog = NewFileCatalog::default();
    let before = catalog.clone();
    assert!(
        catalog
            .apply(NewFileSettingsAction::Add(NewFileFormat::Json))
            .is_err()
    );
    assert_eq!(catalog, before);
    let duplicate: NewFileCatalog = serde_json::from_str(
        r#"{"entries":[{"format":"txt","enabled":true},{"format":"txt","enabled":false}]}"#,
    )
    .unwrap();
    assert!(duplicate.validate().is_err());
    assert!(
        duplicate
            .command(NewFileFormat::Txt, "x.txt".into())
            .is_err()
    );
    assert!(
        serde_json::from_str::<NewFileCatalog>(r#"{"entries":[{"format":"exe","enabled":true}]}"#)
            .is_err()
    );
    catalog
        .apply(NewFileSettingsAction::Remove(NewFileFormat::Json))
        .unwrap();
    let before = catalog.clone();
    assert!(
        catalog
            .apply(NewFileSettingsAction::SetEnabled(NewFileFormat::Json, true))
            .is_err()
    );
    assert_eq!(catalog, before);
}
