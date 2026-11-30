//! Root-only real index actor test. Own generated TEMP files; no GUI or OLE.
use super::*;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("fm-r30-index-capture-{}-{}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(path.join("root")).unwrap();
        std::fs::write(path.join("owner.marker"), b"r30 own index capture fixture").unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let Ok(path) = self.0.canonicalize() else { return; };
        let temp = std::env::temp_dir().canonicalize().unwrap();
        assert!(path.starts_with(&temp) && path != temp);
        assert!(path.file_name().unwrap().to_string_lossy().starts_with("fm-r30-index-capture-"));
        assert_eq!(std::fs::read(path.join("owner.marker")).unwrap(), b"r30 own index capture fixture");
        let _ = std::fs::remove_dir_all(path);
    }
}
fn wait(rx: &Receiver<DirectoryUpdate>, predicate: impl Fn(&DirectoryUpdate) -> bool) -> DirectoryUpdate {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < deadline, "bounded real actor response");
        let event = rx.recv_timeout(Duration::from_secs(2)).expect("real index actor response");
        if predicate(&event) { return event; }
    }
}
fn capture(client: &Client, ticket: Ticket, revision: u64, expected: Option<u64>,
    request: u64, one: Option<RowId>) -> Result<Vec<LocatedFile>, String> {
    let (reply, rx) = mpsc::sync_channel(1);
    let command = if let Some(expected_selection_revision) = expected {
        DirectoryCommand::CaptureSelection { ticket, revision, expected_selection_revision,
            request, one, reply }
    } else { DirectoryCommand::Capture { ticket, revision, request, one, reply } };
    client.send(Command::Directory(command)).unwrap();
    match rx.recv_timeout(Duration::from_secs(10)).expect("real captured reply") {
        DirectoryUpdate::Captured { ticket: actual, request: id, result } => {
            assert_eq!(actual, ticket); assert_eq!(id, request); result
        }
        _ => panic!("wrong captured reply type"),
    }
}

#[test]
fn same_count_search_selection_rejects_stale_without_consuming_view_and_preserves_fresh_capture() {
    let fixture = Fixture::new();
    let root = fixture.0.join("root");
    for name in ["r30-capture-report-a.txt", "r30-capture-report-b.txt", "r30-capture-report-c.txt"] {
        std::fs::write(root.join(name), b"original own fixture").unwrap();
    }
    let client = Client::start(fixture.0.join("cache")).unwrap();
    let ticket = Ticket { session: 930301, lane: Lane::Directory, generation: 1 };
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    client.send(Command::Search { ticket, path: root.clone(), expected: None,
        scope: Scope::Directory, options: ViewOptions { query: Some("r30-capture-report".into()),
            ..Default::default() }, query_generation: 1, cancel: Cancel::default(), reply }).unwrap();
    let DirectoryUpdate::View(initial) = wait(&rx, |e|
        matches!(e, DirectoryUpdate::View(v) if v.total == 3 && matches!(v.state, LoadState::Complete)))
        else { unreachable!() };
    client.send(Command::Directory(DirectoryCommand::Page { ticket,
        revision: initial.revision, start: 0 })).unwrap();
    let DirectoryUpdate::Page { rows, .. } = wait(&rx, |e| matches!(e, DirectoryUpdate::Page { start: 0, .. }))
        else { unreachable!() };
    let a = rows.iter().find(|r| r.entry.name == "r30-capture-report-a.txt").unwrap().id;
    let b = rows.iter().find(|r| r.entry.name == "r30-capture-report-b.txt").unwrap().id;
    client.send(Command::Directory(DirectoryCommand::Select { ticket, revision: initial.revision,
        selection: SelectionCommand::One { row: a, toggle: false }, primary: Some(a) })).unwrap();
    let DirectoryUpdate::View(first) = wait(&rx, |e| matches!(e, DirectoryUpdate::View(v)
        if v.selected == 1 && v.primary.as_ref().is_some_and(|(id,_)| *id == a))) else { unreachable!() };
    assert!(first.selection_revision > initial.selection_revision);
    client.send(Command::Directory(DirectoryCommand::Select { ticket, revision: first.revision,
        selection: SelectionCommand::One { row: b, toggle: false }, primary: Some(b) })).unwrap();
    // Consume no View from rx between submitting the same-count replacement and
    // this stale capture. The actor must not capture B under A's source snapshot.
    assert!(capture(&client, ticket, first.revision, Some(first.selection_revision), 1, None).is_err());
    let DirectoryUpdate::View(second) = wait(&rx, |e| matches!(e, DirectoryUpdate::View(v)
        if v.selected == 1 && v.primary.as_ref().is_some_and(|(id,_)| *id == b))) else { unreachable!() };
    assert!(second.selection_revision > first.selection_revision);
    // Prove this is a selection check even with the now-current data revision.
    let stale = capture(&client, ticket, second.revision, Some(first.selection_revision), 2, None).unwrap_err();
    assert_eq!(stale, "captured search selection changed; no mutation");
    assert!(capture(&client, ticket, second.revision, Some(first.selection_revision), 3, Some(a)).is_err());
    for (request, version) in [(4, Some(second.selection_revision)), (5, None)] {
        let files = capture(&client, ticket, second.revision, version, request, None).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, fm_platform_windows::locate(&root.join("r30-capture-report-b.txt")).unwrap().id);
    }
    client.send(Command::Directory(DirectoryCommand::Close(ticket.session))).unwrap();
    assert!(capture(&client, ticket, second.revision, Some(second.selection_revision), 6, None).is_err());
}
