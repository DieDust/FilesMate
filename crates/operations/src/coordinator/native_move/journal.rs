//! Separate bounded store. Replay reads metadata only and never follows recorded source paths.
use super::*;

const SCHEMA: u32 = 1;
const NAME: &str = "native-move-preparation-v1";
const JOURNAL_BYTES: u64 = 1024 * 1024;
const STORE_BYTES: u64 = 8 * 1024 * 1024;
const JOURNALS: usize = 64;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Owner {
    schema: u32,
    directory: LocatedFile,
    parent: LocatedFile,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "phase", deny_unknown_fields)]
pub(super) enum Event {
    Started {
        request_id: u64,
        sources: Vec<LocatedFile>,
    },
    Captured {
        snapshots: Vec<Snapshot>,
    },
    TargetReported {
        receipt: Receipt,
    },
    Reviewed {
        review: Review,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    store: LocatedFile,
    schema: u32,
    capture_id: u64,
    index: u32,
    previous: [u8; 32],
    event: Event,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    body: Body,
    digest: [u8; 32],
}
#[derive(Clone, Debug, Serialize)]
pub struct RecoveryReview {
    pub capture_id: u64,
    pub valid: bool,
    pub phase: String,
    pub snapshot_count: usize,
    pub issue: Option<String>,
    pub cleanup_enabled: bool,
    pub automatic_recovery_enabled: bool,
}
struct Parsed {
    review: RecoveryReview,
    count: u32,
    digest: [u8; 32],
    sources: Vec<LocatedFile>,
}

pub struct Store {
    root: LocatedFile,
    _parents: authorization::Capture,
    _root_lease: File,
    _lock: File,
    poisoned: bool,
}

fn regular(file: &File, limit: u64) -> io::Result<()> {
    let facts = platform::source_snapshot::read(file)?;
    if facts.attributes & UNSUPPORTED_ATTRIBUTES != 0 || facts.links != 1 || facts.bytes > limit {
        return Err(error("Store entry kind, links or size rejected"));
    }
    Ok(())
}
fn read(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut file = platform::source_lease(path, false)?;
    regular(&file, limit)?;
    let mut bytes = Vec::new();
    (&mut file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(error("Store entry byte budget exceeded"));
    }
    Ok(bytes)
}
fn digest(body: &Body) -> io::Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(body).map_err(io::Error::other)?).into())
}
fn filename(id: u64) -> String {
    format!("move-{id:016x}.jsonl")
}
fn parse_id(name: &str) -> Option<u64> {
    let id = u64::from_str_radix(name.strip_prefix("move-")?.strip_suffix(".jsonl")?, 16).ok()?;
    (id != 0 && filename(id) == name).then_some(id)
}

fn parse(path: &Path, id: u64, store: &LocatedFile) -> io::Result<Parsed> {
    let bytes = read(path, JOURNAL_BYTES)?;
    if bytes.is_empty() || !bytes.ends_with(b"\n") {
        return Err(error("Empty or torn journal; review required"));
    }
    let mut count = 0;
    let mut previous = [0; 32];
    let mut sources = Vec::new();
    let mut snapshot_count = 0;
    let mut phase = String::new();
    for line in bytes[..bytes.len() - 1].split(|b| *b == b'\n') {
        let entry: Envelope = serde_json::from_slice(line).map_err(io::Error::other)?;
        if &entry.body.store != store
            || entry.body.schema != SCHEMA
            || entry.body.capture_id != id
            || entry.body.index != count
            || entry.body.previous != previous
            || entry.digest != digest(&entry.body)?
            || count >= 4
        {
            return Err(error(
                "Journal schema, binding, sequence or digest mismatch; review required",
            ));
        }
        phase = match (&entry.body.event, count) {
            (Event::Started { sources: files, .. }, 0)
                if !files.is_empty() && files.len() <= LIMITS.files =>
            {
                sources = files.clone();
                "Started"
            }
            (Event::Captured { snapshots }, 1)
                if snapshots.len() == sources.len()
                    && snapshots.iter().map(|s| &s.source).eq(sources.iter()) =>
            {
                snapshot_count = snapshots.len();
                "Captured"
            }
            (Event::TargetReported { .. }, 2) => "TargetReported",
            (Event::Reviewed { .. }, 3) => "Reviewed",
            _ => return Err(error("Invalid journal phase order; review required")),
        }
        .into();
        previous = entry.digest;
        count += 1;
    }
    Ok(Parsed {
        review: RecoveryReview {
            capture_id: id,
            valid: true,
            phase,
            snapshot_count,
            issue: None,
            cleanup_enabled: false,
            automatic_recovery_enabled: false,
        },
        count,
        digest: previous,
        sources,
    })
}

impl Store {
    /// Caller provides an exact captured application-profile directory. No old operation journal is opened.
    pub fn open(profile: &LocatedFile) -> io::Result<Self> {
        platform::verify(profile)?;
        if !platform::source_snapshot::local_fixed_path(&profile.path) {
            return Err(error("Store requires a local fixed-drive profile"));
        }
        let parents = authorization::Capture::external(std::slice::from_ref(profile))?;
        let profile_lease = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000 | 0x00200000)
            .open(&profile.path)?;
        if reparse(&profile_lease.metadata()?)
            || platform::identity(&profile_lease)? != profile.id
            || !profile_lease.metadata()?.is_dir()
        {
            return Err(error("Captured profile directory changed"));
        }
        let path = profile.path.join(NAME);
        let fresh = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                platform::private_directory::create(&path)?;
                true
            }
            Ok(_) => {
                platform::private_directory::verify(&path)?;
                false
            }
            Err(e) => return Err(e),
        };
        let root_lease = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02000000 | 0x00200000)
            .open(&path)?;
        if reparse(&root_lease.metadata()?) || !root_lease.metadata()?.is_dir() {
            return Err(error("Store root changed"));
        }
        platform::private_directory::verify(&path)?;
        let root = platform::locate(&path)?;
        if platform::identity(&root_lease)? != root.id {
            return Err(error("Store root identity changed"));
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(fresh)
            .share_mode(0)
            .custom_flags(0x00200000)
            .open(path.join("store.lock"))?;
        regular(&lock, 0)?;
        let owner = Owner {
            schema: SCHEMA,
            directory: root.clone(),
            parent: profile.clone(),
        };
        if fresh {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(1)
                .custom_flags(0x00200000)
                .open(path.join("owner.json"))?;
            file.write_all(&serde_json::to_vec(&owner).map_err(io::Error::other)?)?;
            file.sync_all()?;
            lock.sync_all()?;
        } else {
            let actual: Owner =
                serde_json::from_slice(&read(&path.join("owner.json"), 128 * 1024)?)
                    .map_err(io::Error::other)?;
            if actual != owner {
                return Err(error("Store ownership marker mismatch"));
            }
        }
        // Hold the profile too: freezing only its ancestors would permit profile rename.
        let parents = authorization::Capture::external(&[platform::locate(
            &path.join("owner.json"),
        )?])
        .map(|root_parents| {
            drop(parents);
            root_parents
        })?;
        drop(profile_lease); // root_parents now leases this complete chain.
        let store = Self {
            root,
            _parents: parents,
            _root_lease: root_lease,
            _lock: lock,
            poisoned: false,
        };
        store.entries()?;
        Ok(store)
    }
    pub(super) fn location(&self) -> &LocatedFile {
        &self.root
    }
    fn entries(&self) -> io::Result<Vec<(u64, PathBuf)>> {
        let mut entries = Vec::new();
        let mut total = 0u64;
        for item in fs::read_dir(&self.root.path)? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| error("Unknown store entry"))?;
            if name == "store.lock" || name == "owner.json" {
                continue;
            }
            let id = parse_id(&name)
                .ok_or_else(|| error("Unknown store entry; no eviction or repair"))?;
            let file = platform::source_lease(&item.path(), false)?;
            regular(&file, JOURNAL_BYTES)?;
            total = total
                .checked_add(file.metadata()?.len())
                .ok_or_else(|| error("Store byte overflow"))?;
            entries.push((id, item.path()));
            if entries.len() > JOURNALS || total > STORE_BYTES {
                return Err(error("Store journal budget exceeded"));
            }
        }
        entries.sort_by_key(|(id, _)| *id);
        Ok(entries)
    }
    /// Inspection never opens serialized source paths, even after a fully successful old review.
    pub fn recovery_reviews(&self) -> io::Result<Vec<RecoveryReview>> {
        self.entries()?
            .into_iter()
            .map(|(id, path)| {
                Ok(match parse(&path, id, &self.root) {
                    Ok(parsed) => parsed.review,
                    Err(e) => RecoveryReview {
                        capture_id: id,
                        valid: false,
                        phase: "ReviewRequired".into(),
                        snapshot_count: 0,
                        issue: Some(e.to_string()),
                        cleanup_enabled: false,
                        automatic_recovery_enabled: false,
                    },
                })
            })
            .collect()
    }
    pub(super) fn start(&mut self, request_id: u64, sources: &[LocatedFile]) -> io::Result<u64> {
        if self.poisoned {
            return Err(error("Store writer failed; reopen for review"));
        }
        let entries = self.entries()?;
        if entries.len() >= JOURNALS || self.recovery_reviews()?.iter().any(|r| !r.valid) {
            return Err(error("Journal capacity or integrity requires review"));
        }
        let id = entries
            .last()
            .map_or(Some(1), |(n, _)| n.checked_add(1))
            .ok_or_else(|| error("Capture id exhausted"))?;
        let event = Event::Started {
            request_id,
            sources: sources.to_vec(),
        };
        self.write(id, 0, [0; 32], event, true)?;
        Ok(id)
    }
    pub(super) fn append(&mut self, id: u64, event: Event) -> io::Result<()> {
        if self.poisoned {
            return Err(error("Store writer failed; reopen for review"));
        }
        let parsed = parse(&self.root.path.join(filename(id)), id, &self.root)?;
        let valid = match (&event, parsed.count) {
            (Event::Captured { snapshots }, 1) => snapshots
                .iter()
                .map(|s| &s.source)
                .eq(parsed.sources.iter()),
            (Event::TargetReported { .. }, 2) | (Event::Reviewed { .. }, 3) => true,
            _ => false,
        };
        if !valid {
            return Err(error("Duplicate or out-of-order preparation phase"));
        }
        self.write(id, parsed.count, parsed.digest, event, false)
    }
    fn write(
        &mut self,
        id: u64,
        index: u32,
        previous: [u8; 32],
        event: Event,
        fresh: bool,
    ) -> io::Result<()> {
        let body = Body {
            store: self.root.clone(),
            schema: SCHEMA,
            capture_id: id,
            index,
            previous,
            event,
        };
        let mut bytes = serde_json::to_vec(&Envelope {
            digest: digest(&body)?,
            body,
        })
        .map_err(io::Error::other)?;
        bytes.push(b'\n');
        let entries = self.entries()?;
        let total = entries.iter().try_fold(0u64, |n, (_, p)| {
            Ok::<_, io::Error>(n + fs::metadata(p)?.len())
        })?;
        let path = self.root.path.join(filename(id));
        let current = if fresh { 0 } else { fs::metadata(&path)?.len() };
        if current + bytes.len() as u64 > JOURNAL_BYTES || total + bytes.len() as u64 > STORE_BYTES
        {
            return Err(error("Durable record byte budget exceeded"));
        }
        let result = (|| {
            let mut file = fs::OpenOptions::new()
                .append(true)
                .create_new(fresh)
                .share_mode(1)
                .custom_flags(0x00200000)
                .open(path)?;
            regular(&file, JOURNAL_BYTES)?;
            file.write_all(&bytes)?;
            file.sync_all()
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
}
