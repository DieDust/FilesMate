//! Real actor acceptance against existing, read-only isolated fixtures.
use fm_contracts::*;
use fm_directory::service::{Client, Command};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
fn wait(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    label: &str,
    predicate: impl Fn(&DirectoryUpdate) -> bool,
) -> DirectoryUpdate {
    let end = Instant::now() + Duration::from_secs(20);
    let mut last = String::new();
    while Instant::now() < end {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(50)) {
            if predicate(&e) {
                return e;
            }
            last = format!("{e:?}");
            if last.len() > 1800 {
                last.truncate(last.floor_char_boundary(1800));
            }
        }
    }
    panic!("{label} deadline: {last}")
}
fn terminal(rx: &mpsc::Receiver<DirectoryUpdate>, t: Ticket, g: u64, count: usize) -> ViewSummary {
    let DirectoryUpdate::View(v) = wait(
        rx,
        "terminal",
        |e| matches!(e,DirectoryUpdate::View(v) if v.ticket==t&&v.query_generation==g&&v.total==count&&matches!(v.state,LoadState::Complete|LoadState::Empty)),
    ) else {
        unreachable!()
    };
    v
}
fn page(
    c: &Client,
    rx: &mpsc::Receiver<DirectoryUpdate>,
    v: &ViewSummary,
    start: usize,
) -> Vec<DirectoryRow> {
    c.send(Command::Page {
        ticket: v.ticket,
        revision: v.revision,
        start,
    })
    .unwrap();
    let DirectoryUpdate::Page { rows, .. } = wait(
        rx,
        "page",
        |e| matches!(e,DirectoryUpdate::Page{ticket,revision,start:s,..}if *ticket==v.ticket&&*revision==v.revision&&*s==start),
    ) else {
        unreachable!()
    };
    rows
}
fn hydrate(
    rx: &mpsc::Receiver<DirectoryUpdate>,
    v: &ViewSummary,
    rows: &[DirectoryRow],
) -> MetadataStatus {
    let ids: Vec<_> = rows.iter().map(|r| r.id).collect();
    let DirectoryUpdate::Metadata {
        rows: patches,
        status,
        ..
    } = wait(
        rx,
        "metadata",
        |e| matches!(e,DirectoryUpdate::Metadata{ticket,revision,rows,..}if *ticket==v.ticket&&*revision==v.revision&&rows.iter().any(|p|ids.contains(&p.row))),
    )
    else {
        unreachable!()
    };
    assert_eq!(patches.len(), rows.len());
    for (raw, patch) in rows.iter().zip(&patches) {
        assert_eq!(raw.id, patch.row);
        assert_eq!(raw.entry.file, patch.expected);
        assert_eq!(raw.entry.name, patch.entry.name);
        assert!(patch.entry.details.verification.verified());
        assert!(patch.available);
    }
    status
}
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    assert_eq!(args.len(), 5, "large small private-cache output-json");
    let large = PathBuf::from(&args[1]);
    let small = PathBuf::from(&args[2]);
    let cache = PathBuf::from(&args[3]);
    let out = PathBuf::from(&args[4]);
    assert!(large.ends_with("samples/large"));
    assert!(small.ends_with("fixture/inbox"));
    assert!(
        cache
            .to_string_lossy()
            .contains("directory-admission-20261014")
    );
    assert!(!cache.exists());
    let c = Client::start(cache).unwrap();
    let (tx, rx) = mpsc::sync_channel(64);
    let mut checks = Vec::new();
    let t = Ticket {
        session: 901,
        lane: Lane::Directory,
        generation: 1,
    };
    let cancel = Cancel::default();
    let start = Instant::now();
    c.send(Command::Open {
        ticket: t,
        path: large.clone(),
        expected: None,
        cancel: cancel.clone(),
        reply: tx.clone(),
    })
    .unwrap();
    let v = terminal(&rx, t, 0, 16385);
    assert_eq!(v.metadata.pending, 16385);
    assert_eq!(v.metadata.failed, 0);
    let initial_ms = start.elapsed().as_secs_f64() * 1000.;
    let rows = page(&c, &rx, &v, 0);
    assert_eq!(rows.len(), 128);
    assert!(rows.iter().all(|r| r.entry.details.verification.pending()));
    let status = hydrate(&rx, &v, &rows);
    assert_eq!(status.pending, 16385 - 128);
    checks.push(json!({"check":"atomic membership then visible-page identity resolution","passed":true,"actor_membership_ms":initial_ms,"pending_after":status.pending}));
    let rows = page(&c, &rx, &v, 512);
    let status = hydrate(&rx, &v, &rows);
    assert_eq!(status.pending, 16385 - 256);
    checks.push(json!({"check":"scroll requests complete only requested page","passed":true,"pending_after":status.pending}));
    c.send(Command::Capture {
        ticket: t,
        revision: v.revision,
        request: 11,
        one: Some(rows[0].id),
        reply: tx.clone(),
    })
    .unwrap();
    let DirectoryUpdate::Captured { result, .. } = wait(&rx, "capture", |e| {
        matches!(e, DirectoryUpdate::Captured { request: 11, .. })
    }) else {
        unreachable!()
    };
    let files = result.unwrap();
    assert_eq!(files, vec![rows[0].entry.file.clone()]);
    let mut wrong = files[0].clone();
    wrong.id.object ^= 1;
    assert!(fm_platform_windows::resolve(&wrong, &Cancel::default()).is_err());
    let stopped = Cancel::default();
    stopped.cancel();
    assert!(fm_platform_windows::resolve(&files[0], &stopped).is_err());
    checks.push(json!({"check":"capture uses current real identity; wrong identity/cancel rejected","passed":true}));
    for offset in [1024, 2048, 4096, 8192, 12288, 15000] {
        c.send(Command::Page {
            ticket: t,
            revision: v.revision,
            start: offset,
        })
        .unwrap();
    }
    cancel.cancel();
    let t2 = Ticket { generation: 2, ..t };
    c.send(Command::Open {
        ticket: t2,
        path: small.clone(),
        expected: None,
        cancel: Cancel::default(),
        reply: tx.clone(),
    })
    .unwrap();
    let small_v = terminal(&rx, t2, 0, 13);
    let small_rows = page(&c, &rx, &small_v, 0);
    assert_eq!(hydrate(&rx, &small_v, &small_rows).pending, 0);
    let end = Instant::now() + Duration::from_millis(250);
    while Instant::now() < end {
        if let Ok(e) = rx.recv_timeout(Duration::from_millis(20)) {
            assert!(!matches!(e,DirectoryUpdate::Metadata{ticket,..}if ticket==t));
        }
    }
    checks.push(json!({"check":"rapid navigation cancels old page work; no stale publication after new view","passed":true}));
    let t3 = Ticket { generation: 3, ..t };
    c.send(Command::Open {
        ticket: t3,
        path: large,
        expected: None,
        cancel: Cancel::default(),
        reply: tx.clone(),
    })
    .unwrap();
    let v = terminal(&rx, t3, 0, 16385);
    assert!(v.metadata.pending > 0);
    let start = Instant::now();
    c.send(Command::Options {
        ticket: t3,
        query_generation: 1,
        options: ViewOptions {
            sort: SortKey::Size,
            ..Default::default()
        },
    })
    .unwrap();
    wait(
        &rx,
        "ordering pending",
        |e| matches!(e,DirectoryUpdate::OrderingPending{ticket,query_generation:1} if *ticket==t3),
    );
    let exact = terminal(&rx, t3, 1, 16385);
    assert_eq!(exact.metadata.pending, 0);
    assert_eq!(exact.metadata.failed, 0);
    let sort_ms = start.elapsed().as_secs_f64() * 1000.;
    let mut previous = 0;
    let mut count = 0;
    for start in (0..16385).step_by(128) {
        for r in page(&c, &rx, &exact, start) {
            assert!(r.entry.details.verification.verified());
            assert!(r.entry.size >= previous);
            previous = r.entry.size;
            count += 1;
        }
    }
    assert_eq!(count, 16385);
    c.send(Command::Options {
        ticket: t3,
        query_generation: 2,
        options: ViewOptions {
            sort: SortKey::Modified,
            descending: true,
            ..Default::default()
        },
    })
    .unwrap();
    let exact = terminal(&rx, t3, 2, 16385);
    let mut previous = u64::MAX;
    let mut count = 0;
    for start in (0..16385).step_by(128) {
        for r in page(&c, &rx, &exact, start) {
            assert!(r.entry.details.verification.verified());
            assert!(r.entry.modified_ms <= previous);
            previous = r.entry.modified_ms;
            count += 1;
        }
    }
    assert_eq!(count, 16385);
    checks.push(json!({"check":"precise sorts wait for complete verification; all 16385 rows size asc and modified desc","passed":true,"first_precise_sort_ms":sort_ms}));
    c.send(Command::Close(t3.session)).unwrap();
    drop(c);
    std::fs::write(out,serde_json::to_vec_pretty(&json!({"checks":checks,"fixture_count":16385,"mode":"real service actor; not GUI performance"})).unwrap()).unwrap();
    println!("actor acceptance: {} checks passed", checks.len());
}
