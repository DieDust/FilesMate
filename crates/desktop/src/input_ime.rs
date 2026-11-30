//! A short-lived application Input lease, not a global IME configuration change.
//! Native cancellation is synchronous: never retain an HWND in a delayed task.
use std::{cell::RefCell, collections::HashMap, ffi::c_void};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

type Handle = *mut c_void;
#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: Handle) -> i32;
    fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
    fn GetFocus() -> Handle;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetCurrentProcessId() -> u32;
}
#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: Handle) -> Handle;
    fn ImmReleaseContext(hwnd: Handle, context: Handle) -> i32;
    fn ImmNotifyIME(context: Handle, action: u32, index: u32, value: u32) -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket { hwnd: isize, context: usize, thread: u32, generation: u64 }
pub(super) struct Lease { window: gpui::AnyWindowHandle, ticket: Ticket }
#[derive(Default)]
struct Owners { generation: u64, contexts: HashMap<usize, Ticket> }
impl Owners {
    fn issue(&mut self, hwnd: isize, context: usize, thread: u32) -> Option<Ticket> {
        self.generation = self.generation.checked_add(1)?;
        let lease = Ticket { hwnd, context, thread, generation: self.generation };
        // Default HIMC can be shared across windows on this thread. HWND alone
        // is not an ownership key: a newer input must supersede an older one.
        self.contexts.insert(context, lease);
        Some(lease)
    }
    fn remove(&mut self, lease: Ticket) -> bool {
        if self.contexts.get(&lease.context) != Some(&lease) { return false; }
        self.contexts.remove(&lease.context);
        true
    }
}
thread_local! { static OWNERS: RefCell<Owners> = RefCell::new(Owners::default()); }

fn owned_focused_window(hwnd: isize, thread: u32) -> bool {
    let hwnd = hwnd as Handle;
    let mut pid = 0;
    unsafe {
        !hwnd.is_null() && IsWindow(hwnd) != 0
            && thread == GetCurrentThreadId()
            && GetWindowThreadProcessId(hwnd, &mut pid) == thread
            && pid == GetCurrentProcessId() && GetFocus() == hwnd
    }
}
impl Lease {
    /// Called only from a currently focused app Input's real preedit callback.
    pub(super) fn capture(window: &gpui::Window) -> Option<Self> {
        let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window).ok()?.as_raw() else { return None; };
        let hwnd = raw.hwnd.get();
        let thread = unsafe { GetCurrentThreadId() };
        if !owned_focused_window(hwnd, thread) { return None; }
        let context = unsafe { ImmGetContext(hwnd as Handle) };
        if context.is_null() { return None; }
        let lease = OWNERS.with(|owners| owners.borrow_mut().issue(hwnd, context as usize, thread));
        unsafe { ImmReleaseContext(hwnd as Handle, context); }
        lease.map(|ticket| Self { window: window.window_handle(), ticket })
    }
    /// Commit/unmark has already ended this app composition: no native mutation.
    pub(super) fn finish(self) {
        OWNERS.with(|owners| owners.borrow_mut().remove(self.ticket));
    }
    /// Retire exactly this still-current composition, never another input/window.
    pub(super) fn cancel(self, cx: &gpui::App) -> bool {
        // Revoke before FFI and release TLS borrow before any reentrant messages.
        if !OWNERS.with(|owners| owners.borrow_mut().remove(self.ticket))
            // GPUI's generation-bearing window identity rejects recycled HWNDs.
            || !cx.windows().contains(&self.window)
            || !owned_focused_window(self.ticket.hwnd, self.ticket.thread) { return false; }
        unsafe {
            let hwnd = self.ticket.hwnd as Handle;
            let context = ImmGetContext(hwnd);
            if context.is_null() { return false; }
            let cancelled = context as usize == self.ticket.context
                // imm.h: NI_COMPOSITIONSTR=0x0015, CPS_CANCEL=0x0004.
                // CPS_COMPLETE would commit unwanted old preedit; never use it.
                && ImmNotifyIME(context, 0x0015, 0x0004, 0) != 0;
            ImmReleaseContext(hwnd, context);
            cancelled
        }
    }
}

#[cfg(test)]
mod tests {
    use ::core::prelude::v1::test;
    use super::*;
    #[test]
    fn retired_generation_cannot_cancel_a_new_input_in_the_same_window() {
        let mut owners = Owners::default();
        let old = owners.issue(10, 20, 30).unwrap();
        let new = owners.issue(10, 20, 30).unwrap();
        assert!(!owners.remove(old));
        assert!(owners.remove(new));
        assert!(!owners.remove(new));
    }
    #[test]
    fn shared_thread_context_cannot_be_cancelled_by_the_previous_window() {
        let mut owners = Owners::default();
        let first = owners.issue(10, 20, 30).unwrap();
        let second = owners.issue(11, 20, 30).unwrap();
        assert!(!owners.remove(first));
        assert!(owners.remove(second));
    }
    #[test]
    fn retiring_one_context_preserves_an_independent_window_context() {
        let mut owners = Owners::default();
        let first = owners.issue(10, 20, 30).unwrap();
        let second = owners.issue(11, 21, 30).unwrap();
        assert!(owners.remove(first));
        assert!(owners.remove(second));
    }
    #[test]
    fn a_generation_never_wraps_into_a_stale_lease() {
        let mut owners = Owners { generation: u64::MAX, ..Default::default() };
        assert!(owners.issue(10, 20, 30).is_none());
        assert!(owners.contexts.is_empty());
    }
    #[test]
    fn a_null_window_is_not_a_native_cancellation_target() {
        assert!(!owned_focused_window(0, unsafe { GetCurrentThreadId() }));
    }
}
