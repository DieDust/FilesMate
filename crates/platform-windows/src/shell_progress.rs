//! Balanced global progress registration; never detaches an in-flight Shell call.
use windows::{Win32::UI::Shell::{IFileOperation,IFileOperationProgressSink},core::Result};

pub(super) fn shell_step<T>(name: &str, action: impl FnOnce()->Result<T>) -> Result<T> {
    let trace=fm_contracts::diagnostic_env("FM_SHELL_MUTATION_DIAGNOSTICS").is_some();
    if trace { eprintln!("shell-mutation {:?} {name}: enter",std::thread::current().id()); }
    let result=action();
    if trace { eprintln!("shell-mutation {:?} {name}: returned {:?}",std::thread::current().id(),
        result.as_ref().err().map(|e|e.code().0)); }
    result
}

// The seam lets tests drive the real sink without constructing FileOperation or
// queuing any filesystem action. No test calls the Windows mutation backend.
pub(super) trait ProgressRegistration {
    fn advise(&self, sink:&IFileOperationProgressSink)->Result<u32>;
    fn unadvise(&self, cookie:u32)->Result<()>;
}
impl ProgressRegistration for IFileOperation {
    fn advise(&self,sink:&IFileOperationProgressSink)->Result<u32> {
        shell_step("advise",||unsafe {self.Advise(sink)})
    }
    fn unadvise(&self,cookie:u32)->Result<()> {
        shell_step("unadvise",||unsafe {self.Unadvise(cookie)})
    }
}
struct Subscription<'a,T:ProgressRegistration> { operation:&'a T,cookie:u32 }
impl<T:ProgressRegistration> Drop for Subscription<'_,T> {
    fn drop(&mut self) { let _=self.operation.unadvise(self.cookie); }
}
pub(super) fn with_global_progress<T:ProgressRegistration,R>(operation:&T,
    sink:&IFileOperationProgressSink, action:impl FnOnce()->Result<R>)->Result<R> {
    let cookie=operation.advise(sink)?;
    let _subscription=Subscription {operation,cookie};
    action()
}
