use std::{
    sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}, mpsc},
    time::{Duration, Instant},
};
use super::{Shared, own};
use windows::Win32::{
    Foundation::HWND,
    System::{Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize}, Variant::VARIANT},
    UI::{
        Accessibility::{CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern, TextPatternRangeEndpoint_End,
            TextPatternRangeEndpoint_Start, TreeScope_Descendants, UIA_IsTextPatternAvailablePropertyId, UIA_TextPatternId},
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_F, VK_MENU},
        WindowsAndMessaging::{GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, IsChild},
    },
};
use windows::core::BSTR;

fn window(raw: isize) -> HWND { HWND(raw as *mut _) }

static ACTIVE_REVEALS: AtomicUsize = AtomicUsize::new(0);

/// Keep provider accessibility calls off the broker's placement and liveness loop.
pub(super) struct RevealWorker {
    wake: mpsc::SyncSender<()>,
    alive: Arc<AtomicBool>,
}

impl RevealWorker {
    pub(super) fn start(proxy: isize, pid: u32, owner: isize, shared: Arc<Shared>) -> Option<Self> {
        ACTIVE_REVEALS.fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| (count < 2).then_some(count + 1)).ok()?;
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) { ACTIVE_REVEALS.fetch_sub(1, Ordering::AcqRel); }
        }
        let permit = Permit;
        let alive = Arc::new(AtomicBool::new(true));
        let running = alive.clone();
        let (wake, work) = mpsc::sync_channel(1);
        std::thread::Builder::new().name("office-preview-find".into()).spawn(move || {
            let _permit = permit;
            let valid = || running.load(Ordering::Acquire)
                && !shared.cancel.load(Ordering::Acquire)
                && shared.presented.load(Ordering::Acquire)
                && own(proxy, pid, owner);
            while work.recv().is_ok() && running.load(Ordering::Acquire) {
                let request = shared.find_match.lock().unwrap().take();
                if let Some((text, index)) = request.filter(|_| valid()) {
                    reveal(proxy, &text, index, &valid);
                }
            }
        }).ok()?;
        Some(Self { wake, alive })
    }

    pub(super) fn request(&self) { let _ = self.wake.try_send(()); }
}

impl Drop for RevealWorker {
    fn drop(&mut self) { self.alive.store(false, Ordering::Release); }
}

/// The provider owns its child keyboard focus. Observe Find only while the
/// validated preview child is focused in its own foreground window.
pub(super) fn shortcut_pressed(proxy: isize, owner: isize) -> bool {
    unsafe {
        if GetForegroundWindow() != window(owner) { return false; }
        let mut thread = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(0, &mut thread).is_err() { return false; }
        if thread.hwndFocus != window(proxy) && !IsChild(window(proxy), thread.hwndFocus).as_bool() {
            return false;
        }
        GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0
            && GetAsyncKeyState(i32::from(VK_MENU.0)) >= 0
            && GetAsyncKeyState(i32::from(VK_F.0)) < 0
    }
}

/// Reveal the range without taking selection or keyboard focus from FilesMate.
fn reveal(proxy: isize, text: &str, index: usize, valid: &impl Fn() -> bool) {
    if text.len() > 4096 { return; }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() { return; }
        let _ = reveal_range(window(proxy), &BSTR::from(text), index, valid);
        CoUninitialize();
    }
}

unsafe fn reveal_range(proxy: HWND, text: &BSTR, index: usize, valid: &impl Fn() -> bool) -> windows::core::Result<()> {
    let until = Instant::now() + Duration::from_millis(420);
    unsafe {
        let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(160)?;
        automation.SetTransactionTimeout(160)?;
        let root = automation.ElementFromHandle(proxy)?;
        let pattern = root.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).or_else(|_| {
            let condition = automation.CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true))?;
            let document = root.FindFirst(TreeScope_Descendants, &condition)?;
            document.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        })?;
        let remaining = pattern.DocumentRange()?;
        for occurrence in 0..=index {
            if Instant::now() > until || !valid() { return Ok(()); }
            let found = remaining.FindText(text, false, false)?;
            if occurrence == index {
                if valid() { found.ScrollIntoView(true)?; }
                return Ok(());
            }
            remaining.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &found, TextPatternRangeEndpoint_End)?;
        }
        Ok(())
    }
}
