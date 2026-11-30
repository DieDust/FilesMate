//! Binding failures retain the original path and native observation before String transport.
use fm_contracts::{LocatedFile, Ticket};
use serde_json::{Value, json};
use std::{io,path::{Path,PathBuf},time::{Instant,SystemTime,UNIX_EPOCH}};

pub(super) struct Trace {
    ticket:Ticket,
    captured:LocatedFile,
    started:Instant,
    started_utc_us:u128,
}
fn path_value(path:&Path)->Value {
    #[cfg(windows)]
    let units={use std::os::windows::ffi::OsStrExt;path.as_os_str().encode_wide().collect::<Vec<_>>()};
    #[cfg(not(windows))]
    let units=path.to_string_lossy().encode_utf16().collect::<Vec<_>>();
    json!({"display":path.to_string_lossy(),"utf16":units})
}
impl Trace {
    pub(super) fn new(ticket:Ticket,captured:&LocatedFile)->Self {
        Self{ticket,captured:captured.clone(),started:Instant::now(),
            started_utc_us:SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros()}
    }
    pub(super) fn event(&self,phase:&str,path:&Path,detail:Value) {
        if fm_contracts::directory_timing::enabled() {
            fm_contracts::directory_timing::emit(phase,Path::new(""),json!({"ticket":self.ticket,
                "captured_path":path_value(&self.captured.path),"expected_file_id":self.captured.id,
                "path":path_value(path),"request_started_utc_us":self.started_utc_us,
                "elapsed_ms":self.started.elapsed().as_secs_f64()*1000.,"detail":detail}));
        }
    }
    pub(super) fn start(&self) {self.event("binding_started",&self.captured.path,json!({}));}
    pub(super) fn finish(&self,result:&Result<LocatedFile,String>) {
        self.event("binding_returned",&self.captured.path,match result {
            Ok(file)=>json!({"outcome":"ok","resolved_path":path_value(&file.path),"file_id":file.id}),
            Err(message)=>json!({"outcome":"error","message":message}),
        });
    }
    pub(super) fn captured_path(&self)->PathBuf {self.captured.path.clone()}
}
fn io_details(error:&io::Error)->Value {
    json!({"origin":"io","io_kind":format!("{:?}",error.kind()),"raw_os_error":error.raw_os_error(),"os_code_observed":error.raw_os_error().is_some(),
        "message":error.to_string(),"source":error.get_ref().map(|source|source.to_string())})
}
pub(super) fn native(trace:Option<&Trace>,phase:&str,path:&Path,error:io::Error)->String {
    if let Some(trace)=trace {trace.event(phase,path,io_details(&error));}
    else if fm_contracts::directory_timing::enabled() {
        fm_contracts::directory_timing::emit(phase,Path::new(""),json!({"ticket":null,"path":path_value(path),"detail":io_details(&error)}));
    }
    format!("{phase}: {}: {error} [io_kind={:?}; raw_os_error={:?}]",path.display(),error.kind(),error.raw_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_diagnostics_preserve_native_code_and_do_not_parse_permission_words() {
        let native=io_details(&io::Error::from_raw_os_error(5));
        assert_eq!(native["raw_os_error"],5);
        let product=io_details(&io::Error::other("access denied (os error 5) model"));
        assert!(product["raw_os_error"].is_null());
        let path=Path::new("C:/owned/moved/root");
        let failure=super::native(None,"binding.verify",path,io::Error::from_raw_os_error(3));
        assert!(failure.contains(path.to_str().unwrap()));
        assert!(failure.contains("binding.verify"));
        assert!(failure.contains("Some(3)"));
    }
}
