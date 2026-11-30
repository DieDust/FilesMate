//! Actual broker encoder, local frame and worker decoder; no child process or OLE.
use super::*;

#[test]
fn selection_capture_roundtrip_keeps_expected_revision_and_old_capture_compatibility() {
    let ticket = Ticket { session: 930302, lane: Lane::Directory, generation: 7 };
    let expected = 0xfedc_ba98_7654_3210_u64;
    let (reply, _rx) = mpsc::sync_channel(1);
    let mut routes = HashMap::new();
    let mut requests = HashMap::new();
    let mut management = HashMap::new();
    let request = convert(Command::Directory(DirectoryCommand::CaptureSelection {
        ticket, revision: 71, expected_selection_revision: expected, request: 901,
        one: Some(RowId(12)), reply: reply.clone(),
    }), &mut routes, &mut requests, &mut management).unwrap().unwrap();
    assert_eq!(request.ticket(), Some(ticket));
    assert_eq!(request.request(), Some(901));
    assert_eq!(requests.len(), 1);
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &request).unwrap();
    let decoded: Request = read_frame(&mut bytes.as_slice()).unwrap().unwrap();
    assert!(matches!(decoded, Request::CaptureSelection { ticket: t, revision: 71,
        expected_selection_revision: value, request: 901, one: Some(RowId(12)) }
        if t == ticket && value == expected));
    let tokens = Arc::new(Mutex::new(HashMap::new()));
    let (management_reply, _) = mpsc::sync_channel(1);
    let command = crate::ipc::command(decoded, &tokens, &reply, &management_reply).unwrap().unwrap();
    assert!(matches!(command, Command::Directory(DirectoryCommand::CaptureSelection {
        ticket: t, revision: 71, expected_selection_revision: value,
        request: 901, one: Some(RowId(12)), .. }) if t == ticket && value == expected));
    let mut missing = serde_json::to_value(&request).unwrap();
    missing.get_mut("CaptureSelection").unwrap().as_object_mut().unwrap()
        .remove("expected_selection_revision");
    assert!(serde_json::from_value::<Request>(missing).is_err(), "never default a lost guard");
    assert!(PROTOCOL_MINOR >= 5, "CaptureSelection requires at least minor 5; never lower the guard");
    let old = convert(Command::Directory(DirectoryCommand::Capture {
        ticket, revision: 71, request: 902, one: None, reply: reply.clone(),
    }), &mut routes, &mut requests, &mut management).unwrap().unwrap();
    let mut old_bytes = Vec::new();
    write_frame(&mut old_bytes, &old).unwrap();
    let old: Request = read_frame(&mut old_bytes.as_slice()).unwrap().unwrap();
    assert!(matches!(crate::ipc::command(old, &tokens, &reply, &management_reply).unwrap().unwrap(),
        Command::Directory(DirectoryCommand::Capture { request: 902, one: None, .. })));
}

#[test]
fn replace_management_roundtrip_keeps_both_captured_targets_and_required_fields() {
    let old=LocatedFile{id:FileId{volume:5,object:19},path:r"C:\private\old".into()};
    let new=LocatedFile{id:FileId{volume:5,object:27},path:r"C:\private\new".into()};
    let (reply,_)=mpsc::sync_channel(1);let mut routes=HashMap::new();let mut requests=HashMap::new();let mut management=HashMap::new();
    let request=convert(Command::Manage{request:902,action:crate::management::Action::Replace{old:old.clone(),new:new.clone()},reply},
        &mut routes,&mut requests,&mut management).unwrap().unwrap();
    assert_eq!(management.len(),1);let encoded=encode(&request).unwrap();let encoded:Request=serde_json::from_slice(&encoded).unwrap();
    let mut frame=Vec::new();write_frame(&mut frame,&encoded).unwrap();let decoded:Request=read_frame(&mut frame.as_slice()).unwrap().unwrap();
    let tokens=Arc::new(Mutex::new(HashMap::new()));let(d,_)=mpsc::sync_channel(1);let(m,_)=mpsc::sync_channel(1);
    let decoded=crate::ipc::command(decoded,&tokens,&d,&m).unwrap().unwrap();
    assert!(matches!(decoded,Command::Manage{request:902,action:crate::management::Action::Replace{old:a,new:b},..} if a==old&&b==new));
    for field in ["old","new"] {
        let mut missing=serde_json::to_value(&request).unwrap();missing["Manage"]["action"]["Replace"].as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<Request>(missing).is_err(),"missing {field} must never default");
    }
}

#[test]
fn broker_rejects_minor5_worker_and_all_identity_mismatches_after_real_frame_decode() {
    for (minor,generation,pid,accepted) in [(5,19,333,false),(PROTOCOL_MINOR,19,333,true),(PROTOCOL_MINOR,20,333,false),(PROTOCOL_MINOR,19,334,false)] {
        let hello=Response::Hello{major:PROTOCOL_MAJOR,minor,schema:crate::INDEX_SCHEMA,frame:MAX_FRAME_BYTES,generation,pid};
        let mut bytes=Vec::new();write_frame(&mut bytes,&hello).unwrap();let response:Response=read_frame(&mut bytes.as_slice()).unwrap().unwrap();
        assert_eq!(accept_hello(response,19,333).is_ok(),accepted);
    }
}
