//! Fresh-drive preparation is unsupported once this process has a bound source.
//! Reject before creating an output directory or launching a capture helper.
pub(crate) fn admit_new<T>(configured:bool, prepare:impl FnOnce()->Result<T,String>)->Result<T,String>{
 if configured{return Err("当前会话已绑定一个索引磁盘，不能直接更换或添加另一盘；现有索引未改动。多盘切换尚未接入，请使用已有索引的恢复入口。".into())}
 prepare()
}
#[cfg(test)] mod tests {
 use super::*;
 #[test] fn fresh_process_admits_one_explicit_preparation(){let mut calls=0;assert_eq!(admit_new(false,||{calls+=1;Ok(7)}),Ok(7));assert_eq!(calls,1);}
 #[test] fn bound_source_never_calls_preparation(){let mut created=false;let r:Result<(),String>=admit_new(true,||{created=true;Ok(())});assert!(r.is_err());assert!(!created);assert!(r.unwrap_err().contains("现有索引未改动"));}
 #[test] fn unhealthy_source_is_still_configured_and_never_replaced(){assert!(admit_new::<()>(true,||panic!("must not scan, create, replace or restore a different disk")).is_err());}
 #[test] fn preparation_failure_is_preserved(){assert_eq!(admit_new::<()>(false,||Err("capture failed".into())),Err("capture failed".into()));}
}
