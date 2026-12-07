use super::{protocol::*, *};
use std::path::PathBuf;
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "fm-native-menu-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn request(&self) -> Request {
        let root = self.0.join("root");
        std::fs::create_dir(&root).unwrap();
        let source = root.join("sample.txt");
        std::fs::write(&source, b"private native menu fixture").unwrap();
        Request {
            version: VERSION,
            token: 19,
            parent_pid: std::process::id(),
            owner: 0,
            mode: Mode::Audit,
            target: Target::Items,
            files: vec![crate::locate(&source).unwrap()],
            roots: vec![crate::locate(&root).unwrap()],
            extended: false,
        }
    }
}
#[test]
fn shell_menu_protocol_bounds_and_audit_receipts_are_enforced() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    request.validate().unwrap();
    let mut bytes = Vec::new();
    write_frame(&request, &mut bytes, REQUEST_LIMIT).unwrap();
    let restored: Request = read_frame(&mut bytes.as_slice(), REQUEST_LIMIT).unwrap();
    assert_eq!(restored.files, request.files);
    for size in [0, REQUEST_LIMIT as u32 + 1, u32::MAX] {
        assert!(read_frame::<Request>(&mut size.to_le_bytes().as_slice(), REQUEST_LIMIT).is_err());
    }
    request.version = VERSION + 1;
    assert!(request.validate().is_err());
    request.version = VERSION;
    request.owner = 1;
    assert!(request.validate().is_err());
    request.owner = 0;
    request.files.push(request.files[0].clone());
    assert!(request.validate().is_err());
    request.files.pop();
    request.roots[0].path = "relative-root".into();
    assert!(request.validate().is_err());
    assert!(Event::Closed { token: 20 }.validate(19).is_err());
    assert!(
        Event::Selected {
            token: 19,
            offset: ID_LAST,
            native_new_folder: false,
        }
        .validate(19)
        .is_err()
    );
}
#[test]
fn shell_menu_preparation_locks_identity_then_rejects_replacement() {
    let fixture = Fixture::new();
    let request = fixture.request();
    let source = &request.files[0].path;
    let prepared = prepare::prepare(&request).unwrap();
    assert!(std::fs::rename(source, source.with_file_name("moved.txt")).is_err());
    drop(prepared);
    std::fs::rename(source, source.with_file_name("moved.txt")).unwrap();
    std::fs::write(source, b"replacement").unwrap();
    assert!(
        prepare::prepare(&request)
            .err()
            .unwrap()
            .contains("identity changed")
    );
}
#[test]
fn shell_menu_preparation_rejects_root_replacement_outside_scope_and_mixed_parents() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let outside = fixture.0.join("outside.txt");
    std::fs::write(&outside, b"private").unwrap();
    request.files.push(crate::locate(&outside).unwrap());
    assert!(
        prepare::prepare(&request)
            .err()
            .unwrap()
            .contains("outside")
    );
    request.files.pop();
    let sub = request.roots[0].path.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let item = sub.join("b.txt");
    std::fs::write(&item, b"private").unwrap();
    request.files.push(crate::locate(&item).unwrap());
    assert!(
        prepare::prepare(&request)
            .err()
            .unwrap()
            .contains("Mixed-parent")
    );
    request.files.pop();
    let old = &request.roots[0].path;
    std::fs::rename(old, fixture.0.join("retained-root")).unwrap();
    std::fs::create_dir(old).unwrap();
    assert!(
        prepare::prepare(&request)
            .err()
            .unwrap()
            .contains("root identity")
    );
}
#[test]
fn shell_menu_protocol_keeps_lossless_windows_paths() {
    use std::os::windows::ffi::OsStringExt;
    let fixture = Fixture::new();
    let mut request = fixture.request();
    request.files[0].path =
        std::ffi::OsString::from_wide(&[67, 58, 92, 0xd800, 46, 116, 120, 116]).into();
    let bytes = serde_json::to_vec(&request).unwrap();
    let restored: Request = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(request.files, restored.files);
}
#[test]
fn shell_menu_native_leaf_validation_rejects_disabled_and_submenu_parent_ids() {
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};
    unsafe {
        let root = CreatePopupMenu().unwrap();
        let sub = CreatePopupMenu().unwrap();
        AppendMenuW(root, MF_STRING, 1, w!("enabled")).unwrap();
        AppendMenuW(root, MF_STRING | MF_GRAYED, 2, w!("disabled")).unwrap();
        AppendMenuW(sub, MF_STRING, 3, w!("nested")).unwrap();
        AppendMenuW(root, MF_POPUP, sub.0 as usize, w!("submenu")).unwrap();
        assert!(native::validate_leaf(root, 1).is_ok());
        assert!(native::validate_leaf(root, 3).is_ok());
        assert!(native::validate_leaf(root, 2).is_err());
        assert!(native::validate_leaf(root, 999).is_err());
        DestroyMenu(root).unwrap();
    }
}

#[test]
fn user_captured_shell_roots_do_not_depend_on_developer_samples() {
    use fm_contracts::{Cancel, ExecutionScope};
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let roots = capture_roots_scoped(&request.files, &ExecutionScope::UserCaptured, &Cancel::default()).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].path, request.files[0].path.ancestors().last().unwrap());
    request.roots = roots;
    assert!(prepare::prepare(&request).is_ok());
    request.files[0].id.object ^= 1;
    assert!(capture_roots_scoped(&request.files, &ExecutionScope::UserCaptured, &Cancel::default()).is_err());
}
#[test]
fn isolated_shell_roots_never_fall_back_to_user_captured() {
    use fm_contracts::{Cancel, ExecutionScope};
    let fixture = Fixture::new();
    let request = fixture.request();
    assert!(capture_roots_scoped(&request.files, &ExecutionScope::Isolated(vec![fixture.0.join("missing-root")]), &Cancel::default()).is_err());
    let roots = capture_roots_scoped(&request.files, &ExecutionScope::Isolated(vec![request.roots[0].path.clone()]), &Cancel::default()).unwrap();
    assert_eq!(roots, request.roots);
}

#[test]
fn shell_original_path_depth_and_windows_spellings_are_bounded() {
    use std::path::Path;
    for spelling in [r"C:\", r"C:\owned\file.txt", r"\\?\C:\owned\file.txt",
                     r"\\server\share\owned.txt", r"\\?\UNC\server\share\owned.txt"] {
        let chain = prepare::original_chain(Path::new(spelling)).unwrap();
        assert!(chain.first().unwrap().is_absolute());
        assert_eq!(chain.last().unwrap(), Path::new(spelling));
    }
    assert!(prepare::original_chain(Path::new(r"C:\owned\..\other")).is_err());
    assert!(prepare::original_chain(Path::new(r"C:relative")).is_err());
    let mut path = PathBuf::from(r"C:\");
    for _ in 0..63 {path.push("x");}
    assert_eq!(prepare::original_chain(&path).unwrap().len(),64);
    path.push("x");
    assert!(prepare::original_chain(&path).is_err());
}
#[test]
fn shell_original_ancestor_lease_blocks_replacement_until_release() {
    let fixture = Fixture::new();
    let request = fixture.request();
    let root = &request.roots[0].path;
    let moved = root.with_file_name("moved-root");
    let prepared = prepare::prepare(&request).unwrap();
    assert!(std::fs::rename(root, &moved).is_err());
    drop(prepared);
    std::fs::rename(root, &moved).unwrap();
    std::fs::create_dir(root).unwrap();
    std::fs::write(&request.files[0].path,b"replacement").unwrap();
    assert!(prepare::prepare(&request).err().unwrap().contains("root identity"));
}
#[test]
fn shell_original_lease_reuses_shared_ancestors_and_checks_each_file() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let second = request.roots[0].path.join("second.txt");
    std::fs::write(&second,b"second").unwrap();
    request.files.push(crate::locate(&second).unwrap());
    let prepared = prepare::prepare(&request).unwrap();
    let original_depth = request.files[0].path.ancestors().count();
    assert!(prepared.leases.len() <= original_depth * 2 + 2);
    drop(prepared);
    request.files[1].id.object ^= 1;
    assert!(prepare::prepare(&request).err().unwrap().contains("selection identity"));
}
#[test]
#[ignore = "Needs Windows symlink privilege; use only isolated test fixture, do not elevate or change policy"]
fn shell_original_reparse_ancestor_is_rejected() {
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let alias = fixture.0.join("owned-alias");
    std::os::windows::fs::symlink_dir(&request.roots[0].path,&alias).expect("fixture symlink permission unavailable");
    request.files[0].path = alias.join("sample.txt");
    assert!(prepare::prepare(&request).err().unwrap().contains("Reparse"));
}
#[test]
fn shell_read_access_sharing_refusal_falls_back_to_metadata_identity_check() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let denied = std::fs::OpenOptions::new().read(true).share_mode(0)
        .open(&request.files[0].path).unwrap();
    // An exclusively opened file can still verify FileId via metadata handle so
    // the Windows right-click menu works just like File Explorer.
    assert!(prepare::prepare(&request).is_ok());
    request.files[0].id.object ^= 1;
    assert!(prepare::prepare(&request).is_err());
    drop(denied);
}

#[test]
fn shell_chain_allows_readers_and_writers_while_blocking_rename_until_release() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let request = fixture.request();
    let prepared = prepare::prepare(&request).unwrap();
    let reader = std::fs::OpenOptions::new().read(true).share_mode(7)
        .open(&request.files[0].path).unwrap();
    let writer = std::fs::OpenOptions::new().write(true).share_mode(7)
        .open(&request.files[0].path).unwrap();
    // Rename/delete stays blocked while the read+write shared lease is active.
    assert!(std::fs::rename(&request.files[0].path, request.files[0].path.with_file_name("blocked.txt")).is_err());
    drop(writer);
    drop(reader);
    drop(prepared); // helper Close/cancel drops the same Prepared lease table.
    std::fs::rename(&request.files[0].path, request.files[0].path.with_file_name("after-close.txt")).unwrap();
}
#[test]
fn shell_preexisting_writer_and_cloud_reparse_tags_are_admitted() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = Fixture::new();
    let request = fixture.request();
    let writer = std::fs::OpenOptions::new().write(true).share_mode(7)
        .open(&request.files[0].path).unwrap();
    assert!(prepare::prepare(&request).is_ok());
    drop(writer);
    // Cloud Filter / OneDrive / WOF tags are NOT name surrogates; symlinks & junctions ARE.
    assert!(!crate::shell_commands::is_reparse_tag_name_surrogate(0x9000_001A)); // IO_REPARSE_TAG_CLOUD
    assert!(!crate::shell_commands::is_reparse_tag_name_surrogate(0x9000_301A)); // IO_REPARSE_TAG_CLOUD_3
    assert!(!crate::shell_commands::is_reparse_tag_name_surrogate(0x8000_0021)); // IO_REPARSE_TAG_ONEDRIVE
    assert!(!crate::shell_commands::is_reparse_tag_name_surrogate(0x8000_0017)); // IO_REPARSE_TAG_WOF
    assert!(crate::shell_commands::is_reparse_tag_name_surrogate(0xA000_000C));  // IO_REPARSE_TAG_SYMLINK
    assert!(crate::shell_commands::is_reparse_tag_name_surrogate(0xA000_0003));  // IO_REPARSE_TAG_MOUNT_POINT
}
#[test]
#[ignore = "Explicit owned junction control; reports filesystem/privilege failure, never changes system policy"]
fn shell_actual_junction_control_is_rejected_without_following() {
    use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle,ffi::OsStrExt};
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(h: *mut std::ffi::c_void, code:u32, input:*const u8,
            input_len:u32, output:*mut u8, output_len:u32,
            returned:*mut u32, overlapped:*mut std::ffi::c_void) -> i32;
    }
    let fixture = Fixture::new();
    let mut request = fixture.request();
    let alias = fixture.0.join("owned-junction");
    std::fs::create_dir(&alias).unwrap();
    let canonical = std::fs::canonicalize(&request.roots[0].path).unwrap();
    // canonical Windows spelling starts \\?\; NT substitute spelling uses \??\.
    let mut substitute:Vec<u16> = canonical.as_os_str().encode_wide().collect();
    assert!(substitute.starts_with(&[92,92,63,92]));
    substitute[1]=63;
    let mut names=substitute.clone();names.push(0);
    let print_offset=names.len()*2;
    names.extend(&substitute);names.push(0);
    let mut buffer=Vec::new();
    buffer.extend(0xA0000003u32.to_le_bytes());
    buffer.extend(((8+names.len()*2) as u16).to_le_bytes());
    buffer.extend(0u16.to_le_bytes());
    for n in [0,substitute.len()*2,print_offset,substitute.len()*2] {
        buffer.extend((n as u16).to_le_bytes());
    }
    for unit in names {buffer.extend(unit.to_le_bytes());}
    let handle=std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
        .custom_flags(0x02000000 | 0x00200000).open(&alias).unwrap();
    let mut returned=0;
    let ok=unsafe {DeviceIoControl(handle.as_raw_handle(),0x000900A4,
        buffer.as_ptr().cast(),buffer.len() as u32,std::ptr::null_mut(),0,
        &mut returned,std::ptr::null_mut())};
    assert_ne!(ok,0,"owned junction setup blocked: {}",std::io::Error::last_os_error());
    drop(handle);
    request.files[0].path=alias.join("sample.txt");
    assert!(prepare::prepare(&request).err().unwrap().contains("Reparse"));
    // Fixture remains as evidence. No recursive deletion through a reparse point.
}

#[test]
fn user_captured_multiple_shell_roots_validate_every_selected_identity() {
 use fm_contracts::{Cancel,ExecutionScope};
 let fixture=Fixture::new();let mut request=fixture.request();
 let second=request.roots[0].path.join("second.txt");std::fs::write(&second,b"owned second").unwrap();
 request.files.push(crate::locate(&second).unwrap());
 let roots=capture_roots_scoped(&request.files,&ExecutionScope::UserCaptured,&Cancel::default()).unwrap();
 assert_eq!(roots.len(),1);request.roots=roots;assert!(prepare::prepare(&request).is_ok());
 request.files[1].id.object^=1;
 assert!(capture_roots_scoped(&request.files,&ExecutionScope::UserCaptured,&Cancel::default()).is_err());
 assert!(capture_roots_scoped(&[],&ExecutionScope::UserCaptured,&Cancel::default()).is_err());
}
