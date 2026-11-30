//! Actual public fm_settings resolver in an owned file fixture; no registry or real profile.
use fm_settings::profile_paths::{self,Mode,Request,RequestedMode};
use std::{fs,path::{Path,PathBuf}};
fn quoted(path:&Path)->String {format!("\"{}\"",path.to_string_lossy().replace('\\',"\\\\").replace('"',"\\\""))}
fn fixture()->(PathBuf,PathBuf,PathBuf,PathBuf) {
 let root=std::env::temp_dir().join(format!("fm-route345-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 let local=root.join("local");let program=root.join("install");let exe=program.join("filesmate_rust.exe");
 fs::create_dir_all(&program).unwrap();fs::create_dir_all(local.join("FilesMate")).unwrap();
 fs::write(&exe,b"owned synthetic profile-route host").unwrap();
 fs::write(local.join("FilesMate/appearance.json"),b"owned legacy bytes; do not migrate or remove").unwrap();
 let owner=format!(r#"{{"schema":2,"product_id":"FilesMate.TestBeta.StartupP0","version":"owned-345","install_root":{},"profile_root":{},"manifest_sha256":"{}","files":[{{"path":"filesmate_rust.exe","sha256":"5e599f0ea1bcdcbd0843c5f49a6c655e881882b92fef149f6cb2cb9c05c88087"}}]}}"#,quoted(&program),quoted(&local.join("FilesMate-Test-Beta-StartupP0/Profile")),"a".repeat(64));
 fs::write(program.join(profile_paths::TEST_INSTALL_OWNER_FILE),owner).unwrap();
 (root,local,program,exe)
}
fn request(local:&Path,mode:RequestedMode)->Request {Request{mode,data_override:None,settings_override:None,local_app_data:Some(local.to_path_buf())}}
#[test]
fn registered_installed_entry_keeps_verified_startup_p0_profile() {
 let (_root,local,_program,exe)=fixture();
 let plain=profile_paths::resolve(&exe,&request(&local,RequestedMode::Auto)).unwrap();
 assert_eq!(plain.mode,Mode::TestInstalled);assert!(plain.admit_startup(None).is_ok());
 // This is the exact --installed mode parsed by main for the real registered command.
 let entry=profile_paths::resolve(&exe,&request(&local,RequestedMode::Installed)).unwrap();
 let admission=entry.admit_startup(None);
 println!("actual_registered_entry_admission={:?}",admission);
 assert_eq!(entry.data_directory,plain.data_directory,"registered entry must not bypass the verified install owner");
 assert_eq!(entry.settings_directory,plain.settings_directory);
 assert_eq!(entry.mode,Mode::TestInstalled);assert!(admission.is_ok());
 assert!(!entry.data_directory.exists());
 assert_eq!(fs::read(local.join("FilesMate/appearance.json")).unwrap(),b"owned legacy bytes; do not migrate or remove");
}
#[test]
fn unmarked_installed_entry_still_requires_legacy_migration() {
 let (_root,local,program,exe)=fixture();fs::remove_file(program.join(profile_paths::TEST_INSTALL_OWNER_FILE)).unwrap();
 let plan=profile_paths::resolve(&exe,&request(&local,RequestedMode::Installed)).unwrap();
 assert_eq!(plan.mode,Mode::Installed);assert!(plan.admit_startup(None).is_err());
 assert_eq!(fs::read(local.join("FilesMate/appearance.json")).unwrap(),b"owned legacy bytes; do not migrate or remove");
}
#[test]
fn installed_entry_must_not_ignore_invalid_test_owner() {
 let (_root,local,program,exe)=fixture();fs::write(program.join(profile_paths::TEST_INSTALL_OWNER_FILE),b"{").unwrap();
 assert!(profile_paths::resolve(&exe,&request(&local,RequestedMode::Installed)).is_err(),"invalid test owner must fail closed before native-profile fallback");
}
#[test]
fn explicit_portable_entry_keeps_its_local_profile() {
 let (_root,local,program,exe)=fixture();
 let plan=profile_paths::resolve(&exe,&request(&local,RequestedMode::Portable)).unwrap();
 assert_eq!(plan.mode,Mode::Portable);assert_eq!(plan.data_directory,program.join("FilesMateData"));
 assert!(!plan.data_directory.exists());
}
