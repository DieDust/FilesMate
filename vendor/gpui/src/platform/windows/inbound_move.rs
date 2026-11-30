//! STA-owned async target receipt. Target-owned moves never request source cleanup.
use std::path::PathBuf;
use windows::{core::{Interface, Result, HRESULT, PCWSTR}, Win32::{
    Foundation::{CloseHandle, GlobalFree, E_ABORT, E_FAIL, S_OK},
    Storage::FileSystem::{CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE, OPEN_EXISTING, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
    System::{Com::*, Memory::*, Ole::ReleaseStgMedium, DataExchange::RegisterClipboardFormatW},
    UI::Shell::IDataObjectAsyncCapability,
}};

fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;value.encode_wide().chain(Some(0)).collect()
}

/// MOVE is deliberately limited to ordinary local drive paths. No provider,
/// UNC, extended device path, or reparse-point payload is admitted by this adapter.
pub fn identities(paths: &[PathBuf]) -> Result<Vec<(u64,u64)>> {
    if paths.is_empty() || paths.len()>1024 { return Err(E_FAIL.into()); }
    paths.iter().map(|path| {
        let text=path.as_os_str().to_string_lossy();let bytes=text.as_bytes();
        if bytes.len()<3 || !bytes[0].is_ascii_alphabetic() || bytes[1]!=b':' || bytes[2]!=b'\\' {return Err(E_FAIL.into());}
        unsafe {
            if GetDriveTypeW(PCWSTR(wide(std::ffi::OsStr::new(&text[..3])).as_ptr()))!=3{return Err(E_FAIL.into());}
            let h=CreateFileW(PCWSTR(wide(path.as_os_str()).as_ptr()),FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,None,OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS|FILE_FLAG_OPEN_REPARSE_POINT,None)?;
            let mut info=BY_HANDLE_FILE_INFORMATION::default();let result=GetFileInformationByHandle(h,&mut info);
            let _=CloseHandle(h);result?;
            if info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT.0!=0 {return Err(E_FAIL.into());}
            Ok((info.dwVolumeSerialNumber as u64,((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64))
        }
    }).collect()
}

pub fn capable(data: &IDataObject) -> bool {
    data.cast::<IDataObjectAsyncCapability>().is_ok_and(|a|unsafe {
        a.GetAsyncMode().is_ok_and(|v|v.as_bool()) && a.InOperation().is_ok_and(|v|!v.as_bool())
    })
}

fn receipt(data: &IDataObject, name: &str, effect: u32) -> Result<()> {
    unsafe {
        let format=RegisterClipboardFormatW(PCWSTR(wide(std::ffi::OsStr::new(name)).as_ptr()));
        if format==0 {return Err(E_FAIL.into());}
        let h=GlobalAlloc(GMEM_MOVEABLE,4)?;let p=GlobalLock(h);
        if p.is_null() {let _=GlobalFree(Some(h));return Err(E_FAIL.into());}
        std::ptr::write_unaligned(p.cast::<u32>(),effect);let _=GlobalUnlock(h);
        let etc=FORMATETC{cfFormat:format as u16,ptd:std::ptr::null_mut(),dwAspect:1,lindex:-1,tymed:TYMED_HGLOBAL.0 as u32};
        let mut medium=STGMEDIUM{tymed:TYMED_HGLOBAL.0 as u32,u:STGMEDIUM_0{hGlobal:h},pUnkForRelease:std::mem::ManuallyDrop::new(None)};
        // Keep ownership even for a non-final positive HRESULT: the source
        // copies this four-byte value. Never guess whether S_FALSE consumed it.
        let status=(Interface::vtable(data).SetData)(Interface::as_raw(data),&etc,&medium,false.into());
        ReleaseStgMedium(&mut medium);
        if status==S_OK{Ok(())}else{Err(windows::core::Error::from_hresult(status))}
    }
}

pub struct MoveReceipt { data: IDataObject, asynchronous: IDataObjectAsyncCapability, ended: bool }
pub fn end_operation(asynchronous:&IDataObjectAsyncCapability,result:HRESULT)->Result<()> {
    let status=unsafe{(Interface::vtable(asynchronous).EndOperation)(Interface::as_raw(asynchronous),result,std::ptr::null_mut(),0)};
    if status==S_OK{Ok(())}else{Err(windows::core::Error::from_hresult(status))}
}
impl MoveReceipt {
    pub fn begin(data: &IDataObject) -> Result<Self> {
        if !capable(data){return Err(E_FAIL.into());}
        // No performed/logical receipt before the coordinator's terminal proof.
        // Drop itself returns NONE, never a request for source-side cleanup.
        let asynchronous=data.cast::<IDataObjectAsyncCapability>()?;
        unsafe{asynchronous.StartOperation(None)?;}
        let mut owned=Self{data:data.clone(),asynchronous,ended:false};
        if !unsafe{owned.asynchronous.InOperation()?}.as_bool(){owned.finish(false)?;return Err(E_FAIL.into());}
        Ok(owned)
    }
    pub fn finish(&mut self, success: bool) -> Result<()> {
        if self.ended{return Err(E_FAIL.into());}self.ended=true;
        let status=if success {
            receipt(&self.data,"Performed DropEffect",0)
                .and_then(|_|receipt(&self.data,"Logical Performed DropEffect",2))
        } else {Ok(())};
        let result:HRESULT=if success&&status.is_ok(){S_OK}else{E_ABORT};
        // Optimized target-owned MOVE: effect NONE also prevents a source that
        // ignores asynchronous lifetime from deleting the batch a second time.
        let ended=end_operation(&self.asynchronous,result);
        status.and(ended)
    }
}
impl Drop for MoveReceipt {
    fn drop(&mut self){if !self.ended{let _=self.finish(false);}}
}
