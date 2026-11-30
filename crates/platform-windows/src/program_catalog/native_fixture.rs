//! Explicitly selected Windows fixture: creates private links, never executes them.
use super::*;
use std::os::windows::ffi::OsStrExt;
use windows::{core::PCWSTR,Win32::System::Com::{STATSTG,STATFLAG_NONAME,STREAM_SEEK_SET}};
fn encode(target:&std::path::Path,args:&str,directory:&std::path::Path)->Vec<u8> {
    let _apartment=native::Apartment::new().unwrap();
    let target:Vec<_>=target.as_os_str().encode_wide().chain(Some(0)).collect();
    let directory:Vec<_>=directory.as_os_str().encode_wide().chain(Some(0)).collect();
    let args:Vec<_>=args.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let link:IShellLinkW=CoCreateInstance(&ShellLink,None,CLSCTX_INPROC_SERVER).unwrap();
        link.SetPath(PCWSTR(target.as_ptr())).unwrap();link.SetArguments(PCWSTR(args.as_ptr())).unwrap();
        link.SetWorkingDirectory(PCWSTR(directory.as_ptr())).unwrap();
        let stream=SHCreateMemStream(None).unwrap();let persist:IPersistStream=link.cast().unwrap();
        persist.Save(&stream,true).unwrap();let mut stat=STATSTG::default();stream.Stat(&mut stat,STATFLAG_NONAME).unwrap();
        assert!(stat.cbSize<=MAX_BYTES as u64);let mut bytes=vec![0;stat.cbSize as usize];
        stream.Seek(0,STREAM_SEEK_SET,None).unwrap();let mut read=0;
        stream.Read(bytes.as_mut_ptr().cast(),bytes.len() as u32,Some(&mut read)).ok().unwrap();
        assert_eq!(read as usize,bytes.len());bytes
    }
}
#[test]
#[ignore = "Central runs explicitly with FM_SYSTEM_TEST_ROOT; writes private fixtures only"]
fn native_fixture_preserves_arguments_and_working_directories_without_launching() {
    let canonical=std::fs::canonicalize(std::env::var_os("FM_SYSTEM_TEST_ROOT").expect("explicit private fixture root required")).unwrap();
    let root=super::super::drive_spelling(&canonical);
    let fixture=root.join(format!("program-link-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    assert_eq!(fixture.parent(),Some(root.as_path()));assert!(fixture.starts_with(&root));std::fs::create_dir(&fixture).unwrap();
    let target=fixture.join("QQ.exe");std::fs::write(&target,b"fixture only; never executed").unwrap();
    let work_a=fixture.join("work-a");let work_b=fixture.join("work-b");std::fs::create_dir(&work_a).unwrap();std::fs::create_dir(&work_b).unwrap();
    let cancel=Cancel::default();let mut identities=Vec::new();let mut owned=vec![target.clone()];
    for (name,args,directory) in [("one.lnk","--profile A",&work_a),("two.lnk","--profile B",&work_a),("three.lnk","--profile A",&work_b)] {
        let path=fixture.join(name);std::fs::write(&path,encode(&target,args,directory)).unwrap();owned.push(path.clone());
        let entry=crate::inspect(&path).unwrap();let launch=read(&entry,&cancel).unwrap().expect("ordinary native fixture link must be understood");
        assert_eq!(launch.arguments,args);assert_eq!(launch.target,crate::locate(&target).unwrap().id);
        assert!(matches!(&launch.working_directory,WorkingDirectory::Verified {id,..} if *id==crate::locate(directory).unwrap().id));
        let report=collect(Plan {direct:vec![(path.clone(),Source::UserPrograms,String::new())],..Default::default()},&native::Native,&cancel);
        assert!(!report.incomplete);assert!(report.issues.is_empty());assert_eq!(report.entries.len(),1);
        assert_eq!(report.entries[0].launch,Some(launch.clone()));
        identities.push(launch);
    }
    assert_ne!(identities[0],identities[1]);assert_ne!(identities[0],identities[2]);
    // A stale volume property keeps the original entry opaque; it must not be
    // normalized to the otherwise matching target and launch arguments.
    let mut stale=std::fs::read(fixture.join("one.lnk")).unwrap();
    let volume=ordinary(&stale).unwrap().2.expect("native SDK emits target volume metadata");
    let guid_at=stale.windows(16).position(|v|v==volume).unwrap();stale[guid_at]^=1;
    let stale_path=fixture.join("stale-volume.lnk");std::fs::write(&stale_path,stale).unwrap();owned.push(stale_path.clone());
    assert!(read(&crate::inspect(&stale_path).unwrap(),&cancel).unwrap().is_none());
    let report=collect(Plan {direct:vec![(stale_path.clone(),Source::UserPrograms,String::new())],..Default::default()},&native::Native,&cancel);
    assert!(!report.incomplete);assert!(report.issues.is_empty());assert_eq!(report.entries.len(),1);assert!(report.entries[0].launch.is_none());
    // Removing the target makes the original link unresolved, never a guessed program.
    std::fs::remove_file(&target).unwrap();
    let entry=crate::inspect(&fixture.join("one.lnk")).unwrap();assert!(read(&entry,&cancel).is_err());
    let report=collect(Plan {direct:vec![(fixture.join("one.lnk"),Source::UserPrograms,String::new())],..Default::default()},&native::Native,&cancel);
    assert!(report.incomplete);assert_eq!(report.entries.len(),1);assert!(report.entries[0].launch.is_none());
    assert_eq!(report.issues.len(),1);assert!(report.issues[0].contains("one.lnk"));
    assert!(report.issues[0].contains("Verify shortcut target:"));
    assert!(!report.issues[0].contains(fixture.to_string_lossy().as_ref()));
    for path in owned.into_iter().skip(1) {std::fs::remove_file(path).unwrap();}
    std::fs::remove_dir(work_a).unwrap();std::fs::remove_dir(work_b).unwrap();std::fs::remove_dir(fixture).unwrap();
}
