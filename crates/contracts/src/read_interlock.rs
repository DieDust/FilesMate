//! Process-local read admission. Mutation workers wait for actual owned handle release.
use crate::Cancel;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock, mpsc::SyncSender},
    time::{Duration, Instant},
};

pub fn path_key(path: &Path) -> String {
    #[cfg(windows)]
    let mut units = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect::<Vec<_>>()
    };
    #[cfg(not(windows))]
    let mut units = path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
    if units.starts_with(&[92, 92, 63, 92]) {
        units.drain(..4);
        if units.starts_with(&[85, 78, 67, 92]) {
            units.splice(..4, [92, 92]);
        }
    }
    for u in &mut units {
        if *u == 47 {
            *u = 92;
        }
    }
    while units.last() == Some(&92) {
        units.pop();
    }
    let mut out = String::new();
    for u in char::decode_utf16(units) {
        match u {
            Ok(c) => {
                for lower in c.to_lowercase() {
                    for u in lower.encode_utf16(&mut [0; 2]) {
                        out.push_str(&format!("{u:04x}"));
                    }
                }
            }
            Err(e) => out.push_str(&format!("{:04x}", e.unpaired_surrogate())),
        }
    }
    out
}
fn under(path: &str, root: &str) -> bool {
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with("005c"))
}
fn overlaps(a: &str, b: &str) -> bool {
    under(a, b) || under(b, a)
}
struct Active {
    key: String,
    recursive: bool,
    cancel: Cancel,
    watch_wake: Option<SyncSender<()>>,
}
#[derive(Default)]
struct State {
    next: u64,
    reads: HashMap<u64, Active>,
    pauses: HashMap<u64, Vec<String>>,
}
#[derive(Default)]
pub struct ReadInterlock {
    state: Mutex<State>,
    changed: Condvar,
    participant: Mutex<Option<Arc<dyn RemoteReadPause>>>,
}
/// Optional read-only worker participation. ACK means its owned handles released.
pub trait RemoteReadPause: Send + Sync {
    fn pause(&self, paths: &[PathBuf], cancel: &Cancel) -> Result<Box<dyn Send>, String>;
}
pub fn file_reads() -> &'static Arc<ReadInterlock> {
    static SHARED: OnceLock<Arc<ReadInterlock>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(ReadInterlock::default()))
}

/// Long-lived readers that yield for device removal. An ordinary file rename
/// must not interrupt the filename index's watch of an entire drive.
pub fn volume_reads() -> &'static Arc<ReadInterlock> {
    static SHARED: OnceLock<Arc<ReadInterlock>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(ReadInterlock::default()))
}

pub fn path_on_volume(path: &Path, volume_root: &Path) -> bool {
    under(&path_key(path), &path_key(volume_root))
}
fn blocked(s: &State, key: &str, recursive: bool) -> bool {
    s.pauses
        .values()
        .flatten()
        .any(|p| under(key, p) || (recursive && under(p, key)))
}
impl ReadInterlock {
    pub fn attach(&self, participant: Arc<dyn RemoteReadPause>) -> Result<(), String> {
        let mut slot = self.participant.lock().map_err(|e| e.to_string())?;
        if slot.is_some() {
            return Err("read-only worker pause participant already attached".into());
        }
        *slot = Some(participant);
        Ok(())
    }
    pub fn paused(&self, path: &Path, recursive: bool) -> bool {
        self.state
            .lock()
            .map(|s| blocked(&s, &path_key(path), recursive))
            .unwrap_or(true)
    }
    pub fn enter(
        self: &Arc<Self>,
        path: &Path,
        recursive: bool,
        parent: &Cancel,
    ) -> Result<ReadGuard, String> {
        self.enter_impl(path, recursive, parent, false, None)
    }
    /// A directory watch holds an OS handle even when the worker is asleep.
    /// Wake the owner on both edges of a pause. Only dropping its read guard
    /// after native close can allow the mutation to proceed.
    pub fn enter_watch(
        self: &Arc<Self>,
        path: &Path,
        wake: &SyncSender<()>,
    ) -> Result<ReadGuard, String> {
        self.enter_impl(path, true, &Cancel::default(), false, Some(wake))
    }
    /// For explicit identity refreshes on a worker. Keep the request queued
    /// through a file operation, while allowing newer navigation to cancel it.
    pub fn enter_after_pause(
        self: &Arc<Self>,
        path: &Path,
        recursive: bool,
        parent: &Cancel,
    ) -> Result<ReadGuard, String> {
        self.enter_impl(path, recursive, parent, true, None)
    }
    fn enter_impl(
        self: &Arc<Self>, path: &Path, recursive: bool, parent: &Cancel, wait: bool,
        watch_wake: Option<&SyncSender<()>>,
    ) -> Result<ReadGuard, String> {
        let key = path_key(path);
        let mut s = self.state.lock().map_err(|e| e.to_string())?;
        while blocked(&s, &key, recursive) {
            if !wait {
                return Err("related reads are paused for a captured file operation".into());
            }
            if parent.is_cancelled() {
                return Err("read cancelled while waiting for a file operation".into());
            }
            s = self.changed.wait_timeout(s, Duration::from_millis(50))
                .map_err(|e| e.to_string())?.0;
        }
        if wait && parent.is_cancelled() {
            return Err("read cancelled".into());
        }
        if s.reads.len() >= 256 {
            return Err("owned read lease budget exhausted (256)".into());
        }
        s.next += 1;
        let id = s.next;
        let cancel = parent.child();
        s.reads.insert(
            id,
            Active {
                key,
                recursive,
                cancel: cancel.clone(),
                watch_wake: watch_wake.cloned(),
            },
        );
        Ok(ReadGuard {
            owner: self.clone(),
            id,
            cancel,
        })
    }
    /// Called only by a serialized mutation worker, never by GPUI. No mutation has started.
    pub fn pause(
        self: &Arc<Self>,
        paths: &[PathBuf],
        cancel: &Cancel,
    ) -> Result<PauseGuard, String> {
        if paths.is_empty() || paths.len() > 1025 {
            return Err("invalid read pause scope".into());
        }
        let keys = paths.iter().map(|p| path_key(p)).collect::<Vec<_>>();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut s = self.state.lock().map_err(|e| e.to_string())?;
        while s
            .pauses
            .values()
            .flatten()
            .any(|p| keys.iter().any(|k| overlaps(p, k)))
        {
            if cancel.is_cancelled() || Instant::now() >= deadline {
                return Err("related file operation is busy; no mutation performed".into());
            }
            s = self
                .changed
                .wait_timeout(s, Duration::from_millis(10))
                .map_err(|e| e.to_string())?
                .0;
        }
        s.next += 1;
        let id = s.next;
        s.pauses.insert(id, keys.clone());
        let mut watches = Vec::new();
        for r in s.reads.values() {
            if keys
                .iter()
                .any(|k| under(&r.key, k) || (r.recursive && under(k, &r.key)))
            {
                r.cancel.cancel();
                if let Some(wake) = &r.watch_wake {
                    let _ = wake.try_send(());
                    watches.push(wake.clone());
                }
            }
        }
        let mut guard = PauseGuard {
            owner: self.clone(),
            id,
            remote: None,
            watches,
        };
        while s.reads.values().any(|r| {
            keys.iter()
                .any(|k| under(&r.key, k) || (r.recursive && under(k, &r.key)))
        }) {
            if cancel.is_cancelled() || Instant::now() >= deadline {
                drop(s);
                drop(guard);
                return Err("owned reads did not release within 3 seconds; no mutation performed; retry requires a new command".into());
            }
            s = self
                .changed
                .wait_timeout(s, Duration::from_millis(10))
                .map_err(|e| e.to_string())?
                .0;
        }
        drop(s);
        let participant = self.participant.lock().map_err(|e| e.to_string())?.clone();
        if let Some(participant) = participant {
            guard.remote = Some(participant.pause(paths, cancel)?);
        }
        Ok(guard)
    }
}
pub struct ReadGuard {
    owner: Arc<ReadInterlock>,
    id: u64,
    pub cancel: Cancel,
}
impl Drop for ReadGuard {
    fn drop(&mut self) {
        if let Ok(mut s) = self.owner.state.lock() {
            s.reads.remove(&self.id);
            self.owner.changed.notify_all();
        }
    }
}
pub struct PauseGuard {
    owner: Arc<ReadInterlock>,
    id: u64,
    remote: Option<Box<dyn Send>>,
    watches: Vec<SyncSender<()>>,
}
impl Drop for PauseGuard {
    fn drop(&mut self) {
        self.remote.take();
        if let Ok(mut s) = self.owner.state.lock() {
            s.pauses.remove(&self.id);
            self.owner.changed.notify_all();
        }
        for wake in &self.watches {
            let _ = wake.try_send(());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watch_wakes_on_both_edges_and_pause_still_waits_for_close() {
        let gate = Arc::new(ReadInterlock::default());
        let path = PathBuf::from(r"Q:\owned\incoming");
        let (wake, events) = std::sync::mpsc::sync_channel(1);
        let lease = gate.enter_watch(&path, &wake).unwrap();
        let (other, unrelated) = std::sync::mpsc::sync_channel(1);
        let _other = gate.enter_watch(Path::new(r"Q:\owned\incoming2"), &other).unwrap();
        let worker_gate = gate.clone();
        let child = path.join("rename.txt");
        let worker = std::thread::spawn(move || worker_gate.pause(&[child], &Cancel::default()).unwrap());
        events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(lease.cancel.is_cancelled());
        assert!(!worker.is_finished());
        drop(lease);
        let pause = worker.join().unwrap();
        assert!(gate.enter_watch(&path, &wake).is_err());
        assert!(events.try_recv().is_err());
        drop(pause);
        events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(gate.enter_watch(&path, &wake).is_ok());
        assert!(unrelated.try_recv().is_err());
    }

    #[test]
    fn refresh_waits_for_mutation_and_a_superseded_refresh_can_cancel() {
        let gate = Arc::new(ReadInterlock::default());
        let path = PathBuf::from(r"Q:\owned\incoming");
        let pause = gate.pause(std::slice::from_ref(&path), &Cancel::default()).unwrap();
        let cancel = Cancel::default();
        let cancelled = cancel.clone();
        let queued = gate.clone();
        let target = path.clone();
        let stale = std::thread::spawn(move || queued.enter_after_pause(&target, false, &cancelled));
        cancel.cancel();
        assert!(stale.join().unwrap().is_err());
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let queued = gate.clone();
        let refresh = std::thread::spawn(move || {
            send.send(queued.enter_after_pause(&path, false, &Cancel::default())).unwrap();
        });
        assert!(receive.recv_timeout(Duration::from_millis(80)).is_err());
        drop(pause);
        assert!(receive.recv_timeout(Duration::from_secs(1)).unwrap().is_ok());
        refresh.join().unwrap();
    }
    #[test]
    fn pause_waits_for_release_and_child_cancel_keeps_session_alive() {
        let gate = Arc::new(ReadInterlock::default());
        let session = Cancel::default();
        let read = gate
            .enter(Path::new(r"E:\samples\tree\child"), true, &session)
            .unwrap();
        let local = read.cancel.clone();
        let other = gate
            .enter(Path::new(r"Z:\unrelated"), true, &Cancel::default())
            .unwrap();
        let g = gate.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            tx.send(g.pause(&[PathBuf::from(r"E:\samples\tree")], &Cancel::default()))
                .unwrap()
        });
        let end = Instant::now() + Duration::from_secs(1);
        while !local.is_cancelled() && Instant::now() < end {
            std::thread::yield_now();
        }
        assert!(local.is_cancelled());
        assert!(!session.is_cancelled());
        assert!(rx.try_recv().is_err());
        assert!(
            gate.enter(Path::new(r"e:\samples\tree\new"), false, &session)
                .is_err()
        );
        drop(read);
        let pause = rx.recv_timeout(Duration::from_secs(1)).unwrap().unwrap();
        assert!(!other.cancel.is_cancelled());
        drop(pause);
        worker.join().unwrap();
        assert!(
            gate.enter(Path::new(r"E:\samples\tree"), true, &session)
                .is_ok()
        );
        assert!(!gate.paused(Path::new(r"E:\samples\tree-other"), false));
    }
}
