//! Opt-in support trace. Never serialize names, paths, device identifiers,
//! localized OS messages, file data, or the contents of the Recycle Bin.
use super::recycle_probe::{Access, FIXED, QueryBin, REMOVABLE, Volume};
use fm_contracts::{ItemReceipt, ItemState, LocatedFile};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs::OpenOptions,
    io,
    marker::PhantomData,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HANDLE},
        Storage::FileSystem::*,
        System::{
            IO::DeviceIoControl,
            Ioctl::{IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR},
        },
    },
    core::{HRESULT, PCWSTR},
};

struct Hooks {
    enabled: fn() -> bool,
    send: fn(Value),
}
static HOOKS: OnceLock<Hooks> = OnceLock::new();
pub fn register(enabled: fn() -> bool, send: fn(Value)) {
    let _ = HOOKS.set(Hooks { enabled, send });
}

struct Trace {
    start: Instant,
    data: Value,
}
thread_local! {
    static ACTIVE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

fn hex(code: HRESULT) -> String {
    format!("0x{:08X}", code.0 as u32)
}
fn update(write: impl FnOnce(&mut Value)) {
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(trace) = slot {
            write(&mut trace.data);
        }
    });
}

pub struct Scope(PhantomData<Rc<()>>);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(None);
    }
}

pub fn begin(operation: u64, item: usize, source: &LocatedFile) -> Option<Scope> {
    if !(HOOKS.get()?.enabled)() || ACTIVE.with_borrow(Option::is_some) {
        return None;
    }
    let data = json!({
        "operation":operation, "item":item, "route":"preflight",
        "root_child":source.path.parent().is_some_and(|p| p.parent().is_none()),
        "identified":source.id.volume != 0 && source.id.object != 0,
        "steps":[], "original_check":"not_run"
    });
    ACTIVE.set(Some(Trace {
        start: Instant::now(),
        data,
    }));
    Some(Scope(PhantomData))
}

impl Scope {
    pub fn finish(self, item: &ItemReceipt, paused: bool, raw: Option<i32>) {
        let Some(mut trace) = ACTIVE.take() else {
            return;
        };
        let Some(hooks) = HOOKS.get().filter(|h| (h.enabled)()) else {
            return;
        };
        let data = &mut trace.data;
        data["elapsed_ms"] = json!(trace.start.elapsed().as_millis() as u64);
        data["status"] = json!(match item.state {
            ItemState::Complete => "complete",
            ItemState::Failed(_) => "failed",
            ItemState::OutcomeUnknown(_) => "unknown",
            ItemState::Cancelled => "cancelled",
            ItemState::Skipped => "skipped",
        });
        data["source_removed"] = json!(item.source_removed);
        if matches!(&item.state, ItemState::Failed(message) if message == super::RECYCLE_REMOVABLE)
        {
            data["retained_reason"] = json!("removable_bin_unavailable");
        }
        data["destination_reported"] = json!(item.destination.is_some());
        data["writes_paused"] = json!(paused);
        data["os_error"] = json!(raw);
        if let Some(source) = item.source.as_ref() {
            if data.get("volume").is_none()
                && (item.item == 0 || !matches!(item.state, ItemState::Complete))
            {
                data["volume"] = volume(&Volume::read(&source.path, QueryBin::Skip));
            }
            // Never try a second mutation. These opens set no disposition and
            // cannot create, truncate, rename or remove anything.
            if data["original_check"] == "intact" && crate::verify(source).is_ok() {
                data["access_after_failure"] = access(&source.path);
            }
        }
        (hooks.send)(trace.data);
    }
}

pub fn route(stage: &'static str) {
    update(|d| d["route"] = json!(stage));
}
pub fn original(status: &'static str, raw: Option<i32>) {
    update(|d| {
        d["original_check"] = json!(status);
        d["verification_os_error"] = json!(raw);
    });
}

pub(super) fn step<T>(
    stage: &'static str,
    f: impl FnOnce() -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    if !ACTIVE.with_borrow(Option::is_some) {
        return f();
    }
    let start = Instant::now();
    let result = f();
    update(|d| {
        let error = result.as_ref().err().map(|e| hex(e.code()));
        if error.is_some() && d.get("failed_step").is_none() {
            d["failed_step"] = json!(stage);
            d["hresult"] = json!(error);
        }
        if let Some(steps) = d["steps"].as_array_mut() {
            steps.push(
                json!({"step":stage, "error":error, "ms":start.elapsed().as_millis() as u64}),
            );
        }
    });
    result
}

// Transfer callbacks can arrive from another apartment. An underlying sharing,
// permission, stream or other failure must not be hidden by a final E_FAIL.
// Keep only the decision bit in normal operation. Debug metadata is opt-in.
#[derive(Default)]
struct Failures {
    generic_file_only: Option<bool>,
    trace: Option<Value>,
}

#[derive(Clone)]
pub(super) struct Callbacks(Arc<Mutex<Failures>>);
impl Callbacks {
    pub(super) fn capture() -> Self {
        Self(Arc::new(Mutex::new(Failures {
            generic_file_only: None,
            trace: ACTIVE
                .with_borrow(Option::is_some)
                .then(|| json!({"count":0})),
        })))
    }
    pub(super) fn tracing(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .trace
            .is_some()
    }
    pub(super) fn only_generic_file_failure(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .generic_file_only
            == Some(true)
    }
    pub(super) fn failure(&self, stage: &'static str, hr: HRESULT) {
        let mut facts = self.0.lock().unwrap_or_else(|p| p.into_inner());
        facts.generic_file_only =
            Some(facts.generic_file_only.unwrap_or(true) && stage == "FileFailure" && hr == E_FAIL);
        let Some(d) = &mut facts.trace else { return };
        let count = d["count"].as_u64().unwrap_or(0);
        let entry = json!({"callback":stage,"hresult":hex(hr)});
        if count == 0 {
            d["first"] = entry.clone();
        }
        d["last"] = entry;
        d["count"] = json!(count.saturating_add(1));
    }
    pub(super) fn record(
        &self,
        source: &LocatedFile,
        attempted: bool,
        returned: bool,
        cancelled: bool,
        probed: Option<&Result<Volume, HRESULT>>,
    ) {
        let Some(callbacks) = self
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .trace
            .clone()
        else {
            return;
        };
        let facts = (!returned).then(|| match probed {
            Some(probe) => volume(probe),
            None => volume(&Volume::read(&source.path, QueryBin::Skip)),
        });
        update(|d| {
            d["callbacks"] = callbacks;
            d["attempted"] = json!(attempted);
            d["shell_returned_item"] = json!(returned);
            d["cancel_requested"] = json!(cancelled);
            if let Some(facts) = facts {
                d["volume"] = facts;
            }
        });
    }
}

fn access(path: &Path) -> Value {
    let facts = Access::read(path);
    let check = |r: io::Result<()>| json!({"allowed":r.is_ok(),"win32_error":r.err().and_then(|e|e.raw_os_error())});
    json!({
        "attributes":facts.attrs,
        "directory":facts.attrs.map(|a|a & 16 != 0),
        "read_only":facts.attrs.map(|a|a & 1 != 0),
        "delete":check(facts.delete),
        "parent_delete_child":facts.parent_delete_child.map(check)
    })
}

fn bus(letter: u8) -> io::Result<Value> {
    // Query storage properties with zero desired access and share all opens.
    let dev = OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .open(format!(r"\\.\{}:", char::from(letter)))?;
    let query = [0u32; 3]; // StorageDeviceProperty, PropertyStandardQuery
    let mut bytes = [0u8; 1024];
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            HANDLE(dev.as_raw_handle()),
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(query.as_ptr().cast()),
            size_of_val(&query) as u32,
            Some(bytes.as_mut_ptr().cast()),
            bytes.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|e| io::Error::other(hex(e.code())))?;
    let start = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    if (returned as usize) < start + 4 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let kind = i32::from_le_bytes(bytes[start..start + 4].try_into().unwrap());
    Ok(json!({"type":kind,"usb":kind==BusTypeUsb.0}))
}

fn volume(probe: &Result<Volume, HRESULT>) -> Value {
    let v = match probe {
        Ok(v) => v,
        Err(e) => return json!({"mount_error":hex(*e)}),
    };
    let mount = &v.mount;
    let root = PCWSTR(mount.as_ptr());
    let kind = v.kind;
    let mut out = json!({"drive_type":match kind {REMOVABLE=>"removable",FIXED=>"fixed",4=>"remote",5=>"optical",6=>"ram",_=>"unknown"}});
    if !matches!(kind, REMOVABLE | FIXED) {
        return out;
    }
    match &v.filesystem {
        Ok(fs) => {
            let n = fs
                .name
                .iter()
                .position(|&x| x == 0)
                .unwrap_or(fs.name.len());
            let name = String::from_utf16_lossy(&fs.name[..n]).to_ascii_uppercase();
            out["filesystem"] = json!(match name.as_str() {
                "NTFS" | "FAT" | "FAT32" | "EXFAT" | "REFS" | "UDF" => name.as_str(),
                _ => "other",
            });
            out["read_only"] = json!(fs.read_only);
        }
        Err(e) => out["filesystem_error"] = json!(hex(*e)),
    }
    let mut free = 0u64;
    if unsafe { GetDiskFreeSpaceExW(root, Some(&mut free), None, None) }.is_ok() {
        out["free_mib"] = json!(free >> 20);
    }
    if mount[1..4] == [58, 92, 0] && mount[0] <= 127 && (mount[0] as u8).is_ascii_alphabetic() {
        out["bus"] = bus(mount[0] as u8)
            .unwrap_or_else(|e| json!({"unknown":true,"win32_error":e.raw_os_error()}));
    }
    if let Some(result) = v.bin {
        out["recycle_bin_query"] = json!({"ok":result.is_ok(),"hresult":result.err().map(hex)});
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_diagnostics_preserves_specific_cross_thread_callback_under_generic_failure() {
        assert!(!Callbacks::capture().tracing());
        let _guard = Scope(PhantomData);
        ACTIVE.set(Some(Trace {
            start: Instant::now(),
            data: json!({"steps":[]}),
        }));
        let cb = Callbacks::capture();
        let other = cb.clone();
        std::thread::spawn(move || {
            other.failure("FileFailure", HRESULT(0x80070013u32 as i32));
            other.failure("PropertyFailure", HRESULT(0x80004005u32 as i32));
        })
        .join()
        .unwrap();
        let error = HRESULT(0x80004005u32 as i32);
        step("advise", || Ok(())).unwrap();
        let result = step::<()>("recycle_item", || {
            Err(windows::core::Error::from_hresult(error))
        });
        assert_eq!(result.unwrap_err().code(), error);
        let _ = step::<()>("unadvise", || {
            Err(windows::core::Error::from_hresult(HRESULT(-1)))
        });
        let detail = ACTIVE.take().unwrap().data;
        assert_eq!(detail["steps"].as_array().unwrap().len(), 3);
        assert_eq!(detail["failed_step"], "recycle_item");
        assert_eq!(detail["hresult"], "0x80004005");
        assert!(!cb.only_generic_file_failure());
        let callbacks = cb.0.lock().unwrap();
        let captured = callbacks.trace.as_ref().unwrap();
        assert_eq!(captured["count"], 2);
        assert_eq!(captured["first"]["hresult"], "0x80070013");
        assert_eq!(captured["last"]["callback"], "PropertyFailure");
    }
}
