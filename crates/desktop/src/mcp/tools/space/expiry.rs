//! Sleep on OS events rather than sampling memory or waking up to poll.
//! A replacement can expire earlier than its predecessor, so it must wake us.
use super::{Arc, Cache, Mutex, Weak};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
    System::{
        Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification},
        Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
    },
};

fn own(handle: HANDLE) -> OwnedHandle {
    // Both creation APIs return a fresh handle closed with CloseHandle.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

pub(super) struct Watch {
    changed: OwnedHandle,
    pressure: Option<OwnedHandle>,
}

impl Watch {
    fn new() -> windows::core::Result<Self> {
        Ok(Self {
            changed: own(unsafe { CreateEventW(None, false, false, None)? }),
            // If the notification isn't available the deadline still applies.
            pressure: unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) }
                .ok()
                .map(own),
        })
    }

    fn wake(&self) {
        let _ = unsafe { SetEvent(HANDLE(self.changed.as_raw_handle())) };
    }

    fn low(&self) -> bool {
        self.pressure.as_ref().is_some_and(|p| unsafe {
            WaitForSingleObject(HANDLE(p.as_raw_handle()), 0) == WAIT_OBJECT_0
        })
    }

    fn run(&self, weak: Weak<Mutex<Cache>>) {
        let mut events = [HANDLE(self.changed.as_raw_handle()), HANDLE::default()];
        let count = if let Some(p) = &self.pressure {
            events[1] = HANDLE(p.as_raw_handle());
            2
        } else {
            1
        };
        let mut failed = false;
        loop {
            let remaining = {
                let Some(shared) = weak.upgrade() else { return };
                let mut cache = shared.lock().unwrap();
                // Recompute under the lock. An earlier timeout can race a refresh.
                cache.prune();
                let remaining = cache
                    .entry
                    .iter()
                    .map(|s| s.remaining())
                    .chain(cache.search.iter().map(|s| s.remaining()))
                    .chain(cache.pending.iter().map(|p| p.remaining()))
                    .min();
                if failed || remaining.is_none() {
                    cache.clear();
                    cache.watch = None;
                    return;
                }
                remaining.unwrap()
            };
            let ms = remaining.as_millis().max(1) as u32;
            failed = unsafe { WaitForMultipleObjects(&events[..count], false, ms) } == WAIT_FAILED;
        }
    }
}

impl Cache {
    pub(super) fn clear(&mut self) {
        self.entry = None;
        self.search = None;
        self.pending = None;
        self.wake();
    }

    pub(super) fn wake(&self) {
        if let Some(watch) = &self.watch {
            watch.wake();
        }
    }

    pub(super) fn prune(&mut self) {
        if self.pending.as_ref().is_some_and(|p| p.remaining().is_zero()) {
            self.pending = None;
        }
        if self.entry.as_ref().is_some_and(|s| s.remaining().is_zero()) {
            self.entry = None;
        }
        if self
            .search
            .as_ref()
            .is_some_and(|s| s.remaining().is_zero())
        {
            self.search = None;
        }
        if self.watch.as_ref().is_some_and(|w| w.low()) {
            self.clear();
        }
    }

    pub(super) fn arm(&mut self, weak: Weak<Mutex<Cache>>) -> bool {
        if let Some(watch) = &self.watch {
            watch.wake();
            return true;
        }
        let Ok(watch) = Watch::new() else {
            return false;
        };
        let watch = Arc::new(watch);
        let worker = watch.clone();
        if std::thread::Builder::new()
            .name("space-expiry".into())
            .spawn(move || worker.run(weak))
            .is_err()
        {
            return false;
        }
        self.watch = Some(watch);
        true
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn retained_bytes_determine_expiry() {
        for (bytes, seconds) in [
            ((32 << 20) - 1, 120),
            (32 << 20, 60),
            ((128 << 20) - 1, 60),
            (128 << 20, 30),
        ] {
            assert_eq!(super::super::retention(bytes).as_secs(), seconds);
        }
    }

    #[test]
    fn memory_signal_wakes_an_idle_cache() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = crate::mcp::tools::ToolContext {
            auth:crate::mcp::policy::Session::default(),
        data_dir: dir.path().to_owned(),
            settings_dir: dir.path().to_owned(),
            allowed_roots: vec![dir.path().to_owned()],
            read_only: true,
            cancel: Default::default(),
            space: Default::default(),
        };
        let event = own(unsafe { CreateEventW(None, true, false, None).unwrap() });
        let watch = Arc::new(Watch {
            pressure: Some(event),
            ..Watch::new().unwrap()
        });
        ctx.space.0.lock().unwrap().watch = Some(watch.clone());
        let result = ctx
            .space
            .query(&ctx, &serde_json::json!({"path":dir.path()}), false)
            .unwrap();
        assert_eq!(result["snapshot"]["active"], true);
        let weak = Arc::downgrade(&ctx.space.0);
        let worker = watch.clone();
        let task = std::thread::spawn(move || worker.run(weak));
        unsafe { SetEvent(HANDLE(watch.pressure.as_ref().unwrap().as_raw_handle())).unwrap() };
        let start = Instant::now();
        while !task.is_finished() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(task.is_finished());
        task.join().unwrap();
        let cache = ctx.space.0.lock().unwrap();
        assert!(cache.entry.is_none() && cache.watch.is_none());
    }
}
