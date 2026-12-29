use super::*;

// A journal can fit the first item and its Undo but not the whole selection.
// Keep the real filesystem, authorization, recovery stores and restart path.
fn files72(f: &Fixture) -> Vec<PathBuf> {
    (0..72)
        .map(|i| {
            let p = f
                .root
                .join("src")
                .join(format!("AsideInstaller-1.0.1022.{i:02}-win-x64.exe"));
            fs::write(&p, format!("fixture-{i}")).unwrap();
            p
        })
        .collect()
}

fn verify_batch(f: &mut Fixture, files: &[PathBuf], request: &FileRequest) {
    let report = f.run(request);
    let done = report
        .items
        .iter()
        .filter(|i| i.source_removed && i.undoable && matches!(i.state, ItemState::Complete))
        .count();
    eprintln!(
        "recycled={done}/{} remaining={} first_failure={:?}",
        files.len(),
        files.iter().filter(|p| p.exists()).count(),
        report
            .items
            .iter()
            .find(|i| !matches!(i.state, ItemState::Complete))
            .map(|i| &i.state)
    );
    assert_eq!(report.items.len(), files.len());
    assert_eq!(done, files.len());
    assert!(files.iter().all(|p| !p.exists()));
    let journal = f.c().journal_path.clone();
    f.coordinator = None;
    f.coordinator =
        Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    assert_eq!(f.c().undo.last().unwrap().inverse.len(), files.len());
    verify_undo(f, files, request);
}

fn check_success(report: &FileReport, count: usize) {
    let failure = report
        .items
        .iter()
        .find(|i| !matches!(i.state, ItemState::Complete));
    assert!(failure.is_none(), "first failure: {failure:?}");
    assert_eq!(report.items.len(), count);
}

fn verify_undo(f: &mut Fixture, files: &[PathBuf], request: &FileRequest) {
    let undone = f.history(FileCommand::Undo);
    check_success(&undone, files.len());
    for (i, p) in files.iter().enumerate() {
        assert_eq!(fs::read(p).unwrap(), format!("fixture-{i}").as_bytes());
        assert_eq!(
            platform::locate(p).unwrap().id,
            request.captured.sources[i].id
        );
    }
}

#[test]
fn batch_recycle_with_only_first_items_room_rotates_before_item_one() {
    let mut f = Fixture::new();
    let files = files72(&f);
    let request = f.request(FileCommand::Recycle, &files, &f.root.join("src"));
    let old = f.c().journal_path.clone();
    let capture = serde_json::to_vec(&request).unwrap().len();
    // Match an existing session with room for admission + a little item growth.
    let pad = 16 * 1024 * 1024 - 22 * (32768 * 6 + 2) - capture * 18 - 190 * 1024;
    for _ in 0..2 {
        f.c()
            .log(serde_json::json!({"event":"fixture_padding","text":"x".repeat(pad/2)}))
            .unwrap();
    }
    eprintln!("busy journal={pad} capture={capture}");
    verify_batch(&mut f, &files, &request);
    assert_ne!(old, f.c().journal_path);
    assert!(
        fs::read_to_string(old)
            .unwrap()
            .contains("\"history_archive\"")
    );
}

#[test]
fn batch_recycle_with_detailed_recent_history_keeps_the_whole_selection_undoable() {
    let mut f = Fixture::new();
    let files = files72(&f);
    let request = f.request(FileCommand::Recycle, &files, &f.root.join("src"));
    // Prior detailed feedback is part of the active checkpoint, even when it
    // does not own any files or undo actions.
    f.c().recent.push_back(history::HistoryEntry {
        direction: None,
        relocations: vec![],
        recorded_at_ms: None,
        report: FileReport {
            operation: 0,
            command: FileCommand::Recycle,
            undo_depth: 0,
            changed: vec![],
            items: (0..367)
                .map(|item| ItemReceipt {
                    item,
                    source: None,
                    destination: None,
                    state: ItemState::Failed("x".repeat(4040)),
                    source_removed: false,
                    undoable: false,
                })
                .collect(),
        },
    });
    f.c().external_checkpoint().unwrap();
    eprintln!(
        "checkpoint={} capture={}",
        f.c().checkpoint_size().unwrap(),
        serde_json::to_vec(&request).unwrap().len()
    );
    verify_batch(&mut f, &files, &request);
}

#[test]
fn batch_recycle_archived_observation_keeps_original_undo_and_independent_evidence() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let p = parent.join("prior.txt");
    fs::write(&p, b"prior").unwrap();
    let request = f.request(FileCommand::Recycle, std::slice::from_ref(&p), &parent);
    complete(&f.run(&request));
    let old = f.c().journal_path.clone();
    let original = f.c().recovery[0].clone();
    assert!(original.view.can_archive());
    let receipt = recovery_store::record_path(&old, &original, 1).unwrap();
    let before = fs::read(&receipt).unwrap();
    let mut unresolved = original.view.clone();
    unresolved.frozen = true;
    assert!(!unresolved.can_archive());
    unresolved.frozen = false;
    unresolved.phase = "native observation owned; validation pending".into();
    assert!(!unresolved.can_archive());

    f.c().prepare_recycle_segment(false, 0, 1).unwrap();
    assert!(f.c().recovery.is_empty());
    let journal = f.c().journal_path.clone();
    assert_ne!(old, journal);
    assert_eq!(fs::read(&receipt).unwrap(), before);
    let archive = Coordinator::review_journal(&old).unwrap();
    assert_eq!(archive.status, history::RecoveryStatus::Legacy);
    assert_eq!(
        archive.snapshot.unwrap().shell_recovery[0].durable_key,
        original.view.durable_key
    );
    f.coordinator = None;
    f.coordinator =
        Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    complete(&f.history(FileCommand::Undo));
    assert_eq!(platform::locate(&p).unwrap(), request.captured.sources[0]);
    assert_eq!(fs::read(&p).unwrap(), b"prior");
}

fn large_batch(count: usize, direct: bool) {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let files: Vec<_> = (0..count)
        .map(|i| {
            let p = parent.join(format!("source-{i:04}-用例.txt"));
            fs::write(&p, format!("fixture-{i}")).unwrap();
            p
        })
        .collect();
    let request = f.request(FileCommand::Recycle, &files, &parent);
    f.c().direct_recycle_test_enabled = direct;
    let start = std::time::Instant::now();
    eprintln!(
        "count={count} direct={direct} capture={}",
        serde_json::to_vec(&request).unwrap().len()
    );
    verify_batch(&mut f, &files, &request);
    eprintln!(
        "verified={count} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    if direct && count == DIRECTORY_OPERATION_LIMIT {
        f.c().direct_recycle_test_enabled = true;
        let redone = f.history(FileCommand::Redo);
        check_success(&redone, count);
        assert!(files.iter().all(|p| !p.exists()));
        verify_undo(&mut f, &files, &request);
        eprintln!("redo and second undo verified={count}");
    }
}

#[test]
fn capture_above_the_selection_limit_never_recycles_a_prefix() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let path = parent.join("limit.txt");
    fs::write(&path, b"owned").unwrap();
    let mut request = f.request(FileCommand::Recycle, std::slice::from_ref(&path), &parent);
    let first = request.captured.sources[0].clone();
    request
        .captured
        .sources
        .resize(DIRECTORY_OPERATION_LIMIT + 1, first.clone());
    assert!(Preferences::default().deletion_prompt(&request).is_err());
    let report = f.run(&request);
    assert!(!report.items.is_empty());
    assert!(
        report
            .items
            .iter()
            .all(|i| matches!(i.state, ItemState::Failed(_)) && !i.source_removed)
    );
    assert!(f.c().undo.is_empty() && f.c().recovery.is_empty());
    assert_eq!(platform::locate(&path).unwrap(), first);
    assert_eq!(fs::read(&path).unwrap(), b"owned");
}

#[test]
#[ignore = "Windows integration with an NTFS test drive and the current user's Recycle Bin"]
fn large_recycle_200() {
    large_batch(200, true);
}

#[test]
#[ignore = "Windows integration with an NTFS test drive and the current user's Recycle Bin"]
fn large_recycle_500() {
    large_batch(500, true);
}

#[test]
#[ignore = "Windows integration with an NTFS test drive and the current user's Recycle Bin"]
fn large_recycle_1024() {
    large_batch(DIRECTORY_OPERATION_LIMIT, true);
}
