//! Passive diagnostics for our own HWND. No input injection or settings changes.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
pub fn pin_preview(hwnd: isize, pinned: bool) -> windows::core::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };
    if hwnd == 0 {
        return Ok(());
    }
    unsafe {
        SetWindowPos(
            HWND(hwnd as *mut _),
            Some(if pinned { HWND_TOPMOST } else { HWND_NOTOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        )
    }
}

const ID: usize = 0x464d4f42;
type Subclass = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: HWND, callback: Option<Subclass>, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: HWND, callback: Option<Subclass>, id: usize) -> i32;
    fn DefSubclassProc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT;
}
#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct CandidatePosition {
    pub index: u32,
    pub style: u32,
    pub x: i32,
    pub y: i32,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, serde::Serialize)]
pub struct CompositionPosition { pub style:u32, pub x:i32, pub y:i32, pub left:i32, pub top:i32, pub right:i32, pub bottom:i32 }
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, serde::Serialize)]
pub struct CharacterPosition { pub size:u32, pub character:u32, pub x:i32, pub y:i32, pub line_height:u32, pub left:i32, pub top:i32, pub right:i32, pub bottom:i32 }
unsafe fn character_position(message:u32, w:WPARAM, l:LPARAM) -> Option<CharacterPosition> {
    if message != 0x288 || w.0 != 6 || l.0 == 0 { return None; }
    let ptr=l.0 as *const CharacterPosition;
    if unsafe { (*ptr).size } < std::mem::size_of::<CharacterPosition>() as u32 { return None; }
    Some(unsafe { std::ptr::read_unaligned(ptr) })
}
#[link(name = "imm32")]
unsafe extern "system" {
    fn ImmGetContext(hwnd: HWND) -> isize;
    fn ImmReleaseContext(hwnd: HWND, himc: isize) -> i32;
    fn ImmGetOpenStatus(himc: isize) -> i32;
    fn ImmGetCompositionStringW(
        himc: isize,
        index: u32,
        data: *mut std::ffi::c_void,
        bytes: u32,
    ) -> i32;
    fn ImmGetCandidateWindow(himc: isize, index: u32, form: *mut CandidatePosition) -> i32;
    fn ImmGetCompositionWindow(himc: isize, form: *mut CompositionPosition) -> i32;
}
#[derive(Debug)]
pub struct NativeEvent {
    pub timestamp_micros: u64,
    pub return_value: isize,
    pub composition: Option<CompositionPosition>,
    pub request_before: Option<CharacterPosition>,
    pub request_after: Option<CharacterPosition>,
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub ime_open: Option<bool>,
    pub composition_bytes: Option<i32>,
    pub result_bytes: Option<i32>,
    pub candidate: Option<CandidatePosition>,
}
struct Sink {
    tx: SyncSender<NativeEvent>,
    dropped: Arc<AtomicU64>,
}
pub struct Observer {
    pub rx: Receiver<NativeEvent>,
    pub dropped: Arc<AtomicU64>,
}
/// Call only on the thread owning this HWND. The subclass owns its sink until
/// WM_NCDESTROY; dropping the receiver never leaves a dangling native pointer.
pub fn attach(handle: isize) -> std::io::Result<Observer> {
    let (tx, rx) = mpsc::sync_channel(64);
    let dropped = Arc::new(AtomicU64::new(0));
    let sink = Box::into_raw(Box::new(Sink {
        tx,
        dropped: dropped.clone(),
    }));
    if unsafe { SetWindowSubclass(HWND(handle as *mut _), Some(callback), ID, sink as usize) } == 0
    {
        unsafe {
            drop(Box::from_raw(sink));
        }
        return Err(std::io::Error::last_os_error());
    }
    Ok(Observer { rx, dropped })
}
unsafe extern "system" fn callback(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    let request_before = unsafe { character_position(message,w,l) };
    let result = unsafe { DefSubclassProc(hwnd, message, w, l) };
    if message == 0x82 {
        // WM_NCDESTROY
        unsafe {
            RemoveWindowSubclass(hwnd, Some(callback), ID);
            drop(Box::from_raw(data as *mut Sink));
        }
        return result;
    }
    // The observer is attached only when --trace is enabled. Keep text keys
    // out of this diagnostic: modifier transitions and button messages are
    // sufficient to distinguish native delivery from GPUI row dispatch.
    let modifier_key = matches!(message, 0x100 | 0x101 | 0x104 | 0x105)
        && matches!(w.0, 0x10..=0x12 | 0x5b | 0x5c | 0xa0..=0xa5);
    if modifier_key || matches!(
        message,
        0x3 | 0x5 | 0x7 | 0x8 | 0xd | 0x3d | 0x51 | 0x10d | 0x10e | 0x10f | 0x282 | 0x283 | 0x288 | 0x2e0
            | 0x201 | 0x202
    ) {
        let mut event = NativeEvent {
            timestamp_micros: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros() as u64,
            return_value: result.0,
            composition: None,
            request_before,
            request_after: unsafe { character_position(message,w,l) },
            message,
            wparam: w.0,
            lparam: l.0,
            ime_open: None,
            composition_bytes: None,
            result_bytes: None,
            candidate: None,
        };
        if matches!(message, 0x3 | 0x5 | 0x10d | 0x10e | 0x10f | 0x282 | 0x283 | 0x288) {
            let himc = unsafe { ImmGetContext(hwnd) };
            if himc != 0 {
                event.ime_open = Some(unsafe { ImmGetOpenStatus(himc) } != 0);
                event.composition_bytes =
                    Some(unsafe { ImmGetCompositionStringW(himc, 8, std::ptr::null_mut(), 0) });
                event.result_bytes =
                    Some(unsafe { ImmGetCompositionStringW(himc, 0x800, std::ptr::null_mut(), 0) });
                let mut composition = CompositionPosition::default();
                if unsafe { ImmGetCompositionWindow(himc, &mut composition) } != 0 { event.composition=Some(composition); }
                let mut form = CandidatePosition::default();
                if unsafe { ImmGetCandidateWindow(himc, 0, &mut form) } != 0 {
                    event.candidate = Some(form);
                }
                unsafe {
                    ImmReleaseContext(hwnd, himc);
                }
            }
        }
        let sink = unsafe { &*(data as *const Sink) };
        if sink.tx.try_send(event).is_err() {
            sink.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    result
}
