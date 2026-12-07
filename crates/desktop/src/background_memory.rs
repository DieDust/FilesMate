use super::{Coordinator, exiting};
use crate::{host_search, ui_icons};
use gpui::App;
use std::time::{Duration, Instant};

pub(super) const GRACE: Duration = Duration::from_secs(12);

fn any_actively_shown(cx: &mut App) -> (bool, bool) {
    let mut any_visible = false;
    let mut recent_input = false;
    for handle in cx.windows() {
        let (visible, active) = handle.update(cx, |_, window, _| {
            let hwnd = host_search::native_window_handle(window);
            #[cfg(windows)]
            let shown = hwnd == 0 || fm_platform_windows::tray::actively_shown_owned_window(hwnd);
            #[cfg(not(windows))]
            let shown = true;
            if shown {
                return (true, window.time_since_last_input() < GRACE);
            }
            (false, false)
        }).unwrap_or((true, true));
        any_visible |= visible;
        recent_input |= active;
    }
    (any_visible, recent_input)
}

pub(super) fn poll(cx: &mut App) {
    if exiting() || cx.global::<Coordinator>().memory_release_at.is_none_or(|at| Instant::now() < at) {
        return;
    }
    cx.global_mut::<Coordinator>().memory_release_at = None;

    let (any_visible, recent_input) = any_actively_shown(cx);

    if !any_visible {
        ui_icons::system::release_idle_cache(cx);
        crate::views::thumbnails::flush_idle_caches(true, cx);
    }
    if recent_input {
        super::schedule_memory_release(cx);
        return;
    }
    if any_visible {
        crate::views::thumbnails::flush_idle_caches(false, cx);
    }
    #[cfg(windows)]
    cx.trim_graphics_memory();
    let release = cx.background_executor().spawn(async {
        fm_application::view_thumbnails::Service::release_idle_cache();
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
                    && !any_actively_shown(cx).0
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
