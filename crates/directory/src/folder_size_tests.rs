use super::*;
use fm_contracts::{FileId, Lane};
fn request(id: u64) -> Request {
    Request { id, binding: Binding { ticket: Ticket { session: 1, lane: Lane::Directory, generation: 1 }, revision: 1 },
        mode: Mode::Single, directories: vec![LocatedFile { path: std::env::temp_dir().join("owned-folder-size-queue-test"),
            id: FileId { volume: 1, object: 2 } }], limits: Limits::default(), cancel: Cancel::default() }
}
#[test]
fn a_full_or_disconnected_queue_is_a_product_state_not_os_denial() {
    let (tx, rx) = mpsc::sync_channel(1);
    let client = Client { tx, #[cfg(windows)] control: size_cancel::Observer::for_queue_test() };
    #[cfg(windows)] assert!(client.control.pending(1).is_none());
    let _first = client.submit(request(1)).unwrap();
    let failure = client.submit(request(2)).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Product);
    assert_eq!(failure.stage, Stage::Queue);
    assert_eq!(failure.os_code, None);
    drop(rx);
    let failure = client.submit(request(3)).unwrap_err();
    assert_eq!(failure.kind, FailureKind::Product);
    assert_eq!(failure.stage, Stage::Worker);
    assert_eq!(failure.os_code, None);
}
#[test]
fn invalid_requests_and_zero_partial_totals_are_not_filesystem_observations() {
    let failure = request(0).validate().unwrap_err();
    assert_eq!(failure.kind, FailureKind::Product);
    assert_eq!(failure.stage, Stage::Request);
    let mut value = Measurement::new(request(1).directories.remove(0));
    assert_eq!(value.known_bytes(), Some(0));
    value.status = Status::Partial;
    assert_eq!(value.known_bytes(), None);
    value.bytes = 12;
    assert_eq!(value.known_bytes(), Some(12));
    value.status = Status::Cancelled;
    assert_eq!(value.known_bytes(), None);
}

#[cfg(windows)]
#[test]
fn directory_entry_lengths_include_files_without_following_junctions() {
    use std::{fs, os::windows::process::CommandExt, process::Command, time::SystemTime};

    let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
    let base = std::env::temp_dir().join(format!("fm-size-listing-{}-{nonce}", std::process::id()));
    let root = base.join("root");
    let outside = base.join("outside");
    fs::create_dir_all(root.join("child")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("first.txt"), b"123").unwrap();
    fs::write(root.join("child/second.txt"), b"12345").unwrap();
    fs::write(outside.join("excluded.txt"), b"contents outside the measurement").unwrap();

    let junction = root.join("junction");
    let created = Command::new("cmd.exe").args(["/D", "/C", "mklink", "/J"])
        .arg(&junction).arg(&outside).creation_flags(0x08000000).output().unwrap();
    assert!(created.status.success(), "could not create the owned junction");

    let location = fm_platform_windows::locate(&root).unwrap();
    let measured = measure(&location, &Cancel::default(), Limits::default());
    fs::remove_dir(&junction).unwrap();
    assert_eq!(measured.status, Status::Partial);
    assert_eq!((measured.bytes, measured.files, measured.directories, measured.skipped_links), (8, 2, 2, 1));
}
