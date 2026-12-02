use super::{Coordinator, exiting, window_in_tray};
use crate::{Browser, TabKind, host_search, ui_icons, workspace_host};
use fm_contracts::DIRECTORY_PAGE;
use gpui::{App, Context, Window};
use std::time::{Duration, Instant};

pub(super) const GRACE: Duration = Duration::from_secs(12);

pub(super) fn poll(cx: &mut App) {
    if exiting() || cx.global::<Coordinator>().memory_release_at.is_none_or(|at| Instant::now() < at) {
        return;
    }
    cx.global_mut::<Coordinator>().memory_release_at = None;

    let mut any_visible = false;
    for handle in cx.windows() {
        let visible = handle.update(cx, |root, window, cx| {
            let hwnd = host_search::native_window_handle(window);
            if hwnd == 0 || fm_platform_windows::tray::visible_owned_window(hwnd) {
                return true;
            }
            if window_in_tray(hwnd, cx) {
                if let Ok(browser) = root.clone().downcast::<Browser>() {
                    browser.update(cx, |browser, cx| browser.release_background_view(window, cx));
                } else if let Ok(host) = root.downcast::<workspace_host::Host>() {
                    host.update(cx, |host, cx| {
                        for panel in &host.topology.panels {
                            panel.content.update(cx, |browser, cx| browser.release_background_view(window, cx));
                        }
                    });
                }
            }
            false
        }).unwrap_or(true);
        any_visible |= visible;
    }

    if !any_visible {
        ui_icons::system::release_idle_cache(cx);
        cx.background_executor().spawn(async {
            fm_application::view_thumbnails::Service::release_idle_cache();
        }).detach();
        #[cfg(windows)]
        cx.trim_graphics_memory();
    }
}

impl Browser {
    fn release_background_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suspend_view_thumbnails(cx);
        self.flush_view_thumbnail_atlas(window, cx);
        self.selected_file.borrow_mut().inspector_images.clear(cx);
        for tab in &mut self.tabs {
            if tab.media.is_none() && (tab.image.is_some() || tab.panes.inspector_request.ticket().is_some()) {
                workspace_host::release_inspector(tab, cx);
            }
            if tab.kind == TabKind::Directory && tab.directory_projection_current() {
                // Keep the current viewport and selection ready for the first frame back.
                let first = tab.top / DIRECTORY_PAGE * DIRECTORY_PAGE;
                let end = first.saturating_add(2 * DIRECTORY_PAGE);
                let selected = tab.view.as_ref().and_then(|view| view.primary_index);
                tab.cache.retain(|index, _| (first..end).contains(index) || Some(*index) == selected);
                tab.selection_fresh.retain(|index| tab.cache.contains_key(index));
            }
            for peer in &tab.panes.model.peers {
                peer.update(cx, |browser, cx| browser.release_background_view(window, cx));
            }
        }
    }
}
