//! One global binding; fixed application commands retain their own combinations.
pub const DEFAULT: &str = "Alt+Space";
pub fn default_value() -> String { DEFAULT.into() }
pub fn parse(value: &str) -> Result<fm_platform_windows::quick_hotkey::Binding, String> {
    let binding=fm_platform_windows::quick_hotkey::Binding::parse(value)
        .map_err(|_|crate::localization::tr("settings.search.hotkey.invalid").to_string())?;
    let canonical=binding.label();
    if ["Ctrl+A","Ctrl+N","Ctrl+T","Ctrl+D","Ctrl+W","Ctrl+Alt+2","Ctrl+Alt+O","Ctrl+Alt+E","Ctrl+Alt+C","Ctrl+Alt+W",
        "Ctrl+Shift+C","Ctrl+Shift+M","Ctrl+Shift+T","Ctrl+Shift+N","Ctrl+F","Ctrl+C","Ctrl+X","Ctrl+V","Ctrl+Z","Ctrl+Y"].contains(&canonical.as_str()) {
        return Err(crate::localization::tr("settings.search.hotkey.duplicate").into());
    }
    Ok(binding)
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn existing_commands_cannot_be_shadowed() {
        for duplicate in ["Ctrl+F","Ctrl+Alt+2","Ctrl+Shift+N","control+c"] { assert!(parse(duplicate).is_err()); }
        assert!(parse(DEFAULT).is_ok());
        assert!(parse("Ctrl+Alt+Shift+F10").is_ok());
    }
    #[test] fn legacy_default_restore_and_rejected_save_preserve_disk() {
        let legacy:crate::search_preferences::SearchPreferences=serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.global_hotkey,DEFAULT);
        let root=std::env::temp_dir().join(format!("fm-owned-global-hotkey-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let (mut store,mut loaded)=crate::Store::open(root.clone(),None).unwrap();
        loaded.snapshot.preferences.search.global_hotkey=parse("shift+ALT+ctrl+f10").unwrap().label();
        loaded.snapshot.revision+=1;store.save(&loaded.snapshot).unwrap();drop(store);
        let (mut store,mut restored)=crate::Store::open(root.clone(),None).unwrap();
        assert_eq!(restored.snapshot.preferences.search.global_hotkey,"Ctrl+Alt+Shift+F10");
        let before=std::fs::read(root.join("settings.json")).unwrap();
        for invalid in ["Ctrl+F","Win+Space","Ctrl+Ctrl+Q"] {
            restored.snapshot.preferences.search.global_hotkey=invalid.into();
            restored.snapshot.revision+=1;
            assert!(store.save(&restored.snapshot).is_err());
            assert_eq!(std::fs::read(root.join("settings.json")).unwrap(),before);
        }
    }
}
