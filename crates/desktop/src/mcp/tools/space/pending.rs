//! At most one read-only disk walk per connection. A pending scan is never
//! usable as a snapshot or as evidence that a file can be modified.
use super::*;
use std::sync::{Condvar, MutexGuard, atomic::Ordering};

const IDLE: Duration = Duration::from_secs(120);
const MAX_WAIT_MS: u64 = 45_000;

pub(super) fn wait_time(args: &Value, resume: bool) -> Result<Duration, String> {
    let ms = match args.get("wait_ms") {
        None if resume => MAX_WAIT_MS,
        None => 15_000,
        Some(v) => v
            .as_u64()
            .filter(|n| *n <= MAX_WAIT_MS)
            .ok_or("wait_ms must be an integer from 0 to 45000.")?,
    };
    Ok(Duration::from_millis(ms))
}

pub(super) struct Scan {
    pub(super) id: String,
    pub(super) path: PathBuf,
    start: Instant,
    deadline: Instant,
    progress: Arc<scan::Progress>,
    stop: Cancel,
    ready: Arc<Condvar>,
    result: Option<Result<(Snapshot, Value), String>>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.cancel();
        self.ready.notify_all();
    }
}

impl Scan {
    pub(super) fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub(super) fn status(&self) -> Value {
        json!({
            "status": if self.result.is_some() { "ready" } else { "scanning" },
            "scan_id":self.id,
            "elapsed_ms":self.start.elapsed().as_millis() as u64,
            "expires_in_ms":self.remaining().as_millis() as u64,
            "progress":{
                "files":self.progress.files.load(Ordering::Relaxed),
                "folders":self.progress.dirs.load(Ordering::Relaxed),
                "bytes":self.progress.bytes.load(Ordering::Relaxed)
            }
        })
    }
}

impl Session {
    pub(super) fn start_scan(
        &self,
        cache: &mut Cache,
        path: PathBuf,
        args: &Value,
        cleanup: bool,
        cancel: &Cancel,
    ) -> Result<(), String> {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        cache.entry = None;
        cache.serial += 1;
        let id = format!(
            "scan-{:x}-{:x}-{:x}",
            std::process::id(),
            now_ms(),
            cache.serial
        );
        let progress = Arc::new(scan::Progress::default());
        let stop = cancel.child();
        let start = Instant::now();
        let job = Scan {
            id: id.clone(),
            path: path.clone(),
            start,
            deadline: start + IDLE,
            progress: progress.clone(),
            stop: stop.clone(),
            ready: Arc::new(Condvar::new()),
            result: None,
        };
        // Keep the original filters. A continuation only needs the path and ticket.
        let args = args.clone();
        let weak = Arc::downgrade(&self.0);
        if !cache.arm(weak.clone()) {
            return Err("Unable to schedule space scan expiry.".into());
        }
        std::thread::Builder::new()
            .name("mcp-space".into())
            .spawn(move || {
                // No session lock during I/O, hard-link accounting, ranking or cleanup filtering.
                let result = (|| {
                    let (tree, audit) = scan::audited_with_progress(&path, &stop, &progress)
                        .map_err(|f| format!("Space scan failed: {}", f.label()))?;
                    let mut snap = Snapshot {
                        tree,
                        audit,
                        created: Instant::now(),
                        id: format!("inventory-{id}"),
                        summaries: VecDeque::new(),
                        candidates: VecDeque::new(),
                    };
                    let out = snap.render(0, &args, cleanup, &stop)?;
                    Ok((snap, out))
                })();
                let Some(shared) = weak.upgrade() else { return };
                let mut cache = shared.lock().unwrap();
                // A cancelled, replaced or invalidated scan must never publish late.
                let Some(current) = cache.pending.as_mut().filter(|p| p.id == id) else {
                    return;
                };
                current.deadline = Instant::now()
                    + result
                        .as_ref()
                        .map_or(IDLE, |(snap, _)| retention(snap.estimated_bytes()));
                current.result = Some(result);
                current.ready.notify_all();
                cache.wake();
            })
            .map_err(|e| format!("Cannot start space scan: {e}"))?;
        cache.pending = Some(job);
        Ok(())
    }

    pub(super) fn wait_for_scan(
        &self,
        mut cache: MutexGuard<'_, Cache>,
        cancel: &Cancel,
        wait: Duration,
        key: &str,
    ) -> Result<Value, String> {
        let end = Instant::now() + wait;
        let current = cache.pending.as_mut().unwrap();
        if current.result.is_none() {
            // A caller that resumes just before idle expiry owns a full wait.
            current.deadline = Instant::now() + IDLE;
        }
        let ticket = current.id.clone();
        loop {
            let Some(job) = cache.pending.as_mut().filter(|p| p.id == ticket) else {
                return Err("Scan cancelled or expired. No scan performed.".into());
            };
            if cancel.is_cancelled() || job.stop.is_cancelled() {
                cache.pending = None;
                cache.wake();
                return Err("Cancelled".into());
            }
            if let Some(result) = job.result.take() {
                let start = job.start;
                cache.pending = None;
                cache.wake();
                let (mut snap, output) = result?;
                if snap.tree.checked_location(0).is_none() {
                    return Err("Space scan root changed. Result discarded.".into());
                }
                // Snapshot reuse time starts on delivery, not at scan start.
                snap.created = Instant::now();
                cache.entry = Some(snap);
                return Ok(self.publish(&mut cache, output, false, true, start));
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                job.deadline = Instant::now() + IDLE;
                let mut progress = job.status();
                progress["continue_with"] = json!({(key):job.path, "scan_id":job.id});
                return Ok(progress);
            }
            let ready = job.ready.clone();
            // Cancellation notifications arrive on the stdin thread without taking this lock.
            cache = ready
                .wait_timeout(cache, left.min(Duration::from_millis(100)))
                .unwrap()
                .0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abandoned_scan_expires_and_invalidates_its_cancellation_token() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = ToolContext {
            auth: crate::mcp::policy::Session::default(),
            data_dir: tmp.path().to_owned(),
            settings_dir: tmp.path().to_owned(),
            allowed_roots: vec![tmp.path().to_owned()],
            read_only: true,
            cancel: Default::default(),
            space: Default::default(),
        };
        let res = ctx
            .space
            .query(&ctx, &json!({"path":tmp.path(),"wait_ms":0}), false)
            .unwrap();
        let stop = {
            let mut cache = ctx.space.0.lock().unwrap();
            let job = cache.pending.as_mut().unwrap();
            let stop = job.stop.clone();
            job.deadline = Instant::now();
            cache.prune();
            assert!(cache.pending.is_none() && cache.entry.is_none());
            stop
        };
        assert!(stop.is_cancelled());
        assert!(!ctx.cancel.is_cancelled());
        assert!(ctx.space.query(&ctx, &res["continue_with"], false).is_err());
        assert!(ctx.space.status().get("space_scan").is_none());
    }
}
