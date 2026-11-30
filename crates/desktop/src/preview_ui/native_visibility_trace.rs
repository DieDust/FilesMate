//! Task-local passive native-message evidence for our own preview HWND.
//! Uses the same owner-thread SetWindowSubclass/DefSubclassProc mechanism as
//! platform-windows::window_observer. Never changes visibility, placement or style.
//! The caller must opt in explicitly and drain records outside this callback.
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};

const ID: usize = 0x464d5653;
const CAPACITY: usize = 256;
const WM_NCDESTROY: u32 = 0x82;
const WS_VISIBLE: u32 = 0x1000_0000;
type Subclass = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: isize, callback: Option<Subclass>, id: usize, data: usize) -> i32;
    fn GetWindowSubclass(hwnd: isize, callback: Option<Subclass>, id: usize, data: *mut usize) -> i32;
    fn RemoveWindowSubclass(hwnd: isize, callback: Option<Subclass>, id: usize) -> i32;
    fn DefSubclassProc(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawWindowPos {
    hwnd: isize,
    insert_after: isize,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    flags: u32,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct RawStyle { old: u32, new: u32 }

#[derive(Clone, Copy, Debug)]
pub(crate) struct WindowPos {
    pub hwnd: isize,
    pub insert_after: isize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub flags: u32,
    pub requests_show: bool,
    pub requests_hide: bool,
    pub no_move: bool,
    pub no_activate: bool,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct StyleChange {
    pub index: i32,
    pub old: u32,
    pub new: u32,
    pub clears_visible: bool,
    pub sets_visible: bool,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct State {
    pub exists: bool,
    pub same_owner: bool,
    pub visible: bool,
    pub style: Option<u32>,
    pub exstyle: Option<u32>,
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Phase { Before, After }
#[derive(Clone, Copy, Debug)]
pub(crate) struct Event {
    pub hwnd: isize,
    pub owner_pid: u32,
    pub owner_thread: u32,
    pub sequence: u64,
    pub call_id: u64,
    pub depth: u32,
    pub utc_us: u64,
    pub phase: Phase,
    pub message: u32,
    pub message_name: &'static str,
    pub wparam: usize,
    pub lparam_was_nonzero: bool,
    pub original_destroy_seen: bool,
    /// Absent after this original HWND's WM_NCDESTROY: do not inspect a possible
    /// reused numeric handle, even if a new window has the same owner thread.
    pub state: Option<State>,
    /// Copied once, on entry while the native message owns lParam. The after
    /// event reuses this value; it never dereferences lParam after DefSubclassProc.
    pub window_pos_at_entry: Option<WindowPos>,
    pub style_change_at_entry: Option<StyleChange>,
    pub result: Option<isize>,
}

impl Event {
    // Build JSON only when drained on the UI side, never in the native callback.
    pub(crate) fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "hwnd":self.hwnd,"owner_pid":self.owner_pid,"owner_thread":self.owner_thread,
            "sequence":self.sequence,"call_id":self.call_id,"depth":self.depth,"utc_us":self.utc_us,
            "phase":match self.phase { Phase::Before=>"before",Phase::After=>"after" },
            "message":self.message,"message_name":self.message_name,"wparam":self.wparam,
            "lparam_was_nonzero":self.lparam_was_nonzero,"original_destroy_seen":self.original_destroy_seen,
            "state":self.state.map(|s|serde_json::json!({"exists":s.exists,"same_owner":s.same_owner,"visible":s.visible,"style":s.style,"exstyle":s.exstyle})),
            "window_pos_at_entry":self.window_pos_at_entry.map(|p|serde_json::json!({
                "hwnd":p.hwnd,"insert_after":p.insert_after,"x":p.x,"y":p.y,"width":p.width,"height":p.height,
                "flags":p.flags,"requests_show":p.requests_show,"requests_hide":p.requests_hide,"no_move":p.no_move,"no_activate":p.no_activate})),
            "style_change_at_entry":self.style_change_at_entry.map(|s|serde_json::json!({
                "index":s.index,"old":s.old,"new":s.new,"clears_visible":s.clears_visible,"sets_visible":s.sets_visible})),
            "result":self.result
        })
    }
}

struct Sink {
    hwnd: isize,
    owner_pid: u32,
    owner_thread: u32,
    tx: SyncSender<Event>,
    dropped: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    destroy_seen: AtomicBool,
    native_owned: AtomicBool,
    sequence: AtomicU64,
    calls: AtomicU64,
    depth: AtomicU32,
    wake: Arc<dyn Fn() + Send + Sync>,
}
pub(crate) struct Observer {
    pub rx: Receiver<Event>,
    pub dropped: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    last_dropped: u64,
}
impl Observer {
    pub fn take_new_dropped(&mut self) -> Option<u64> {
        let count = self.dropped.load(Ordering::Relaxed);
        if count == self.last_dropped { return None; }
        self.last_dropped = count;
        Some(count)
    }
}
impl Drop for Observer {
    fn drop(&mut self) {
        // The HWND still owns its subclass data until WM_NCDESTROY. Dropping a
        // receiver disables collection, never leaves a dangling native pointer.
        self.alive.store(false, Ordering::Release);
    }
}

/// Must run on the exact owning GUI thread, not an external helper/injected DLL.
pub(crate) fn attach(hwnd: isize, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Observer> {
    let mut actual_pid = 0;
    let actual_thread = unsafe { GetWindowThreadProcessId(hwnd, &mut actual_pid) };
    if hwnd == 0 || unsafe { IsWindow(hwnd) } == 0
        || actual_pid != unsafe { GetCurrentProcessId() }
        || actual_thread != unsafe { GetCurrentThreadId() }
    {
        return Err(io::Error::other("preview trace requires our exact owner HWND/thread"));
    }
    let mut existing = 0;
    if unsafe { GetWindowSubclass(hwnd, Some(callback), ID, &mut existing) } != 0 {
        return Err(io::Error::other("preview trace already attached"));
    }
    let (tx, rx) = mpsc::sync_channel(CAPACITY);
    let dropped = Arc::new(AtomicU64::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let sink = Arc::into_raw(Arc::new(Sink {
        hwnd, owner_pid: actual_pid, owner_thread: actual_thread, tx,
        dropped: dropped.clone(), alive: alive.clone(),
        destroy_seen: AtomicBool::new(false), native_owned: AtomicBool::new(true),
        sequence: AtomicU64::new(1), calls: AtomicU64::new(1), depth: AtomicU32::new(0), wake,
    }));
    if unsafe { SetWindowSubclass(hwnd, Some(callback), ID, sink as usize) } == 0 {
        unsafe { drop(Arc::from_raw(sink)); }
        return Err(io::Error::last_os_error());
    }
    Ok(Observer { rx, dropped, alive, last_dropped: 0 })
}

fn message_name(message: u32) -> Option<&'static str> {
    Some(match message {
        0x46 => "WM_WINDOWPOSCHANGING",
        0x47 => "WM_WINDOWPOSCHANGED",
        0x7c => "WM_STYLECHANGING",
        0x7d => "WM_STYLECHANGED",
        0x18 => "WM_SHOWWINDOW",
        0x05 => "WM_SIZE",
        0x03 => "WM_MOVE",
        0x83 => "WM_NCCALCSIZE",
        0x112 => "WM_SYSCOMMAND",
        0x10 => "WM_CLOSE",
        0x02 => "WM_DESTROY",
        WM_NCDESTROY => "WM_NCDESTROY",
        0x06 => "WM_ACTIVATE",
        0x86 => "WM_NCACTIVATE",
        _ => return None,
    })
}
fn state(hwnd: isize, expected_pid: u32, expected_thread: u32) -> State {
    if unsafe { IsWindow(hwnd) } == 0 {
        return State { exists: false, same_owner: false, visible: false, style: None, exstyle: None };
    }
    let mut pid = 0;
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let same_owner = pid == expected_pid && thread == expected_thread;
    State {
        exists: true, same_owner,
        visible: same_owner && unsafe { IsWindowVisible(hwnd) } != 0,
        style: same_owner.then(|| unsafe { GetWindowLongPtrW(hwnd, -16) } as u32),
        exstyle: same_owner.then(|| unsafe { GetWindowLongPtrW(hwnd, -20) } as u32),
    }
}
impl Sink {
    fn snapshot(&self) -> Option<State> {
        (!self.destroy_seen.load(Ordering::Acquire))
            .then(|| state(self.hwnd, self.owner_pid, self.owner_thread))
    }
    fn emit(&self, mut event: Event) {
        if !self.alive.load(Ordering::Acquire) { return; }
        event.sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        event.utc_us = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default().as_micros().min(u128::from(u64::MAX)) as u64;
        if self.tx.try_send(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        } else {
            (self.wake)();
        }
    }
}

unsafe extern "system" fn callback(
    hwnd: isize, message: u32, wparam: usize, lparam: isize, _: usize, data: usize,
) -> isize {
    // A callback owns its own strong reference. A nested message can destroy
    // the HWND while DefSubclassProc is running; the outer callback must still
    // have valid data when it returns. The native reference is released once.
    let pointer = data as *const Sink;
    unsafe { Arc::increment_strong_count(pointer); }
    let sink = unsafe { Arc::from_raw(pointer) };
    let name = message_name(message);
    if hwnd != sink.hwnd || name.is_none() || !sink.alive.load(Ordering::Acquire) {
        if message == WM_NCDESTROY { sink.destroy_seen.store(true, Ordering::Release); }
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        if message == WM_NCDESTROY && sink.native_owned.swap(false, Ordering::AcqRel) {
            unsafe { RemoveWindowSubclass(hwnd, Some(callback), ID); drop(Arc::from_raw(pointer)); }
        }
        return result;
    }
    let call_id = sink.calls.fetch_add(1, Ordering::Relaxed);
    let depth = sink.depth.fetch_add(1, Ordering::Relaxed);
    // Only documented OS-owned synchronous message payloads are copied here.
    // Nothing retains/dereferences the native pointer after the call below.
    let window_pos = if matches!(message, 0x46 | 0x47) && lparam != 0 {
        let p = unsafe { std::ptr::read_unaligned(lparam as *const RawWindowPos) };
        Some(WindowPos { hwnd: p.hwnd, insert_after: p.insert_after, x: p.x, y: p.y,
            width: p.width, height: p.height, flags: p.flags,
            requests_show: p.flags & 0x40 != 0, requests_hide: p.flags & 0x80 != 0,
            no_move: p.flags & 0x02 != 0, no_activate: p.flags & 0x10 != 0 })
    } else { None };
    let style_change = if matches!(message, 0x7c | 0x7d) && lparam != 0 {
        let p = unsafe { std::ptr::read_unaligned(lparam as *const RawStyle) };
        let index = wparam as u32 as i32;
        Some(StyleChange { index, old: p.old, new: p.new,
            clears_visible: index == -16 && p.old & WS_VISIBLE != 0 && p.new & WS_VISIBLE == 0,
            sets_visible: index == -16 && p.old & WS_VISIBLE == 0 && p.new & WS_VISIBLE != 0 })
    } else { None };
    let mut event = Event {
        hwnd, owner_pid: sink.owner_pid, owner_thread: sink.owner_thread,
        sequence: 0, call_id, depth, utc_us: 0, phase: Phase::Before,
        message, message_name: name.unwrap(), wparam, lparam_was_nonzero: lparam != 0,
        original_destroy_seen: sink.destroy_seen.load(Ordering::Acquire), state: sink.snapshot(),
        window_pos_at_entry: window_pos, style_change_at_entry: style_change, result: None,
    };
    sink.emit(event);
    if message == WM_NCDESTROY { sink.destroy_seen.store(true, Ordering::Release); }
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    event.phase = Phase::After;
    event.original_destroy_seen = sink.destroy_seen.load(Ordering::Acquire);
    event.state = sink.snapshot();
    event.result = Some(result);
    // Payload remains the copied entry value. No lParam read occurs here.
    sink.emit(event);
    sink.depth.fetch_sub(1, Ordering::Relaxed);
    if message == WM_NCDESTROY && sink.native_owned.swap(false, Ordering::AcqRel) {
        unsafe { RemoveWindowSubclass(hwnd, Some(callback), ID); drop(Arc::from_raw(pointer)); }
    }
    result
}
