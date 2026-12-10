use super::{Coordinator, exiting};
use crate::{host_search, ui_icons};
use gpui::App;
use std::time::{Duration, Instant};

pub(super) const GRACE: Duration = Duration::from_secs(12);
const MINIMIZE_GRACE: Duration = Duration::from_secs(4);
const VISIBILITY_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const VISIBLE_IDLE: Duration = Duration::from_secs(45);
const VISIBLE_TRIM_INTERVAL: Duration = Duration::from_secs(60);

struct WindowActivity {
    any_visible: bool,
    recent_input: bool,
    visible_idle: bool,
}

fn inspect_windows(cx: &mut App) -> WindowActivity {
    let mut any_visible = false;
    let mut recent_input = false;
    let mut visible_idle = true;
    for handle in cx.windows() {
        let (visible, active, idle_long) = handle.update(cx, |_, window, _| {
            let hwnd = host_search::native_window_handle(window);
            #[cfg(windows)]
            let shown = hwnd == 0 || fm_platform_windows::tray::actively_shown_owned_window(hwnd);
            #[cfg(not(windows))]
            let shown = true;
            if shown {
                let since = window.time_since_last_input();
                return (true, since < GRACE, since >= VISIBLE_IDLE);
            }
            (false, false, true)
        }).unwrap_or((true, true, false));
        any_visible |= visible;
        recent_input |= active;
        if visible {
            visible_idle &= idle_long;
        }
    }
    WindowActivity {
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
