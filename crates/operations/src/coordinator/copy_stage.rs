use super::pinned_file::PinnedFile;
use super::*;
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(test)]
#[path = "copy_stage_tests.rs"]
mod tests;

const BUFFER_BYTES: usize = 128 * 1024;
const MIN_PARALLEL_FILES: usize = 64;
const MAX_WORKERS: usize = 4;
const FILES_PER_WORKER: usize = 4;
const PROGRESS_BYTES: u64 = 4 * 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

struct CopyProgress<'a> {
    operation: u64,
    total: u64,
    copied: u64,
    published: Option<(u64, Instant)>,
    report: &'a mut dyn FnMut(OperationProgress),
}

impl CopyProgress<'_> {
    fn checkpoint(&mut self, phase: &str) {
        (self.report)(OperationProgress {
            operation: self.operation,
            completed_bytes: self.copied,
            total_bytes: self.total,
            phase: phase.into(),
            detail: Some(OperationProgressDetail::CopyCheckpoint {
                completed: self.copied,
                total: Some(self.total),
            }),
        });
    }

    fn advance(&mut self, bytes: u64) {
        self.copied += bytes;
        let now = Instant::now();
        if self.copied >= self.total || self.published.is_none_or(|(previous, at)| {
            self.copied - previous >= PROGRESS_BYTES || now.duration_since(at) >= PROGRESS_INTERVAL
        }) {
            self.published = Some((self.copied, now));
            self.checkpoint("copy");
        }
    }
}

fn buffer_bytes(length: u64) -> usize {
    if length <= 1024 * 1024 { BUFFER_BYTES }
    else if length <= 32 * 1024 * 1024 { 1024 * 1024 }
    else { 2 * 1024 * 1024 }
}

pub(super) fn publish_staged_copy(
    stage: &Path,
    destination: &Path,
    cancel: &Cancel,
    mut revalidate: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    check(cancel)?;
    let mut result = platform::publish_no_replace(stage, destination);
    // A watcher may briefly open the staging directory without sharing delete.
    // Retry the same no-replace move after the caller verifies the proof again.
    for delay_ms in [20, 40, 80, 160] {
        if !matches!(&result, Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)) {
            break;
        }
        check(cancel)?;
        thread::sleep(Duration::from_millis(delay_ms));
        check(cancel)?;
        result = revalidate().and_then(|()| {
            check(cancel)?;
            platform::publish_no_replace(stage, destination)
        });
    }
    result
}

#[derive(Clone, Copy)]
struct Stage<'a> {
    cross: Option<&'a cross_move::Tree>,
    source: &'a Path,
    target: &'a Path,
    cancel: &'a Cancel,
}

impl Coordinator {
    pub(super) fn copy_pinned_file(
        &mut self,
        request: &FileRequest,
        source: &LocatedFile,
        mut pinned: PinnedFile,
        destination: PathBuf,
        cancel: &Cancel,
        report: &mut impl FnMut(OperationProgress),
        transaction: &mut Transaction,
    ) -> io::Result<(Option<LocatedFile>, bool, ItemState)> {
        let operation = request.captured.id;
        let target = &request.captured.target;
        let total = pinned.bytes();
        self.budget(total + transaction.retained)?;
        self.require_space(&target.path, total, 1)?;
        let stage = unique(&target.path, "stage", operation);
        report(OperationProgress {
            operation,
            completed_bytes: 0,
            total_bytes: 0,
            phase: "destination-bound".into(),
            detail: Some(OperationProgressDetail::Destination {
                path: destination.clone(),
            }),
        });
        let mut owned = None;
        let staged: io::Result<(LocatedFile, File, Stamp)> = (|| {
            let mut progress = CopyProgress {
                operation,
                total,
                copied: 0,
                published: None,
                report,
            };
            progress.checkpoint("copy-checkpoint");
            check(cancel)?;
            let mut output = mutations::create_rename_stage(&stage)?;
            let file = LocatedFile {
                id: platform::identity(&output)?,
                path: stage,
            };
            owned = Some(file.clone());
            let mut buffer = vec![0; buffer_bytes(total)];
            let digest = copy_bytes(
                &mut pinned.input,
                &mut output,
                &mut buffer,
                cancel,
                |bytes| progress.advance(bytes),
            )?;
            let modified = pinned.input.metadata()?.modified()?;
            if progress.copied != total {
                return Err(error("source length changed during copy"));
            }
            output.set_times(fs::FileTimes::new().set_modified(modified))?;
            output.sync_all()?;
            let expected = Stamp {
                file: source.clone(),
                relative: LocatedFile {
                    id: source.id,
                    path: PathBuf::new(),
                },
                directory: false,
                size: total,
                modified: modified
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(io::Error::other)?
                    .as_nanos() as u64,
                digest,
                streams: Vec::new(),
            };
            Ok((file, output, expected))
        })();
        finish_copy_phase(operation, report);

        let result = (|| -> io::Result<LocatedFile> {
            let (stage, output, expected) = staged?;
            check(cancel)?;
            platform::verify(target)?;
            let actual = manifest_owned(&stage, cancel, Some(&output))?;
            verify_copied_tree(std::slice::from_ref(&expected), &actual, &target.path)?;
            if !pinned.unchanged()? {
                return Err(error("source changed before publication; source retained"));
            }
            self.metadata_budget(transaction, metadata_bytes(&actual)?.saturating_mul(3))?;
            check(cancel)?;
            self.log(serde_json::json!({"event":"before_publish","source":source,"stage":stage,"destination":destination}))?;
            mutations::rename_leased(&output, &destination)?;
            let file = LocatedFile {
                id: stage.id,
                path: destination,
            };
            owned = None;
            transaction.retained += total;
            transaction.inverse.push(Inverse::Remove {
                file: file.clone(),
                stamp: relocate_manifest(&actual, &file),
            });
            self.confirm_identity_rename(&output, &file.path)?;
            Ok(file)
        })();
        if result.is_err()
            && let Some(stage) = owned
        {
            self.cleanup_stage(&stage)?;
        }
        let file = result?;
        report(OperationProgress {
            operation,
            completed_bytes: total,
            total_bytes: total,
            phase: "verified publication".into(),
            detail: Some(OperationProgressDetail::Bytes {
                completed: total,
                total: Some(total),
            }),
        });
        Ok((Some(file), false, ItemState::Complete))
    }

    pub(super) fn copy_stage(
        &self,
        source: &LocatedFile,
        tree: &[Stamp],
        stage: &Path,
        operation: u64,
        cancel: &Cancel,
        report: &mut impl FnMut(OperationProgress),
        cross: Option<&cross_move::Tree>,
    ) -> io::Result<LocatedFile> {
        let mut owned = None;
        let result = (|| {
            let total = tree_bytes(tree);
            let parent = stage
                .parent()
                .ok_or_else(|| error("Stage parent missing"))?;
            self.require_space(parent, total, tree.len())?;
            let mut progress = CopyProgress {
                operation,
                total,
                copied: 0,
                published: None,
                report,
            };
            let copy = Stage {
                cross,
                source: &source.path,
                target: stage,
                cancel,
            };
            if let Some((workers, files)) = parallel_plan(tree, source, parent) {
                copy.prepare_directories(tree, &mut owned, &mut progress)?;
                copy.parallel_files(&files, workers, &mut progress)?;
            } else {
                copy.serial(tree, &mut owned, &mut progress)?;
            }
            if let Some(movement) = cross {
                movement.finish(tree, stage, cancel)?;
            }
            let staged = platform::locate(stage)?;
            if owned.as_ref().is_none_or(|created| created.id != staged.id) {
                return Err(error("staged root changed during copy"));
            }
            Ok(staged)
        })();
        finish_copy_phase(operation, report);
        if result.is_err()
            && let Some(file) = owned
        {
            // All writers have stopped. Delete only the exclusively created stage.
            if let Some(movement) = cross { movement.rollback_attributes(tree, &file); }
            self.cleanup_stage(&file)?;
        }
        result
    }
}

fn finish_copy_phase(operation: u64, report: &mut impl FnMut(OperationProgress)) {
    report(OperationProgress {
        operation,
        completed_bytes: 0,
        total_bytes: 0,
        phase: "copy-pause-window-ended".into(),
        detail: Some(OperationProgressDetail::CopyPhaseEnded),
    });
}

fn copy_bytes(
    input: &mut File,
    output: &mut File,
    buffer: &mut [u8],
    cancel: &Cancel,
    mut advance: impl FnMut(u64),
) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    loop {
        check(cancel)?;
        let count = input.read(buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        advance(count as u64);
    }
    Ok(hash.finalize().into())
}

fn parallel_plan<'a>(
    tree: &'a [Stamp],
    source: &LocatedFile,
    parent: &Path,
) -> Option<(usize, Vec<&'a Stamp>)> {
    let workers = thread::available_parallelism().ok()?.get().min(MAX_WORKERS);
    if workers < 2
        || tree.len() <= MIN_PARALLEL_FILES
        || !tree.first()?.directory
        || !platform::source_snapshot::local_fixed_path(&source.path)
        || !platform::source_snapshot::local_fixed_path(parent)
    {
        return None;
    }
    let mut groups: BTreeMap<&Path, VecDeque<&Stamp>> = BTreeMap::new();
    let mut count = 0;
    for stamp in tree.iter().filter(|stamp| !stamp.directory) {
        let bytes = stamp.streams.iter().fold(stamp.size, |bytes, stream| {
            bytes.saturating_add(stream.size)
        });
        if bytes > BUFFER_BYTES as u64 || stamp.file.id.volume != source.id.volume {
            return None;
        }
        groups
            .entry(stamp.relative.path.parent()?)
            .or_default()
            .push_back(stamp);
        count += 1;
    }
    if count < MIN_PARALLEL_FILES
        || !platform::ntfs::supports_parallel_copy(&source.path, parent, source.id.volume)
    {
        return None;
    }
    // Interleave parent directories so concurrent creates contend less on one directory.
    let mut groups: VecDeque<_> = groups.into_values().collect();
    let mut files = Vec::with_capacity(count);
    while let Some(mut group) = groups.pop_front() {
        files.extend(group.pop_front());
        if !group.is_empty() {
            groups.push_back(group);
        }
    }
    Some((workers, files))
}

impl Stage<'_> {
    fn serial(
        self,
        tree: &[Stamp],
        owned: &mut Option<LocatedFile>,
        progress: &mut CopyProgress<'_>,
    ) -> io::Result<()> {
        let mut buffer = vec![0; BUFFER_BYTES];
        for stamp in tree {
            progress.checkpoint("copy-checkpoint");
            check(self.cancel)?;
            let needed = buffer_bytes(stamp.size);
            if buffer.len() < needed { buffer.resize(needed, 0); }
            if stamp.directory {
                self.directory(stamp, &mut buffer, owned, |bytes| progress.advance(bytes))?;
            } else {
                self.file(
                    stamp,
                    &mut buffer,
                    |id| {
                        owned.get_or_insert_with(|| LocatedFile {
                            id,
                            path: self.target.to_owned(),
                        });
                    },
                    |bytes| progress.advance(bytes),
                )?;
            }
        }
        Ok(())
    }

    fn prepare_directories(
        self,
        tree: &[Stamp],
        owned: &mut Option<LocatedFile>,
        progress: &mut CopyProgress<'_>,
    ) -> io::Result<()> {
        let mut buffer = vec![0; BUFFER_BYTES];
        for stamp in tree.iter().filter(|stamp| stamp.directory) {
            progress.checkpoint("copy-checkpoint");
            check(self.cancel)?;
            self.directory(stamp, &mut buffer, owned, |bytes| progress.advance(bytes))?;
        }
        Ok(())
    }

    fn directory(
        self,
        stamp: &Stamp,
        buffer: &mut [u8],
        owned: &mut Option<LocatedFile>,
        advance: impl FnMut(u64),
    ) -> io::Result<()> {
        let path = tree_path(self.target, &stamp.relative.path);
        if let Some(movement) = self.cross {
            movement.create(stamp, &path)?;
        } else {
            fs::create_dir(&path)?;
        }
        if owned.is_none() {
            *owned = Some(platform::locate(self.target)?);
        }
        if let Some(movement) = self.cross {
            movement.bind(stamp, &path, platform::locate(&path)?.id)?;
        }
        if !stamp.streams.is_empty() {
            let original = tree_path(self.source, &stamp.relative.path);
            let directory = streams::directory_lease(&path)?;
            streams::stage(
                &original,
                &path,
                stamp,
                platform::identity(&directory)?,
                self.cancel,
                buffer,
                advance,
            )?;
        }
        Ok(())
    }

    fn file(
        self,
        stamp: &Stamp,
        buffer: &mut [u8],
        created: impl FnOnce(FileId),
        mut advance: impl FnMut(u64),
    ) -> io::Result<()> {
        let original = tree_path(self.source, &stamp.relative.path);
        let path = tree_path(self.target, &stamp.relative.path);
        let mut input = platform::source_lease(&original, false)?;
        if platform::identity(&input)? != stamp.file.id {
            return Err(error("source changed during staged copy"));
        }
        let mut output = match self.cross {
            Some(movement) => movement.create(stamp, &path)?.ok_or_else(||error(cross_move::VERIFY))?,
            None => platform::staging(&path)?,
        };
        let id = platform::identity(&output)?;
        created(id);
        if let Some(movement)=self.cross { movement.bind(stamp, &path, id)?; }
        if copy_bytes(&mut input, &mut output, buffer, self.cancel, &mut advance)? != stamp.digest {
            return Err(error("source content changed during copy"));
        }
        streams::stage(
            &original,
            &path,
            stamp,
            id,
            self.cancel,
            buffer,
            &mut advance,
        )?;
        output.set_times(fs::FileTimes::new().set_modified(input.metadata()?.modified()?))?;
        output.sync_all()
    }

    fn parallel_files(
        self,
        files: &[&Stamp],
        workers: usize,
        progress: &mut CopyProgress<'_>,
    ) -> io::Result<()> {
        let stage_cancel = self.cancel.child();
        let copy = Stage {
            cancel: &stage_cancel,
            ..self
        };
        thread::scope(|scope| {
            let (complete, completed) = mpsc::channel();
            let mut queues = Vec::with_capacity(workers);
            for _ in 0..workers {
                let (queue, jobs) = mpsc::sync_channel::<&[&Stamp]>(1);
                let complete = complete.clone();
                thread::Builder::new()
                    .name("fm-staged-copy".into())
                    .spawn_scoped(scope, move || {
                        let mut buffer = vec![0; BUFFER_BYTES];
                        for batch in jobs {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    copy.file_batch(batch, &mut buffer)
                                }))
                                .unwrap_or_else(|_| Err(error("staged copy worker stopped")));
                            if result.is_err() {
                                copy.cancel.cancel();
                            }
                            if complete.send(result).is_err() {
                                break;
                            }
                        }
                    })?;
                queues.push(queue);
            }
            drop(complete);
            progress.checkpoint("copy-checkpoint");
            for wave in files.chunks(workers * FILES_PER_WORKER) {
                check(self.cancel)?;
                let jobs = wave.chunks(FILES_PER_WORKER);
                let job_count = jobs.len();
                for (queue, job) in queues.iter().zip(jobs) {
                    queue
                        .send(job)
                        .map_err(|_| error("staged copy worker stopped"))?;
                }
                let mut copied = 0;
                let mut failure: Option<io::Error> = None;
                for _ in 0..job_count {
                    match completed
                        .recv()
                        .map_err(|_| error("staged copy worker stopped"))?
                    {
                        Ok(bytes) => copied += bytes,
                        Err(e)
                            if failure
                                .as_ref()
                                .is_none_or(|e| e.kind() == io::ErrorKind::Interrupted) =>
                        {
                            failure = Some(e)
                        }
                        Err(_) => {}
                    }
                }
                if let Some(error) = failure {
                    return Err(error);
                }
                // Only acknowledge pause when no wave can still write to staging.
                progress.advance(copied);
            }
            check(self.cancel)
        })
    }

    fn file_batch(self, entries: &[&Stamp], buffer: &mut [u8]) -> io::Result<u64> {
        let mut copied = 0;
        for stamp in entries {
            check(self.cancel)?;
            self.file(stamp, buffer, |_| {}, |bytes| copied += bytes)?;
        }
        Ok(copied)
    }
}
