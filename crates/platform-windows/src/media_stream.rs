//! Read-only COM stream backed by an already identity-verified handle.
//! Clones have independent logical cursors; the native handle never reopens a path.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
use windows::{
    Win32::{
        Foundation::{
            E_ACCESSDENIED, E_POINTER, S_FALSE, S_OK, STG_E_INVALIDFUNCTION, STG_E_READFAULT,
        },
        System::Com::*,
    },
    core::{Error, HRESULT, Ref, Result, implement},
};

#[implement(IStream)]
struct HandleStream {
    file: Arc<Mutex<File>>,
    cursor: Mutex<u64>,
}
fn failure() -> Error {
    Error::new(STG_E_READFAULT, "Verified media stream read failed")
}
fn unsupported() -> Error {
    Error::new(
        STG_E_INVALIDFUNCTION,
        "Unsupported read-only stream operation",
    )
}
pub fn from_file(file: &File) -> Result<IStream> {
    let clone = file.try_clone().map_err(|_| failure())?;
    Ok(HandleStream {
        file: Arc::new(Mutex::new(clone)),
        cursor: Mutex::new(0),
    }
    .into())
}
impl ISequentialStream_Impl for HandleStream_Impl {
    fn Read(&self, pv: *mut std::ffi::c_void, cb: u32, count: *mut u32) -> HRESULT {
        if !count.is_null() {
            unsafe {
                *count = 0;
            }
        }
        if cb == 0 {
            return S_OK;
        }
        if pv.is_null() {
            return E_POINTER;
        }
        // The caller owns its buffer. No source-sized allocation is made here.
        let result = (|| -> Result<usize> {
            let mut cursor = self.cursor.lock().map_err(|_| failure())?;
            let mut file = self.file.lock().map_err(|_| failure())?;
            file.seek(SeekFrom::Start(*cursor)).map_err(|_| failure())?;
            let buffer = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize) };
            let mut read = 0;
            while read < buffer.len() {
                match file.read(&mut buffer[read..]) {
                    Ok(0) => break,
                    Ok(n) => read += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(failure()),
                }
            }
            *cursor = cursor.checked_add(read as u64).ok_or_else(failure)?;
            Ok(read)
        })();
        match result {
            Ok(n) => {
                if !count.is_null() {
                    unsafe {
                        *count = n as u32;
                    }
                }
                if n == cb as usize { S_OK } else { S_FALSE }
            }
            Err(e) => e.code(),
        }
    }
    fn Write(&self, _: *const std::ffi::c_void, _: u32, count: *mut u32) -> HRESULT {
        if !count.is_null() {
            unsafe {
                *count = 0;
            }
        }
        E_ACCESSDENIED
    }
}
impl IStream_Impl for HandleStream_Impl {
    fn Seek(&self, distance: i64, origin: STREAM_SEEK, output: *mut u64) -> Result<()> {
        let mut cursor = self.cursor.lock().map_err(|_| failure())?;
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *cursor,
            STREAM_SEEK_END => self
                .file
                .lock()
                .map_err(|_| failure())?
                .metadata()
                .map_err(|_| failure())?
                .len(),
            _ => return Err(unsupported()),
        };
        let position = (base as i128) + (distance as i128);
        if !(0..=u64::MAX as i128).contains(&position) {
            return Err(unsupported());
        }
        *cursor = position as u64;
        if !output.is_null() {
            unsafe {
                *output = *cursor;
            }
        }
        Ok(())
    }
    fn SetSize(&self, _: u64) -> Result<()> {
        Err(Error::new(E_ACCESSDENIED, "Read-only media stream"))
    }
    fn CopyTo(&self, _: Ref<'_, IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(unsupported())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Err(unsupported())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(unsupported())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(unsupported())
    }
    fn Stat(&self, output: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if output.is_null() {
            return Err(Error::from_hresult(E_POINTER));
        }
        let size = self
            .file
            .lock()
            .map_err(|_| failure())?
            .metadata()
            .map_err(|_| failure())?
            .len();
        unsafe {
            *output = STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: size,
                grfMode: STGM_READ,
                ..Default::default()
            };
        }
        Ok(())
    }
    fn Clone(&self) -> Result<IStream> {
        let position = *self.cursor.lock().map_err(|_| failure())?;
        Ok(HandleStream {
            file: self.file.clone(),
            cursor: Mutex::new(position),
        }
        .into())
    }
}
