use fm_contracts::*;
pub mod batch;
#[cfg(all(test, windows))]
mod batch_tests;
pub mod coordinator;
pub mod new_file_templates;
pub mod preferences;
pub mod copy_control;
#[cfg(all(test, windows))]
mod coordinator_tests;
use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static TEMP: AtomicU64 = AtomicU64::new(1);
fn sample_path(path: &Path, roots: &[PathBuf]) -> io::Result<PathBuf> {
    let p = fs::canonicalize(path)?;
    if roots.is_empty() || roots.len() > 2 {
        return Err(io::Error::other(
            "one or two explicit sample roots required",
        ));
    }
    for root in roots {
        if p.starts_with(fs::canonicalize(root)?) {
            return Ok(p);
        }
    }
    Err(io::Error::other(
        "first node writes only within dedicated samples",
    ))
}
pub fn execute(
    intent: &OperationIntent,
    root: &Path,
    cancel: &Cancel,
    progress: impl FnMut(OperationProgress),
) -> Vec<OperationResult> {
    execute_in_samples(intent, &[root.to_path_buf()], cancel, progress)
}
/// The optional second root is an explicit development sample on another volume.
/// Default callers still authorize one sample root; no drive-wide fallback exists.
pub fn execute_in_samples(
    intent: &OperationIntent,
    roots: &[PathBuf],
    cancel: &Cancel,
    mut progress: impl FnMut(OperationProgress),
) -> Vec<OperationResult> {
    let mut results = vec![];
    for source in &intent.sources {
        if cancel.is_cancelled() {
            results.push(OperationResult::Cancelled);
            break;
        }
        results.push(one(intent, source, roots, cancel, &mut progress));
    }
    results
}
fn one(
    intent: &OperationIntent,
    source: &LocatedFile,
    roots: &[PathBuf],
    cancel: &Cancel,
    progress: &mut impl FnMut(OperationProgress),
) -> OperationResult {
    let mut published = None;
    let mut stage_path = None;
    let result = (|| -> io::Result<OperationResult> {
        sample_path(&source.path, roots)?;
        sample_path(&intent.target.path, roots)?;
        let directory_lease = fm_platform_windows::directory_lease(&intent.target.path)?;
        if fm_platform_windows::identity(&directory_lease)? != intent.target.id {
            return Err(io::Error::other(
                "target identity changed; command rejected",
            ));
        }
        if !fs::symlink_metadata(&intent.target.path)?.is_dir() {
            return Err(io::Error::other("target must be a real directory"));
        }
        let metadata = fs::symlink_metadata(&source.path)?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(io::Error::other("first node supports regular files only"));
        }
        let mut input =
            fm_platform_windows::source_lease(&source.path, intent.kind == OperationKind::Move)?;
        if fm_platform_windows::identity(&input)? != source.id {
            return Err(io::Error::other(
                "source identity changed; command rejected",
            ));
        }
        let target = intent.target.path.join(
            source
                .path
                .file_name()
                .ok_or_else(|| io::Error::other("source name missing"))?,
        );
        if target.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "target conflict; no overwrite",
            ));
        }
        let temp = intent.target.path.join(format!(
            ".filesmate-stage-{}-{}-{}",
            std::process::id(),
            intent.id,
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let mut output = fm_platform_windows::staging(&temp)?;
        stage_path = Some(temp.clone());
        let mut buffer = vec![0; 128 * 1024];
        let mut copied = 0;
        loop {
            if cancel.is_cancelled() {
                return Ok(OperationResult::Cancelled);
            }
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
            copied += count as u64;
            progress(OperationProgress {
                operation: intent.id,
                detail: Some(OperationProgressDetail::Bytes { completed: copied, total: Some(metadata.len()) }),
                completed_bytes: copied,
                total_bytes: metadata.len(),
                phase: "复制".into(),
            });
        }
        output.sync_all()?;
        input.seek(SeekFrom::Start(0))?;
        output.seek(SeekFrom::Start(0))?;
        let mut check = vec![0; buffer.len()];
        loop {
            if cancel.is_cancelled() {
                return Ok(OperationResult::Cancelled);
            }
            let n = input.read(&mut buffer)?;
            let m = output.read(&mut check)?;
            if n != m || buffer[..n] != check[..m] {
                return Err(io::Error::other(
                    "copy verification failed; source retained",
                ));
            }
            if n == 0 {
                break;
            }
        }
        if copied != input.metadata()?.len() {
            return Err(io::Error::other("source size changed; source retained"));
        }
        fm_platform_windows::verify(&intent.target)?;
        fm_platform_windows::publish_no_replace(&temp, &target)?;
        published = Some(target.clone());
        stage_path = None;
        if cancel.is_cancelled() {
            return Ok(OperationResult::Failed {
                message: "cancelled after verified publication; source retained".into(),
                published: Some(target),
                source_retained: true,
            });
        }
        let moved = intent.kind == OperationKind::Move;
        if moved {
            if let Err(e) = fm_platform_windows::delete_leased(&input) {
                return Ok(OperationResult::OutcomeUnknown {
                    message: format!(
                        "verified copy at {}; source deletion returned {e}; do not retry automatically",
                        target.display()
                    ),
                });
            }
            drop(input);
        }
        Ok(OperationResult::Complete {
            destination: target,
            source_removed: moved,
        })
    })();
    if let Some(path) = stage_path {
        if let Err(error) = fs::remove_file(&path) {
            return OperationResult::Failed {
                message: format!(
                    "temporary cleanup failed at {}: {error}; original result: {result:?}",
                    path.display()
                ),
                published,
                source_retained: true,
            };
        }
    }
    result.unwrap_or_else(|e| OperationResult::Failed {
        message: e.to_string(),
        published,
        source_retained: true,
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    fn fixture() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "fm-ops-test-{}-{}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(p.join("src")).unwrap();
        fs::create_dir(p.join("dst")).unwrap();
        p
    }
    fn intent(p: &Path, kind: OperationKind) -> OperationIntent {
        OperationIntent {
            id: 1,
            origin: CommandOrigin::Tab,
            kind,
            sources: vec![fm_platform_windows::locate(&p.join("src/a.txt")).unwrap()],
            target: fm_platform_windows::locate(&p.join("dst")).unwrap(),
        }
    }
    #[test]
    fn copy_move_conflict_cancel_and_stale_source() {
        let p = fixture();
        let data = vec![42u8; 300_000];
        fs::write(p.join("src/a.txt"), &data).unwrap();
        let i = intent(&p, OperationKind::Copy);
        let r = execute(&i, &p, &Cancel::default(), |_| {});
        assert!(matches!(
            &r[0],
            OperationResult::Complete {
                source_removed: false,
                ..
            }
        ));
        assert_eq!(fs::read(p.join("dst/a.txt")).unwrap(), data);
        assert!(p.join("src/a.txt").exists());
        assert!(matches!(
            &execute(&i, &p, &Cancel::default(), |_| {})[0],
            OperationResult::Failed { .. }
        ));
        fs::remove_file(p.join("dst/a.txt")).unwrap();
        let c = Cancel::default();
        c.cancel();
        assert!(matches!(
            execute(&i, &p, &c, |_| {})[0],
            OperationResult::Cancelled
        ));
        assert!(!p.join("dst/a.txt").exists());
        let stale = i.clone();
        fs::rename(p.join("src/a.txt"), p.join("src/old.txt")).unwrap();
        fs::write(p.join("src/a.txt"), b"replacement").unwrap();
        assert!(matches!(
            execute(&stale, &p, &Cancel::default(), |_| {})[0],
            OperationResult::Failed { .. }
        ));
        let m = intent(&p, OperationKind::Move);
        assert!(matches!(
            execute(&m, &p, &Cancel::default(), |_| {})[0],
            OperationResult::Complete {
                source_removed: true,
                ..
            }
        ));
        assert!(!p.join("src/a.txt").exists());
        assert_eq!(fs::read(p.join("dst/a.txt")).unwrap(), b"replacement");
        fs::remove_dir_all(&p).unwrap();
    }
    #[test]
    fn cancel_during_copy_retains_source_and_cleans_stage() {
        let p = fixture();
        fs::write(p.join("src/a.txt"), vec![1; 400_000]).unwrap();
        let i = intent(&p, OperationKind::Move);
        let c = Cancel::default();
        let r = execute(&i, &p, &c, |_| c.cancel());
        assert!(matches!(&r[0], OperationResult::Cancelled));
        assert!(p.join("src/a.txt").exists());
        assert_eq!(fs::read_dir(p.join("dst")).unwrap().count(), 0);
        fs::remove_dir_all(&p).unwrap();
    }
    #[test]
    fn captured_target_replacement_is_rejected() {
        let p = fixture();
        fs::write(p.join("src/a.txt"), b"original").unwrap();
        let i = intent(&p, OperationKind::Move);
        fs::rename(p.join("dst"), p.join("old-dst")).unwrap();
        fs::create_dir(p.join("dst")).unwrap();
        assert!(matches!(
            &execute(&i, &p, &Cancel::default(), |_| {})[0],
            OperationResult::Failed { .. }
        ));
        assert!(p.join("src/a.txt").exists());
        assert_eq!(fs::read_dir(p.join("dst")).unwrap().count(), 0);
        fs::remove_dir_all(&p).unwrap();
    }
    #[test]
    fn second_sample_root_must_be_explicit_and_third_root_is_rejected() {
        let p = fixture();
        let peer = fixture();
        fs::write(p.join("src/a.txt"), b"sample boundary").unwrap();
        let mut i = intent(&p, OperationKind::Move);
        i.target = fm_platform_windows::locate(&peer.join("dst")).unwrap();
        assert!(matches!(
            execute(&i, &p, &Cancel::default(), |_| {})[0],
            OperationResult::Failed { .. }
        ));
        assert!(p.join("src/a.txt").exists());
        assert!(!peer.join("dst/a.txt").exists());
        assert!(matches!(
            execute_in_samples(
                &i,
                &[p.clone(), peer.clone(), p.clone()],
                &Cancel::default(),
                |_| {}
            )[0],
            OperationResult::Failed { .. }
        ));
        assert!(matches!(
            execute_in_samples(&i, &[p.clone(), peer.clone()], &Cancel::default(), |_| {})[0],
            OperationResult::Complete {
                source_removed: true,
                ..
            }
        ));
        assert_eq!(
            fs::read(peer.join("dst/a.txt")).unwrap(),
            b"sample boundary"
        );
        assert!(!p.join("src/a.txt").exists());
        fs::remove_dir_all(&p).unwrap();
        fs::remove_dir_all(&peer).unwrap();
    }
    #[test]
    fn publication_race_does_not_overwrite_and_source_lease_blocks_writer() {
        let p = fixture();
        fs::write(p.join("src/a.txt"), vec![2; 400_000]).unwrap();
        let i = intent(&p, OperationKind::Move);
        let mut injected = false;
        let r = execute(&i, &p, &Cancel::default(), |_| {
            if !injected {
                injected = true;
                assert!(fs::write(p.join("src/a.txt"), b"intruder").is_err());
                fs::write(p.join("dst/a.txt"), b"winner").unwrap();
            }
        });
        assert!(matches!(
            &r[0],
            OperationResult::Failed {
                published: None,
                ..
            }
        ));
        assert_eq!(fs::read(p.join("dst/a.txt")).unwrap(), b"winner");
        assert_eq!(fs::read(p.join("src/a.txt")).unwrap(), vec![2; 400_000]);
        assert_eq!(fs::read_dir(p.join("dst")).unwrap().count(), 1);
        fs::remove_dir_all(&p).unwrap();
    }
}
