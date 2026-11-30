//! Real directory actor and owned native hidden attributes. No injected frames.
//! Run RED with the unmodified service plus only the cfg(test) module hook.
use super::*;
use std::{fs, os::windows::ffi::OsStrExt, path::Path, sync::{Condvar, Mutex}};

const BODY: &[u8] = b"owned H74 visibility selection\n";
type Gate = Arc<(Mutex<bool>, Condvar)>;
struct Release(Gate);
impl Drop for Release {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.0.1.notify_all();
    }
}

fn hidden_attribute(path: &Path) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileAttributesW(path: *const u16) -> u32;
        fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
    }
    let wide = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let before = unsafe { GetFileAttributesW(wide.as_ptr()) };
    assert_ne!(before, u32::MAX, "owned attribute read: {}", std::io::Error::last_os_error());
    assert_ne!(unsafe { SetFileAttributesW(wide.as_ptr(), before | 2) }, 0,
        "owned hidden attribute: {}", std::io::Error::last_os_error());
    assert_ne!(unsafe { GetFileAttributesW(wide.as_ptr()) } & 2, 0);
}

fn recv_view(rx: &Receiver<DirectoryUpdate>, ticket: Ticket,
    accept: impl Fn(&ViewSummary) -> bool) -> ViewSummary
{
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            .expect("H74 actual actor View deadline")
        {
            DirectoryUpdate::View(v) if v.ticket == ticket && accept(&v) => return v,
            DirectoryUpdate::Error { ticket: actual, message } if actual == ticket =>
                panic!("H74 native actor error: {message}"),
            _ => {}
        }
    }
}

struct Probe {
    base: PathBuf,
    client: Client,
    rx: Receiver<DirectoryUpdate>,
    ticket: Ticket,
    latest: ViewSummary,
    options: ViewOptions,
    rescan_started: Receiver<()>,
    _rescan_release: Release,
}
impl Probe {
    fn open(label: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "fm-h74-{label}-{}-{nonce}", std::process::id()));
        assert!(!base.exists());
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        for name in ["a-visible.txt", "b-visible.txt", "c-hidden.txt", "d-visible.txt",
            "e-visible.txt", "f-visible.txt", "g-visible.txt", "h-visible.txt"]
        {
            fs::write(root.join(name), BODY).unwrap();
        }
        // Set before opening/watching; no fixture mutation during projections.
        hidden_attribute(&root.join("c-hidden.txt"));
        let located = fm_platform_windows::locate(&root).unwrap();
        let client = Client::start(base.join("cache")).unwrap();
        let (reply, rx) = mpsc::sync_channel(RESPONSE_QUEUE);
        let ticket = Ticket { session: 7401, lane: Lane::Directory, generation: 1 };
        let options = ViewOptions::default();
        assert!(options.show_hidden);
        client.send(Command::Open { ticket, path: root.clone(), expected: Some(located.id),
            cancel: Cancel::default(), reply }).unwrap();
        let opened = recv_view(&rx, ticket, |v| v.rows == 8 && v.state == LoadState::Complete);
        assert_eq!(opened.root_file.as_ref(), Some(&located));
        // This warm-exact fixture requires handle proof explicitly. Passive
        // display is intentionally allowed to retain complete parent records.
        for (index,(_,row)) in opened.cached_rows.iter().enumerate() {
            let (reply,captured)=mpsc::sync_channel(1);
            client.send(Command::Capture{ticket,revision:opened.revision,request:163000+index as u64,one:Some(row.id),reply}).unwrap();
            match captured.recv_timeout(Duration::from_secs(6)).expect("explicit owned metadata capture deadline") {
                DirectoryUpdate::Captured{result,..}=>assert_eq!(result.unwrap(),vec![row.entry.file.clone()]),
                _=>panic!("expected explicit own-file capture"),
            }
        }
        if opened.metadata.pending != 0 {
            let until = Instant::now() + Duration::from_secs(6);
            loop {
                match rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                    .expect("H74 initial metadata deadline")
                {
                    DirectoryUpdate::Metadata { ticket: actual, status, .. }
                        if actual == ticket && status.pending == 0 =>
                    { assert_eq!(status.failed, 0); break; }
                    DirectoryUpdate::View(v) if v.ticket == ticket && v.metadata.pending == 0 =>
                    { assert_eq!(v.metadata.failed, 0); break; }
                    DirectoryUpdate::Error { message, .. } => panic!("{message}"),
                    _ => {}
                }
            }
        }
        // Obtain a genuine warm View after Metadata; do not patch a fake frame.
        client.send(Command::Options { ticket, query_generation: 0, options: options.clone() }).unwrap();
        let latest = recv_view(&rx, ticket, |v| v.rows == 8 && v.metadata.pending == 0
            && v.metadata.failed == 0 && v.state == LoadState::Complete);
        assert_eq!(latest.cached_rows.len(), 8);
        assert!(latest.cached_rows.iter().all(|(_, row)| row.entry.details.verification.verified()));
        assert_ne!(latest.cached_rows.iter().find(|(_, r)| r.entry.name == "c-hidden.txt")
            .unwrap().1.entry.details.attributes.unwrap() & 2, 0);
        let (rescan_started, gate) = crate::io_pool::block_test_scan(root);
        Self { base, client, rx, ticket, latest, options,
            rescan_started, _rescan_release: Release(gate) }
    }
    fn select_index(&mut self, index: usize) -> RowId {
        let row = self.latest.cached_rows.iter().find(|(i, _)| *i == index).unwrap().1.id;
        let next = self.latest.selection_revision + 1;
        self.client.send(Command::Select { ticket: self.ticket, revision: self.latest.revision,
            selection: SelectionCommand::Index { index, toggle: false }, primary: None }).unwrap();
        self.latest = recv_view(&self.rx, self.ticket, |v| v.selection_revision == next);
        assert_eq!(self.latest.primary.as_ref().map(|(id, _)| *id), Some(row));
        assert_eq!(self.latest.anchor_index, index);
        row
    }
    fn options(&mut self, options: ViewOptions, generation: u64, rows: usize) {
        self.client.send(Command::Options { ticket: self.ticket,
            query_generation: generation, options: options.clone() }).unwrap();
        self.latest = recv_view(&self.rx, self.ticket, |v| v.query_generation == generation);
        assert_eq!(self.latest.rows, rows);
        assert_eq!(self.latest.state, LoadState::Complete,
            "a local projection must not wait for a gated native scan");
        self.options = options;
        self.assert_no_rescan();
    }
    fn show(&mut self, show: bool, generation: u64) {
        let mut options = self.options.clone(); options.show_hidden = show;
        self.options(options, generation, if show { 8 } else { 7 });
    }
    fn memory(&mut self) -> ViewMemory {
        let (reply, rx) = mpsc::sync_channel(1);
        self.client.send(Command::CaptureMemory { ticket: self.ticket,
            revision: Some(self.latest.revision), request: 7402,
            fractional_ratio: 0.375, reply }).unwrap();
        let until = Instant::now() + Duration::from_secs(6);
        loop {
            // Keep the actual panel channel drained while using the explicit ACK.
            while let Ok(event) = self.rx.try_recv() {
                match event {
                    DirectoryUpdate::View(v) if v.ticket == self.ticket => self.latest = v,
                    DirectoryUpdate::Error { message, .. } => panic!("{message}"),
                    _ => {}
                }
            }
            match rx.try_recv() {
                Ok(DirectoryUpdate::MemoryCaptured { ticket, revision, request: 7402, result }) => {
                    assert_eq!(ticket, self.ticket);
                    assert_eq!(revision, self.latest.revision);
                    return result.expect("H74 current-revision real memory capture");
                }
                Ok(_) => panic!("unexpected H74 explicit reply"),
                Err(mpsc::TryRecvError::Disconnected) => panic!("H74 ACK disconnected"),
                Err(mpsc::TryRecvError::Empty) => {}
            }
            assert!(Instant::now() < until, "H74 explicit ACK deadline");
            thread::yield_now();
        }
    }
    fn assert_no_rescan(&self) {
        assert!(matches!(self.rescan_started.try_recv(), Err(mpsc::TryRecvError::Empty)),
            "visibility projection started a fresh native directory scan");
        assert_eq!(self.latest.ticket, self.ticket);
        assert_eq!(self.latest.state, LoadState::Complete);
    }
    fn assert_visible_selection(&self, row: RowId, index: usize, selection_revision: u64) {
        assert_eq!(self.latest.selected, 1, "H74 show_hidden must retain logical selection");
        assert_eq!(self.latest.selection_revision, selection_revision);
        assert_eq!(self.latest.primary.as_ref().map(|(id, _)| *id), Some(row));
        assert_eq!(self.latest.primary_index, Some(index));
        assert_eq!(self.latest.anchor_index, index);
        assert_eq!(self.latest.cached_rows.iter().filter(|(_, r)| r.selected)
            .map(|(i, r)| (*i, r.id)).collect::<Vec<_>>(), vec![(index, row)]);
        assert_eq!(self.latest.selection_size.files, 1);
        assert_eq!(self.latest.selection_size.bytes, BODY.len() as u64);
        self.assert_no_rescan();
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.client.send(Command::Close(self.ticket.session));
        // Release field Drop unblocks any unexpected native scan, including panic.
        // Retain only this small owned fixture; never recursively remove in Drop.
    }
}

#[test]
fn visible_selection_primary_and_nonzero_row_anchor_survive_hidden_off_on() {
    let mut p = Probe::open("visible");
    let row = p.select_index(5);
    let selection_revision = p.latest.selection_revision;
    let cache_epoch = p.latest.cache_epoch;
    let before = p.memory();
    p.show(false, 1);
    p.assert_visible_selection(row, 4, selection_revision);
    let hidden = p.memory();
    assert_eq!(hidden.selected, before.selected);
    assert_eq!(hidden.primary, before.primary);
    assert_eq!(hidden.anchor, before.anchor);
    assert_eq!(hidden.anchor_index, 4);
    assert_eq!(hidden.fractional_ratio, 0.375);
    p.show(true, 2);
    p.assert_visible_selection(row, 5, selection_revision);
    assert_eq!(p.latest.cache_epoch, cache_epoch);
    let restored = p.memory();
    assert_eq!(restored.selected, before.selected);
    assert_eq!(restored.primary, before.primary);
    assert_eq!(restored.anchor, before.anchor);
    assert_eq!(restored.anchor_index, 5);
    p.assert_no_rescan();
}

#[test]
fn hidden_primary_is_retained_logically_without_a_fake_visible_primary() {
    let mut p = Probe::open("hidden-primary");
    let row = p.select_index(2);
    let selected = p.memory();
    let selection_revision = p.latest.selection_revision;
    p.show(false, 1);
    assert_eq!(p.latest.selected, 1, "hidden logical selection remains counted");
    assert_eq!(p.latest.selection_revision, selection_revision);
    assert!(p.latest.primary.is_none(), "do not display a hidden primary as visible");
    assert!(p.latest.primary_index.is_none());
    assert_eq!(p.latest.anchor_index, 2, "bounded fallback, not a made-up hidden-row index");
    assert!(!p.latest.cached_rows.iter().any(|(_, r)| r.id == row || r.selected));
    assert_eq!(p.latest.selection_size.files, 1);
    let memory = p.memory();
    assert_eq!(memory.selected, selected.selected);
    assert_eq!(memory.primary, selected.primary);
    assert_eq!(memory.anchor, selected.anchor);
    p.show(true, 2);
    p.assert_visible_selection(row, 2, selection_revision);
    p.assert_no_rescan();
}

#[test]
fn rapid_hidden_toggles_and_stale_query_options_keep_current_selection() {
    let mut p = Probe::open("rapid-stale");
    let row = p.select_index(5);
    let selection_revision = p.latest.selection_revision;
    for (generation, show_hidden) in [(10, false), (11, true), (12, false),
        (13, true), (14, false), (15, true)]
    {
        let mut options = p.options.clone(); options.show_hidden = show_hidden;
        p.client.send(Command::Options { ticket: p.ticket, query_generation: generation, options }).unwrap();
    }
    let mut stale = p.options.clone();
    stale.show_hidden = false; stale.filter = "not-a-current-filter".into();
    stale.query = Some("not-a-current-query".into());
    p.client.send(Command::Options { ticket: p.ticket, query_generation: 5, options: stale }).unwrap();
    // This current-generation real View is the FIFO barrier after the stale send.
    p.options(p.options.clone(), 16, 8);
    p.assert_visible_selection(row, 5, selection_revision);
    let memory = p.memory();
    assert_eq!(memory.options, p.options);
    assert!(memory.options.query.is_none());
    assert!(memory.options.filter.is_empty());
    assert!(memory.options.show_hidden);
    p.assert_no_rescan();
}

#[test]
fn query_and_filter_changes_still_clear_selection_with_hidden_toggle() {
    let mut p = Probe::open("query-filter-control");
    p.select_index(5);
    let mut filtered = p.options.clone();
    filtered.filter = "d-visible".into(); filtered.show_hidden = false;
    p.options(filtered, 1, 1);
    assert_eq!(p.latest.selected, 0);
    assert!(p.latest.primary.is_none());
    p.select_index(0);
    let mut queried = p.options.clone();
    queried.query = Some("visible".into()); queried.show_hidden = true;
    p.options(queried, 2, 7);
    assert_eq!(p.latest.selected, 0);
    assert!(p.latest.primary.is_none());
    assert_eq!(p.latest.anchor_index, 0, "query change retains its original reset semantics");
    p.assert_no_rescan();
}

#[test]
fn warm_exact_sort_hidden_projection_keeps_selection_without_native_rescan() {
    let mut p = Probe::open("warm-exact-sort");
    let mut sorted = p.options.clone(); sorted.sort = SortKey::Size;
    p.options(sorted, 1, 8);
    let row = p.select_index(5);
    let selection_revision = p.latest.selection_revision;
    p.show(false, 2);
    p.assert_visible_selection(row, 4, selection_revision);
    p.show(true, 3);
    p.assert_visible_selection(row, 5, selection_revision);
    p.assert_no_rescan();
}
