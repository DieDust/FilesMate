//! Read loaded images only for an already identified owner in a local folder.
use super::process::Handle;
use fm_contracts::Cancel;
use std::{mem::size_of, time::Instant};

#[repr(C)]
struct ModuleEntry {
    size: u32,
    module_id: u32,
    pid: u32,
    global_usage: u32,
    process_usage: u32,
    base: *mut u8,
    base_size: u32,
    module: Handle,
    name: [u16; 256],
    path: [u16; 260],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Module32FirstW(snapshot: Handle, record: *mut ModuleEntry) -> i32;
    fn Module32NextW(snapshot: Handle, record: *mut ModuleEntry) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

struct Snapshot(Handle);
impl Drop for Snapshot {
    fn drop(&mut self) { unsafe { CloseHandle(self.0); } }
}

pub(super) fn visit(pid: u32, cancel: &Cancel, deadline: Instant, mut item: impl FnMut(&[u16])) {
    // Keep the surrounding owner query responsive if a module list is changing.
    const MODULES: u32 = 0x08 | 0x10;
    let snapshot = (0..2).find_map(|_| {
        if cancel.is_cancelled() || Instant::now() >= deadline { return None; }
        let handle = unsafe { CreateToolhelp32Snapshot(MODULES, pid) };
        (handle as isize != -1).then(|| Snapshot(handle))
    });
    let Some(snapshot) = snapshot else { return; };
    let mut record = unsafe { std::mem::zeroed::<ModuleEntry>() };
    record.size = size_of::<ModuleEntry>() as u32;
    let mut ok = unsafe { Module32FirstW(snapshot.0, &mut record) };
    while ok != 0 && !cancel.is_cancelled() && Instant::now() < deadline {
        if let Some(end) = record.path.iter().position(|&unit| unit == 0) {
            item(&record.path[..end]);
        }
        ok = unsafe { Module32NextW(snapshot.0, &mut record) };
    }
}
