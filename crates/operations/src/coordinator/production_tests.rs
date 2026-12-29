use super::*;
use crate::preferences::Preferences;

#[path = "recycle_batch_tests.rs"]
mod recycle_batch_tests;

struct Fixture { root: PathBuf, peer: Option<PathBuf>, coordinator: Option<Coordinator> }
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("fm-production-ops-{}-{}", std::process::id(), IDS.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(root.join("dst")).unwrap();
        let c = Coordinator::new_for_scope(ExecutionScope::UserCaptured, &root.join("history.jsonl")).unwrap();
        Self { root, peer: None, coordinator: Some(c) }
    }
    fn c(&mut self) -> &mut Coordinator { self.coordinator.as_mut().unwrap() }
    fn request(&self, command: FileCommand, files: &[PathBuf], parent: &Path) -> FileRequest {
        FileRequest { schema: OPERATION_SCHEMA, command,
            captured: OperationIntent { id: IDS.fetch_add(1, Ordering::Relaxed), origin: CommandOrigin::Menu,
                kind: OperationKind::Copy, sources: files.iter().map(|p| platform::locate(p).unwrap()).collect(),
                target: platform::locate(parent).unwrap() } }
    }
    fn run(&mut self, r: &FileRequest) -> FileReport {
        self.c().run(r, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel)
    }
    fn history(&mut self, command: FileCommand) -> FileReport {
        let r = self.request(command, &[], &self.root);
        self.run(&r)
    }
    fn cross_source(&mut self) -> PathBuf {
        let base = PathBuf::from(std::env::var_os("FM_OPERATION_CROSS_FIXTURES").expect("Explicit second-volume fixture directory required"));
        assert!(base.is_absolute());
        let peer = base.join(format!("fm-production-ops-{}-{}", std::process::id(), IDS.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(&peer).unwrap();
        assert_ne!(platform::locate(&peer).unwrap().id.volume, platform::locate(&self.root).unwrap().id.volume);
        let source = peer.join("cross.bin"); fs::write(&source, vec![73; 1024 * 1024]).unwrap();
        self.peer = Some(peer); source
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Keep all fixture directories/evidence. Restore only exact recycle receipts
        // created by these tests; never enumerate/empty the user's recycle bin.
        if let Some(c) = self.coordinator.take() {
            let direct: Vec<_> = c.recovery.iter().filter_map(|entry| entry.direct.clone())
                .filter(|receipt| receipt.source.path.starts_with(&self.root)).collect();
            let mut seen = BTreeSet::new();
            let saved: Vec<_> = c.undo.iter().chain(&c.redo).chain(&c.preserved)
                .flat_map(|t| t.inverse.iter().chain(&t.completed)).filter_map(|a| match a {
                    Inverse::Restore(s) if seen.insert((s.shell.file.id.volume, s.shell.file.id.object)) => Some(s.shell.clone()),
                    _ => None,
                }).collect();
            drop(c);
            for (i, saved) in saved.iter().enumerate() {
                if platform::verify(&saved.file).is_ok() {
                    let parent = if saved.file.id.volume == platform::locate(&self.root).unwrap().id.volume {
                        &self.root
                    } else { self.peer.as_ref().expect("Known peer receipt") };
                    mutations::restore_recycled(saved, &parent.join(format!("restored-receipt-{i}")), &Cancel::default()).unwrap();
                }
            }
            for (i, record) in direct.iter().enumerate() {
                if let Ok(leases) = record.leases(true) {
                    mutations::rename_leased(&leases.item, &self.root.join(format!("direct-receipt-{i}"))).unwrap();
                    platform::direct_recycle::remove_info(&leases.info).unwrap();
                }
            }
        }
    }
}

#[test]
#[ignore = "Requires an NTFS test host with a compatible current-user Windows Recycle Bin"]
fn production_direct_recycle_undo_redo_restart_and_late_collision() {
    let mut fixture = Fixture::new();
    fixture.c().direct_recycle_test_enabled = true;
    let parent = fixture.root.join("src");
    let source = parent.join("目录");
    fs::create_dir(&source).unwrap();
    let child = source.join("copy.bin");
    fs::write(&child, b"owned data").unwrap();
    fs::write(source.join("copy.bin:details"), b"named stream").unwrap();
    let object = platform::locate(&source).unwrap();
    let request = fixture.request(FileCommand::Recycle, &[source.clone()], &parent);
    let report = fixture.run(&request);
    complete(&report);
    let record = match fixture.c().undo.last().unwrap().inverse.as_slice() {
        [Inverse::RestoreDirect { record, .. }] => record.clone(),
        _ => panic!("expected a verified direct recycle receipt"),
    };
    let shell = fm_recycle_bin::WindowsProvider::new().unwrap();
    assert!(shell.recognizes(&record.item, &source, record.deleted, &Cancel::default()).unwrap());
    assert_eq!(report.items[0].destination.as_ref(), Some(&record.item));
    assert!(report.items[0].undoable && report.items[0].source_removed);
    let receipt_time = fixture.c().history_snapshot().recent[0].recorded_at_ms.unwrap();
    let journal = fixture.c().journal_path.clone();
    fixture.coordinator = None;
    fixture.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    fixture.c().direct_recycle_test_enabled = true;
    assert_eq!(fixture.c().history_snapshot().recent[0].recorded_at_ms, Some(receipt_time));

    let restore = fixture.request(FileCommand::Undo, &[], &fixture.root);
    let displaced = fixture.c().run(&restore, &Cancel::default(), |progress| {
        if matches!(progress.detail, Some(OperationProgressDetail::Steps { .. })) && !source.exists() {
            fs::create_dir(&source).unwrap();
            fs::write(source.join("late.txt"), b"unrelated occupant").unwrap();
        }
    }, |_| panic!("history restore must not request an overwrite"));
    assert!(matches!(displaced.items.last().unwrap().state, ItemState::Failed(_)));
    assert_eq!(fs::read(source.join("late.txt")).unwrap(), b"unrelated occupant");
    assert!(record.verify().is_ok());
    fs::remove_file(source.join("late.txt")).unwrap();
    fs::remove_dir(&source).unwrap();

    complete(&fixture.history(FileCommand::Undo));
    assert_eq!(platform::locate(&source).unwrap().id, object.id);
    assert_eq!(fs::read(source.join("copy.bin:details")).unwrap(), b"named stream");
    assert!(!record.info.path.exists() && !record.item.path.exists());
    fs::write(&child, b"changed after restoring").unwrap();
    complete(&fixture.history(FileCommand::Redo));
    complete(&fixture.history(FileCommand::Undo));
    assert_eq!(fs::read(&child).unwrap(), b"changed after restoring");
}

#[test]
#[ignore = "Requires an NTFS test host with a compatible current-user Windows Recycle Bin"]
fn production_direct_recycle_interrupted_intent_recovers_both_exact_locations() {
    let mut fixture = Fixture::new();
    let source_path = fixture.root.join("src/crash-sample.bin");
    fs::write(&source_path, b"only this owned file").unwrap();
    let source = platform::locate(&source_path).unwrap();
    let cancel = Cancel::default();
    let candidate = platform::direct_recycle::Candidate::prepare(&source, &cancel).unwrap().unwrap();
    let mut created = candidate.create_record().unwrap();
    let record = created.receipt.clone();
    let journal = fixture.c().journal_path.clone();
    fixture.c().active_operation = Some(1);
    fixture.c().reserve_direct(&record, false).unwrap();
    created.retain();
    mutations::rename_leased(&candidate.lease, &record.item.path).unwrap();
    drop(created);
    drop(candidate);
    // Review the exact durable intent before the eventual coordinator commit.
    let review = Coordinator::review_journal(&journal).unwrap();
    assert_eq!(review.status, history::RecoveryStatus::OutcomeUnknown);
    let snapshot = review.snapshot.unwrap();
    assert!(snapshot.outcome_unknown && !snapshot.can_undo);
    let observed = snapshot.shell_recovery.last().unwrap();
    assert_eq!(observed.source, source);
    assert_eq!(observed.resolved.as_ref(), Some(&record.item));
    assert_eq!(fs::read(&record.item.path).unwrap(), b"only this owned file");
    // Fixture::drop restores only the verified record it created.
}

#[test]
#[ignore = "Requires an NTFS test host with a compatible current-user Windows Recycle Bin"]
fn production_direct_recycle_reviews_old_intent_with_different_path_casing() {
    let mut fixture = Fixture::new();
    let original = fixture.root.join("src/isolated-download.fdownloading");
    let bytes = b"owned partial download";
    fs::write(&original, bytes).unwrap();
    let source = platform::locate(&original).unwrap();
    let cancel = Cancel::default();
    let candidate = platform::direct_recycle::Candidate::prepare(&source, &cancel).unwrap().unwrap();
    let mut created = candidate.create_record().unwrap();
    let actual = created.receipt.clone();
    let mut recorded = actual.clone();
    recorded.item.path.set_extension("FDOWNLOADING");
    recorded.info.path.set_extension("FDOWNLOADING");
    assert_ne!(recorded.item.path, actual.item.path);

    let coordinator = fixture.c();
    let journal = coordinator.journal_path.clone();
    coordinator.active_operation = Some(1);
    let slot = coordinator.reserve_direct(&recorded, false).unwrap();
    created.retain();
    mutations::rename_leased(&candidate.lease, &actual.item.path).unwrap();
    let _ = coordinator.freeze_recovery(slot, "direct recycle destination could not be verified");
    drop(created);
    drop(candidate);

    let journal_before = fs::read(&journal).unwrap();
    let review = Coordinator::review_journal(&journal);
    assert_eq!(fs::read(&journal).unwrap(), journal_before);
    assert!(!original.exists());
    // Return only the owned fixture, even when the review rejects the older spelling.
    let leases = actual.leases(true).unwrap();
    mutations::rename_leased(&leases.item, &original).unwrap();
    platform::direct_recycle::remove_info(&leases.info).unwrap();
    drop(leases);

    let review = review.unwrap();
    assert_eq!(review.status, history::RecoveryStatus::OutcomeUnknown);
    let snapshot = review.snapshot.unwrap();
    assert!(!snapshot.can_undo && !snapshot.can_redo);
    let observed = snapshot.shell_recovery.last().unwrap();
    assert_eq!(observed.source, source);
    assert_eq!(observed.resolved.as_ref(), Some(&recorded.item));
    assert_eq!(platform::locate(&original).unwrap().id, source.id);
    assert_eq!(fs::read(&original).unwrap(), bytes);
}

fn complete(report: &FileReport) {
    assert!(!report.items.is_empty());
    assert!(report.items.iter().all(|i| matches!(i.state, ItemState::Complete)), "{report:?}");
}
fn digest(path: &Path) -> [u8; 32] {
    fingerprint(&mut File::open(path).unwrap(), &Cancel::default(), &mut Vec::new()).unwrap()
}

#[test]
fn production_identity_move_preserves_edits_and_reopens_history() {
    let mut fixture = Fixture::new();
    let source = fixture.root.join("src/tree");
    let target = fixture.root.join("dst");
    let moved = target.join("tree");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("child.bin"), vec![1; 4 * 1024 * 1024]).unwrap();
    fs::write(source.join("child.bin:details"), b"named stream").unwrap();
    let id = platform::locate(&source).unwrap().id;
    let mut request = fixture.request(FileCommand::Transfer(OperationKind::Move), &[source.clone()], &target);
    request.captured.kind = OperationKind::Move;
    complete(&fixture.run(&request));
    assert!(!source.exists());
    assert_eq!(platform::locate(&moved).unwrap().id, id);
    assert!(matches!(
        fixture.c().undo.last().unwrap().inverse.as_slice(),
        [Inverse::MoveBackIdentity { .. }]
    ));
    fs::write(moved.join("child.bin"), b"saved in new folder").unwrap();
    let mut probe = history_availability::ProbeCache::default();
    let (checks, stats) = probe.check(fixture.c().history_probe());
    assert_eq!(checks.transactions[0].state, history_availability::Availability::Available);
    assert_eq!(stats.hashed_bytes, 0);

    let journal = fixture.c().journal_path.clone();
    fixture.coordinator = None;
    fixture.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    complete(&fixture.history(FileCommand::Undo));
    assert_eq!(platform::locate(&source).unwrap().id, id);
    assert_eq!(fs::read(source.join("child.bin")).unwrap(), b"saved in new folder");
    assert_eq!(fs::read(source.join("child.bin:details")).unwrap(), b"named stream");
    complete(&fixture.history(FileCommand::Redo));
    assert_eq!(platform::locate(&moved).unwrap().id, id);
}

#[test]
fn production_rename_uses_owned_identity_for_files_and_nonempty_folders() {
    let mut fixture = Fixture::new();
    let parent = fixture.root.join("src");
    let folder = parent.join("Folder");
    fs::create_dir(&folder).unwrap();
    let data = b"keep the original data";
    fs::write(folder.join("inside.txt"), data).unwrap();
    let file = parent.join("File.bin");
    fs::write(&file, data).unwrap();
    for (source, name) in [(file, "文件名已更改.bin"), (folder, "文件夹已更改")] {
        let path = parent.join(name);
        let original = platform::locate(&source).unwrap();
        let request = fixture.request(FileCommand::Rename { name: name.into() }, &[source.clone()], &parent);
        let report = fixture.run(&request);
        complete(&report);
        assert_eq!(report.items[0].destination.as_ref(), Some(&platform::locate(&path).unwrap()));
        assert!(matches!(fixture.c().undo.last().unwrap().inverse.as_slice(), [Inverse::MoveBackIdentity { .. }]));
        assert!(!source.exists());
        complete(&fixture.history(FileCommand::Undo));
        assert_eq!(platform::locate(&source).unwrap(), original);
        complete(&fixture.history(FileCommand::Redo));
        let content = if path.is_dir() { path.join("inside.txt") } else { path };
        assert_eq!(fs::read(content).unwrap(), data);
    }
}

#[test]
fn production_identity_move_leaves_late_destination_collision_intact() {
    let mut fixture = Fixture::new();
    let source = fixture.root.join("src/item.txt");
    let target = fixture.root.join("dst");
    let destination = target.join("item.txt");
    fs::write(&source, b"source").unwrap();
    let mut request = fixture.request(FileCommand::Transfer(OperationKind::Move), &[source.clone()], &target);
    request.captured.kind = OperationKind::Move;
    let report = fixture.c().run(
        &request,
        &Cancel::default(),
        |progress| {
            if matches!(progress.detail, Some(OperationProgressDetail::Destination { .. })) {
                fs::write(&destination, b"concurrent item").unwrap();
            }
        },
        |_| panic!("destination was initially empty"),
    );
    assert!(matches!(report.items[0].state, ItemState::Failed(_)), "{report:?}");
    assert_eq!(fs::read(source).unwrap(), b"source");
    assert_eq!(fs::read(destination).unwrap(), b"concurrent item");
    assert!(!fixture.c().history_snapshot().can_undo);
}

#[test]
fn production_pinned_copy_cancellation_releases_leases_and_removes_stage() {
    let mut fixture = Fixture::new();
    let source = fixture.root.join("src/item.bin");
    let target = fixture.root.join("dst");
    fs::write(&source, vec![7; 5 * 1024 * 1024]).unwrap();
    let before = digest(&source);
    let request = fixture.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    let cancel = Cancel::default();
    let report = fixture.c().run(
        &request,
        &cancel,
        |progress| {
            if let Some(OperationProgressDetail::CopyCheckpoint { completed, .. }) = progress.detail
                && completed > 0
            {
                assert_eq!(
                    fs::OpenOptions::new().write(true).open(&source).unwrap_err().raw_os_error(),
                    Some(32)
                );
                cancel.cancel();
            }
        },
        |_| panic!("destination was initially empty"),
    );
    assert!(matches!(report.items[0].state, ItemState::Cancelled), "{report:?}");
    assert!(fs::read_dir(&target).unwrap().next().is_none());
    assert_eq!(digest(&source), before);
    fs::OpenOptions::new().write(true).open(&source).unwrap();
    assert!(!fixture.c().history_snapshot().can_undo);
}

#[test]
fn batch_recycle_rotates_a_busy_journal_and_preserves_undo() {
    let mut fixture = Fixture::new();
    let parent = fixture.root.join("src");
    let files: Vec<_> = (0..85).map(|index| {
        let path = parent.join(format!("known-recycle-item-{index:04}.jpg"));
        fs::write(&path, format!("disposable fixture {index}")).unwrap();
        path
    }).collect();
    let original = fixture.c().journal_path.clone();
    // Generic admission fits here, but an in-place Recycle and its inverse do not.
    for _ in 0..2 {
        fixture.c().log(serde_json::json!({
            "event":"fixture_padding",
            "text":"x".repeat(6 * 1024 * 1024),
        })).unwrap();
    }
    let recycle = fixture.request(FileCommand::Recycle, &files, &parent);
    let report = fixture.run(&recycle);
    assert_eq!(report.items.len(), files.len());
    assert!(report.items.iter().all(|item| matches!(item.state, ItemState::Complete) && item.undoable), "{:?}", report.items.iter().find(|item| !matches!(item.state, ItemState::Complete)));
    assert_ne!(fixture.c().journal_path, original);
    assert!(files.iter().all(|path| !path.exists()));
    let archive = fs::read_to_string(&original).unwrap();
    assert!(archive.contains("\"event\":\"history_archive\"") && archive.contains("fixture_padding"));

    let active_journal = fixture.c().journal_path.clone();
    fixture.coordinator = None;
    fixture.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &active_journal).unwrap());
    let undo = fixture.history(FileCommand::Undo);
    assert!(undo.items.iter().all(|item| matches!(item.state, ItemState::Complete)), "{:?}", undo.items.iter().find(|item| !matches!(item.state, ItemState::Complete)));
    assert!(files.iter().enumerate().all(|(index, path)| {
        fs::read_to_string(path).is_ok_and(|value| value == format!("disposable fixture {index}"))
    }));
}

#[test]
fn production_pinned_recycle_keeps_a_restartable_shell_receipt() {
    let mut fixture = Fixture::new();
    let parent = fixture.root.join("src");
    let source = parent.join("item.bin");
    fs::write(&source, vec![29; 5 * 1024 * 1024]).unwrap();
    let located = platform::locate(&source).unwrap();
    assert!(pinned_file::PinnedFile::for_recycle(&located).unwrap().is_some());
    let before = digest(&source);
    let request = fixture.request(FileCommand::Recycle, &[source.clone()], &parent);
    let report = fixture.run(&request);
    complete(&report);
    assert!(!source.exists());
    assert!(report.items[0].undoable);
    assert_eq!(report.items[0].destination.as_ref().unwrap().id, located.id);
    let journal = fixture.c().journal_path.clone();
    fixture.coordinator = None;
    fixture.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    complete(&fixture.history(FileCommand::Undo));
    assert_eq!(platform::locate(&source).unwrap().id, located.id);
    assert_eq!(digest(&source), before);
}

#[test]
fn production_directory_copy_rejects_changed_bytes_with_the_same_timestamp() {
    let mut fixture = Fixture::new();
    let source = fixture.root.join("src/tree");
    let target = fixture.root.join("dst");
    fs::create_dir(&source).unwrap();
    for i in 0..96 {
        fs::write(source.join(format!("{i}.bin")), [3; 4096]).unwrap();
    }
    let changed = source.join("1.bin");
    let modified = fs::metadata(&changed).unwrap().modified().unwrap();
    let request = fixture.request(FileCommand::Transfer(OperationKind::Copy), &[source], &target);
    let report = fixture.c().run(
        &request,
        &Cancel::default(),
        |progress| {
            if matches!(progress.detail, Some(OperationProgressDetail::CopyPhaseEnded)) {
                fs::write(&changed, [9; 4096]).unwrap();
                fs::OpenOptions::new().write(true).open(&changed).unwrap()
                    .set_times(fs::FileTimes::new().set_modified(modified)).unwrap();
            }
        },
        |_| panic!("destination was initially empty"),
    );
    assert!(matches!(report.items[0].state, ItemState::Failed(_)), "{report:?}");
    assert_eq!(modified, fs::metadata(&changed).unwrap().modified().unwrap());
    assert_eq!(fs::read(&changed).unwrap(), [9; 4096]);
    assert!(fs::read_dir(&target).unwrap().next().is_none());
}

#[test]
fn production_tree_receipt_handles_4096_files_and_legacy_restart() {
    let mut f=Fixture::new();
    let source=f.root.join("src/long-parent-directory-for-realistic-path-budget/tree");
    fs::create_dir_all(&source).unwrap();
    for i in 0..4096 { fs::write(source.join(format!("file-{i:05}.txt")),format!("fixture {i}")).unwrap(); }
    // Match real development-profile path lengths; short TEMP paths hid the
    // recovery-only reservation failure after Undo/Redo of this directory.
    let target=f.root.join("dst").join("x".repeat(190usize.saturating_sub(f.root.to_string_lossy().len())));
    fs::create_dir_all(&target).unwrap();
    let request=f.request(FileCommand::Transfer(OperationKind::Copy),&[source.clone()],&target);
    complete(&f.run(&request));
    for i in 0..4096 { let name=format!("file-{i:05}.txt");assert_eq!(fs::read(source.join(&name)).unwrap(),fs::read(target.join("tree").join(name)).unwrap()); }
    let journal=f.c().journal_path.clone();f.coordinator=None;
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::Ready);
    f.coordinator=Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).unwrap());
    assert!(f.c().history_snapshot().can_undo);
    complete(&f.history(FileCommand::Undo));
    complete(&f.history(FileCommand::Redo));
    let state=f.c().durable_state().unwrap();
    let legacy=stamp_receipt::legacy_recovery_bytes(&state).unwrap();
    let mut recovery_only:serde_json::Value=serde_json::from_slice(&legacy).unwrap();
    for field in ["undo","redo","preserved","recent"] { recovery_only[field]=serde_json::json!([]); }
    assert!(serde_json::to_vec(&recovery_only).unwrap().len()*4+MAX_FRAME_BYTES*2+4096>16*1024*1024,
        "fixture must reproduce the old recovery-only admission limit");
    let recovery_before=f.c().recovery.len();
    assert_eq!(recovery_before,2);
    for (name,bytes) in [("intermediate",legacy),("legacy",stamp_receipt::legacy_bytes(&state).unwrap())] {
        let path=f.root.join(format!("{name}-recovery-checkpoint.jsonl"));
        let digest=format!("{:x}",Sha256::digest(&bytes));
        let state:serde_json::Value=serde_json::from_slice(&bytes).unwrap();
        let mut record=serde_json::json!({"event":"history_commit","sha256":digest,"state":state});
        fs::write(&path,format!("{record}\n")).unwrap();
        assert_eq!(Coordinator::review_journal(&path).unwrap().status,history::RecoveryStatus::Ready);
        record["state"]["retained"]=999999.into();
        fs::write(&path,format!("{record}\n")).unwrap();
        assert_eq!(Coordinator::review_journal(&path).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
    }
    let next_source=f.root.join("src/after-large-redo.txt");
    fs::write(&next_source,b"next independent copy").unwrap();
    let next_request=f.request(FileCommand::Transfer(OperationKind::Copy),&[next_source],&target);
    complete(&f.run(&next_request));
    assert_eq!(fs::read(target.join("after-large-redo.txt")).unwrap(),b"next independent copy");
    assert_eq!(f.c().recovery.len(),recovery_before,"no recovery evidence may be discarded");
}

#[test]
fn production_keyboard_pastes_large_directory_and_preserves_history() {
    use std::os::windows::ffi::OsStrExt;

    const FILES: usize = 16_000;
    let mut fixture = Fixture::new();
    let source = fixture.root.join("src/project");
    let target = fixture.root.join("dst");
    let letter_count = 222usize.saturating_sub(source.as_os_str().encode_wide().count() + 16);
    let nested = "n".repeat(letter_count.max(16));
    let branch = source.join(&nested);
    fs::create_dir_all(&branch).unwrap();
    for i in 0..FILES {
        fs::write(branch.join(format!("item-{i:05}.txt")), (i as u64).to_le_bytes()).unwrap();
    }
    let first = branch.join("item-00000.txt");
    let last = branch.join("item-15999.txt");
    let previous_path_charge = FILES * (last.as_os_str().encode_wide().count() * 4 + 256);
    assert!(previous_path_charge > 16 * 1024 * 1024);
    fs::write(branch.join("item-00000.txt:details"), b"owned named data").unwrap();

    let mut request = fixture.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    request.captured.origin = CommandOrigin::Keyboard;
    let report = fixture.run(&request);
    if !matches!(report.items.as_slice(), [item] if matches!(item.state, ItemState::Complete)) {
        assert_eq!(fs::read(&first).unwrap(), 0u64.to_le_bytes());
        assert_eq!(fs::read(&last).unwrap(), ((FILES - 1) as u64).to_le_bytes());
        assert!(fs::read_dir(&target).unwrap().next().is_none());
        panic!("keyboard directory paste did not complete: {report:?}");
    }
    assert!(report.items[0].undoable);
    assert!(!report.items[0].source_removed);
    let copied = target.join("project").join(&nested);
    assert_eq!(fs::read_dir(&copied).unwrap().count(), FILES);
    assert_eq!(fs::read(copied.join("item-00000.txt:details")).unwrap(), b"owned named data");
    for i in 0..FILES {
        assert_eq!(fs::read(copied.join(format!("item-{i:05}.txt"))).unwrap(), (i as u64).to_le_bytes());
    }

    let journal = fixture.c().journal_path.clone();
    fixture.coordinator = None;
    fixture.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    complete(&fixture.history(FileCommand::Undo));
    assert!(!copied.exists());
    assert_eq!(fs::read(&last).unwrap(), ((FILES - 1) as u64).to_le_bytes());
    complete(&fixture.history(FileCommand::Redo));
    assert_eq!(fs::read_dir(&copied).unwrap().count(), FILES);
    assert_eq!(fs::read(copied.join("item-00000.txt:details")).unwrap(), b"owned named data");
}

#[test]
fn production_legacy_stamp_checkpoint_remains_verified_and_tampering_rejected() {
    let mut f=Fixture::new();let source=f.root.join("src/old.txt");fs::write(&source,b"legacy").unwrap();
    let target=f.root.join("dst");let r=f.request(FileCommand::Transfer(OperationKind::Copy),&[source],&target);complete(&f.run(&r));
    let state=f.c().durable_state().unwrap();let encoded=stamp_receipt::legacy_bytes(&state).unwrap();
    let digest=format!("{:x}",Sha256::digest(&encoded));let value:serde_json::Value=serde_json::from_slice(&encoded).unwrap();
    let journal=f.root.join("legacy-checkpoint.jsonl");
    let record=serde_json::json!({"event":"history_commit","sha256":digest,"state":value});
    fs::write(&journal,format!("{record}\n")).unwrap();
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::Ready);
    let mut bad=record;bad["state"]["retained"]=999.into();fs::write(&journal,format!("{bad}\n")).unwrap();
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,history::RecoveryStatus::OutcomeUnknown);
}

#[test]
fn production_large_copy_streams_above_undo_byte_budget_and_resumes() {
    let mut f = Fixture::new(); let source = f.root.join("src/large.bin");
    let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&source).unwrap();
    file.set_len(257 * 1024 * 1024 + 19).unwrap(); file.write_all(b"bounded streaming fixture").unwrap(); file.sync_all().unwrap(); drop(file);
    let before = digest(&source); let target = f.root.join("dst");
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    let mut max_progress = 0; let mut total = 0;
    let report = f.c().run(&r, &Cancel::default(), |p| { max_progress = max_progress.max(p.completed_bytes); total = total.max(p.total_bytes); }, |_| ConflictChoice::Cancel);
    complete(&report); assert_eq!(digest(&source), before); assert_eq!(digest(&target.join("large.bin")), before);
    assert_eq!(max_progress, fs::metadata(&source).unwrap().len()); assert_eq!(max_progress, total);
    assert!(f.c().retained > RETAIN_LIMIT); assert!(f.c().history_snapshot().can_undo);
    let journal = f.c().journal_path.clone(); f.coordinator = None;
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status, history::RecoveryStatus::Ready);
    assert!(Coordinator::resume(vec![f.root.clone()], &journal).is_err());
    f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    assert!(f.c().history_snapshot().can_undo);
}

#[test]
fn production_active_history_retires_and_continues_without_deleting_files() {
    let mut f = Fixture::new(); let target = f.root.join("dst"); let mut first = None;
    for i in 0..36 {
        let r = f.request(FileCommand::Create { name: format!("item-{i}.txt"), directory: false }, &[], &target);
        if first.is_none() { first = Some(r.clone()); } complete(&f.run(&r));
    }
    assert_eq!(f.c().undo_depth(), 32); assert_eq!(f.c().archived_transactions, 4);
    for i in 0..36 { assert!(target.join(format!("item-{i}.txt")).is_file()); }
    let archived = fs::read_dir(&f.root).unwrap().filter_map(Result::ok).map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with("-retired.jsonl")).collect::<Vec<_>>();
    assert_eq!(archived.len(), 4);
    for path in archived { assert_eq!(Coordinator::review_journal(&path).unwrap().status, history::RecoveryStatus::Legacy); assert!(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &path).is_err()); }
    let before = f.c().archived_transactions;
    assert!(matches!(f.run(&first.unwrap()).items[0].state, ItemState::Failed(_)));
    assert_eq!(f.c().archived_transactions, before);
    complete(&f.history(FileCommand::Undo)); assert!(!target.join("item-35.txt").exists());
    complete(&f.history(FileCommand::Redo)); assert!(target.join("item-35.txt").exists());
}

#[test]
fn production_configured_history_limit_archives_with_mandatory_notice() {
    let mut f = Fixture::new(); let target = f.root.join("dst");
    let mut prefs = Preferences::default(); prefs.operations.history_limit = 1; prefs.operations.notify = false;
    for i in 0..3 {
        let r = f.request(FileCommand::Create { name: format!("limited-{i}.txt"), directory: false }, &[], &target);
        let o = f.c().run_with_preferences(&r, &prefs, None, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
        complete(&o.report); assert_eq!(o.history.undo.len(), 1);
        if i > 0 { assert!(!o.effects.attention.is_empty()); }
    }
    assert_eq!(fs::read_dir(&target).unwrap().count(), 3);
}

#[test]
fn production_low_space_refuses_before_conflict_or_replacement() {
    let mut f = Fixture::new(); let source = f.root.join("src/a.txt"); let target = f.root.join("dst");
    fs::write(&source, b"new bytes").unwrap(); fs::write(target.join("a.txt"), b"old bytes").unwrap();
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    f.c().available_space = Some(0); let mut asked = 0;
    let report = f.c().run(&r, &Cancel::default(), |_| {}, |_| { asked += 1; ConflictChoice::Replace });
    assert!(matches!(&report.items[0].state, ItemState::Failed(e) if e.contains("Insufficient destination space")));
    assert_eq!(asked, 0); assert_eq!(fs::read(&source).unwrap(), b"new bytes"); assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"old bytes");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
}

#[test]
fn production_stream_cancel_removes_only_owned_stage_and_retains_source() {
    let mut f = Fixture::new(); let source = f.root.join("src/cancel.bin"); let target = f.root.join("dst");
    fs::write(&source, vec![51; 2 * 1024 * 1024]).unwrap(); let before = digest(&source);
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    let cancel = Cancel::default(); let signal = cancel.clone();
    let report = f.c().run(&r, &cancel, |p| { if p.completed_bytes >= 512 * 1024 { signal.cancel(); } }, |_| ConflictChoice::Cancel);
    assert!(matches!(report.items[0].state, ItemState::Cancelled)); assert_eq!(digest(&source), before);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0); assert!(!f.c().uncertain);
}

#[test]
#[ignore = "Requires FM_OPERATION_CROSS_FIXTURES on another fixed NTFS volume"]
fn production_cross_volume_move_verifies_before_recycle_and_can_undo() {
    let mut f=Fixture::new();let source=f.cross_source();let before=digest(&source);let target=f.root.join("dst");
    let mut r=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()],&target);
    r.captured.kind=OperationKind::Move;
    let original=r.captured.sources[0].clone();
    let report=f.c().run(&r,&Cancel::default(),|progress| {
        if progress.phase=="verified publication" {
            assert_eq!(digest(&source),before);
            assert_eq!(digest(&target.join("cross.bin")),before);
        }
    },|_|panic!("no conflict"));
    assert!(matches!(report.items[0].state,ItemState::Complete),"{report:?}");
    assert!(report.items[0].source_removed && !source.exists());
    assert!(f.c().history_snapshot().completed_move.unwrap().matches(&r.captured,&report));
    let undo=f.history(FileCommand::Undo);
    assert!(undo.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{undo:?}");
    assert_eq!(platform::locate(&source).unwrap(),original);
    assert_eq!(digest(&source),before);
    assert!(!target.join("cross.bin").exists());
}

#[test]
#[ignore = "Requires FM_OPERATION_CROSS_FIXTURES on another fixed NTFS volume"]
fn production_cross_volume_cancel_before_publication() {
    let mut f=Fixture::new();let source=f.cross_source();let before=digest(&source);let target=f.root.join("dst");
    let r=f.request(FileCommand::Transfer(OperationKind::Move),&[source.clone()],&target);let original=r.captured.sources[0].clone();
    let cancel=Cancel::default();
    let report=f.c().run(&r,&cancel,|p|if p.phase=="copy"{cancel.cancel()},|_|panic!("no conflict"));
    assert!(matches!(report.items[0].state,ItemState::Cancelled),"{report:?}");
    assert_eq!(platform::locate(&source).unwrap(),original);assert_eq!(digest(&source),before);
    assert_eq!(fs::read_dir(&target).unwrap().count(),0);
}

#[test]
fn production_partial_conflict_cancel_keeps_completed_receipt_and_old_target() {
    let mut f = Fixture::new(); let a = f.root.join("src/a.txt"); let b = f.root.join("src/b.txt"); let target = f.root.join("dst");
    fs::write(&a,b"first").unwrap(); fs::write(&b,b"second").unwrap(); fs::write(target.join("b.txt"),b"old").unwrap();
    let r = f.request(FileCommand::Transfer(OperationKind::Copy), &[a.clone(),b.clone()], &target);
    let report = f.run(&r); assert!(matches!(report.items[0].state,ItemState::Complete)); assert!(matches!(report.items[1].state,ItemState::Cancelled));
    assert_eq!(fs::read(target.join("a.txt")).unwrap(),b"first"); assert_eq!(fs::read(target.join("b.txt")).unwrap(),b"old");
    complete(&f.history(FileCommand::Undo)); assert!(!target.join("a.txt").exists()); assert_eq!(fs::read(target.join("b.txt")).unwrap(),b"old"); assert!(a.exists() && b.exists());
}

#[test]
fn production_capture_identity_and_lifetime_are_not_unrestricted_authority() {
    let mut f=Fixture::new(); let source=f.root.join("src/a"); let target=f.root.join("dst"); fs::write(&source,b"owned").unwrap();
    let mut r=f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    r.captured.target.id.object+=1; assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(fs::read_dir(&target).unwrap().count(),0);
    let mut r=f.request(FileCommand::Transfer(OperationKind::Copy), &[source.clone()], &target);
    r.captured.sources[0].id.object+=1; assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(fs::read_dir(&target).unwrap().count(),0);
    assert!(f.c().capture.is_none()); assert!(f.c().target(&platform::locate(&target).unwrap()).is_err());
}

#[test]
fn production_capture_leases_block_parent_and_ancestor_rename_until_release() {
    let mut f=Fixture::new(); let source=f.root.join("src/a");fs::write(&source,b"leased source").unwrap();
    let target=f.root.join("dst");let r=f.request(FileCommand::Transfer(OperationKind::Copy),&[source.clone()],&target);
    f.c().authorize(&r,None).unwrap();
    assert!(fs::rename(&target,f.root.join("moved-dst")).is_err(),"target parent must be frozen");
    assert!(fs::rename(f.root.join("src"),f.root.join("moved-src")).is_err(),"source parent must be frozen");
    let ancestor=f.root.with_file_name(format!("leased-ancestor-{}",IDS.fetch_add(1,Ordering::Relaxed)));
    assert!(fs::rename(&f.root,&ancestor).is_err(),"ancestor must be frozen");
    f.c().capture=None;
    fs::rename(&target,f.root.join("moved-dst")).unwrap();fs::rename(f.root.join("moved-dst"),&target).unwrap();
    complete(&f.run(&r));assert_eq!(fs::read(target.join("a")).unwrap(),b"leased source");
}

#[test]
fn production_isolated_roots_still_reject_external_sources_and_keep_strict_limit() {
    let f=Fixture::new(); let outside=f.root.join("src/a"); fs::write(&outside,b"outside").unwrap(); let isolated=f.root.join("dst");
    let mut c=Coordinator::new(vec![isolated.clone()], &isolated.join("isolated.jsonl")).unwrap();
    let r=f.request(FileCommand::Transfer(OperationKind::Copy), &[outside.clone()], &isolated);
    assert!(matches!(c.run(&r,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel).items[0].state,ItemState::Failed(_)));
    assert_eq!(fs::read(outside).unwrap(),b"outside"); assert!(c.budget(RETAIN_LIMIT+1).is_err());
}

#[test]
fn production_retirement_keeps_recycle_object_and_unknown_blocks_new_writes() {
    let mut f=Fixture::new(); let source=f.root.join("src/recycled"); fs::write(&source,b"retained original").unwrap();
    let r=f.request(FileCommand::Recycle,&[source.clone()],&f.root.join("src")); complete(&f.run(&r));
    let saved=match &f.c().undo[0].inverse[0] { Inverse::Restore(s)=>s.clone(), _=>panic!() };
    for i in 0..32 { let r=f.request(FileCommand::Create{name:format!("next-{i}"),directory:false},&[],&f.root.join("dst"));complete(&f.run(&r)); }
    assert!(f.c().archived_transactions>0); platform::verify(&saved.shell.file).unwrap();
    mutations::restore_recycled(&saved.shell,&source,&Cancel::default()).unwrap(); assert_eq!(fs::read(&source).unwrap(),b"retained original");
    f.c().uncertain=true; let archived=f.c().archived_transactions;
    let r=f.request(FileCommand::Create{name:"must-not-exist".into(),directory:false},&[],&f.root.join("dst"));
    assert!(matches!(f.run(&r).items[0].state,ItemState::Failed(_))); assert_eq!(f.c().archived_transactions,archived); assert!(!f.root.join("dst/must-not-exist").exists());
}

#[test]
fn production_journal_rollover_seals_old_segment_and_latest_resumes() {
    let mut f=Fixture::new(); let r=f.request(FileCommand::Create{name:"before".into(),directory:false},&[],&f.root.join("dst")); complete(&f.run(&r));
    let old=f.c().journal_path.clone(); f.c().rotate_journal().unwrap(); let latest=f.c().journal_path.clone(); assert_ne!(old,latest);
    assert_eq!(Coordinator::review_journal(&old).unwrap().status,history::RecoveryStatus::Legacy);
    let r=f.request(FileCommand::Create{name:"after".into(),directory:false},&[],&f.root.join("dst")); complete(&f.run(&r)); f.coordinator=None;
    assert!(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&old).is_err());
    f.coordinator=Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&latest).unwrap()); assert_eq!(f.c().undo_depth(),2);
}

#[test]
#[ignore = "Creates 200,000 scratch files and uses the current user's Windows Recycle Bin"]
fn production_large_shell_recycle_restart_and_undo() {
    use std::time::Instant;
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let source = parent.join("测试-200k");
    fs::create_dir(&source).unwrap();
    eprintln!(
        "pid={} exe={} fixture={}",
        std::process::id(),
        std::env::current_exe().unwrap().display(),
        source.display()
    );
    let started = Instant::now();
    for i in 0..200_000u32 {
        fs::write(source.join(format!("{i:06}.dat")), i.to_le_bytes()).unwrap();
    }
    let nested = source.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("last.bin"), b"last").unwrap();
    fs::write(nested.join("last.bin:details"), b"stream").unwrap();
    let original = platform::locate(&source).unwrap();
    let request = f.request(FileCommand::Recycle, std::slice::from_ref(&source), &parent);
    eprintln!("created_ms={}", started.elapsed().as_millis());
    let before = Instant::now();
    // Direct NTFS recycling stays disabled to exercise the reported Shell fallback.
    let report = f.run(&request);
    complete(&report);
    assert!(report.items[0].source_removed && report.items[0].undoable && !source.exists());
    let journal = f.c().journal_path.clone();
    match f.c().undo.last().unwrap().inverse.as_slice() {
        [Inverse::Restore(saved)] => {
            assert_eq!(saved.shell.file.id, original.id);
            assert_eq!(tree_bytes(&saved.stamp), 800_010);
            assert_eq!(saved.stamp.len(), 1);
            eprintln!(
                "recycle_ms={} receipt_bytes={} journal_bytes={}",
                before.elapsed().as_millis(),
                metadata_bytes(&saved.stamp).unwrap() - 512,
                fs::metadata(&journal).unwrap().len()
            );
        }
        _ => panic!("missing Shell receipt"),
    }
    f.coordinator = None;
    f.coordinator =
        Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    let (checks, stats) = history_availability::ProbeCache::default().check(f.c().history_probe());
    assert_eq!(
        checks.transactions[0].state,
        history_availability::Availability::Available
    );
    assert_eq!(stats.hashed_bytes, 0);
    let before = Instant::now();
    complete(&f.history(FileCommand::Undo));
    eprintln!("restart_undo_ms={}", before.elapsed().as_millis());
    assert_eq!(platform::locate(&source).unwrap(), original);
    assert_eq!(fs::read_dir(&source).unwrap().count(), 200_001);
    assert_eq!(
        fs::read(nested.join("last.bin:details")).unwrap(),
        b"stream"
    );
    for i in 0..200_000u32 {
        assert_eq!(
            fs::read(source.join(format!("{i:06}.dat"))).unwrap(),
            i.to_le_bytes()
        );
    }
    eprintln!("verified_all_files=200000 nested=true ads=true");
}

#[test]
fn shell_summary_recycle_redo_refuses_changed_descendants() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let source = parent.join("folder");
    let child = source.join("nested");
    fs::create_dir_all(&child).unwrap();
    for n in 0..512 {
        fs::write(child.join(format!("{n}.txt")), b"item").unwrap();
    }
    let stream = child.join("511.txt:details");
    fs::write(&stream, b"old").unwrap();
    let request = f.request(FileCommand::Recycle, std::slice::from_ref(&source), &parent);
    complete(&f.run(&request));
    assert!(!source.exists());
    complete(&f.history(FileCommand::Undo));
    complete(&f.history(FileCommand::Redo));
    complete(&f.history(FileCommand::Undo));
    let path = child.join("511.txt");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&stream, b"new").unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    let report = f.history(FileCommand::Redo);
    assert!(matches!(report.items[0].state, ItemState::Failed(_)));
    assert_eq!(fs::read(stream).unwrap(), b"new");
    assert_eq!(fs::read_dir(child).unwrap().count(), 512);
}

#[test]
fn shell_summary_checks_last_file_identity_bytes_paths_and_cancel() {
    let f = Fixture::new();
    let folder = f.root.join("src");
    let child = folder.join("nested");
    fs::create_dir(&child).unwrap();
    for n in 0..512 {
        fs::write(folder.join(format!("{n}.txt")), b".").unwrap();
    }
    let path = child.join("last.bin");
    fs::write(&path, b"first").unwrap();
    let root = platform::locate(&folder).unwrap();
    let cancel = Cancel::default();
    let reader = tree_manifest::Reader::default();
    let stamp = reader.recycle(&root, &cancel, None).unwrap();
    assert!(tree_manifest::summarized(&stamp));
    assert_eq!(tree_bytes(&stamp), 517);
    assert!(verify_receipt(&root, &stamp, &cancel, None).unwrap());
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let set = |bytes| {
        fs::write(&path, bytes).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    };
    set(b"other");
    assert!(!verify_receipt(&root, &stamp, &cancel, None).unwrap());
    set(b"first");
    assert!(verify_receipt(&root, &stamp, &cancel, None).unwrap());
    let moved = child.join("Last-Renamed.bin");
    fs::rename(&path, &moved).unwrap();
    assert!(!verify_receipt(&root, &stamp, &cancel, None).unwrap());
    fs::rename(&moved, f.root.join("dst/old.bin")).unwrap();
    set(b"first");
    assert!(!verify_receipt(&root, &stamp, &cancel, None).unwrap());
    cancel.cancel();
    assert!(
        matches!(reader.recycle(&root, &cancel, None), Err(e) if e.kind() == io::ErrorKind::Interrupted)
    );
}

#[test]
fn shell_summary_intent_write_failure_keeps_the_whole_folder() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let folder = parent.join("many");
    fs::create_dir(&folder).unwrap();
    for n in 0..512 {
        fs::write(folder.join(format!("{n}.txt")), b"intact").unwrap();
    }
    let request = f.request(FileCommand::Recycle, std::slice::from_ref(&folder), &parent);
    f.c().recovery_store_probe = Some(Box::new(|path, version| {
        if version == 0 {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"occupied intent path").unwrap();
        }
    }));
    let report = f.run(&request);
    assert!(
        report
            .items
            .iter()
            .all(|i| !matches!(i.state, ItemState::Complete))
    );
    assert!(f.c().uncertain);
    assert!(
        f.c()
            .history_snapshot()
            .shell_recovery
            .iter()
            .all(|v| v.observed.is_none())
    );
    assert_eq!(
        platform::locate(&folder).unwrap(),
        request.captured.sources[0]
    );
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 512);
    assert_eq!(fs::read(folder.join("511.txt")).unwrap(), b"intact");
}

#[path = "recycle_access_tests.rs"]
mod recycle_access_tests;

#[path = "recycle_link_tests.rs"]
mod recycle_link_tests;
