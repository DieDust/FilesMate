//! Read evidence keeps OS observations separate from cancellation and product failures.
use fm_contracts::{Cancel, RowId, Ticket};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub(crate) struct Scope {
    pub path: PathBuf,
    pub operation: &'static str,
    pub revision: Option<u64>,
    pub query_generation: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct Trace {
    scope: Scope,
    job: u64,
    ticket: Ticket,
    row: Option<(RowId, i64)>,
    cancel: Cancel,
    started: Instant,
    started_utc_us: u128,
    sequence: Arc<AtomicU64>,
    progress_ms: Arc<AtomicU64>,
}
thread_local! {
    static CURRENT: RefCell<Option<Trace>> = const { RefCell::new(None) };
}
pub(crate) fn compact_diagnostics()->bool {
    static COMPACT:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
    *COMPACT.get_or_init(||fm_contracts::diagnostic_env("FM_DIRECTORY_DIAGNOSTIC_DETAIL").is_some_and(|v|v=="compact"))
}
fn keep_trace_event(compact:bool,phase:&str)->bool {
    !compact || !matches!(phase,"read_requested"|"read_started"|"read_worker_returned"
        |"actor_read_ready"|"read_result_selected"|"read_result_applied")
}

pub(crate) struct Guard(Option<Trace>);
impl Drop for Guard {
    fn drop(&mut self) {
        CURRENT.with(|slot| *slot.borrow_mut() = self.0.take());
    }
}
fn utc_us() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros()
}
pub(crate) fn path_value(path: &Path) -> Value {
    #[cfg(windows)]
    let units = {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect::<Vec<_>>()
    };
    #[cfg(not(windows))]
    let units = path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
    json!({"display":path.to_string_lossy(),"utf16":units})
}
impl Trace {
    pub(crate) fn new(job:u64,ticket:Ticket,row:Option<(RowId,i64)>,cancel:Cancel,scope:Scope) -> Self {
        Self { scope,job,ticket,row,cancel,started:Instant::now(),started_utc_us:utc_us(),
            sequence:Arc::new(AtomicU64::new(0)),progress_ms:Arc::new(AtomicU64::new(0)) }
    }
    pub(crate) fn progress_age(&self)->std::time::Duration {
        self.started.elapsed().saturating_sub(std::time::Duration::from_millis(self.progress_ms.load(Ordering::Relaxed)))
    }
    pub(crate) fn enter(&self) -> Guard {
        Guard(CURRENT.with(|slot| slot.borrow_mut().replace(self.clone())))
    }
    fn detail(&self, phase:&str, detail:Value) -> Value {
        json!({"phase":phase,"operation":self.scope.operation,"job":self.job,"ticket":self.ticket,
            "row":self.row,"root":path_value(&self.scope.path),"revision":self.scope.revision,
            "query_generation":self.scope.query_generation,"request_started_utc_us":self.started_utc_us,
            "elapsed_ms":self.started.elapsed().as_secs_f64()*1000.,
            "sequence":self.sequence.fetch_add(1,Ordering::Relaxed)+1,
            "cancelled":self.cancel.is_cancelled(),"detail":detail})
    }
    pub(crate) fn event(&self, phase:&str, detail:Value) {
        if !keep_trace_event(compact_diagnostics(),phase){return;}
        if fm_contracts::directory_timing::enabled() {
            // Exact Windows path units live in detail; an unpaired surrogate must
            // not make diagnostic serialization panic while handling another error.
            fm_contracts::directory_timing::emit(phase,Path::new(""),self.detail(phase,detail));
        }
    }
}
/// Actual enumerated entries, independent of diagnostic enablement and UI drains.
pub(crate) fn scan_progress() {
    CURRENT.with(|slot| {if let Some(trace)=slot.borrow().as_ref() {
        trace.progress_ms.store(trace.started.elapsed().as_millis() as u64,Ordering::Relaxed);
    }});
}
fn evidence(phase:&str,path:&Path,detail:Value) {
    CURRENT.with(|slot| {
        if let Some(trace) = slot.borrow().as_ref() {
            trace.event(phase,json!({"path":path_value(path),"failure":detail}));
        } else if fm_contracts::directory_timing::enabled() {
            fm_contracts::directory_timing::emit(phase,Path::new(""),
                json!({"path":path_value(path),"failure":detail,"request_binding":null}));
        }
    });
}
pub(crate) fn actor(phase:&str,path:&Path,ticket:Ticket,revision:Option<u64>,query_generation:Option<u64>,detail:Value) {
    if fm_contracts::directory_timing::enabled() {
        fm_contracts::directory_timing::emit(phase,Path::new(""),
            json!({"path":path_value(path),"ticket":ticket,"revision":revision,
                "query_generation":query_generation,"detail":detail}));
    }
}
pub(crate) fn io_details(error:&io::Error) -> Value {
    json!({"origin":"io","io_kind":format!("{:?}",error.kind()),
        "raw_os_error":error.raw_os_error(),"os_code_observed":error.raw_os_error().is_some(),"message":error.to_string(),
        "source":error.get_ref().map(|cause|cause.to_string())})
}
/// Native supplemental evidence is encoded before any persistence/presentation.
pub(crate) fn metadata_native(phase:&str,path:&Path,error:io::Error) -> String {
    evidence(phase,path,io_details(&error));
    crate::diagnostic_failure::NativeReadFailure::from_io(phase,path,&error).encode()
}
pub(crate) fn native(phase:&str,path:&Path,error:io::Error) -> String {
    evidence(phase,path,io_details(&error));
    // Never infer a permission error or an HRESULT from an English message.
    format!("{phase}: {}: {error} [io_kind={:?}; raw_os_error={:?}]",
        path.display(),error.kind(),error.raw_os_error())
}
pub(crate) fn product(phase:&str,path:&Path,message:impl std::fmt::Display) -> String {
    let message=message.to_string();
    evidence(phase,path,json!({"origin":"product","raw_os_error":null,"message":message}));
    format!("{phase}: {}: {message}",path.display())
}
pub(crate) fn cancelled(phase:&str,path:&Path,message:&str) -> String {
    evidence(phase,path,json!({"origin":"cancellation","raw_os_error":null,"message":message}));
    format!("{phase}: {}: {message}",path.display())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::Lane;
    #[test]
    fn read_failure_keeps_actual_os_code_without_parsing_text() {
        let os=io_details(&io::Error::from_raw_os_error(5));
        assert_eq!(os["raw_os_error"],5);
        let product=io_details(&io::Error::new(io::ErrorKind::PermissionDenied,"access denied (os error 5) model"));
        assert!(product["raw_os_error"].is_null(),"a message cannot fabricate an OS observation");
        let other=io_details(&io::Error::from_raw_os_error(32));
        assert_eq!(other["raw_os_error"],32);
        assert_ne!(other["raw_os_error"],os["raw_os_error"]);
    }
    #[test]
    fn read_failure_returns_complete_phase_path_and_native_message() {
        let path=Path::new("C:/owned/root/missing-child");
        let native_error=io::Error::from_raw_os_error(3);
        let original=native_error.to_string();
        let message=native("snapshot.next",path,native_error);
        assert!(message.contains("snapshot.next"));
        assert!(message.contains(path.to_str().unwrap()));
        assert!(message.contains(&original));
        assert!(message.contains("Some(3)"));
        assert!(product("catalog.stage",path,"access denied model").ends_with("access denied model"));
    }
    #[test]
    fn read_failure_orders_one_job_across_threads_and_preserves_binding() {
        let cancel=Cancel::default();
        let trace=Trace::new(9,Ticket{session:17,lane:Lane::Directory,generation:4},None,cancel.clone(),
            Scope{path:"C:/owned/root".into(),operation:"scan",revision:Some(12),query_generation:Some(7)});
        let first=trace.detail("read_requested",json!({}));
        let child=trace.clone();
        let second=std::thread::spawn(move||child.detail("read_returned",json!({"error":"fixture"}))).join().unwrap();
        cancel.cancel();
        let third=trace.detail("read_discarded",json!({"reason":"cancelled"}));
        assert_eq!((first["sequence"].as_u64(),second["sequence"].as_u64(),third["sequence"].as_u64()),(Some(1),Some(2),Some(3)));
        assert_eq!(first["request_started_utc_us"],second["request_started_utc_us"]);
        assert_eq!(second["ticket"]["generation"],4);
        assert_eq!(second["query_generation"],7);
        assert_eq!(second["revision"],12);
        assert_eq!(second["root"]["display"],"C:/owned/root");
        assert!(second["elapsed_ms"].as_f64().unwrap()>=first["elapsed_ms"].as_f64().unwrap());
        assert_eq!(third["cancelled"],true);
    }
}
