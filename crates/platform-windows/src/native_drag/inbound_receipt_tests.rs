//! Controlled STA/COM and owned path tests; no physical desktop input.
use super::*;
use super::m77_inbound_receipt as inbound;
#[windows::core::implement(IDataObjectAsyncCapability, Agile=false)]
struct NonFinalEnd;
#[allow(non_snake_case)]
impl IDataObjectAsyncCapability_Impl for NonFinalEnd_Impl {
    fn SetAsyncMode(&self,_:BOOL)->WResult<()>{Ok(())}
    fn GetAsyncMode(&self)->WResult<BOOL>{Ok(true.into())}
    fn StartOperation(&self,_:windows::core::Ref<'_,IBindCtx>)->WResult<()>{Ok(())}
    fn InOperation(&self)->WResult<BOOL>{Ok(true.into())}
    fn EndOperation(&self,_:HRESULT,_:windows::core::Ref<'_,IBindCtx>,_:u32)->WResult<()>{
        Err(windows::core::Error::from_hresult(HRESULT(1)))
    }
}
struct Ole;
impl Ole {fn new()->Self{unsafe{OleInitialize(None).unwrap();}Self}}
impl Drop for Ole {fn drop(&mut self){unsafe{OleUninitialize();}}}
fn object()->(IDataObject,IDataObjectAsyncCapability,std::rc::Rc<Effects>){
    let (data,effects)=data(vec![0;22],None);let asynchronous=data.cast().unwrap();(data,asynchronous,effects)
}
#[test]
fn target_move_requires_source_async_mode_and_refuses_an_existing_operation(){
    let _ole=Ole::new();let (data,asynchronous,effects)=object();
    assert!(!inbound::capable(&data));assert!(inbound::MoveReceipt::begin(&data).is_err());assert_eq!(effects.performed.get(),None);
    unsafe{asynchronous.SetAsyncMode(true).unwrap();asynchronous.StartOperation(None).unwrap();}
    assert!(!inbound::capable(&data));assert!(inbound::MoveReceipt::begin(&data).is_err());
    assert!(unsafe{asynchronous.InOperation().unwrap()}.as_bool());
    unsafe{asynchronous.EndOperation(HRESULT(0x80004004u32 as i32),None,0).unwrap();}
}
#[test]
fn target_move_reports_only_optimized_no_cleanup_after_explicit_completion(){
    let _ole=Ole::new();let (data,asynchronous,effects)=object();unsafe{asynchronous.SetAsyncMode(true).unwrap();}
    let mut receipt=inbound::MoveReceipt::begin(&data).unwrap();
    assert!(unsafe{asynchronous.InOperation().unwrap()}.as_bool());assert_eq!(effects.performed.get(),None);
    assert_eq!(effects.asynchronous.get().terminal(),None);assert_eq!(effects.logical.get(),None);
    receipt.finish(true).unwrap();assert_eq!(effects.performed.get(),Some(0));assert_eq!(effects.logical.get(),Some(2));assert_eq!(effects.paste.get(),None);
    assert_eq!(effects.asynchronous.get().terminal(),Some(Completion::Ended{result:0,effect:0}));
    assert!(!effects.source_cleanup_rejected.get());assert!(!unsafe{asynchronous.InOperation().unwrap()}.as_bool());
    assert!(receipt.finish(true).is_err());assert_eq!(effects.callback_thread.get(),unsafe{GetCurrentThreadId()});
}
#[test]
fn target_move_failure_and_dropped_receipt_never_publish_success_or_cleanup(){
    let _ole=Ole::new();
    for abandoned in [false,true]{
        let (data,asynchronous,effects)=object();unsafe{asynchronous.SetAsyncMode(true).unwrap();}
        let mut receipt=inbound::MoveReceipt::begin(&data).unwrap();
        if abandoned{drop(receipt);}else{receipt.finish(false).unwrap();}
        assert_eq!(effects.asynchronous.get().terminal(),Some(Completion::Ended{result:0x80004004u32 as i32,effect:0}));
        assert_eq!(effects.performed.get(),None);assert_eq!(effects.logical.get(),None);assert_eq!(effects.paste.get(),None);
        assert!(!effects.source_cleanup_rejected.get());
    }
}
#[test]
fn target_source_rpc_non_final_positive_status_is_not_acknowledged(){
    let _ole=Ole::new();let source:IDataObjectAsyncCapability=NonFinalEnd.into();
    assert!(inbound::end_operation(&source,S_OK_).is_err());
}
#[test]
fn target_identity_snapshot_rejects_unbounded_or_provider_payloads(){
    assert!(inbound::identities(&[]).is_err());
    assert!(inbound::identities(&vec![PathBuf::from("C:\\owned");1025]).is_err());
    for path in ["relative","\\\\server\\share\\file","\\\\?\\C:\\file"]{
        assert!(inbound::identities(&[PathBuf::from(path)]).is_err());
    }
}
#[test]
fn target_identity_snapshot_binds_real_owned_files_and_detects_replacement(){
    let root=std::env::temp_dir().join(format!("fm-v77-native-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();let path=root.join("owned");std::fs::write(&path,b"original").unwrap();
    let before=inbound::identities(&[path.clone()]).unwrap();let captured=locate(&path).unwrap();
    assert_eq!(before,vec![(captured.id.volume,captured.id.object)]);
    std::fs::rename(&path,root.join("retained")).unwrap();std::fs::write(&path,b"replacement").unwrap();
    assert_ne!(inbound::identities(&[path.clone()]).unwrap(),before);
    assert_eq!(root.parent(),Some(std::env::temp_dir().as_path()));
    std::fs::remove_file(path).unwrap();std::fs::remove_file(root.join("retained")).unwrap();std::fs::remove_dir(root).unwrap();
}
