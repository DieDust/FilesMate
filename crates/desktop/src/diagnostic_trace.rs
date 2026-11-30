//! Diagnostic evidence must not panic on a Windows path containing an unpaired surrogate.
use serde_json::{Value,json};
use std::{path::Path,sync::atomic::{AtomicU64,Ordering},time::{SystemTime,UNIX_EPOCH}};
static SEQUENCE:AtomicU64=AtomicU64::new(0);
// Only slow callbacks are recorded, within the existing bounded diagnostics
// sink. This separates event-loop work from layout/paint and worker latency.
pub(crate) struct SlowUiSpan(Option<(&'static str,std::path::PathBuf,std::time::Instant)>);
impl SlowUiSpan {
    pub(crate) fn new(phase:&'static str,root:&Path)->Self {
        Self(fm_contracts::directory_timing::enabled().then(||(phase,root.to_path_buf(),std::time::Instant::now())))
    }
}
impl Drop for SlowUiSpan {
    fn drop(&mut self) {
        if let Some((phase,root,start))=&self.0 {
            let duration_ms=start.elapsed().as_secs_f64()*1000.;
            if duration_ms>=5. {
                fm_contracts::directory_timing::emit(phase,root,json!({"duration_ms":duration_ms,"threshold_ms":5.}));
            }
        }
    }
}
pub(crate) fn path(path:&Path)->Value {
    #[cfg(windows)]
    let units={use std::os::windows::ffi::OsStrExt;path.as_os_str().encode_wide().collect::<Vec<_>>()};
    #[cfg(not(windows))]
    let units=path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
    json!({"display":path.to_string_lossy(),"utf16":units})
}
pub(crate) fn stamp(value:&mut Value) {
    if let Some(fields)=value.as_object_mut() {
        fields.insert("trace_utc_us".into(),json!(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros()));
        fields.insert("trace_sequence".into(),json!(SEQUENCE.fetch_add(1,Ordering::Relaxed)+1));
    }
}

// Fixed-size optional diagnostics. No timer, key allocation or JSON when TRACE is off.
#[derive(Clone,Copy)]
struct UiPerfKey {
    hwnd:isize, session:u64, ticket:Option<fm_contracts::Ticket>, revision:Option<u64>, query_generation:u64,
    selection_revision:Option<u64>, cache_epoch:Option<u64>,
}
struct ApplyTiming {
    key:UiPerfKey, kind:&'static str, started:std::time::Instant, boundary:std::time::Instant,
    phase:u8, logging:std::time::Duration, apply:std::time::Duration,
    input_rows:usize, processed_rows:usize, cached_before:usize, cached_after:usize, completed:bool,
}
pub(crate) struct UiApplySpan(Option<ApplyTiming>);
impl UiApplySpan {
    pub(crate) fn new(kind:&'static str,hwnd:isize,session:u64,ticket:fm_contracts::Ticket,
        revision:u64,query_generation:u64,selection_revision:Option<u64>,cache_epoch:Option<u64>,input_rows:usize,cached_before:usize)->Self {
        Self(crate::TRACE.get().map(|_|{
            let now=std::time::Instant::now();
            ApplyTiming {key:UiPerfKey{hwnd,session,ticket:Some(ticket),revision:Some(revision),query_generation,selection_revision,cache_epoch},
                kind,started:now,boundary:now,phase:0,logging:std::time::Duration::ZERO,
                apply:std::time::Duration::ZERO,input_rows,processed_rows:0,cached_before,
                cached_after:cached_before,completed:false}
        }))
    }
    fn phase(&mut self,next:u8) {
        if let Some(t)=self.0.as_mut() {
            let now=std::time::Instant::now();let elapsed=now.duration_since(t.boundary);
            match t.phase {1=>t.logging+=elapsed,2=>t.apply+=elapsed,_=>{}}
            t.boundary=now;t.phase=next;
        }
    }
    // The explicit main trace block is separate; nested calls inside apply stay inclusive.
    pub(crate) fn logging(&mut self) {self.phase(1);}
    pub(crate) fn apply(&mut self) {self.phase(2);}
    pub(crate) fn complete(&mut self,cached_after:usize,processed_rows:usize) {
        if let Some(t)=self.0.as_mut() {t.cached_after=cached_after;t.processed_rows=processed_rows;t.completed=true;}
    }
}
impl Drop for UiApplySpan {
    fn drop(&mut self) {
        self.phase(0);
        if let Some(t)=self.0.take() {
            let total=t.started.elapsed();let other=total.saturating_sub(t.logging+t.apply);
            crate::record(json!({"event":"ui_directory_apply_timing","hwnd":t.key.hwnd,
                "session":t.key.session,"ticket":t.key.ticket,"revision":t.key.revision,
                "query_generation":t.key.query_generation,"selection_revision":t.key.selection_revision,
                "cache_epoch":t.key.cache_epoch,"kind":t.kind,"completed":t.completed,
                "input_rows":t.input_rows,"processed_rows":t.processed_rows,
                "cached_before":t.cached_before,"cached_after":t.cached_after,
                "branch_elapsed_ms":total.as_secs_f64()*1000.,"logging_elapsed_ms":t.logging.as_secs_f64()*1000.,
                "apply_elapsed_ms":t.apply.as_secs_f64()*1000.,"other_elapsed_ms":other.as_secs_f64()*1000.,
                "clock":"monotonic_wall","present_complete":false}));
        }
    }
}
pub(crate) struct RenderBuildSpan(Option<(UiPerfKey,std::time::Instant)>);
impl RenderBuildSpan {
    pub(crate) fn new(hwnd:isize,session:u64,ticket:Option<fm_contracts::Ticket>,revision:Option<u64>,query_generation:u64)->Self {
        Self(crate::TRACE.get().map(|_|(UiPerfKey{hwnd,session,ticket,revision,query_generation,selection_revision:None,cache_epoch:None},std::time::Instant::now())))
    }
}
impl Drop for RenderBuildSpan {
    fn drop(&mut self) {
        if let Some((key,start))=self.0.take() {
            // UI-thread elapsed construction work, inclusive of eager nested peers.
            // This is not OS thread CPU accounting, layout completion or Present.
            let elapsed=start.elapsed().as_secs_f64()*1000.;
            crate::record(json!({"event":"ui_render_build_timing","hwnd":key.hwnd,"session":key.session,
                "ticket":key.ticket,"revision":key.revision,"query_generation":key.query_generation,
                "render_build_cpu_ms":elapsed,"clock":"monotonic_wall","inclusive":true,
                "present_complete":false}));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn diagnostic_path_preserves_unpaired_windows_units_without_serialization_failure() {
        use std::{ffi::OsString,os::windows::ffi::OsStringExt};
        let units=[b'C' as u16,b':' as u16,b'\\' as u16,0xd800,b'x' as u16];
        let p=std::path::PathBuf::from(OsString::from_wide(&units));let evidence=path(&p);
        assert_eq!(evidence["utf16"],json!(units));
        assert!(!serde_json::to_vec(&evidence).unwrap().is_empty());
    }
    #[test]
    fn diagnostic_sequence_orders_events_and_retains_original_error_evidence() {
        let mut first=json!({"event":"root_unavailable","reason":"owned failure","raw_os_error":5});
        let mut second=json!({"event":"directory_error","raw_os_error":null});
        stamp(&mut first);stamp(&mut second);
        assert!(second["trace_sequence"].as_u64().unwrap()>first["trace_sequence"].as_u64().unwrap());
        assert!(first["trace_utc_us"].as_u64().unwrap()>0);
        assert_eq!(first["raw_os_error"],5);assert!(second["raw_os_error"].is_null());
        assert_eq!(first["reason"],"owned failure");
    }
}
