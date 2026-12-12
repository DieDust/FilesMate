//! The Shell moves a folder as one object. Keep exact stamps for small folders
//! and a relocation-independent proof of *every* descendant for large ones.
//! Never use a summary where individual entries drive copying or deletion.
use super::*;

const BATCH: usize = 256;

// Ordinary directory stamps always have zero size, modified time and digest.
// A single directory root with a nonzero digest denotes a v1 subtree proof.
// Its size counts descendant bytes only. Root ADS are still stored separately.
pub(crate) fn summarized(stamps: &[Stamp]) -> bool {
    matches!(stamps, [root] if root.directory && root.relative.path.as_os_str().is_empty()
        && root.digest != [0; 32])
}

impl Reader {
    pub(in crate::coordinator) fn recycle(
        self,
        root: &LocatedFile,
        cancel: &Cancel,
        owned: Option<&File>,
    ) -> io::Result<Vec<Stamp>> {
        check(cancel)?;
        let meta = fs::symlink_metadata(&root.path)?;
        if meta.file_attributes() & 0x400 != 0 {
            // A standalone link can only move via the no-follow NTFS rename.
            return Err(error("recycle link requires same-volume placement"));
        }
        if owned.is_some() || !meta.is_dir() {
            return self.read(root, cancel, owned, true);
        }
        self.directory_receipt(root, cancel, None, false)
    }

    // Select by the saved proof, not today's threshold. Pre-existing receipts
    // (including Undo of a copy) must still use their original full manifest.
    pub(in crate::coordinator) fn reread(
        self,
        root: &LocatedFile,
        cancel: &Cancel,
        owned: Option<&File>,
        expected: &[Stamp],
    ) -> io::Result<Vec<Stamp>> {
        if summarized(expected) {
            self.directory_receipt(root, cancel, owned, true)
        } else {
            self.read(root, cancel, owned, true)
        }
    }

    fn directory_receipt(
        self,
        root: &LocatedFile,
        cancel: &Cancel,
        owned: Option<&File>,
        force_summary: bool,
    ) -> io::Result<Vec<Stamp>> {
        check(cancel)?;
        let read = ReadTree {
            root,
            cancel,
            recycle: true,
            budget: None,
        };
        let mut buffer = Vec::new();
        let open = |path: &Path, owned: Option<&File>, buffer: &mut Vec<u8>| {
            let lease = if owned.is_none() {
                Some(streams::directory_lease(path)?)
            } else {
                None
            };
            let handle = owned
                .or(lease.as_ref())
                .ok_or_else(|| error("directory lease missing"))?;
            let node = Node {
                path: path.to_owned(),
                directory: true,
            };
            let stamp = read.stamp(&node, handle, buffer)?;
            Ok::<_, io::Error>((stamp, (fs::read_dir(path)?, lease)))
        };
        let (mut top, first) =
            open(&root.path, owned, &mut buffer).map_err(|e| read.named(&root.path, e))?;
        let mut stack = vec![first];
        let mut batch = Vec::new();
        let mut proof = Proof::default();
        let mut summarize = force_summary || top.digest != [0; 32];
        // Keep leases along the active branch, and only one bounded batch of
        // small files. A flat directory never builds a queue of all its paths.
        while let Some((entries, _)) = stack.last_mut() {
            check(cancel)?;
            let Some(entry) = entries.next() else {
                for node in batch.drain(..) {
                    proof.push(read.file(&node, None, &mut buffer)?)?;
                }
                stack.pop();
                continue;
            };
            let entry = entry.map_err(|e| read.named(&root.path, e))?;
            let path = entry.path();
            let meta = entry.metadata().map_err(|e| read.named(&path, e))?;
            let attributes = meta.file_attributes();
            if attributes & 0x400 != 0 {
                // A link is a single leaf even when it points back at this folder.
                // Its raw name/tag data and identity travel in the tree proof.
                let handle = streams::directory_lease(&path).map_err(|e| read.named(&path, e))?;
                let facts = source_snapshot::read(&handle)?;
                if facts.attributes & 0x400 == 0 || facts.attributes & 0x40 != 0
                    || facts.id.volume != root.id.volume || !streams::list(&handle)?.is_empty()
                {
                    return Err(error("unsupported recycle link or volume mount"));
                }
                let data = platform::direct_recycle::link_data(&handle)?;
                let relative = path.strip_prefix(&root.path).map_err(io::Error::other)?.to_owned();
                proof.push(Stamp {
                    file: LocatedFile { id: facts.id, path },
                    relative: LocatedFile { id: facts.id, path: relative },
                    directory: facts.attributes & DIRECTORY != 0,
                    size: facts.bytes,
                    modified: facts.modified_100ns,
                    digest: Sha256::new().chain_update(b"FilesMate/recycle-link/v1")
                        .chain_update(data).finalize().into(),
                    streams: Vec::new(),
                })?;
                summarize = true;
                continue;
            }
            check_attributes(attributes, true)?;
            summarize |= attributes & ENCRYPTED != 0;
            if meta.is_dir() {
                let (stamp, frame) =
                    open(&path, None, &mut buffer).map_err(|e| read.named(&path, e))?;
                proof.push(stamp)?;
                stack.push(frame);
            } else {
                let node = Node {
                    path,
                    directory: false,
                };
                if self.workers > 1 && meta.len() <= MAX_PARALLEL_FILE_BYTES {
                    batch.push(node);
                    if batch.len() == BATCH {
                        for stamp in read.parallel(&batch, self.workers)? {
                            proof.push(stamp)?;
                        }
                        batch.clear();
                    }
                } else {
                    proof.push(read.file(&node, None, &mut buffer)?)?;
                }
            }
        }
        check(cancel)?;
        if proof.count == 0 {
            proof.small.push(top);
            proof
                .small
                .sort_by(|a, b| a.relative.path.cmp(&b.relative.path));
            if !summarize && metadata_bytes(&proof.small)? <= TREE_METADATA_LIMIT / 2 {
                return Ok(proof.small);
            }
            top = proof.small.remove(0);
            proof.fold_small()?;
        }
        top.size = proof.bytes;
        top.digest = if top.digest == [0; 32] {
            proof.digest()
        } else {
            content_digest(proof.digest(), ENCRYPTED)
        };
        if top.digest == [0; 32] {
            return Err(error("invalid recycle directory digest"));
        }
        Ok(vec![top])
    }
}

#[derive(Default)]
struct Proof {
    small: Vec<Stamp>,
    count: u64,
    bytes: u64,
    sum: [u64; 8],
}

impl Proof {
    fn push(&mut self, stamp: Stamp) -> io::Result<()> {
        if self.count == 0 {
            if self.small.len() < BATCH {
                self.small.push(stamp);
                return Ok(());
            }
            self.fold_small()?;
        }
        self.add(stamp)
    }

    fn fold_small(&mut self) -> io::Result<()> {
        for stamp in std::mem::take(&mut self.small) {
            self.add(stamp)?;
        }
        Ok(())
    }

    fn add(&mut self, stamp: Stamp) -> io::Result<()> {
        let overflow = || error("recycle directory size overflow");
        self.count = self.count.checked_add(1).ok_or_else(overflow)?;
        self.bytes = self.bytes.checked_add(stamp.size).ok_or_else(overflow)?;
        // Explicit length prefixes, fixed-width integers and UTF-8 names.
        // Omit the absolute root, which changes at each Shell/staging rename.
        let mut h = sha2::Sha512::new();
        let name = stamp
            .relative
            .path
            .to_str()
            .ok_or_else(|| error("invalid receipt path"))?
            .as_bytes();
        h.update((name.len() as u64).to_le_bytes());
        h.update(name);
        h.update(stamp.file.id.volume.to_le_bytes());
        h.update(stamp.file.id.object.to_le_bytes());
        h.update([u8::from(stamp.directory)]);
        h.update(stamp.size.to_le_bytes());
        h.update(stamp.modified.to_le_bytes());
        h.update(stamp.digest);
        for stream in stamp.streams {
            self.bytes = self.bytes.checked_add(stream.size).ok_or_else(overflow)?;
            h.update((stream.name.len() as u64).to_le_bytes());
            for unit in stream.name {
                h.update(unit.to_le_bytes());
            }
            h.update(stream.size.to_le_bytes());
            h.update(stream.digest);
        }
        // ReadDir order is unspecified. Add 512-bit leaf hashes modulo 2^512
        // (including multiplicity) instead of sorting or retaining all leaves.
        let mut carry = 0u128;
        for (word, chunk) in self.sum.iter_mut().zip(h.finalize().chunks_exact(8)) {
            carry += *word as u128 + u64::from_le_bytes(chunk.try_into().unwrap()) as u128;
            *word = carry as u64;
            carry >>= 64;
        }
        Ok(())
    }

    fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"FilesMate/recycle-tree/v1");
        h.update(self.count.to_le_bytes());
        for word in self.sum {
            h.update(word.to_le_bytes());
        }
        h.finalize().into()
    }
}
