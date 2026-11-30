//! Same-handle, metadata-only ChangeTime signal. This is not a content digest.
//! No file open, directory/volume query, journal operation or privilege request.
use serde_json::{Value,json};
use std::{fs::File,io};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum WeakReason { ApiUnsupported, ZeroUnavailable, PlatformUnsupported }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ChangeTime {
    Known(u64),
    Unsupported { reason:WeakReason, os_error:Option<i32> },
}
fn unsupported_api(code:i32)->bool {matches!(code,1|50|87|124)}
impl ChangeTime {
    pub fn is_weak(self)->bool {matches!(self,Self::Unsupported{..})}
    pub fn json(self)->Value {
        match self {
            Self::Known(filetime)=>json!({"state":"known","filetime":filetime}),
            Self::Unsupported{reason,os_error}=> {
                let reason=match reason {WeakReason::ApiUnsupported=>"api_unsupported",
                    WeakReason::ZeroUnavailable=>"zero_unavailable",WeakReason::PlatformUnsupported=>"platform_unsupported"};
                let mut value=json!({"state":"unsupported","reason":reason});
                if let Some(code)=os_error {value["os_error"]=json!(code);}
                value
            }
        }
    }
    /// Strict wire parser: missing/zero or old-worker fields never become an
    /// invented usable ChangeTime. OS5 cannot masquerade as unsupported.
    pub fn parse(value:&Value)->Result<Self,String> {
        let object=value.as_object().ok_or_else(||"missing ChangeTime state".to_owned())?;
        let exact_keys=|keys:&[&str]|object.len()==keys.len() && keys.iter().all(|key|object.contains_key(*key));
        match value["state"].as_str() {
            Some("known") if exact_keys(&["state","filetime"])=> {
                let time=value["filetime"].as_u64().filter(|time|*time>0 && *time<=i64::MAX as u64)
                    .ok_or_else(||"invalid known ChangeTime".to_owned())?;
                Ok(Self::Known(time))
            }
            Some("unsupported")=> {
                let (reason,code)=match value["reason"].as_str() {
                    Some("api_unsupported") if exact_keys(&["state","reason","os_error"])=> {
                        let code=value["os_error"].as_i64().and_then(|n|i32::try_from(n).ok()).filter(|n|unsupported_api(*n))
                            .ok_or_else(||"invalid unsupported ChangeTime OS code".to_owned())?;
                        (WeakReason::ApiUnsupported,Some(code))
                    }
                    Some("zero_unavailable") if exact_keys(&["state","reason"]) =>(WeakReason::ZeroUnavailable,None),
                    Some("platform_unsupported") if exact_keys(&["state","reason"]) =>(WeakReason::PlatformUnsupported,None),
                    _=>return Err("invalid unsupported ChangeTime reason or fields".into()),
                };
                Ok(Self::Unsupported {reason,os_error:code})
            }
            _=>Err("invalid ChangeTime state or fields".into()),
        }
    }
}
fn classify(result:io::Result<i64>)->io::Result<ChangeTime> {
    match result {
        Ok(value) if value>0=>Ok(ChangeTime::Known(value as u64)),
        Ok(0)=>Ok(ChangeTime::Unsupported {reason:WeakReason::ZeroUnavailable,os_error:None}),
        Ok(_)=>Err(io::Error::new(io::ErrorKind::InvalidData,"FileBasicInfo returned a negative ChangeTime")),
        Err(error) if error.raw_os_error().is_some_and(unsupported_api)=>Ok(ChangeTime::Unsupported {
            reason:WeakReason::ApiUnsupported,os_error:error.raw_os_error()}),
        Err(error)=>Err(error),
    }
}
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct BasicInfo {creation:i64,access:i64,write:i64,change:i64,attributes:u32}
#[cfg(windows)]
#[link(name="kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(file:*mut std::ffi::c_void,class:i32,info:*mut std::ffi::c_void,size:u32)->i32;
}
/// Call inside the already controlled child, on its one verified source lease.
pub fn read(file:&File)->io::Result<ChangeTime> {
    #[cfg(windows)] {
        use std::os::windows::io::AsRawHandle;
        let mut info=BasicInfo::default();
        // FileBasicInfo=0, FILE_BASIC_INFO is four LARGE_INTEGERs and a DWORD.
        // The buffer is valid/aligned for its complete size; the OS copies data.
        let ok=unsafe {GetFileInformationByHandleEx(file.as_raw_handle(),0,
            (&mut info as *mut BasicInfo).cast(),std::mem::size_of::<BasicInfo>() as u32)};
        classify(if ok!=0 {Ok(info.change)} else {Err(io::Error::last_os_error())})
    }
    #[cfg(not(windows))] {
        let _=file;
        Ok(ChangeTime::Unsupported {reason:WeakReason::PlatformUnsupported,os_error:None})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn usable_time_and_unsupported_are_distinct_and_round_trip() {
        for result in [Ok(1),Ok(i64::MAX),Ok(0),Err(io::Error::from_raw_os_error(50))] {
            let signal=classify(result).unwrap();
            assert_eq!(ChangeTime::parse(&signal.json()).unwrap(),signal);
        }
        assert!(!classify(Ok(1)).unwrap().is_weak());
        let zero=classify(Ok(0)).unwrap();assert!(zero.is_weak());
        assert!(zero.json().get("filetime").is_none());
    }
    #[test]
    fn permissions_io_and_corrupt_values_do_not_downgrade() {
        for code in [5,32,1117] {assert_eq!(classify(Err(io::Error::from_raw_os_error(code))).unwrap_err().raw_os_error(),Some(code));}
        assert!(classify(Ok(-1)).is_err());
        for code in [1,50,87,124] {assert!(classify(Err(io::Error::from_raw_os_error(code))).unwrap().is_weak());}
    }
    #[test]
    fn missing_malformed_unsupported_and_fabricated_zero_are_rejected() {
        for value in [Value::Null,json!({"state":"known","filetime":0}),json!({"state":"known","filetime":u64::MAX}),
            json!({"state":"unsupported","reason":"api_unsupported","os_error":5}),
            json!({"state":"unsupported","reason":"zero_unavailable","filetime":0}),
            json!({"state":"known","filetime":1,"extra":0})] {assert!(ChangeTime::parse(&value).is_err());}
    }
    #[test]
    fn same_length_restored_mtime_has_a_distinct_optional_signal() {
        let before=(10,20,ChangeTime::Known(30));
        let ordinary_restore=(10,20,ChangeTime::Known(31));
        assert_ne!(before,ordinary_restore);
        // Explicitly reset/suppressed ChangeTime remains a documented limit.
        assert_eq!(before,(10,20,ChangeTime::Known(30)));
        assert_ne!(before,(10,20,ChangeTime::Unsupported {reason:WeakReason::ZeroUnavailable,os_error:None}));
    }
    #[cfg(windows)]
    #[test]
    fn file_basic_info_abi_layout() {
        assert_eq!(std::mem::size_of::<BasicInfo>(),40);
        assert_eq!(std::mem::offset_of!(BasicInfo,change),24);
        assert_eq!(std::mem::offset_of!(BasicInfo,attributes),32);
    }
}
