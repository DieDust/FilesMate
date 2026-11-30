//! Bounded, cancellable local cloud-directory cache. Rendering reads published data only.
//! A cancelled native metadata call retains its worker permit until it actually returns.
use fm_contracts::{Cancel, LocatedFile, path_key};
use fm_settings::sidebar::CloudFolder;
use std::path::PathBuf;
use fm_platform_windows::shell_commands::features::cloud_locations as platform;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, Receiver},
};
use std::thread::{self, JoinHandle};

pub const WORKER_LIMIT: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub panel: u64,
    pub session: u64,
    pub directory_generation: u64,
}

#[derive(Clone, Debug)]
pub struct CustomLocation { pub folder: CloudFolder, pub unavailable: Option<String> }
fn custom_root(folder: &CloudFolder) -> platform::Root {
    platform::Root {id:"cloud:Custom",label:folder.label.clone(),directory:folder.directory.clone()}
}
#[derive(Clone, Debug, Default)]
pub struct Published {
    pub revision: u64,
    pub roots: Vec<platform::Root>,
    pub custom: Vec<CustomLocation>,
    pub unavailable: Vec<platform::Unavailable>,
    pub warnings: Vec<String>,
}
#[derive(Default)]
pub struct Delivery {
    pub changed: bool,
    pub navigation: Option<(Owner, LocatedFile)>,
    pub inspected: Option<LocatedFile>,
    pub error: Option<String>,
}

trait Backend: Send + Sync {
    fn scan(&self, cancel: &Cancel) -> (platform::Snapshot, Vec<String>);
    fn inspect(&self, path: &std::path::Path, cancel: &Cancel) -> Result<LocatedFile,String> {
        if cancel.is_cancelled() { return Err("目录选择已取消".into()); }
        platform::capture_local_directory(path)
    }
    fn verify(&self, root: &platform::Root, cancel: &Cancel) -> Result<LocatedFile, String>;
}
struct Native;
impl Backend for Native {
    fn scan(&self, cancel: &Cancel) -> (platform::Snapshot, Vec<String>) {
        if cancel.is_cancelled() {
            return (
                platform::Snapshot {
                    cancelled: true,
                    ..Default::default()
                },
                Vec::new(),
            );
        }
        let (inputs, warnings) = platform::capture_inputs();
        (platform::scan(&inputs, cancel), warnings)
    }
    fn verify(&self, root: &platform::Root, cancel: &Cancel) -> Result<LocatedFile, String> {
        if cancel.is_cancelled() {
            return Err("Cloud navigation cancelled".into());
        }
        platform::verify_root(root)
    }
}

struct Gate {
    active: AtomicUsize,
    limit: usize,
}
struct Permit(Arc<Gate>);
impl Gate {
    fn acquire(self: &Arc<Self>) -> Option<Permit> {
        self.active
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < self.limit).then_some(n + 1)
            })
            .ok()
            .map(|_| Permit(self.clone()))
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
enum Work {
    Scan,
    Inspect(PathBuf),
    Open {
        root: platform::Root,
        revision: u64,
        owner: Owner,
    },
}
enum Reply {
    Scan(platform::Snapshot, Vec<String>, Vec<CustomLocation>),
    Inspect(Result<LocatedFile,String>),
    Open(Result<LocatedFile, String>),
}
struct Running {
    epoch: u64,
    work: Work,
    cancel: Cancel,
    receiver: Receiver<Reply>,
    thread: JoinHandle<()>,
}

pub struct Catalog {
    published: Published,
    configured: Vec<CloudFolder>,
    epoch: u64,
    pending: Option<Work>,
    running: Option<Running>,
    backend: Arc<dyn Backend>,
    gate: Arc<Gate>,
}
impl Default for Catalog {
    fn default() -> Self {
        static GATE: OnceLock<Arc<Gate>> = OnceLock::new();
        Self::with_backend(
            Arc::new(Native),
            GATE.get_or_init(|| {
                Arc::new(Gate {
                    active: AtomicUsize::new(0),
                    limit: WORKER_LIMIT,
                })
            })
            .clone(),
        )
    }
}
impl Catalog {
    fn with_backend(backend: Arc<dyn Backend>, gate: Arc<Gate>) -> Self {
        Self {
            published: Published::default(),
            configured: Vec::new(),
            epoch: 0,
            pending: None,
            running: None,
            backend,
            gate,
        }
    }
    pub fn configure(&mut self, folders: Vec<CloudFolder>) -> bool {
        if self.configured == folders { return false; }
        self.configured=folders; self.refresh(); true
    }
    pub fn inspect(&mut self, path: PathBuf) {
        self.invalidate(); self.pending=Some(Work::Inspect(path));
    }
    pub fn contains(&self, file: &LocatedFile) -> bool {
        self.configured.iter().map(|folder|&folder.directory)
            .chain(self.published.roots.iter().map(|root|&root.directory))
            .any(|other|other.id==file.id || path_key(&other.path)==path_key(&file.path))
    }
    pub fn open_custom(&mut self,id:u64,revision:u64,owner:Owner)->Result<(),String> {
        if revision==0 || revision!=self.published.revision { return Err("云盘列表已更新，请重新选择".into()); }
        let location=self.published.custom.iter().find(|item|item.folder.id==id).ok_or("本地同步目录已移除")?;
        if !self.configured.contains(&location.folder) { return Err("本地同步目录已更新".into()); }
        if let Some(error)=&location.unavailable {return Err(format!("目录不可用：{error}"));}
        let root=custom_root(&location.folder);
        self.invalidate(); self.pending=Some(Work::Open {root,revision,owner}); Ok(())
    }
    pub fn published(&self) -> &Published {
        &self.published
    }
    pub fn busy(&self) -> bool {
        self.pending.is_some() || self.running.is_some()
    }
    fn invalidate(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("cloud catalog epoch exhausted");
        if let Some(running) = &self.running {
            running.cancel.cancel();
        }
        self.pending = None;
    }
    /// Coalesces repeated refreshes to one pending scan; keeps the published cache.
    pub fn refresh(&mut self) {
        self.invalidate();
        self.pending = Some(Work::Scan);
    }
    pub fn cancel(&mut self) {
        self.invalidate();
    }
    /// The click carries the displayed revision and owner; a stale click cannot
    /// resolve a provider ID against a newer catalog or a different active panel.
    pub fn open(&mut self, id: &str, revision: u64, owner: Owner) -> Result<(), String> {
        if revision == 0 || revision != self.published.revision {
            return Err("Cloud folder list changed; refresh the selection".into());
        }
        let root = self
            .published
            .roots
            .iter()
            .find(|root| root.id == id)
            .cloned()
            .ok_or("Cloud folder is no longer available")?;
        self.invalidate();
        self.pending = Some(Work::Open {
            root,
            revision,
            owner,
        });
        Ok(())
    }
    /// Nonblocking UI pump: join only finished workers, publish current replies,
    /// and start at most one queued job. No filesystem work occurs on this thread.
    pub fn poll(&mut self, current_owner: Option<Owner>) -> Delivery {
        let mut delivery = Delivery::default();
        let stale_pending =
            matches!(&self.pending, Some(Work::Open {owner, ..}) if Some(*owner) != current_owner);
        let stale_running = matches!(&self.running, Some(Running {work:Work::Open {owner, ..}, epoch, ..}) if *epoch == self.epoch && Some(*owner) != current_owner);
        if stale_pending || stale_running {
            self.invalidate();
            delivery.changed = true;
        }
        if self
            .running
            .as_ref()
            .is_some_and(|job| job.thread.is_finished())
        {
            let job = self.running.take().unwrap();
            let reply = job.receiver.try_recv().ok();
            let joined = job.thread.join();
            delivery.changed = true;
            if job.epoch == self.epoch && !job.cancel.is_cancelled() {
                match (job.work, reply) {
                    (Work::Scan, Some(Reply::Scan(snapshot, warnings, custom))) if !snapshot.cancelled => {
                        self.published = Published {
                            revision: job.epoch,
                            roots: snapshot.roots,
                            custom,
                            unavailable: snapshot.unavailable,
                            warnings,
                        };
                    }
                    (
                        Work::Open {
                            root,
                            revision,
                            owner,
                        },
                        Some(Reply::Open(result)),
                    ) if Some(owner) == current_owner && revision == self.published.revision => {
                        match result {
                            Ok(file) if file == root.directory => {
                                delivery.navigation = Some((owner, file))
                            }
                            Ok(_) => {
                                delivery.error = Some(
                                    "Cloud folder identity changed; refresh the location list"
                                        .into(),
                                )
                            }
                            Err(error) => delivery.error = Some(error),
                        }
                    }
                    (Work::Inspect(_),Some(Reply::Inspect(result))) => match result {
                        Ok(file) if self.contains(&file) => delivery.error=Some("该本地同步目录已在云盘列表中".into()),
                        Ok(file) => delivery.inspected=Some(file),
                        Err(error) => delivery.error=Some(error),
                    },
                    (_, None) if joined.is_err() => {
                        delivery.error = Some("Cloud folder worker failed".into())
                    }
                    _ => {}
                }
            }
        }
        if self.running.is_none() && self.pending.is_some() {
            if let Some(permit) = self.gate.acquire() {
                let work = self.pending.take().unwrap();
                let worker_work = work.clone();
                let cancel = Cancel::default();
                let worker_cancel = cancel.clone();
                let backend = self.backend.clone();
                let configured=self.configured.clone();
                let (sender, receiver) = mpsc::sync_channel(1);
                match thread::Builder::new()
                    .name("filesmate-cloud-folders".into())
                    .spawn(move || {
                        let _permit = permit;
                        let reply = match worker_work {
                            Work::Scan => {
                                let (mut snapshot, warnings) = backend.scan(&worker_cancel);
                                let mut custom=Vec::new();
                                for folder in configured {
                                    if worker_cancel.is_cancelled() { break; }
                                    let unavailable=match backend.verify(&custom_root(&folder),&worker_cancel) {
                                        Ok(current) if current==folder.directory => None,
                                        Ok(_) => Some("目录身份已改变，请移除引用后重新选择".into()),
                                        Err(error) => Some(error),
                                    };
                                    // Persisted references own matching paths even when replaced/unavailable.
                                    snapshot.roots.retain(|root| root.directory.id!=folder.directory.id
                                        && path_key(&root.directory.path)!=path_key(&folder.directory.path));
                                    custom.push(CustomLocation {folder,unavailable});
                                }
                                Reply::Scan(snapshot, warnings, custom)
                            }
                            Work::Inspect(path) => Reply::Inspect(backend.inspect(&path,&worker_cancel)),
                            Work::Open { root, .. } => {
                                Reply::Open(backend.verify(&root, &worker_cancel))
                            }
                        };
                        if !worker_cancel.is_cancelled() {
                            let _ = sender.try_send(reply);
                        }
                    }) {
                    Ok(thread) => {
                        self.running = Some(Running {
                            epoch: self.epoch,
                            work,
                            cancel,
                            receiver,
                            thread,
                        })
                    }
                    Err(error) => {
                        delivery.error = Some(format!("Cloud folder worker unavailable: {error}"))
                    }
                }
                delivery.changed = true;
            }
        }
        delivery
    }
}
impl Drop for Catalog {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{
        CommandOrigin, FileId, SYSTEM_COMMAND_SCHEMA, SystemCommand, SystemOutcome, SystemRequest,
    };
    use std::{
        path::PathBuf,
        sync::{Mutex, mpsc::SyncSender},
        time::{Duration, Instant},
    };
    fn root(path: PathBuf) -> platform::Root {
        platform::Root {
            id: "cloud:OneDrive",
            label: "fixture".into(),
            directory: LocatedFile {
                id: FileId {
                    volume: 1,
                    object: 2,
                },
                path,
            },
        }
    }
    fn gate(limit: usize) -> Arc<Gate> {
        Arc::new(Gate {
            active: AtomicUsize::new(0),
            limit,
        })
    }
    struct Controlled {
        entered: SyncSender<usize>,
        release: Mutex<Receiver<()>>,
        calls: AtomicUsize,
        root: platform::Root,
    }
    impl Backend for Controlled {
        fn scan(&self, _: &Cancel) -> (platform::Snapshot, Vec<String>) {
            let call = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
            self.entered.send(call).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            let mut root = self.root.clone();
            root.label = format!("scan {call}");
            (
                platform::Snapshot {
                    roots: vec![root],
                    ..Default::default()
                },
                Vec::new(),
            )
        }
        fn verify(&self, root: &platform::Root, _: &Cancel) -> Result<LocatedFile, String> {
            Ok(root.directory.clone())
        }
    }
    fn pump(c: &mut Catalog, owner: Option<Owner>) -> Delivery {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let d = c.poll(owner);
            if !c.busy() {
                return d;
            }
            assert!(Instant::now() < until, "worker did not finish");
            thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn refresh_coalesces_and_cancelled_os_call_keeps_slot_until_actual_return() {
        let (entered_tx, entered) = mpsc::sync_channel(4);
        let (release, rx) = mpsc::sync_channel(4);
        let backend = Arc::new(Controlled {
            entered: entered_tx,
            release: Mutex::new(rx),
            calls: AtomicUsize::new(0),
            root: root(r"C:\fixture".into()),
        });
        let gate = gate(1);
        let mut c = Catalog::with_backend(backend.clone(), gate.clone());
        c.refresh();
        c.poll(None);
        assert_eq!(entered.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
        for _ in 0..20 {
            c.refresh();
            c.poll(None);
        }
        assert_eq!(gate.active.load(Ordering::Acquire), 1);
        assert_eq!(backend.calls.load(Ordering::Acquire), 1);
        assert_eq!(c.published().revision, 0);
        release.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while backend.calls.load(Ordering::Acquire) < 2 {
            c.poll(None);
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            c.published().revision,
            0,
            "cancelled scan must never publish"
        );
        assert_eq!(entered.recv_timeout(Duration::from_secs(5)).unwrap(), 2);
        release.send(()).unwrap();
        pump(&mut c, None);
        assert_eq!(c.published().roots[0].label, "scan 2");
        assert_eq!(backend.calls.load(Ordering::Acquire), 2);
        assert_eq!(gate.active.load(Ordering::Acquire), 0);
    }
    #[test]
    fn dropping_owner_does_not_free_a_blocked_native_worker_permit() {
        let (entered_tx, entered) = mpsc::sync_channel(4);
        let (release, rx) = mpsc::sync_channel(4);
        let backend = Arc::new(Controlled {
            entered: entered_tx,
            release: Mutex::new(rx),
            calls: AtomicUsize::new(0),
            root: root(r"C:\fixture".into()),
        });
        let gate = gate(1);
        let mut a = Catalog::with_backend(backend.clone(), gate.clone());
        a.refresh();
        a.poll(None);
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(a);
        let mut b = Catalog::with_backend(backend.clone(), gate.clone());
        b.refresh();
        b.poll(None);
        assert_eq!(backend.calls.load(Ordering::Acquire), 1);
        assert!(b.busy());
        release.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while backend.calls.load(Ordering::Acquire) < 2 {
            b.poll(None);
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
        pump(&mut b, None);
        assert_eq!(b.published().roots[0].label, "scan 2");
    }
    struct Fixture(platform::Inputs);
    impl Backend for Fixture {
        fn scan(&self, cancel: &Cancel) -> (platform::Snapshot, Vec<String>) {
            (platform::scan(&self.0, cancel), Vec::new())
        }
        fn verify(&self, root: &platform::Root, _: &Cancel) -> Result<LocatedFile, String> {
            platform::verify_root(root)
        }
    }
    #[test]
    fn cached_click_keeps_owner_and_revision_then_uses_real_navigation_verification() {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let owned = base.join(format!(
            "fm-cloud-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&owned).unwrap();
        let path = owned.join("sync");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("retained.txt"), b"original").unwrap();
        let mut c = Catalog::with_backend(
            Arc::new(Fixture(platform::Inputs {
                one_drive: Some(path.clone()),
                ..Default::default()
            })),
            gate(1),
        );
        let owner = Owner {
            panel: 1,
            session: 9,
            directory_generation: 1,
        };
        c.refresh();
        pump(&mut c, Some(owner));
        let revision = c.published().revision;
        assert!(c.open("cloud:OneDrive", revision + 1, owner).is_err());
        c.open("cloud:OneDrive", revision, owner).unwrap();
        let moved = Owner {
            panel: 1,
            session: 10,
            directory_generation: 1,
        };
        let stale = pump(&mut c, Some(moved));
        assert!(stale.navigation.is_none());
        c.open("cloud:OneDrive", revision, owner).unwrap();
        let delivered = pump(&mut c, Some(owner));
        let (actual_owner, file) = delivered.navigation.unwrap();
        assert_eq!(actual_owner, owner);
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: 1,
            origin: CommandOrigin::Sidebar,
            session: actual_owner.session,
            command: SystemCommand::Open,
            files: vec![file.clone()],
        };
        assert!(
            matches!(fm_platform_windows::shell_commands::execute(0,&request,&[],&Cancel::default()),SystemOutcome::Navigate(value) if value==file)
        );
        let retained = owned.join("retained-original");
        assert!(
            path.starts_with(&owned)
                && retained.starts_with(&owned)
                && owned.parent() == Some(base.as_path())
        );
        std::fs::rename(&path, &retained).unwrap();
        std::fs::create_dir(&path).unwrap();
        c.open("cloud:OneDrive", revision, owner).unwrap();
        let rejected = pump(&mut c, Some(owner));
        assert!(rejected.navigation.is_none() && rejected.error.is_some());
        assert_eq!(
            std::fs::read(retained.join("retained.txt")).unwrap(),
            b"original"
        );
        let previous = revision;
        c.refresh();
        pump(&mut c, Some(owner));
        assert_ne!(c.published().revision, previous);
        assert!(c.open("cloud:OneDrive", previous, owner).is_err());
    }
    #[test]
    fn navigation_completion_is_discarded_after_same_tab_directory_generation_changes() {
        struct SlowOpen {
            root: platform::Root,
            entered: SyncSender<()>,
            release: Mutex<Receiver<()>>,
        }
        impl Backend for SlowOpen {
            fn scan(&self, _: &Cancel) -> (platform::Snapshot, Vec<String>) {
                (
                    platform::Snapshot {
                        roots: vec![self.root.clone()],
                        ..Default::default()
                    },
                    Vec::new(),
                )
            }
            fn verify(&self, root: &platform::Root, _: &Cancel) -> Result<LocatedFile, String> {
                self.entered.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                Ok(root.directory.clone())
            }
        }
        let (entered_tx, entered) = mpsc::sync_channel(1);
        let (release, rx) = mpsc::sync_channel(1);
        let backend = Arc::new(SlowOpen {
            root: root(r"C:\fixture".into()),
            entered: entered_tx,
            release: Mutex::new(rx),
        });
        let mut c = Catalog::with_backend(backend, gate(1));
        let owner = Owner {
            panel: 4,
            session: 8,
            directory_generation: 12,
        };
        c.refresh();
        pump(&mut c, Some(owner));
        let revision = c.published().revision;
        c.open("cloud:OneDrive", revision, owner).unwrap();
        c.poll(Some(owner));
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let changed = Owner {
            directory_generation: 13,
            ..owner
        };
        assert!(c.poll(Some(changed)).navigation.is_none());
        assert!(c.busy());
        release.send(()).unwrap();
        assert!(pump(&mut c, Some(changed)).navigation.is_none());
        assert_eq!(c.published().revision, revision);
    }
}

#[cfg(test)]
#[path="cloud_locations_custom_tests.rs"]
mod custom_tests;
