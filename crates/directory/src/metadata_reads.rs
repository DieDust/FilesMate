//! Bounded exact metadata reads. The parent scan retains its native budget until
//! every child returns, including when a driver ignores cancellation.
use fm_contracts::{Cancel, Entry};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

pub const BATCH: usize = 64;
type Job = Vec<(usize, PathBuf)>;
type Reply = (usize, io::Result<Entry>);
type Inspect = Arc<dyn Fn(&Path) -> io::Result<Entry> + Send + Sync>;
pub struct MetadataReads {
    jobs: Vec<mpsc::SyncSender<Job>>,
    replies: Option<mpsc::Receiver<Reply>>,
    threads: Vec<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    cancel: Cancel,
}
impl MetadataReads {
    pub fn new(workers: usize, cancel: Cancel) -> io::Result<Self> {
        Self::with_inspect(workers, cancel, Arc::new(fm_platform_windows::inspect))
    }
    fn with_inspect(workers: usize, cancel: Cancel, inspect: Inspect) -> io::Result<Self> {
        assert!((1..=2).contains(&workers));
        let (tx, rx) = mpsc::sync_channel(BATCH);
        let mut pool = Self {
            jobs: Vec::new(),
            replies: Some(rx),
            threads: Vec::new(),
            stop: Arc::new(AtomicBool::new(false)),
            cancel,
        };
        for index in 0..workers {
            let (job_tx, job_rx) = mpsc::sync_channel::<Job>(1);
            let reply = tx.clone();
            let stop = pool.stop.clone();
            let cancel = pool.cancel.clone();
            let inspect = inspect.clone();
            let worker = thread::Builder::new()
                .name(format!("fm-metadata-{index}"))
                .spawn(move || {
                    while let Ok(batch) = job_rx.recv() {
                        for (index, path) in batch {
                            if stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                                return;
                            }
                            let value =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    inspect(&path)
                                }))
                                .unwrap_or_else(|_| {
                                    Err(io::Error::other("metadata worker panicked"))
                                });
                            if reply.send((index, value)).is_err() {
                                return;
                            }
                        }
                    }
                })?;
            pool.jobs.push(job_tx);
            pool.threads.push(worker);
        }
        Ok(pool)
    }
    pub fn read(&self, paths: &[PathBuf]) -> io::Result<Vec<io::Result<Entry>>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if paths.len() > BATCH {
            return Err(io::Error::other("metadata batch exceeds budget"));
        }
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("directory read cancelled"));
        }
        let mut jobs = vec![Vec::new(); self.jobs.len()];
        for (index, path) in paths.iter().enumerate() {
            jobs[index % self.jobs.len()].push((index, path.clone()));
        }
        for (sender, job) in self.jobs.iter().zip(jobs) {
            sender
                .try_send(job)
                .map_err(|_| io::Error::other("metadata worker queue unavailable"))?;
        }
        let mut results: Vec<_> = (0..paths.len()).map(|_| None).collect();
        let mut received = 0;
        while received < paths.len() {
            if self.cancel.is_cancelled() {
                return Err(io::Error::other("directory read cancelled"));
            }
            match self
                .replies
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_millis(5))
            {
                Ok((index, value)) if index < results.len() && results[index].is_none() => {
                    results[index] = Some(value);
                    received += 1;
                }
                Ok(_) => return Err(io::Error::other("invalid metadata worker response")),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("metadata workers stopped"));
                }
            }
        }
        Ok(results.into_iter().map(Option::unwrap).collect())
    }
}
impl Drop for MetadataReads {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.replies.take(); // A producer blocked on the bounded reply queue can exit.
        self.jobs.clear();
        for worker in &self.threads {
            let _ = fm_platform_windows::cancel_thread_io(worker);
        }
        for worker in self.threads.drain(..) {
            let _ = worker.join();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_result_order_errors_and_bounds() {
        let pool = MetadataReads::with_inspect(
            2,
            Cancel::default(),
            Arc::new(|path| {
                if path == Path::new("slow") {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(io::Error::other(path.to_string_lossy().to_string()))
            }),
        )
        .unwrap();
        let values = pool.read(&["slow".into(), "fast".into()]).unwrap();
        let messages: Vec<_> = values
            .into_iter()
            .map(|v| v.unwrap_err().to_string())
            .collect();
        assert_eq!(messages, ["slow", "fast"]);
        assert!(pool.read(&vec![PathBuf::new(); BATCH + 1]).is_err());
    }
    #[test]
    fn cancellation_joins_owned_native_calls_before_returning_budget() {
        let cancel = Cancel::default();
        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let finished = Arc::new(AtomicBool::new(false));
        let marker = finished.clone();
        let pool = MetadataReads::with_inspect(
            1,
            cancel.clone(),
            Arc::new(move |_| {
                entered_tx.send(()).unwrap();
                thread::sleep(Duration::from_millis(80)); // Controlled non-interruptible call.
                marker.store(true, Ordering::Release);
                Err(io::Error::other("returned"))
            }),
        )
        .unwrap();
        let cancelling = thread::spawn(move || {
            entered_rx.recv().unwrap();
            cancel.cancel();
        });
        assert!(pool.read(&[PathBuf::new()]).is_err());
        drop(pool);
        cancelling.join().unwrap();
        assert!(finished.load(Ordering::Acquire));
    }
}
