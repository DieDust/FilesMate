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
