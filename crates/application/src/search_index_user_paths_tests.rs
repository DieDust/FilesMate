//! Opt-in real application -> broker -> worker regression input. NOT_RUN in this task.
//! Writes only a fresh fixture under an explicit private temp base. Retains all files.
//! No GUI/file operations/configuration changes. Global catalog discovery can read
//! system program sources; execution requires separate native authorization.
use super::*;
use std::{collections::HashMap, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

struct Harness {
    client: DirectoryClient,
    fixture: PathBuf,
    roots: Vec<LocatedFile>,
    truth: HashMap<String, Vec<Entry>>,
    files: Vec<(PathBuf, Vec<u8>)>,
    request: u64,
}
impl Drop for Harness {
    fn drop(&mut self) { self.client.index.shutdown(); }
}
impl Harness {
    fn new() -> Self {
        let worker = PathBuf::from(std::env::var_os("FM_SEARCH_TEST_WORKER").expect("explicit same-version worker required"));
        assert!(worker.is_absolute() && worker.is_file());
        let base = PathBuf::from(std::env::var_os("FM_SEARCH_TEST_BASE").expect("explicit private temp base required"));
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let base = base.canonicalize().unwrap();
        assert!(base.is_absolute() && base.starts_with(&temp) && base != temp);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let fixture = base.join(format!("fm-search-source-{}-{nonce}", std::process::id()));
        assert!(!fixture.exists());
        let root = fixture.join("资料/嵌套索引根");
        let child = root.join("下层");
        let sibling = fixture.join("资料/嵌套索引根-邻居");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        let roots = vec![fm_platform_windows::locate(&root).unwrap(), fm_platform_windows::locate(&sibling).unwrap()];
        let mut truth = HashMap::new();
        let mut files = Vec::new();
        // Each advertised cardinality is exact for its intended scope. Local
        // queries also have a matching out-of-scope sentinel to catch widening.
        for code in ["directory", "subtree", "global"] {
            for count in [0usize, 1, 50, 51, MAX_PAGE + 1] {
                let token = format!("fmprobe{nonce}-{code}-n{count}-报告");
                let mut expected = Vec::new();
                for i in 0..count {
                    let parent = match code {
                        "directory" => &root,
                        "subtree" => if i % 2 == 0 { &root } else { &child },
                        _ => match i % 3 { 0 => &root, 1 => &child, _ => &sibling },
                    };
                    let path = parent.join(format!("{token}-{i:03}.txt"));
                    // Equal sizes exercise the stable name/path/id tail order.
                    let bytes = vec![b'x'; i / 3 + 1];
                    std::fs::write(&path, &bytes).unwrap();
                    expected.push(fm_platform_windows::inspect(&path).unwrap());
                    files.push((path, bytes));
                }
                if code != "global" {
                    let parent = if code == "directory" { &child } else { &sibling };
                    let path = parent.join(format!("{token}-outside.txt"));
                    let bytes = b"out-of-scope sentinel".to_vec();
                    std::fs::write(&path, &bytes).unwrap();
                    files.push((path, bytes));
                }
                truth.insert(format!("{code}:{count}"), expected);
            }
        }
        let client = DirectoryClient::start_with_index(
            fixture.join("directory-cache"), fixture.join("index-cache"), worker,
        ).unwrap();
        let mut h = Self { client, fixture, roots, truth, files, request: 0 };
        for root in h.roots.clone() { h.manage(IndexAction::Register(root)); }
        h.wait_ready();
        h
    }
    fn manage(&mut self, action: IndexAction) -> IndexStatus {
        self.request += 1;
        let (tx, rx) = mpsc::sync_channel(4);
        self.client.manage_index(self.request, action, tx).unwrap();
        let reply = rx.recv_timeout(Duration::from_secs(15)).expect("management response");
        assert_eq!(reply.request, self.request);
        reply.result.expect("management must not hide an error")
    }
    fn wait_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let status = self.manage(IndexAction::Inspect);
            assert_eq!(status.roots.len(), 2);
            if status.roots.iter().all(|r| !r.work_pending && matches!(r.state, LoadState::Complete | LoadState::Empty)) { break; }
            assert!(Instant::now() < deadline, "index did not become fully ready: {status:?}");
            std::thread::park_timeout(Duration::from_millis(30));
        }
    }
    fn shutdown(&self) {
        self.client.index.shutdown();
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.client.index_pid() != 0 && Instant::now() < deadline {
            std::thread::park_timeout(Duration::from_millis(10));
        }
        assert_eq!(self.client.index_pid(), 0, "owned worker must finish");
    }
}
fn wait_event(rx: &Receiver<DirectoryUpdate>, accepts: impl Fn(&DirectoryUpdate) -> bool) -> DirectoryUpdate {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "bounded worker response timeout");
        let event = rx.recv_timeout(remaining).expect("worker response");
        if accepts(&event) { return event; }
        if let DirectoryUpdate::Error { ticket, message } = event {
            panic!("unexpected worker error for {ticket:?}: {message}");
        }
    }
}
fn terminal_view(rx: &Receiver<DirectoryUpdate>, ticket: Ticket, query: u64, scope: SearchScope) -> ViewSummary {
    let event = wait_event(rx, |event| match event {
        DirectoryUpdate::View(v) if v.ticket == ticket && v.query_generation == query => match &v.state {
            LoadState::Complete | LoadState::Empty => true,
            LoadState::Partial(reason) if scope == SearchScope::Global && reason == "PROGRAM_CATALOG_INCOMPLETE" => {
                assert!(v.issues > 0, "incomplete must remain explicit, not silently Complete"); true
            }
            LoadState::Partial(reason) if scope == SearchScope::Global && reason == "PROGRAM_CATALOG_LOADING" => false,
            LoadState::Loading => false,
            other => panic!("unexpected terminal state: {other:?}"),
        },
        _ => false,
    });
    let DirectoryUpdate::View(v) = event else { unreachable!() }; v
}
fn options(text: &str, sort: &str, descending: bool, offset: usize) -> ViewOptions {
    ViewOptions {
        query: Some(text.into()), query_offset: offset,
        search: Some(SearchSnapshot { sort: sort.into(), descending, ..Default::default() }),
        grouping: EntryGrouping::Mixed,
        ..Default::default()
    }
}
fn collect(h: &Harness, session: &mut Session, path: &Path, expected: Option<FileId>,
           scope: SearchScope, opts: ViewOptions, total: usize) -> Vec<DirectoryRow> {
    let mut result = Vec::new();
    let mut offset = 0;
    loop {
        let (query, _) = session.begin(Lane::Query);
        let (ticket, cancel) = session.begin(Lane::Directory);
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let mut page_options = opts.clone(); page_options.query_offset = offset;
        h.client.search_captured(ticket, path.into(), expected, scope, page_options,
                                 query.generation, cancel, reply).unwrap();
        let view = terminal_view(&rx, ticket, query.generation, scope);
        assert!(session.accepts(query) && session.accepts(ticket));
        assert_eq!(view.total, total, "full cardinality before any windowing");
        assert_eq!(view.rows, MAX_PAGE.min(total.saturating_sub(offset)));
        assert_eq!(view.root_file.as_ref().map(|f| f.id), expected);
        for start in (0..view.rows).step_by(DIRECTORY_PAGE) {
            h.client.send(DirectoryCommand::Page { ticket, revision: view.revision, start }).unwrap();
            let event = wait_event(&rx, |event| matches!(event, DirectoryUpdate::Page { ticket: got, revision, query_generation, start: got_start, .. }
                if *got == ticket && *revision == view.revision && *query_generation == query.generation && *got_start == start));
            let DirectoryUpdate::Page { rows, .. } = event else { unreachable!() };
            assert_eq!(rows.len(), DIRECTORY_PAGE.min(view.rows - start));
            assert!(rows.iter().all(|r| r.available));
            result.extend(rows);
        }
        if total == 0 || offset + MAX_PAGE >= total { break; }
        offset += MAX_PAGE;
    }
    assert_eq!(result.len(), total);
    result
}
fn assert_identity_order(actual: &[DirectoryRow], truth: &[Entry], sort: &str, descending: bool) {
    let mut expected = truth.to_vec();
    expected.sort_by(|a, b| {
        let column = match sort { "size" => a.size.cmp(&b.size), _ => fm_directory::catalog::natural(&a.name, &b.name) };
        let column = if descending { column.reverse() } else { column };
        column.then_with(|| fm_directory::catalog::natural(&a.name, &b.name))
    });
    assert_eq!(actual.len(), expected.len());
    let unique: std::collections::HashSet<_> = actual.iter().map(|r| (r.entry.file.id, r.entry.file.path.clone())).collect();
    assert_eq!(unique.len(), expected.len(), "no duplicated/missing path+file identities");
    for (row, entry) in actual.iter().zip(expected) {
        assert_eq!(row.entry.file, entry.file);
        assert_eq!(row.entry.name, entry.name);
        assert_eq!(row.entry.size, entry.size);
    }
}

#[test]
#[ignore = "Requires explicit same-version worker, private temp base and separate native execution authorization"]
fn registered_chinese_nested_root_scope_cardinality_paging_cancel_failure_and_retry() {
    let mut h = Harness::new();
    let root = h.roots[0].clone();
    let mut session = Session::new(803000, root.path.clone());
    for (code, scope) in [("directory", SearchScope::Directory), ("subtree", SearchScope::Subtree), ("global", SearchScope::Global)] {
        for count in [0usize, 1, 50, 51, MAX_PAGE + 1] {
            let truth = &h.truth[&format!("{code}:{count}")];
            let token = if let Some(entry) = truth.first() {
                entry.name.rsplit_once('-').unwrap().0.to_owned()
            } else {
                // Retrieve the unique token from a retained local sentinel, or
                // reconstruct the global-zero token from another truth entry.
                let any = &h.truth["global:1"][0].name;
                let prefix = any.split_once("-global-").unwrap().0;
                format!("{prefix}-{code}-n0-报告")
            };
            for sort in ["name", "size"] {
                for descending in [false, true] {
                    let contexts = if scope == SearchScope::Global {
                        vec![h.fixture.join("never-created-context"), PathBuf::new()]
                    } else { vec![root.path.clone()] };
                    for context in contexts {
                        let expected = (scope != SearchScope::Global).then_some(root.id);
                        let rows = collect(&h, &mut session, &context, expected, scope,
                                           options(&token, sort, descending, 0), count);
                        assert_identity_order(&rows, truth, sort, descending);
                    }
                }
            }
        }
    }
    // Native worker error, not an injected Session::Failed or fake transport.
    for scope in [SearchScope::Directory, SearchScope::Subtree, SearchScope::Global] {
        let (query, _) = session.begin(Lane::Query);
        let (ticket, cancel) = session.begin(Lane::Directory);
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let mut invalid = options("[", "name", false, 0); invalid.query_regex = true;
        h.client.search_captured(ticket, root.path.clone(), None, scope, invalid, query.generation, cancel, reply).unwrap();
        let event = wait_event(&rx, |e| matches!(e, DirectoryUpdate::Error { ticket: got, .. } if *got == ticket));
        assert!(matches!(event, DirectoryUpdate::Error { message, .. } if !message.is_empty()));
        session.cancel(Lane::Query); session.cancel(Lane::Directory);
        assert!(!session.accepts(query) && !session.accepts(ticket));
    }
    // Missing/replaced local context must error, never widen to Global.
    for scope in [SearchScope::Directory, SearchScope::Subtree] {
        let (query, _) = session.begin(Lane::Query);
        let (ticket, cancel) = session.begin(Lane::Directory);
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        h.client.search_captured(ticket, h.fixture.join("missing-local"), Some(root.id), scope,
            options("报告", "name", false, 0), query.generation, cancel, reply).unwrap();
        let event = wait_event(&rx, |e| matches!(e, DirectoryUpdate::Error { ticket: got, .. } if *got == ticket));
        assert!(matches!(event, DirectoryUpdate::Error { message, .. } if !message.is_empty()));
    }
    // Explicit captured Global is a distinct API contract: valid identity is
    // retained, while missing/mismatched roots still fail (not UI context).
    let truth = &h.truth["global:1"];
    let token = truth[0].name.rsplit_once('-').unwrap().0;
    let rows = collect(&h, &mut session, &root.path, Some(root.id), SearchScope::Global,
        options(token, "name", false, 0), truth.len());
    assert_identity_order(&rows, truth, "name", false);
    for context in [root.path.clone(), h.fixture.join("missing-captured-global")] {
        let (query, _) = session.begin(Lane::Query);
        let (ticket, cancel) = session.begin(Lane::Directory);
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        h.client.search_captured(ticket, context, Some(h.roots[1].id), SearchScope::Global,
            options(token, "name", false, 0), query.generation, cancel, reply).unwrap();
        let event = wait_event(&rx, |e| matches!(e, DirectoryUpdate::Error { ticket: got, .. } if *got == ticket));
        assert!(matches!(event, DirectoryUpdate::Error { message, .. } if !message.is_empty()));
    }
    // Begin a real accepted worker query, capture an actual row, then revoke
    // both delivery lanes. Capture is read-only: no Shell/file action is invoked.
    let truth = &h.truth["global:51"];
    let token = truth[0].name.rsplit_once('-').unwrap().0;
    let (old_query, _) = session.begin(Lane::Query);
    let (old_directory, cancel) = session.begin(Lane::Directory);
    let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
    h.client.search(old_directory, PathBuf::new(), SearchScope::Global,
        options(token, "size", true, 0), old_query.generation, cancel, reply.clone()).unwrap();
    let accepted = terminal_view(&rx, old_directory, old_query.generation, SearchScope::Global);
    assert_eq!(accepted.total, truth.len());
    h.client.send(DirectoryCommand::Page { ticket: old_directory, revision: accepted.revision, start: 0 }).unwrap();
    let event = wait_event(&rx, |e| matches!(e, DirectoryUpdate::Page { ticket, revision, query_generation, start: 0, .. }
        if *ticket == old_directory && *revision == accepted.revision && *query_generation == old_query.generation));
    let DirectoryUpdate::Page { rows, .. } = event else { unreachable!() };
    let row = rows.first().unwrap();
    h.client.send(DirectoryCommand::Capture { ticket: old_directory, revision: accepted.revision,
        request: 8032, one: Some(row.id), reply }).unwrap();
    let captured = wait_event(&rx, |e| matches!(e, DirectoryUpdate::Captured { ticket, request: 8032, .. } if *ticket == old_directory));
    assert!(matches!(captured, DirectoryUpdate::Captured { result: Ok(files), .. }
        if files == vec![row.entry.file.clone()]));
    session.cancel(Lane::Query); session.cancel(Lane::Directory);
    assert!(!session.accepts(old_query) && !session.accepts(old_directory));
    // Successful worker retry must not relabel either old ticket as current.
    let rows = collect(&h, &mut session, Path::new(""), None, SearchScope::Global,
                       options(token, "size", true, 0), truth.len());
    assert_identity_order(&rows, truth, "size", true);
    assert!(!session.accepts(old_query) && !session.accepts(old_directory));

    let status = h.manage(IndexAction::CancelBuild(root.clone()));
    let paused = status.roots.iter().find(|r| r.root == root).unwrap();
    assert!(paused.paused && !paused.work_pending);
    h.manage(IndexAction::Rebuild(root)); h.wait_ready();
    for (path, bytes) in &h.files { assert_eq!(std::fs::read(path).unwrap(), *bytes, "source fixture must remain intact"); }
    h.shutdown();
}
