//! Controlled callback simulations only. Never instantiate FileOperation.
use super::*;
use super::shell_progress::{ProgressRegistration,with_global_progress};
use std::cell::{Cell,RefCell};

#[derive(Default)]
struct MockOperation {
    global:RefCell<Option<IFileOperationProgressSink>>,
    calls:RefCell<Vec<&'static str>>,
    reject_subscription:bool,
}
impl ProgressRegistration for MockOperation {
    fn advise(&self,sink:&IFileOperationProgressSink)->windows::core::Result<u32> {
        self.calls.borrow_mut().push("advise");
        if self.reject_subscription { return Err(aborted()); }
        assert!(self.global.borrow().is_none());
        *self.global.borrow_mut()=Some(sink.clone());Ok(77)
    }
    fn unadvise(&self,cookie:u32)->windows::core::Result<()> {
        assert_eq!(cookie,77);self.calls.borrow_mut().push("unadvise");
        assert!(self.global.borrow_mut().take().is_some());Ok(())
    }
}
impl MockOperation {
    // Model the global notifications independently from per-item callbacks.
    // No IShellItem, parsing name, shell backend or filesystem operation exists.
    fn progress_then_cancel(&self,cancel:&Cancel)->windows::core::Result<()> {
        self.calls.borrow_mut().push("perform");
        if let Some(sink)=self.global.borrow().as_ref() {
            unsafe {sink.StartOperations()?;sink.UpdateProgress(10,1)?;}
            cancel.cancel();
            unsafe {sink.UpdateProgress(10,2)?;}
        } else { cancel.cancel(); }
        Ok(())
    }
}
fn sink(cancel:&Cancel,progress_only:bool,receipt:Arc<Mutex<Option<Result<(String,PathBuf),String>>>>)
    ->IFileOperationProgressSink {
    Sink { source:LocatedFile {id:fm_contracts::FileId {volume:1,object:1},
        path:PathBuf::from(r"C:\mock-not-opened")}, cancel:cancel.clone(),
        recycle:true,progress_only,receipt,refusal:Default::default(),delete_result:None }.into()
}

#[test]
fn recycle_progress_subscription_delivers_cancellation_without_any_delete() {
    let old=MockOperation::default();let old_cancel=Cancel::default();
    assert!(old.progress_then_cancel(&old_cancel).is_ok());
    let operation=MockOperation::default();let cancel=Cancel::default();
    let receipt=Arc::new(Mutex::new(None));let progress=sink(&cancel,true,receipt.clone());
    let result=with_global_progress(&operation,&progress,||operation.progress_then_cancel(&cancel));
    assert_eq!(result.unwrap_err().code(),aborted().code());
    assert_eq!(*operation.calls.borrow(),["advise","perform","unadvise"]);
    assert!(operation.global.borrow().is_none());
    assert!(receipt.lock().unwrap().is_none());
}

#[test]
fn recycle_progress_subscription_releases_on_success_and_error() {
    for fails in [false,true] {
        let operation=MockOperation::default();let cancel=Cancel::default();
        let progress=sink(&cancel,true,Arc::new(Mutex::new(None)));
        let result=with_global_progress(&operation,&progress,|| {
            assert!(operation.global.borrow().is_some());
            if fails {Err(aborted())}else{Ok(())}
        });
        assert_eq!(result.is_err(),fails);
        assert_eq!(*operation.calls.borrow(),["advise","unadvise"]);
        assert!(operation.global.borrow().is_none());
    }
}

#[test]
fn recycle_subscription_failure_prevents_native_body() {
    let operation=MockOperation {reject_subscription:true,..Default::default()};
    let progress=sink(&Cancel::default(),true,Arc::new(Mutex::new(None)));
    let called=Cell::new(false);
    assert!(with_global_progress(&operation,&progress,|| {called.set(true);Ok(())}).is_err());
    assert!(!called.get());assert_eq!(*operation.calls.borrow(),["advise"]);
}

#[test]
fn recycle_global_callbacks_never_overwrite_the_per_item_receipt() {
    let cancel=Cancel::default();let receipt=Arc::new(Mutex::new(None));
    let global=sink(&cancel,true,receipt.clone());let item=sink(&cancel,false,receipt.clone());
    unsafe {item.PostDeleteItem(0,None,aborted().code(),None).unwrap();}
    let original=receipt.lock().unwrap().clone();assert!(original.as_ref().unwrap().is_err());
    unsafe {global.PostDeleteItem(0,None,HRESULT(0),None).unwrap();}
    assert_eq!(*receipt.lock().unwrap(),original);
    cancel.cancel();
    assert_eq!(unsafe{global.UpdateProgress(2,1)}.unwrap_err().code(),aborted().code());
    assert_eq!(*receipt.lock().unwrap(),original);
}
