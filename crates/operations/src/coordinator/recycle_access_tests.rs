//! Reproduce the Windows Shell denial with our own NTFS fixtures, without UAC.
use super::*;
use std::os::windows::process::CommandExt;

struct DenyDelete(Vec<PathBuf>);

impl DenyDelete {
    fn apply(path: &Path, args: &[&str]) {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let output = std::process::Command::new(system.join("System32/icacls.exe"))
            .arg(path).args(args)
            .creation_flags(0x08000000)
            .output().unwrap();
        assert!(output.status.success(), "icacls: {output:?}");
    }

    fn new(parent: &Path, paths: &[PathBuf]) -> Self {
        let mut guard = Self(Vec::new());
        // Deny DELETE_CHILD on our test folder as well as DELETE on each file.
        // No inherited flags, no volume-root ACL changes, no system files.
        Self::apply(parent, &["/deny", "*S-1-1-0:(DC)"]);
        guard.0.push(parent.to_owned());
        for path in paths {
            assert_eq!(path.parent(), Some(parent));
            Self::apply(path, &["/deny", "*S-1-1-0:(DE)"]);
            guard.0.push(path.clone());
        }
        guard
    }
}

impl Drop for DenyDelete {
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            if path.exists() {
                Self::apply(path, &["/remove:d", "*S-1-1-0"]);
            }
        }
    }
}

// A reader such as a game or an indexer can deny FILE_SHARE_DELETE while
// another file in the same folder is being received. No administrator token.
#[test]
#[ignore = "Windows NTFS integration, uses only fixture files and the current user's Recycle Bin"]
fn recycle_access_denied_by_sharing_does_not_pause_writes_or_replay_on_unlock() {
    use std::{io::Write, os::windows::fs::OpenOptionsExt};
    for (size, direct) in [(37, false), (27_300_000, true)] {
        let mut f = Fixture::new();
        f.c().direct_recycle_test_enabled = direct;
        let parent = f.root.join("src");
        let source = parent.join("mod-old.jar");
        let incoming = parent.join("mod-new.jar");
        fs::write(&source, vec![0x51u8; size]).unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(3).open(&source).unwrap();
        let mut receive = fs::File::create_new(&incoming).unwrap();
        receive.write_all(b"part one").unwrap();
        let request = f.request(FileCommand::Recycle, std::slice::from_ref(&source), &parent);
        let report = f.run(&request);
        let item = &report.items[0];
        eprintln!("sharing conflict ({size} bytes): {:?}, Shell: {:?}, paused: {}",
            item.state, f.c().recovery.last().and_then(|e| e.view.aggregate_failure.clone()),
            f.c().history_snapshot().outcome_unknown);
        assert_eq!(platform::locate(&source).unwrap(), request.captured.sources[0]);
        assert!(!f.c().history_snapshot().outcome_unknown);
        assert!(matches!(&item.state, ItemState::Failed(reason) if reason == mutations::RECYCLE_IN_USE));
        assert!(!item.source_removed && !item.undoable && item.destination.is_none());
        assert!(!permission_history::denied(item, &report.command));
        assert!(f.c().recovery.iter().all(|entry| !entry.view.frozen));
        let next = f.request(FileCommand::Create { name: "still-writable".into(), directory: false }, &[], &parent);
        complete(&f.run(&next));
        receive.write_all(b" and two").unwrap();
        drop(receive);
        drop(lock);
        f.coordinator = None;
        f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &f.root.join("history.jsonl")).unwrap());
        assert!(!f.c().history_snapshot().outcome_unknown);
        assert_eq!(platform::locate(&source).unwrap(), request.captured.sources[0]);
        assert_eq!(fs::read(&source).unwrap(), vec![0x51u8; size]);
        let retry = f.request(FileCommand::Recycle, std::slice::from_ref(&source), &parent);
        complete(&f.run(&retry));
        assert!(!source.exists());
        complete(&f.history(FileCommand::Undo));
        assert_eq!(platform::locate(&source).unwrap(), request.captured.sources[0]);
        assert_eq!(fs::read(&incoming).unwrap(), b"part one and two");
    }
}

#[test]
#[ignore = "Windows NTFS integration using only test files and the current user's Recycle Bin"]
fn recycle_access_denied_by_sharing_preserves_the_locked_items_only() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut f = Fixture::new();
    f.c().direct_recycle_test_enabled = true;
    let parent = f.root.join("src");
    let paths = ["locked.jar", "ordinary.jar", "exclusive.jar"].map(|name| parent.join(name));
    for path in &paths {
        fs::write(path, b"original").unwrap();
    }
    let request = f.request(FileCommand::Recycle, &paths, &parent);
    let _reader = fs::OpenOptions::new().read(true).share_mode(3).open(&paths[0]).unwrap();
    let _writer = fs::OpenOptions::new().write(true).share_mode(0).open(&paths[2]).unwrap();
    let report = f.run(&request);
    eprintln!("mixed recycle: {:?}", report.items);
    for index in [0, 2] {
        let item = &report.items[index];
        assert!(matches!(&item.state, ItemState::Failed(e) if e == mutations::RECYCLE_IN_USE));
        assert!(!item.source_removed && !item.undoable && !permission_history::denied(item, &report.command));
        assert_eq!(platform::locate(&paths[index]).unwrap(), request.captured.sources[index]);
    }
    assert!(matches!(report.items[1].state, ItemState::Complete));
    assert!(report.items[1].source_removed && report.items[1].undoable && !paths[1].exists());
    assert!(!f.c().history_snapshot().outcome_unknown);
    complete(&f.history(FileCommand::Undo));
    assert_eq!(platform::locate(&paths[1]).unwrap(), request.captured.sources[1]);
    assert_eq!(fs::read(&paths[1]).unwrap(), b"original");
}

#[test]
#[ignore = "Windows NTFS integration, requires icacls and a current-user Recycle Bin"]
fn recycle_access_denied_three_files_retained_without_pausing_writes() {
    let mut f = Fixture::new();
    f.c().direct_recycle_test_enabled = true;
    let parent = f.root.join("src");
    let paths: Vec<_> = (0..3).map(|n| parent.join(format!("sample-{n}.exe"))).collect();
    for (i, path) in paths.iter().enumerate() {
        // Include one pinned file as well as two ordinary small files.
        fs::write(path, vec![i as u8; if i == 1 { 4 * 1024 * 1024 } else { 29 }]).unwrap();
    }
    let guard = DenyDelete::new(&parent, &paths);
    let request = f.request(FileCommand::Recycle, &paths, &parent);
    let report = f.run(&request);
    eprintln!("recycle: {:?}", report.items.iter().map(|r| &r.state).collect::<Vec<_>>());
    for entry in &f.c().recovery {
        eprintln!("observation: {:?} {}", entry.view.aggregate_failure, entry.view.phase);
    }
    assert_eq!(report.items.len(), 3);
    for (i, receipt) in report.items.iter().enumerate() {
        assert_eq!(receipt.source.as_ref(), Some(&request.captured.sources[i]));
        assert_eq!(platform::locate(&paths[i]).unwrap(), request.captured.sources[i]);
        assert_eq!(fs::read(&paths[i]).unwrap(), vec![i as u8; if i == 1 { 4 * 1024 * 1024 } else { 29 }]);
        assert!(!receipt.source_removed && receipt.destination.is_none() && !receipt.undoable);
        assert!(matches!(&receipt.state, ItemState::Failed(e) if e == mutations::RECYCLE_ACCESS_DENIED),
            "{receipt:?}");
    }
    assert!(!f.c().history_snapshot().outcome_unknown);
    assert_eq!(f.c().recovery.len(), 3);
    assert!(f.c().recovery.iter().all(|entry| !entry.view.frozen
        && entry.view.aggregate_failure.is_some() && entry.view.resolved.is_none()));
    drop(guard);
    let journal = f.root.join("history.jsonl");
    f.coordinator = None;
    f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    assert!(!f.c().history_snapshot().outcome_unknown);
    let next = f.request(FileCommand::Create { name: "after-denial.txt".into(), directory: false }, &[], &parent);
    complete(&f.run(&next));
    assert!(parent.join("after-denial.txt").exists());
}

#[test]
#[ignore = "Windows NTFS integration, requires icacls and a current-user Recycle Bin"]
fn recycle_access_denied_mixed_batch_keeps_completed_item_undoable() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let paths = [parent.join("protected.txt"), parent.join("ordinary.txt")];
    for path in &paths {
        fs::write(path, b"owned").unwrap();
    }
    let guard = DenyDelete::new(&parent, &paths[..1]);
    let request = f.request(FileCommand::Recycle, &paths, &parent);
    let report = f.run(&request);
    assert!(matches!(&report.items[0].state, ItemState::Failed(e) if e == mutations::RECYCLE_ACCESS_DENIED));
    assert!(matches!(report.items[1].state, ItemState::Complete), "{report:?}");
    assert!(report.items[1].source_removed && report.items[1].undoable);
    assert!(paths[0].exists() && !paths[1].exists());
    assert!(!f.c().history_snapshot().outcome_unknown);
    drop(guard);
    complete(&f.history(FileCommand::Undo));
    for (path, expected) in paths.iter().zip(request.captured.sources) {
        assert_eq!(platform::locate(path).unwrap(), expected);
        assert_eq!(fs::read(path).unwrap(), b"owned");
    }
}

#[test]
#[ignore = "Windows NTFS integration, applies delete restrictions only to synthetic test files"]
fn permission_retry_permanent_delete_requires_approval_and_never_reruns_completed_files() {
    use platform::elevation::{ElevatedOp, dispatch_authorized};
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let paths = [parent.join("blocked.txt"), parent.join("normal.txt")];
    for path in &paths { fs::write(path, b"test only").unwrap(); }
    let guard = DenyDelete::new(&parent, &paths[..1]);
    let request = f.request(FileCommand::DeletePermanent, &paths, &parent);
    let prefs = Preferences::default();
    let approval = prefs.deletion_prompt(&request).unwrap().unwrap().confirm();
    let out = f.c().run_with_preferences(&request, &prefs, Some(&approval), &Cancel::default(), |_| {}, |_| panic!());
    eprintln!("permanent: {:?}", out.report.items);
    assert!(matches!(&out.report.items[0].state, ItemState::Failed(e) if e == mutations::FILE_ACCESS_DENIED));
    assert!(matches!(out.report.items[1].state, ItemState::Complete));
    assert!(!out.history.outcome_unknown && !out.report.items[0].source_removed);
    assert_eq!(fs::read(&paths[0]).unwrap(), b"test only");
    assert!(!paths[1].exists());
    drop(guard);
    fs::write(&paths[1], b"another file").unwrap();
    let batch = ElevatedOp::DeletePermanent { sources: vec![request.captured.sources[0].clone()] };
    let receipt = dispatch_authorized(&batch, run_permission_transfer);
    assert_eq!(receipt.succeeded, 1, "{receipt:?}");
    let update = permission_history::PermissionUpdate::resolve(request.captured.id,&batch,
        &mut Ok(receipt),std::time::SystemTime::now()).unwrap();
    f.c().record_permission_update(&update).unwrap();
    let view = f.c().history_snapshot();
    assert!(view.recent.last().unwrap().report.items.iter().all(|r| matches!(r.state, ItemState::Complete) && r.source_removed && !r.undoable));
    assert!(!paths[0].exists());
    assert_eq!(fs::read(&paths[1]).unwrap(), b"another file");
}

#[test]
#[ignore = "Windows NTFS integration, applies write restrictions only to the synthetic target"]
fn permission_retry_copy_and_move_denied_then_continue_a_whole_batch() {
    use platform::elevation::{ElevatedOp, dispatch_authorized};
    for kind in [OperationKind::Copy, OperationKind::Move] {
        let mut f = Fixture::new();
        let dst = f.root.join("dst");
        let files: Vec<_> = (0..3).map(|i| f.root.join(format!("src/item{i}"))).collect();
        for path in &files { fs::write(path, b"sample").unwrap(); }
        DenyDelete::apply(&dst, &["/deny", "*S-1-1-0:(WD,AD)"]);
        let guard = DenyDelete(vec![dst.clone()]);
        let req = f.request(FileCommand::Transfer(kind), &files, &dst);
        let report = f.run(&req);
        eprintln!("{kind:?} denied: {:?}", report.items);
        assert_eq!(report.items.len(), 3);
        for receipt in &report.items {
            assert!(matches!(&receipt.state, ItemState::Failed(e) if e == mutations::FILE_ACCESS_DENIED));
            assert!(!receipt.source_removed && !receipt.undoable && receipt.destination.is_none());
        }
        assert!(!f.c().history_snapshot().outcome_unknown);
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 0);
        drop(guard);
        let sources = req.captured.sources;
        let target_dir = req.captured.target;
        let op = match kind {
            OperationKind::Copy => ElevatedOp::Copy { sources, target_dir },
            OperationKind::Move => ElevatedOp::Move { sources, target_dir },
        };
        let completed = dispatch_authorized(&op, run_permission_transfer);
        assert_eq!(completed.succeeded, 3, "{completed:?}");
        let update = permission_history::PermissionUpdate::resolve(report.operation,&op,
            &mut Ok(completed),std::time::SystemTime::now()).unwrap();
        f.c().record_permission_update(&update).unwrap();
        let view = f.c().history_snapshot();
        assert!(view.recent.last().unwrap().report.items.iter().all(|r| matches!(r.state, ItemState::Complete)
            && r.source_removed == (kind == OperationKind::Move) && !r.undoable));
        for path in &files {
            assert_eq!(path.exists(), kind == OperationKind::Copy);
            assert_eq!(fs::read(dst.join(path.file_name().unwrap())).unwrap(), b"sample");
        }
    }
}

// Reproduce denied -> authorized -> receipt unreadable with three real files.
// Drop the test-only denial to exercise the destructive step without UAC.
#[test]
#[ignore = "Windows NTFS, uses icacls and the current user's Shell Recycle Bin"]
fn permission_retry_missing_receipt_reconciles_three_recycled_files_on_restart() {
    use platform::elevation::ElevatedOp;
    use permission_history::PermissionUpdate;
    let mut f = Fixture::new();
    let dir = f.root.join("src");
    let paths = ["portable.zip","setup.exe","setup-network.exe"].map(|name| dir.join(name));
    for path in &paths { fs::write(path, b"isolated receipt").unwrap(); }
    let guard = DenyDelete::new(&dir, &paths);
    let req = f.request(FileCommand::Recycle,&paths,&dir);
    let report = f.run(&req);
    assert_eq!(report.items.len(),3);
    assert!(report.items.iter().all(|r| permission_history::denied(r,&report.command)));
    let mut view = f.c().history_snapshot();
    let op = ElevatedOp::Recycle { sources: req.captured.sources.clone() };
    drop(guard);
    let start = std::time::SystemTime::now();
    let mut recycled = Vec::new();
    for src in &req.captured.sources {
        recycled.push(mutations::recycle(src,&Cancel::default()).unwrap());
    }
    let mut lost = Err("receipt unavailable".to_string());
    let update = PermissionUpdate::resolve(report.operation,&op,&mut lost,start).unwrap();
    if lost.as_ref().map(|out| out.succeeded).ok() != Some(3) {
        // Restrict diagnostic output to these fixtures. Never print unrelated bin entries.
        use fm_recycle_bin::{Provider, WindowsProvider};
        let mut seen = 0usize;
        let mut matched = 0usize;
        let tick = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()/100+116_444_736_000_000_000;
        eprintln!("receipt check window {}..{}, paths absent: {:?}",tick(start),tick(std::time::SystemTime::now()),paths.each_ref().map(|p| !p.exists()));
        let queried=WindowsProvider::new().and_then(|mut bin| bin.enumerate(&Cancel::default(),&mut |entry| {
            seen+=1;
            if let Some(index)=req.captured.sources.iter().position(|src|
                entry.identity.as_ref().is_some_and(|id|id.file_id==src.id)
                || entry.original_path.as_ref()==Some(&src.path)) {
                matched+=1;
                let src=&req.captured.sources[index];
                if let Some(id) = entry.identity.as_ref().filter(|id|id.file_id==src.id) {
                    eprintln!("fixture {index} leaf={:?} parse_ext={:?}",id.original_path.file_name(),
                        std::path::Path::new(&String::from_utf16_lossy(&id.parsing_name)).extension());
                }
                eprintln!("fixture {index} identity={:?} name_ok={} parent_ok={} deleted={:?} metadata_errors={}",
                    entry.identity.as_ref().map(|id|id.file_id==src.id),
                    entry.original_path.as_ref().and_then(|p|p.file_name())==src.path.file_name(),
                    entry.original_path.as_ref().and_then(|p|p.parent())==src.path.parent(),
                    entry.deleted_filetime,entry.errors.len());
            }
            seen<10000
        }));
        eprintln!("Shell enumeration result: {queried:?} count={seen} matched={matched}");
    }
    // Restore every owned object before making assertions about reconciliation.
    for (item,source) in recycled.iter().zip(&req.captured.sources) {
        let restored = mutations::restore_recycled(item,&source.path,&Cancel::default()).unwrap();
        assert_eq!(restored.id,source.id);
    }
    assert_eq!(lost.unwrap().succeeded,3);
    assert!(update.update_view(&mut view));
    assert!(!update.update_view(&mut view));
    f.c().record_permission_update(&update).unwrap();
    assert!(f.c().record_permission_update(&update).is_err());
    let journal = f.root.join("history.jsonl");
    f.coordinator = None;
    f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured,&journal).unwrap());
    for snapshot in [view, f.c().history_snapshot()] {
        assert_eq!(snapshot.recent.len(),1);
        assert_eq!(snapshot.recent[0].report.operation,report.operation);
        assert_eq!(snapshot.recent[0].report.items.len(),3);
        assert!(snapshot.recent[0].report.items.iter().all(|r|
            matches!(r.state,ItemState::Complete) && r.source_removed && !r.undoable));
        assert!(!snapshot.can_undo && !snapshot.outcome_unknown);
    }
}

#[test]
#[ignore = "Windows NTFS, uses icacls only in the fixture"]
fn permission_retry_replaced_missing_and_retained_items_are_distinct() {
    use permission_history::PermissionUpdate;
    use platform::elevation::ElevatedOp;
    let mut f = Fixture::new();
    let dir = f.root.join("src");
    let paths = ["retained.txt","missing.txt","replaced.txt"].map(|name| dir.join(name));
    for path in &paths { fs::write(path,b"fixture").unwrap(); }
    let guard = DenyDelete::new(&dir,&paths);
    let req = f.request(FileCommand::Recycle,&paths,&dir);
    let report = f.run(&req);
    drop(guard);
    let start = std::time::SystemTime::now();
    fs::rename(&paths[1],dir.join("moved.txt")).unwrap();
    fs::rename(&paths[2],dir.join("original.txt")).unwrap();
    fs::write(&paths[2],b"different file").unwrap();
    let op = ElevatedOp::Recycle {sources:req.captured.sources};
    let mut result = Err("lost".into());
    let update = PermissionUpdate::resolve(report.operation,&op,&mut result,start).unwrap();
    assert_eq!(result.unwrap().succeeded,0);
    assert!(update.has_unconfirmed());
    f.c().record_permission_update(&update).unwrap();
    let history = f.c().history_snapshot();
    let items = &history.recent[0].report.items;
    assert!(matches!(&items[0].state,ItemState::Failed(msg) if msg == permission_history::RETRY_RETAINED));
    assert!(items[1..].iter().all(|r|matches!(r.state, ItemState::OutcomeUnknown(_)) && !r.undoable));
    assert!(!history.outcome_unknown);
    assert_eq!(fs::read(&paths[2]).unwrap(),b"different file");
}
