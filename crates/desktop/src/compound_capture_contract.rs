//! Shared by the actual capture client and small protocol tests; no process/UI dependencies.
#[path="compound_checkpoint_gate.rs"]mod gate;
use serde_json::Value;use std::path::Path;
#[derive(Clone,Copy)]pub(crate) struct Request<'a>{pub compound:bool,pub owned:bool,pub allow_previous:bool,pub intent:&'a str,pub record:Option<&'a Path>,pub write_budget:Option<i64>,pub free_reserve:Option<i64>}
fn schema(r:Request<'_>)->u32{if r.compound{3}else if r.owned{2}else{1}}
pub(crate) fn validate(r:Request<'_>)->Result<(),String>{
 if !r.owned&&r.allow_previous{return Err("未授权选择上一代".into())}
 let v=serde_json::json!({"Schema":schema(r),"CompoundCheckpointV2":r.compound,"Intent":r.intent,"OwnedCommit":r.owned,"AllowVerifiedPrevious":r.allow_previous,"RecordPath":r.record,"SnapshotWriteBudgetBytes":r.write_budget,"VolumeFreeReserveBytes":r.free_reserve});gate::validate_request(&v).map_err(str::to_owned)
}
pub(crate) fn returned_matches(v:&Value,r:Request<'_>)->bool{
 let opt=|name:&str,expected:Option<i64>|match expected{Some(x)=>v.get(name).and_then(Value::as_i64)==Some(x),None=>v.get(name).is_none_or(Value::is_null)};
 let mode=|name:&str|match v.get(name){None if !r.owned=>Some(false),Some(v)=>v.as_bool(),_=>None};
 let compound=match v.get("CompoundCheckpointV2"){None=>Some(false),Some(v)=>v.as_bool()};
 validate(r).is_ok()&&compound==Some(r.compound)&&v["Schema"].as_u64()==Some(schema(r)as u64)&&mode("OwnedCommit")==Some(r.owned)&&mode("AllowVerifiedPrevious")==Some(r.allow_previous)&&opt("SnapshotWriteBudgetBytes",r.write_budget)&&opt("VolumeFreeReserveBytes",r.free_reserve)&&gate::validate_request(v).is_ok()
}
#[cfg(test)]mod tests{use super::*;
 fn request()->Request<'static>{Request{compound:true,owned:true,allow_previous:false,intent:"restore",record:Some(Path::new(r"C:\owned\current.compound.source.json")),write_budget:Some(1024),free_reserve:Some(0)}}
 fn response(r:Request<'_>)->Value{serde_json::json!({"Schema":schema(r),"CompoundCheckpointV2":r.compound,"Intent":r.intent,"OwnedCommit":r.owned,"AllowVerifiedPrevious":r.allow_previous,"RecordPath":r.record,"SnapshotWriteBudgetBytes":r.write_budget,"VolumeFreeReserveBytes":r.free_reserve})}
 #[test]fn explicit_v2_exact_schema_flag_and_budget(){let r=request();let v=response(r);assert!(returned_matches(&v,r));for(name,value)in[("Schema",2.into()),("CompoundCheckpointV2",false.into()),("SnapshotWriteBudgetBytes",1025.into()),("AllowVerifiedPrevious",true.into())]{let mut bad=v.clone();bad[name]=value;assert!(!returned_matches(&bad,r));}}
 #[test]fn legacy_omission_is_false_and_never_inherits_opt_in(){let r=Request{compound:false,owned:false,allow_previous:false,intent:"restore",record:Some(Path::new(r"C:\owned\seed.json")),write_budget:None,free_reserve:None};let mut v=response(r);v.as_object_mut().unwrap().remove("CompoundCheckpointV2");v.as_object_mut().unwrap().remove("OwnedCommit");v.as_object_mut().unwrap().remove("AllowVerifiedPrevious");assert!(returned_matches(&v,r));v["CompoundCheckpointV2"]=true.into();assert!(!returned_matches(&v,r));}
 #[test]fn build_missing_budget_and_unauthorized_fallback_rejected(){let r=request();assert!(validate(Request{intent:"build",..r}).is_err());assert!(validate(Request{write_budget:None,..r}).is_err());assert!(validate(Request{owned:false,allow_previous:true,..r}).is_err());}
}
