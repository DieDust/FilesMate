//! Real lock-owning Store provenance; no revision-based freshness inference.
use super::*;
use std::sync::atomic::{AtomicU64,Ordering};
fn fixture(label:&str)->PathBuf{static N:AtomicU64=AtomicU64::new(1);let p=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture parent")).join(format!("fresh-settings-{label}-{}-{}",std::process::id(),N.fetch_add(1,Ordering::Relaxed)));assert!(!p.exists());fs::create_dir(&p).unwrap();p}
#[test]fn fresh_evidence_requires_this_open_success_not_existing_revision_one(){
 let p=fixture("fresh");let(store,loaded)=Store::open(p.clone(),None).unwrap();assert!(store.fresh_initialization());assert_eq!(loaded.snapshot.revision,1);assert!(loaded.writable);drop(store);
 let before=fs::read(p.join("settings.json")).unwrap();let(store,loaded)=Store::open(p.clone(),None).unwrap();assert!(!store.fresh_initialization());assert_eq!(loaded.snapshot.revision,1);assert_eq!(fs::read(p.join("settings.json")).unwrap(),before);
}
#[test]fn backup_legacy_and_corrupt_input_do_not_grant_fresh_evidence(){
 let p=fixture("backup");fs::write(p.join("settings.bak"),b"retained backup bytes").unwrap();let(s,_)=Store::open(p.clone(),None).unwrap();assert!(!s.fresh_initialization());assert_eq!(fs::read(p.join("settings.bak")).unwrap(),b"retained backup bytes");drop(s);
 let p=fixture("legacy");let old=fixture("legacy-input");fs::write(old.join("appearance.json"),b"{}").unwrap();let(s,_)=Store::open(p,Some(&old)).unwrap();assert!(!s.fresh_initialization());drop(s);
 let p=fixture("corrupt");fs::write(p.join("settings.json"),b"invalid JSON retained").unwrap();let(s,l)=Store::open(p.clone(),None).unwrap();assert!(!s.fresh_initialization());assert!(!l.writable);assert_eq!(fs::read(p.join("settings.json")).unwrap(),b"invalid JSON retained");
}
#[test]fn initial_save_io_failure_returns_no_store_or_fresh_evidence(){
 let p=fixture("save-failure");let temp=p.join(format!("write-{}.json",std::process::id()));fs::create_dir(&temp).unwrap();
 assert!(Store::open(p.clone(),None).is_err());assert!(!p.join("settings.json").exists());assert!(temp.is_dir());
 // Real I/O failure with retained temp fixture, not ACL mutation. This fixture
 // is not an otherwise-empty profile, so it does not exercise a late failure
 // after fresh_profile=true; the production assignment is strictly after save?.
}

#[test]
fn default_pins_are_saved_once_and_removed_pins_stay_removed() {
    use crate::bookmarks::{Command, Surface};
    use fm_contracts::LocatedFile;
    let directory = fixture("default-pins");
    let (mut store, loaded) = Store::open_with_initial_preferences(directory.clone(), None, |prefs| {
        prefs.seed_default_pins(|folder| {
            let object = match folder {
                DefaultPinnedFolder::Downloads => 1,
                DefaultPinnedFolder::Pictures | DefaultPinnedFolder::Videos => 2,
                _ => return None,
            };
            Some(LocatedFile {
                id: fm_contracts::FileId { volume: 1, object },
                path: format!("C:/fixture/{object}").into(),
            })
        });
    }).unwrap();
    assert!(store.fresh_initialization());
    let mut snapshot = loaded.snapshot;
    let pins = &snapshot.preferences.navigation.pins;
    assert_eq!(pins.iter().map(|pin| pin.default_folder).collect::<Vec<_>>(), vec![
        Some(DefaultPinnedFolder::Downloads), Some(DefaultPinnedFolder::Pictures),
    ]);
    assert!(snapshot.preferences.navigation.references(Surface::Bar).is_empty());
    let download = pins[0].id;
    let pictures = pins[1].id;
    snapshot.preferences.bookmark_command(Command::Remove(download)).unwrap();
    snapshot.preferences.bookmark_command(Command::Rename { id: pictures, label: "My photos".into() }).unwrap();
    snapshot.revision += 1;
    store.save(&snapshot).unwrap();
    drop(store);

    let (store, loaded) = Store::open_with_initial_preferences(directory, None, |_| {
        panic!("Existing profiles must skip initial preferences");
    }).unwrap();
    assert!(!store.fresh_initialization());
    let pins = &loaded.snapshot.preferences.navigation.pins;
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].display_label(), "My photos");
    assert!(pins[0].default_folder.is_none());
    for language in localization::Language::ALL {
        for folder in DefaultPinnedFolder::ALL {
            assert!(localization::lookup(language, folder.label()).is_some());
        }
    }
}
