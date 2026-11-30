//! Deterministic observation/publication interleaving. Only owned TEMP fixtures.
use super::*;
use std::{process::{Command, Stdio}, time::{Duration, Instant}};

#[test]
fn publication_child() {
    let Some(root) = std::env::var_os("FM_ADMISSION_PUBLISH_ROOT").map(PathBuf::from) else { return; };
    let mode = std::env::var("FM_ADMISSION_PUBLISH_MODE").unwrap();
    let settings = root.join("data/settings-v1");
    if mode == "legacy" {
        fs::create_dir_all(&settings).unwrap();
        fs::write(settings.join("appearance.json"), b"{\"theme\":\"Dark\"}").unwrap();
        return;
    }
    if mode == "sessions-only" {
        fs::create_dir_all(settings.join("sessions-v1")).unwrap();
        return;
    }
    let (store, loaded) = crate::Store::open(settings.clone(), None).unwrap();
    assert!(loaded.writable);
    assert!(settings.join("settings.json").exists());
    if mode == "native-sessions" {
        use fm_contracts::*;
        let source = root.join("source"); fs::create_dir(&source).unwrap();
        let directory = fm_platform_windows::locate(&source).unwrap();
        let memory = ViewMemory {schema:VIEW_MEMORY_SCHEMA,root:directory,
            options:ViewOptions::default(),query_scope:None,selected:vec![],expanded:vec![],parents:vec![],
            primary:None,anchor:None,anchor_index:0,fractional_ratio:0.,state:LoadState::Complete};
        let repo = store.sessions(); repo.save(&memory, 1).unwrap();
        assert!(settings.join("sessions-v1").is_dir());
    }
    drop(store);
    match mode.as_str() {
        "future" => { let mut snapshot=loaded.snapshot; snapshot.schema=crate::SCHEMA+1;
            fs::write(settings.join("settings.json"),serde_json::to_vec(&snapshot).unwrap()).unwrap(); }
        "corrupt" => { fs::write(settings.join("settings.json"),b"{broken").unwrap(); }
        "invalid-preferences" => { let mut snapshot=loaded.snapshot; snapshot.preferences.name_size=0.;
            fs::write(settings.join("settings.json"),serde_json::to_vec(&snapshot).unwrap()).unwrap(); }
        "prepared" => { fs::write(root.join("data/migration-report.json"),
            br#"{"schemaVersion":1,"readyForNativeValidation":false}"#).unwrap(); }
        "native-with-legacy" => { fs::write(settings.join("appearance.json"),b"old-data").unwrap(); },
        "native" | "native-sessions" => {},
        _ => panic!("unsupported synthetic mode"),
    }
}

fn bytes_under(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(base:&Path, path:&Path, out:&mut Vec<(PathBuf,Vec<u8>)>) {
        if !path.exists() { return; }
        for entry in fs::read_dir(path).unwrap() {
            let path=entry.unwrap().path();
            let meta=fs::symlink_metadata(&path).unwrap();
            assert!(!reparse(&meta));
            if meta.is_dir() { walk(base,&path,out); }
            else { out.push((path.strip_prefix(base).unwrap().to_path_buf(),fs::read(path).unwrap())); }
        }
    }
    let mut out=vec![];walk(root,root,&mut out);out.sort_by(|a,b|a.0.cmp(&b.0));out
}
fn publication_case(mode: &'static str, admitted: bool) {
    let root=std::env::temp_dir().join(format!("fm-ar-{}-{}-{mode}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&root).unwrap();
    let data=root.join("data"); let settings=data.join("settings-v1");
    let plan=resolve(&std::env::current_exe().unwrap(),&Request {mode:RequestedMode::Auto,
        data_override:Some(data),settings_override:Some(settings.clone()),local_app_data:None}).unwrap();
    assert!(!settings.exists());
    let receipt=std::rc::Rc::new(std::cell::RefCell::new(None));
    let observed=receipt.clone();let published_root=root.clone();
    AFTER_MISSING_SETTINGS.with(|slot| *slot.borrow_mut()=Some(Box::new(move || {
        assert!(!settings.exists(),"read-only admission created state before the gate");
        let mut child=Command::new(std::env::current_exe().unwrap())
            .args(["--exact","profile_paths::admission_race_tests::publication_child","--nocapture","--test-threads=1"])
            .env("FM_ADMISSION_PUBLISH_ROOT",&published_root).env("FM_ADMISSION_PUBLISH_MODE",mode)
            .stdout(Stdio::from(fs::File::create(published_root.join("child.stdout")).unwrap()))
            .stderr(Stdio::from(fs::File::create(published_root.join("child.stderr")).unwrap())).spawn().unwrap();
        let deadline=Instant::now()+Duration::from_secs(15);
        loop {
            if let Some(status)=child.try_wait().unwrap() { assert!(status.success());break; }
            if Instant::now()>=deadline { let _=child.kill();let _=child.wait();panic!("owned publication child timed out"); }
            std::thread::sleep(Duration::from_millis(10));
        }
        *observed.borrow_mut()=Some(bytes_under(&published_root));
    })));
    let result=plan.admit_startup(None);
    assert!(AFTER_MISSING_SETTINGS.with(|slot|slot.borrow().is_none()));
    assert_eq!(result.is_ok(),admitted,"{mode}: {result:?}");
    assert_eq!(bytes_under(&root),receipt.borrow().as_ref().unwrap().clone(),"admission wrote state");
}
#[test]
fn concurrent_native_publication_after_missing_observation_is_admitted() { publication_case("native",true); }
#[test]
fn concurrent_native_and_sessions_publication_is_admitted() { publication_case("native-sessions",true); }
#[test]
fn concurrent_legacy_unknown_corrupt_and_prepared_evidence_remains_blocked() {
    for mode in ["legacy","sessions-only","future","corrupt","invalid-preferences","prepared","native-with-legacy"] { publication_case(mode,false); }
}
