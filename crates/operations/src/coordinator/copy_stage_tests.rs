use super::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("fm-parallel-stage-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.0.canonicalize().ok().as_ref() == Some(&self.0) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn staged_folder_publication_recovers_after_a_delete_sharing_conflict() {
    let fixture = Fixture::new();
    let stage = fixture.0.join(".filesmate-stage-sharing");
    let destination = fixture.0.join("Folder (2)");
    fs::create_dir(&stage).unwrap();
    fs::write(stage.join("item.txt"), b"staged content").unwrap();
    let staged = platform::locate(&stage).unwrap();
    let mut lock = Some(
        fs::OpenOptions::new()
            .read(true)
            .share_mode(3) // Share reads and writes, deny delete/rename.
            .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
            .open(&stage)
            .unwrap(),
    );

    publish_staged_copy(&stage, &destination, &Cancel::default(), || {
        drop(lock.take().expect("sharing conflict retried"));
        assert!(!destination.exists());
        platform::verify(&staged)
    })
    .unwrap();

    assert!(lock.is_none());
    assert!(!stage.exists());
    assert_eq!(platform::locate(&destination).unwrap().id, staged.id);
    assert_eq!(fs::read(destination.join("item.txt")).unwrap(), b"staged content");
}

#[test]
fn parallel_stage_waits_for_writers_at_a_checkpoint_and_preserves_streams() {
    let fixture = Fixture::new();
    let root = &fixture.0;
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    for folder in ["pictures", "documents"] {
        let path = source.join(folder);
        fs::create_dir(&path).unwrap();
        for index in 0..40 {
            fs::write(path.join(format!("{index:02}.txt")), vec![index; 4096]).unwrap();
        }
    }
    fs::write(
        source.join("pictures/00.txt:owned-stream"),
        b"NTFS data stream",
    )
    .unwrap();
    let original = platform::locate(&source).unwrap();
    let entries = manifest(&original, &Cancel::default()).unwrap();
    let leaves: Vec<_> = entries.iter().filter(|entry| !entry.directory).collect();
    let engine = Coordinator::new(vec![root.clone()], &root.join("journal/owned.jsonl")).unwrap();

    for interrupt in [true, false] {
        let target = root.join(if interrupt {
            ".filesmate-stage-cancel"
        } else {
            ".filesmate-stage-copy"
        });
        let cancel = Cancel::default();
        let stage = Stage {
            cross: None,
            source: &source,
            target: &target,
            cancel: &cancel,
        };
        let mut owned = None;
        let mut observed = false;
        let copied_entries = || {
            ["pictures", "documents"]
                .iter()
                .map(|dir| fs::read_dir(target.join(dir)).unwrap().count())
                .sum::<usize>()
        };
        let mut report = |progress: OperationProgress| {
            if !observed && progress.completed_bytes > 0 {
                observed = true;
                let count = copied_entries();
                assert_eq!(count, MAX_WORKERS * FILES_PER_WORKER);
                thread::sleep(Duration::from_millis(20));
                assert_eq!(
                    count,
                    copied_entries(),
                    "while pause is acknowledged no worker may create files"
                );
                if interrupt {
                    cancel.cancel();
                }
            }
        };
        let mut progress = CopyProgress {
            operation: 1,
            total: tree_bytes(&entries),
            copied: 0,
            published: None,
            report: &mut report,
        };
        stage
            .prepare_directories(&entries, &mut owned, &mut progress)
            .unwrap();
        let result = stage.parallel_files(&leaves, MAX_WORKERS, &mut progress);
        let owned = owned.unwrap();
        if interrupt {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            assert_eq!(copied_entries(), MAX_WORKERS * FILES_PER_WORKER);
        } else {
            result.unwrap();
            assert_eq!(progress.copied, tree_bytes(&entries));
            let staged = manifest(&owned, &Cancel::default()).unwrap();
            assert!(same_tree(&entries, &staged, false));
        }
        assert!(observed);
        engine.cleanup_stage(&owned).unwrap();
        assert!(!target.exists());
    }
    assert!(same_tree(
        &entries,
        &manifest(&original, &Cancel::default()).unwrap(),
        true
    ));
}
