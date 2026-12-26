use super::{Coordinator, exiting};
use crate::{host_search, ui_icons};
use gpui::App;
use std::time::{Duration, Instant};

pub(super) const GRACE: Duration = Duration::from_secs(12);
const MINIMIZE_GRACE: Duration = Duration::from_secs(4);
const VISIBILITY_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const VISIBLE_IDLE: Duration = Duration::from_secs(45);
const VISIBLE_TRIM_INTERVAL: Duration = Duration::from_secs(60);

// Use the existing visibility poll, not an extra timer or a per-frame heap
// query. Return unused D3D allocations alongside free heap pages without
// evicting the working set, active textures or directory/preview caches.
const HEAP_QUIET: Duration = Duration::from_secs(2);
const HEAP_INTERVAL: Duration = Duration::from_secs(6);

pub(super) struct HeapIdle {
    pending: Option<Instant>,
    last: Option<Instant>,
}

impl HeapIdle {
    pub(super) fn startup(now: Instant) -> Self {
        Self { pending: Some(now), last: None }
    }

    pub(super) fn request(&mut self, now: Instant) {
        self.pending = Some(now);
    }

    fn released(&mut self, now: Instant) {
        self.pending = None;
        self.last = Some(now);
    }

    fn take_if_due(&mut self, now: Instant, quiet: bool) -> bool {
        if !quiet || self.pending.is_none_or(|at| now.saturating_duration_since(at) < HEAP_QUIET)
            || self.last.is_some_and(|at| now.saturating_duration_since(at) < HEAP_INTERVAL)
        {
            return false;
        }
        self.released(now);
        true
    }
}

struct WindowActivity {
    heap_quiet: bool,
    any_visible: bool,
    recent_input: bool,
    visible_idle: bool,
}

fn inspect_windows(cx: &mut App) -> WindowActivity {
    let mut any_visible = false;
    let mut recent_input = false;
    let mut visible_idle = true;
    let mut heap_quiet = true;
    for handle in cx.windows() {
        let (visible, active, idle_long, quiet) = handle.update(cx, |_, window, _| {
            let hwnd = host_search::native_window_handle(window);
            #[cfg(windows)]
            let shown = hwnd == 0 || fm_platform_windows::tray::actively_shown_owned_window(hwnd);
            #[cfg(not(windows))]
            let shown = true;
            if shown {
                let since = window.time_since_last_input();
                return (true, since < GRACE, since >= VISIBLE_IDLE, since >= HEAP_QUIET);
            }
            (false, false, true, true)
        }).unwrap_or((true, true, false, false));
        heap_quiet &= quiet;
        any_visible |= visible;
        recent_input |= active;
        if visible {
            visible_idle &= idle_long;
        }
    }
    WindowActivity {
        heap_quiet,
        any_visible,
        recent_input,
        visible_idle: any_visible && visible_idle,
    }
}

pub(super) fn poll(cx: &mut App) {
    if exiting() {
        return;
    }
    let now = Instant::now();
    // Periodically observe minimize/hide transitions and sustained visible idle so
    // background and minimized windows reclaim GPU, icon, text, and SQLite memory
    // automatically instead of waiting solely for window/tab close events.
    if now >= cx.global::<Coordinator>().next_memory_check {
        let activity = inspect_windows(cx);
        let coordinator = cx.global_mut::<Coordinator>();
        coordinator.next_memory_check = now + VISIBILITY_CHECK_INTERVAL;
        let became_hidden = coordinator.was_actively_shown && !activity.any_visible;
        coordinator.was_actively_shown = activity.any_visible;
        if became_hidden {
            let soon = now + MINIMIZE_GRACE;
            coordinator.memory_release_at = Some(
                coordinator
                    .memory_release_at
                    .map_or(soon, |existing| existing.min(soon)),
            );
        } else if activity.visible_idle
            && coordinator.memory_release_at.is_none()
            && coordinator
                .last_visible_trim
                .is_none_or(|at| now.duration_since(at) >= VISIBLE_TRIM_INTERVAL)
        {
            coordinator.memory_release_at = Some(now);
        }
        // A hidden window or a full cache release already has its own heap pass.
        #[cfg(windows)]
        if activity.any_visible
            && coordinator.memory_release_at.is_none_or(|at| at > now)
            && coordinator.heap_idle.take_if_due(now, activity.heap_quiet)
        {
            // With a visible window the Windows backend only asks DXGI to
            // trim unused driver resources. Keep the device and swap chain.
            cx.trim_graphics_memory();
            cx.background_executor().spawn(async { release_idle_heap_pages() }).detach();
        }
    }

    if cx.global::<Coordinator>().memory_release_at.is_none_or(|at| now < at) {
        return;
    }
    cx.global_mut::<Coordinator>().memory_release_at = None;

    let activity = inspect_windows(cx);
    let any_visible = activity.any_visible;
    cx.global_mut::<Coordinator>().was_actively_shown = any_visible;

    if !any_visible {
        ui_icons::system::release_idle_cache(cx);
        crate::views::thumbnails::flush_idle_caches(true, cx);
    }
    if activity.recent_input {
        super::schedule_memory_release(cx);
        return;
    }
    cx.global_mut::<Coordinator>().heap_idle.released(now);
    if any_visible {
        cx.global_mut::<Coordinator>().last_visible_trim = Some(now);
        crate::views::thumbnails::flush_idle_caches(false, cx);
    }
    #[cfg(windows)]
    cx.trim_graphics_memory();
    let release = cx.background_executor().spawn(async move {
        fm_application::view_thumbnails::Service::release_idle_cache();
        fm_application::image_preview::clear_prefetched_fits();
        crate::body_content::clear_idle_cache(!any_visible);
        #[cfg(feature = "experimental-native-filename-index")]
        fm_application::lertaro_query::release_native_readers_now(!any_visible);
        #[cfg(windows)]
        release_idle_heap_pages();
    });

    #[cfg(windows)]
    if !any_visible {
        cx.spawn(async move |cx| {
            release.await;
            let _ = cx.update(|cx| {
                if !exiting()
                    && cx.global::<Coordinator>().memory_release_at.is_none()
                    && !inspect_windows(cx).any_visible
                {
                    release_idle_working_set();
                }
            });
        }).detach();
        return;
    }
    release.detach();
}

#[cfg(windows)]
fn release_idle_working_set() {
    use windows::Win32::System::{ProcessStatus::K32EmptyWorkingSet, Threading::GetCurrentProcess};

    // Return resident code and data pages once after the last window goes idle.
    // The index and tray keep running, and Windows can page code back in on demand.
    unsafe { let _ = K32EmptyWorkingSet(GetCurrentProcess()); }
}

#[cfg(windows)]
fn release_idle_heap_pages() {
    use windows::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION},
    };

    let options = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // The Windows allocator can decommit unused pages retained by its heaps.
    unsafe {
        let _ = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&options).cast()),
            std::mem::size_of_val(&options),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heap_pass_is_quiet_coalesced_and_never_periodic() {
        let t = Instant::now();
        let mut heap = HeapIdle::startup(t);
        assert!(!heap.take_if_due(t, true));
        assert!(!heap.take_if_due(t + HEAP_QUIET, false));
        assert!(heap.take_if_due(t + HEAP_QUIET, true));
        heap.request(t + HEAP_QUIET);
        assert!(!heap.take_if_due(t + HEAP_QUIET * 2, true));
        let next = t + HEAP_QUIET + HEAP_INTERVAL;
        heap.request(next);
        assert!(!heap.take_if_due(next, true));
        assert!(heap.take_if_due(next + HEAP_QUIET, true));
        assert!(!heap.take_if_due(next + VISIBLE_IDLE, true));
    }

    #[test]
    fn full_release_consumes_pending_work() {
        let t = Instant::now();
        let mut heap = HeapIdle::startup(t);
        heap.released(t);
        assert!(!heap.take_if_due(t + HEAP_INTERVAL, true));
    }
}
