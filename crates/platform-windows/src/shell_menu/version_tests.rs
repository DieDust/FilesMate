use super::*;
#[path="legacy_v1_protocol_fixture.rs"]
mod legacy;
#[test]
fn dismissed_native_background_menu_cannot_pollute_the_next_popup() {
    let mut request = valid();
    request.mode = Mode::PopupOnly;
    request.target = Target::DirectoryBackground;
    assert!(!request.can_reuse_worker());
    request.target = Target::Items;
    assert!(request.can_reuse_worker());
    request.mode = Mode::Interactive;
    assert!(request.can_reuse_worker());
    request.mode = Mode::Audit;
    assert!(!request.can_reuse_worker());
}

fn valid() -> Request {
    let f=fm_contracts::LocatedFile {id:fm_contracts::FileId{volume:1,object:2},path:std::path::PathBuf::from(r"C:\owned\file.txt")};
    Request{version:VERSION,token:1,parent_pid:1,owner:0,mode:Mode::Audit,target:Target::Items,
        files:vec![f.clone()],roots:vec![fm_contracts::LocatedFile{path:std::path::PathBuf::from(r"C:\owned"),..f}],extended:false}
}
#[test]fn matching_shell_frame_accepts_without_filesystem_or_com(){
    let request=valid();let frame=serde_json::to_vec(&request).unwrap();
    assert_eq!(VERSION,5);assert!(serde_json::from_slice::<Request>(&frame).unwrap().validate().is_ok());
}
#[test]fn shell_new_parent_old_host_fails_initial_request_before_ready(){
    let frame=serde_json::to_vec(&valid()).unwrap();
    // Byte-exact original legacy protocol implementation, not a fabricated guard.
    let old:legacy::Request=serde_json::from_slice(&frame).unwrap();
    assert_eq!(old.validate().unwrap_err(),"Invalid menu protocol/version/token");
}
#[test]fn shell_old_parent_new_host_fails_before_target_access(){
    let mut old=valid();old.version=legacy::VERSION;old.files.clear();old.roots.clear();
    let frame=serde_json::to_vec(&old).unwrap();let current:Request=serde_json::from_slice(&frame).unwrap();
    let error=current.validate().unwrap_err();assert!(error.contains("version mismatch"));assert!(!error.contains("captured roots"));
}

#[test]
fn sequential_input_frames_preserve_each_request_and_command_token() {
    let first = valid();
    let mut second = valid();
    second.token = first.token + 1;
    second.files[0].id.object += 1;
    let mut pipe = Vec::new();
    write_frame(&Input::Open(first.clone()), &mut pipe, REQUEST_LIMIT).unwrap();
    write_frame(&Input::Command(Command::Close { token: first.token }), &mut pipe, REQUEST_LIMIT).unwrap();
    write_frame(&Input::Open(second.clone()), &mut pipe, REQUEST_LIMIT).unwrap();
    let mut pipe = pipe.as_slice();
    assert!(matches!(read_frame(&mut pipe, REQUEST_LIMIT).unwrap(), Input::Open(request)
        if request.token == first.token && request.files == first.files));
    assert!(matches!(read_frame(&mut pipe, REQUEST_LIMIT).unwrap(), Input::Command(Command::Close { token })
        if token == first.token));
    assert!(matches!(read_frame(&mut pipe, REQUEST_LIMIT).unwrap(), Input::Open(request)
        if request.token == second.token && request.files == second.files));
    assert!(pipe.is_empty());
}

#[test]
fn shell_rejects_a_helper_without_package_preview_identity_checks() {
    let mut request = valid();
    request.version = 4;
    assert!(request.validate().unwrap_err().contains("version mismatch"));
}
