//! Bounded content proofs for file operations, with parallel reads on local SSDs.
use super::*;
mod recycle;
pub(super) use recycle::summarized;
use std::{
    io::{Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    sync::atomic::AtomicUsize,
    thread,
};

const DIRECTORY: u32 = 0x10;
const REPARSE_OR_DEVICE: u32 = 0x400 | 0x40;
const ENCRYPTED: u32 = 0x4000;
const MIN_PARALLEL_FILES: usize = 64;
const MAX_WORKERS: usize = 4;
const MAX_PARALLEL_FILE_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy)]
pub(super) struct Reader {
    workers: usize,
}

impl Default for Reader {
    fn default() -> Self {
        Self { workers: 1 }
    }
}

impl Reader {
    pub(super) fn for_tree(source: &LocatedFile, peer: &Path) -> Self {
        let workers =
            thread::available_parallelism().map_or(1, |count| count.get().min(MAX_WORKERS));
        if workers > 1
            && source_snapshot::local_fixed_path(&source.path)
            && source_snapshot::local_fixed_path(peer)
            && fs::symlink_metadata(&source.path).is_ok_and(|meta| meta.is_dir() && !reparse(&meta))
            && platform::ntfs::supports_parallel_copy(&source.path, peer, source.id.volume)
        {
            Self { workers }
        } else {
            Self::default()
        }
    }

    pub(super) fn read(
        self,
        root: &LocatedFile,
        cancel: &Cancel,
        owned: Option<&File>,
        recycle: bool,
    ) -> io::Result<Vec<Stamp>> {
        check(cancel)?;
        let budget = AtomicUsize::new(0);
        let read = ReadTree {
            root,
            cancel,
            recycle,
            budget: Some(&budget),
        };
        let root_facts = match owned {
            Some(handle) => platform::verify(root).and_then(|()| source_snapshot::read(handle)),
            None => source_snapshot::read_path(&root.path),
        }
        .map_err(|e| read.named(&root.path, e))?;
        if root_facts.id != root.id {
            return Err(error("source identity changed while reading"));
        }
        check_attributes(root_facts.attributes, recycle)?;
        read.reserve_path(&root.path)?;
        let mut queue = VecDeque::from([Node {
            path: root.path.clone(),
            directory: root_facts.attributes & DIRECTORY != 0,
        }]);
        let mut files = Vec::new();
        let mut stamps = Vec::new();
        let mut hash_buffer = Vec::new();
        let mut small_files = owned.is_none();
        while let Some(node) = queue.pop_front() {
            check(cancel)?;
            if node.directory {
                let handle;
                let directory = if node.path == root.path
                    && let Some(owned) = owned
                {
                    owned
                } else {
                    handle = streams::directory_lease(&node.path)
                        .map_err(|e| read.named(&node.path, e))?;
                    &handle
                };
                let stamp = read
                    .stamp(&node, directory, &mut hash_buffer)
                    .map_err(|e| read.named(&node.path, e))?;
                stamps.push(stamp);
                for entry in fs::read_dir(&node.path).map_err(|e| read.named(&node.path, e))? {
                    check(cancel)?;
                    let entry = entry.map_err(|e| read.named(&node.path, e))?;
                    if stamps.len() + files.len() + queue.len() + 1 > ENTRY_LIMIT {
                        return Err(error(
                            "tree exceeds 65536-entry safety budget; nothing silently truncated",
                        ));
                    }
                    let path = entry.path();
                    // Count queued paths before retaining them. A wide directory
                    // cannot build an unbounded queue before its first child is read.
                    read.reserve_path(&path)?;
                    let meta = entry.metadata().map_err(|e| read.named(&path, e))?;
                    check_attributes(meta.file_attributes(), recycle)?;
                    small_files &= meta.len() <= MAX_PARALLEL_FILE_BYTES || meta.is_dir();
                    queue.push_back(Node {
                        path,
                        directory: meta.is_dir(),
                    });
                }
            } else if self.workers > 1 && owned.is_none() {
                files.push(node);
            } else {
                stamps.push(read.file(
                    &node,
                    owned.filter(|_| node.path == root.path),
                    &mut hash_buffer,
                )?);
            }
        }
        if small_files && files.len() >= MIN_PARALLEL_FILES && self.workers > 1 {
            stamps.extend(read.parallel(&files, self.workers)?);
        } else {
            for node in &files {
                stamps.push(read.file(node, None, &mut hash_buffer)?);
            }
        }
        stamps.sort_by(|a, b| a.relative.path.cmp(&b.relative.path));
        if metadata_bytes(&stamps)? > TREE_METADATA_LIMIT {
            return Err(error(
                "tree receipt exceeds 2 MiB metadata budget; original retained",
            ));
        }
        Ok(stamps)
    }
}

struct Node {
    path: PathBuf,
    directory: bool,
}

#[derive(Clone, Copy)]
struct ReadTree<'a> {
    root: &'a LocatedFile,
    cancel: &'a Cancel,
    recycle: bool,
    budget: Option<&'a AtomicUsize>,
}

impl ReadTree<'_> {
    fn reserve(self, bytes: usize) -> io::Result<()> {
        // The streaming reader bounds paths and streams by batch instead.
        let Some(budget) = self.budget else { return Ok(()) };
        budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(bytes).filter(|&total| total <= TREE_PATH_MEMORY_LIMIT)
            })
            .map(|_| ())
            .map_err(|_| error("tree path/metadata budget reached; original retained, no truncation"))
    }

    fn reserve_path(self, path: &Path) -> io::Result<()> {
        let absolute = path.as_os_str().as_encoded_bytes().len();
        let relative = path.strip_prefix(&self.root.path).map_err(io::Error::other)?;
        // A queued Node and the completed Stamp can briefly own the absolute
        // path together. The retained relative name is charged separately.
        self.reserve(absolute.saturating_mul(2).saturating_add(relative.as_os_str().as_encoded_bytes().len()).saturating_add(256))
    }

    fn named(self, path: &Path, e: io::Error) -> io::Error {
        // The coordinator already knows the selected path. Preserve the native
        // code for a root sharing conflict, but keep naming blocked descendants.
        if self.recycle && path == self.root.path && matches!(e.raw_os_error(), Some(32 | 33)) {
            return e;
        }
        if self.recycle && matches!(e.raw_os_error(), Some(5 | 32 | 33)) {
            io::Error::new(e.kind(), format!("{}: {}", path.display(), e))
        } else {
            e
        }
    }

    fn file(self, node: &Node, owned: Option<&File>, buffer: &mut Vec<u8>) -> io::Result<Stamp> {
        (|| {
            check(self.cancel)?;
            let input = if let Some(owned) = owned {
                let mut input = owned.try_clone()?;
                input.seek(SeekFrom::Start(0))?;
                input
            } else {
                platform::source_lease(&node.path, false)?
            };
            self.stamp(node, &input, buffer)
        })()
        .map_err(|e| self.named(&node.path, e))
    }

    fn stamp(self, node: &Node, mut handle: &File, buffer: &mut Vec<u8>) -> io::Result<Stamp> {
        let facts = source_snapshot::read(handle)?;
        check_attributes(facts.attributes, self.recycle)?;
        if (facts.attributes & DIRECTORY != 0) != node.directory {
            return Err(error("source type changed while reading"));
        }
        if node.path.to_str().is_none() {
            return Err(error(
                "M3 mutation receipts require Unicode paths; original retained",
            ));
        }
        if node.path == self.root.path && facts.id != self.root.id {
            return Err(error("source identity changed while reading"));
        }
        let relative = LocatedFile {
            id: facts.id,
            path: node
                .path
                .strip_prefix(&self.root.path)
                .map_err(io::Error::other)?
                .to_owned(),
        };
        let file = LocatedFile {
            id: facts.id,
            path: node.path.clone(),
        };
        let modified = if node.directory {
            0
        } else {
            facts
                .modified_100ns
                .checked_sub(WINDOWS_UNIX_EPOCH_100NS)
                .ok_or_else(|| error("file modified before the Unix epoch"))?
                .wrapping_mul(100)
        };
        let digest = if node.directory {
            [0; 32]
        } else {
            fingerprint(&mut handle, self.cancel, buffer)?
        };
        let streams = streams::stamp(handle, &file, self.cancel, buffer)?;
        let stream_bytes = streams.iter().fold(0usize, |total, stream| {
            total.saturating_add(size_of::<streams::StreamStamp>()).saturating_add(stream.name.len().saturating_mul(2))
        });
        if stream_bytes != 0 {
            self.reserve(stream_bytes)?;
        }
        if !node.directory {
            let after = handle.metadata()?;
            if after.len() != facts.bytes || after.last_write_time() != facts.modified_100ns {
                return Err(error("source changed while reading"));
            }
        }
        Ok(Stamp {
            file,
            relative,
            directory: node.directory,
            size: if node.directory { 0 } else { facts.bytes },
            modified,
            digest: content_digest(digest, facts.attributes),
            streams,
        })
    }

    fn parallel(self, files: &[Node], workers: usize) -> io::Result<Vec<Stamp>> {
        let cancel = self.cancel.child();
        let read = ReadTree {
            cancel: &cancel,
            ..self
        };
        thread::scope(|scope| {
            let mut jobs = Vec::new();
            for files in files.chunks(files.len().div_ceil(workers)) {
                jobs.push(
                    thread::Builder::new()
                        .name("fm-tree-proof".into())
                        .spawn_scoped(scope, move || {
                            let mut buffer = Vec::new();
                            let result = files
                                .iter()
                                .map(|node| read.file(node, None, &mut buffer))
                                .collect::<io::Result<Vec<_>>>();
                            if result.is_err() {
                                read.cancel.cancel();
                            }
                            result
                        })?,
                );
            }
            let mut proof = Vec::new();
            let mut failure: Option<io::Error> = None;
            for job in jobs {
                match job
                    .join()
                    .unwrap_or_else(|_| Err(error("tree proof worker stopped")))
                {
                    Ok(mut stamps) => proof.append(&mut stamps),
                    Err(e)
                        if failure
                            .as_ref()
                            .is_none_or(|old| old.kind() == io::ErrorKind::Interrupted) =>
                    {
                        failure = Some(e)
                    }
                    Err(_) => {}
                }
            }
            failure.map_or(Ok(proof), Err)
        })
    }
}

// EFS data is never copied by recycle. Bind the encrypted attribute to
// the proof so an in-place decryption cannot pass a later history check.
pub(super) fn content_digest(digest: [u8; 32], attributes: u32) -> [u8; 32] {
    if attributes & ENCRYPTED == 0 { return digest; }
    Sha256::new().chain_update(b"FilesMate/recycle-efs/v1").chain_update(digest).finalize().into()
}

fn check_attributes(attributes: u32, recycle: bool) -> io::Result<()> {
    if attributes & REPARSE_OR_DEVICE != 0 {
        return Err(error(
            "reparse points and special files require a separate explicit policy",
        ));
    }
    if !recycle && attributes & ENCRYPTED != 0 {
        return Err(error(
            "encrypted files need security-preserving transfer receipts; original retained",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_attribute_is_bound_to_recycle_only() {
        for attrs in [ENCRYPTED | DIRECTORY, ENCRYPTED | 0x20] {
            assert!(check_attributes(attrs, false).is_err());
            assert!(check_attributes(attrs, true).is_ok());
            assert!(check_attributes(attrs | 0x400, true).is_err());
            assert_ne!(content_digest([1; 32], attrs), content_digest([1; 32], 0));
        }
    }

    #[test]
    fn parallel_tree_proof_matches_serial_including_named_streams() {
        let root = std::env::temp_dir().join(format!(
            "fm-parallel-tree-proof-{}-{}",
            std::process::id(),
            IDS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("nested")).unwrap();
        for i in 0..128 {
            let parent = if i % 2 == 0 {
                root.clone()
            } else {
                root.join("nested")
            };
            fs::write(parent.join(format!("{i}.bin")), [i as u8; 4096]).unwrap();
        }
        fs::write(root.join("nested/1.bin:details"), b"alternate data").unwrap();
        let root = platform::locate(&root).unwrap();
        let cancel = Cancel::default();
        let serial = Reader::default().read(&root, &cancel, None, false).unwrap();
        let reader = Reader { workers: 4 };
        let parallel = reader.read(&root, &cancel, None, false).unwrap();
        assert!(same_tree(&serial, &parallel, true));
        assert!(parallel.iter().any(|stamp| stamp.streams.len() == 1));
        fs::write(root.path.join("nested/1.bin:details"), b"modified data!").unwrap();
        let updated = reader.read(&root, &cancel, None, false).unwrap();
        assert!(!same_tree(&serial, &updated, true));
        cancel.cancel();
        assert!(
            matches!(reader.read(&root, &cancel, None, false), Err(e) if e.kind() == io::ErrorKind::Interrupted)
        );
    }
}
