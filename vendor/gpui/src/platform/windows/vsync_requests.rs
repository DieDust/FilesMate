// Modified by the FilesMate contributors.

use std::time::Duration;

use parking_lot::{Condvar, Mutex};
use smallvec::SmallVec;

type Windows = SmallVec<[isize; 4]>;

#[derive(Default)]
pub(crate) struct VSyncRequests {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    windows: Windows,
    stopped: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    Frame,
    CheckDevice,
    Stop,
}

impl VSyncRequests {
    pub(crate) fn request(&self, hwnd: isize) {
        let mut state = self.state.lock();
        if state.stopped || state.windows.contains(&hwnd) {
            return;
        }
        let wake = state.windows.is_empty();
        state.windows.push(hwnd);
        if wake {
            self.changed.notify_one();
        }
    }

    pub(crate) fn wait(&self, device_check_interval: Duration) -> Wake {
        let mut state = self.state.lock();
        self.changed.wait_while_for(
            &mut state,
            |state| !state.stopped && state.windows.is_empty(),
            device_check_interval,
        );
        if state.stopped {
            Wake::Stop
        } else if state.windows.is_empty() {
            Wake::CheckDevice
        } else {
            Wake::Frame
        }
    }

    /// Drain after vblank so requests made while waiting share this frame.
    pub(crate) fn take_windows(&self) -> Windows {
        std::mem::take(&mut self.state.lock().windows)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.state.lock().stopped
    }

    pub(crate) fn stop(&self) {
        let mut state = self.state.lock();
        state.stopped = true;
        state.windows.clear();
        self.changed.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_requests_until_vblank_and_rearms_after_a_batch() {
        let frames = VSyncRequests::default();
        frames.request(12);
        frames.request(12);
        assert_eq!(frames.wait(Duration::ZERO), Wake::Frame);
        frames.request(17);
        assert_eq!(frames.take_windows().as_slice(), &[12, 17]);
        assert_eq!(frames.wait(Duration::ZERO), Wake::CheckDevice);
        frames.request(12);
        assert_eq!(frames.take_windows().as_slice(), &[12]);
    }

    #[test]
    fn request_wakes_an_idle_worker() {
        let frames = VSyncRequests::default();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| frames.wait(Duration::from_secs(2)));
            frames.request(12);
            assert_eq!(worker.join().unwrap(), Wake::Frame);
        });
    }

    #[test]
    fn shutdown_drops_pending_frames_and_wakes_the_worker() {
        let frames = VSyncRequests::default();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| frames.wait(Duration::from_secs(2)));
            frames.stop();
            frames.request(12);
            assert_eq!(worker.join().unwrap(), Wake::Stop);
        });
        assert!(frames.take_windows().is_empty());
    }
}
