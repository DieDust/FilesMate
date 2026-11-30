//! Own child lifetime and process memory budget; no elevated token or service.
#[cfg(windows)]
pub struct Lifetime(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl Lifetime {
    pub fn bind(child: &std::process::Child) -> Result<Self, String> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
        unsafe {
            let job = CreateJobObjectW(None, None).map_err(|e| e.to_string())?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            limits.ProcessMemoryLimit = 384 * 1024 * 1024;
            if let Err(e) = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as _,
                std::mem::size_of_val(&limits) as u32,
            )
            .and_then(|_| AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())))
            {
                let _ = windows::Win32::Foundation::CloseHandle(job);
                return Err(e.to_string());
            }
            Ok(Self(job))
        }
    }
}
#[cfg(windows)]
impl Drop for Lifetime {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
#[cfg(not(windows))]
pub struct Lifetime;
#[cfg(not(windows))]
impl Lifetime {
    pub fn bind(_: &std::process::Child) -> Result<Self, String> {
        Ok(Self)
    }
}
