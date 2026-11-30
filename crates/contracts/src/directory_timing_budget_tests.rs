 use super::*;

 struct CountingWrite {
  bytes:Vec<u8>,write_calls:usize,flush_calls:usize,max_request:usize,
  max_accept:usize,fail_after:Option<usize>,write_zero:bool,fail_flush:bool,
 }
 impl Default for CountingWrite {
  fn default()->Self {Self{bytes:Vec::new(),write_calls:0,flush_calls:0,max_request:0,
   max_accept:usize::MAX,fail_after:None,write_zero:false,fail_flush:false}}
 }
 impl Write for CountingWrite {
  fn write(&mut self,bytes:&[u8])->io::Result<usize> {
   self.write_calls+=1;self.max_request=self.max_request.max(bytes.len());
   if self.write_zero {return Ok(0);}
   if self.fail_after.is_some_and(|limit|self.bytes.len()>=limit) {
    return Err(io::Error::new(io::ErrorKind::BrokenPipe,"owned test write failure"));
   }
   let remaining=self.fail_after.map_or(usize::MAX,|limit|limit-self.bytes.len());
   let accepted=bytes.len().min(self.max_accept).min(remaining);
   self.bytes.extend_from_slice(&bytes[..accepted]);Ok(accepted)
  }
  fn flush(&mut self)->io::Result<()> {
   self.flush_calls+=1;
   if self.fail_flush {Err(io::Error::other("owned test flush failure"))} else {Ok(())}
  }
 }

 fn expected(value:&serde_json::Value)->Vec<u8> {format!("{value}\n").into_bytes()}
 fn assert_complete(output:&CountingWrite,value:&serde_json::Value) {
  assert_eq!(output.bytes,expected(value));
  assert_eq!(output.bytes.last(),Some(&b'\n'));
  assert_eq!(output.bytes.iter().filter(|byte|**byte==b'\n').count(),1,
   "embedded newlines must remain escaped inside one JSON record");
  assert_eq!(serde_json::from_slice::<serde_json::Value>(&output.bytes).unwrap(),*value);
  assert_eq!(output.flush_calls,1,"a completed record must leave no persistent buffer");
 }
 fn numeric_frame()->serde_json::Value {
  let mut units=vec![0u16,0x4e2d,0xd800,0xdc00,0xffff];
  units.extend((0..20_000u32).map(|value|((value*131)%65_536)as u16));
  serde_json::json!({"phase":"read_result_applied","root":"",
   "utc_us":123456789u64,"detail":{"path":{"utf16":units},"cancelled":false}})
 }

 #[test]
 fn ordinary_records_match_original_value_display_and_parse() {
  for value in [serde_json::json!({"phase":"apply_scan","root":"E:/owned",
   "utc_us":42,"detail":{"rows":120600,"ok":true}}),serde_json::json!({}),serde_json::Value::Null] {
   let mut output=CountingWrite::default();write_line(&mut output,&value).unwrap();
   assert_complete(&output,&value);
  }
 }

 #[test]
 fn chinese_unicode_quotes_and_embedded_newlines_remain_one_complete_record() {
  let value=serde_json::json!({"phase":"owned","root":"E:/\u{4e2d}\u{6587}/\u{6587}\u{4ef6}",
   "utc_us":42,"detail":{"message":"\u{8bfb}\u{53d6}\u{8be6}\u{60c5} \u{1f600}\nsecond\r\n\"quote\"\\slash","empty":""}});
  let mut output=CountingWrite::default();write_line(&mut output,&value).unwrap();
  assert_complete(&output,&value);assert!(std::str::from_utf8(&output.bytes).unwrap().contains("\u{4e2d}\u{6587}"));
 }

 #[test]
 fn long_string_within_allowance_is_streamed_without_truncation() {
  let value=serde_json::json!({"phase":"owned-long","root":"","utc_us":42,
   "detail":{"message":"\u{6587}\u{4ef6}\"\\\n".repeat(12_000)}});
  let mut output=CountingWrite::default();write_line(&mut output,&value).unwrap();
  assert_complete(&output,&value);assert!(output.bytes.len()>LINE_BUFFER_BYTES*16);
  // BufWriter may directly pass an already-owned long string slice to Write.
  // The configured buffer is bounded; individual write requests need not be.
 }

 #[test]
 fn large_utf16_numeric_array_is_complete_and_uses_the_fixed_buffer() {
  let value=numeric_frame();let mut output=CountingWrite::default();
  write_line(&mut output,&value).unwrap();assert_complete(&output,&value);
  assert_eq!(LINE_BUFFER_BYTES,4096);
  // This array is serialized as small number/separator fragments, so these
  // requests specifically expose the buffer's chunking instead of direct IO.
  assert!(output.max_request<=LINE_BUFFER_BYTES);
  assert!(output.max_request>=LINE_BUFFER_BYTES/2);
  assert!(output.write_calls<=output.bytes.len()/(LINE_BUFFER_BYTES-64)+2);
 }

 #[test]
 fn multiple_records_are_flushed_separately_with_no_cross_record_tail() {
  let values=[serde_json::json!({"sequence":1}),numeric_frame(),serde_json::json!({"sequence":3})];
  let mut output=CountingWrite::default();let mut all=Vec::new();
  for (index,value) in values.iter().enumerate() {
   write_line(&mut output,value).unwrap();all.extend(expected(value));
   assert_eq!(output.bytes,all,"the whole record must be available before return");
   assert_eq!(output.flush_calls,index+1);
  }
  let parsed=output.bytes.split(|byte|*byte==b'\n').filter(|line|!line.is_empty())
   .map(|line|serde_json::from_slice::<serde_json::Value>(line).unwrap()).collect::<Vec<_>>();
  assert_eq!(parsed,values.to_vec());
 }

 #[test]
 fn short_writes_are_completed_via_the_standard_write_contract() {
  let value=numeric_frame();let mut output=CountingWrite{max_accept:7,..Default::default()};
  write_line(&mut output,&value).unwrap();assert_complete(&output,&value);
  assert!(output.write_calls>output.bytes.len()/8);
 }

 #[test]
 fn zero_write_returns_write_zero_without_a_drop_retry() {
  let value=serde_json::json!({"sequence":1});
  let mut output=CountingWrite{write_zero:true,..Default::default()};
  let error=write_line(&mut output,&value).unwrap_err();assert_eq!(error.kind(),io::ErrorKind::WriteZero);
  assert_eq!(output.write_calls,1);assert_eq!(output.flush_calls,0);assert!(output.bytes.is_empty());
 }

 #[test]
 fn failed_final_buffer_write_returns_once_without_implicit_retry() {
  let value=serde_json::json!({"sequence":1});
  let mut output=CountingWrite{fail_after:Some(0),..Default::default()};
  let error=write_line(&mut output,&value).unwrap_err();assert_eq!(error.kind(),io::ErrorKind::BrokenPipe);
  assert_eq!(output.write_calls,1);assert_eq!(output.flush_calls,0);assert!(output.bytes.is_empty());
 }

 #[test]
 fn mid_record_write_failure_keeps_only_the_written_prefix_without_drop_retry() {
  let value=numeric_frame();let mut output=CountingWrite{fail_after:Some(37),..Default::default()};
  let error=write_line(&mut output,&value).unwrap_err();assert_eq!(error.kind(),io::ErrorKind::BrokenPipe);
  assert_eq!(output.bytes,expected(&value)[..37]);
  assert_eq!(output.write_calls,2,"one short prefix write, then one error; no third Drop attempt");
  assert_eq!(output.flush_calls,0,"formatting failed, so do not attempt the final flush");
 }

 #[test]
 fn underlying_flush_error_is_returned_without_repeating_io() {
  let value=serde_json::json!({"sequence":1});
  let mut output=CountingWrite{fail_flush:true,..Default::default()};
  let error=write_line(&mut output,&value).unwrap_err();assert_eq!(error.kind(),io::ErrorKind::Other);
  assert_eq!(output.bytes,expected(&value));assert_eq!(output.write_calls,1);assert_eq!(output.flush_calls,1);
 }

 #[test]
 fn interface_write_calls_are_reduced_without_claiming_os_syscall_counts() {
  let value=numeric_frame();let mut original=CountingWrite::default();let mut buffered=CountingWrite::default();
  writeln!(&mut original,"{value}").unwrap();write_line(&mut buffered,&value).unwrap();
  assert_eq!(original.bytes,buffered.bytes);
  assert!(buffered.write_calls<original.write_calls/8,
   "Write interface calls: original={}, buffered={}",original.write_calls,buffered.write_calls);
  eprintln!("Current137 Write-interface evidence only: bytes={}, original_calls={}, buffered_calls={}, configured_buffer_bytes={}; no OS-syscall claim",
   buffered.bytes.len(),original.write_calls,buffered.write_calls,LINE_BUFFER_BYTES);
 }

// Source-only definitions. No environment mutation, filesystem IO, sleeps, or GUI.
// The original 11 serializer/short-write regressions now exercise write_record.
fn write_line(output:&mut impl Write,value:&serde_json::Value)->io::Result<()> {
 let bytes=measure(value,FILE_BYTES).expect("fixture fits one slot");
 let (written,failure)=write_record(output,value,bytes);
 if let Some(error)=failure{return Err(io::Error::new(error.io_kind.unwrap_or(io::ErrorKind::Other),error.message));}
 assert_eq!(written,bytes);Ok(())
}

use std::{cell::RefCell,rc::Rc};
struct Memory {
 files:[Option<Vec<u8>>;SLOT_COUNT],writes:usize,flushes:usize,creates:usize,closes:usize,
 max_accept:usize,interruptions:usize,fail_after:Option<usize>,raw_error:Option<i32>,
 write_zero:bool,fail_flush:bool,fail_create:bool,
}
impl Default for Memory {
 fn default()->Self {Self{files:std::array::from_fn(|_|None),writes:0,flushes:0,creates:0,closes:0,
  max_accept:usize::MAX,interruptions:0,fail_after:None,raw_error:None,write_zero:false,fail_flush:false,fail_create:false}}
}
type Shared=Rc<RefCell<Memory>>;
struct MemorySlots(Shared);
struct MemorySink {shared:Shared,index:usize}
impl Write for MemorySink {
 fn write(&mut self,bytes:&[u8])->io::Result<usize> {
  let mut state=self.shared.borrow_mut();state.writes+=1;
  if state.interruptions>0 {state.interruptions-=1;return Err(io::ErrorKind::Interrupted.into());}
  if state.write_zero{return Ok(0);}
  let prior=state.files[self.index].as_ref().unwrap().len();
  if state.fail_after.is_some_and(|limit|prior>=limit) {
   return Err(state.raw_error.map(io::Error::from_raw_os_error)
    .unwrap_or_else(||io::Error::new(io::ErrorKind::BrokenPipe,"owned test write error")));
  }
  let allowance=state.fail_after.map_or(usize::MAX,|limit|limit-prior);
  let accepted=bytes.len().min(state.max_accept).min(allowance);
  state.files[self.index].as_mut().unwrap().extend_from_slice(&bytes[..accepted]);Ok(accepted)
 }
 fn flush(&mut self)->io::Result<()> {
  let mut state=self.shared.borrow_mut();state.flushes+=1;
  if state.fail_flush {Err(io::Error::other("owned test flush error"))} else {Ok(())}
 }
}
impl Slots for MemorySlots {
 type Sink=MemorySink;
 fn create_unused(&mut self)->Result<Option<(usize,MemorySink)>,DiagnosticFailure> {
  let mut state=self.0.borrow_mut();
  if state.fail_create{return Err(DiagnosticFailure::io("create_slot",&io::Error::from_raw_os_error(5)));}
  let index=state.files.iter().position(Option::is_none);
  if let Some(index)=index {
   state.files[index]=Some(Vec::new());state.creates+=1;
   Ok(Some((index,MemorySink{shared:self.0.clone(),index})))
  } else {Ok(None)}
 }
 fn close(&mut self){self.0.borrow_mut().closes+=1;}
}
fn memory(limits:Limits)->(Session<MemorySlots>,Shared) {
 let shared=Rc::new(RefCell::new(Memory::default()));
 (Session::new(MemorySlots(shared.clone()),limits),shared)
}
fn count_calls(shared:&Shared)->(usize,usize,usize) {
 let state=shared.borrow();(state.writes,state.flushes,state.creates)
}
fn failure(session:&Session<MemorySlots>)->&DiagnosticFailure {
 assert_eq!(session.status.mode,DiagnosticMode::Halted);session.status.first_failure.as_ref().unwrap()
}
fn lines(bytes:&[u8])->Vec<serde_json::Value> {
 if bytes.is_empty(){return Vec::new();}
 assert_eq!(bytes.last(),Some(&b'\n'),"successful slots end at a complete record boundary");
 bytes.split(|byte|*byte==b'\n').filter(|line|!line.is_empty())
  .map(|line|serde_json::from_slice(line).unwrap()).collect()
}

#[test]
fn timing_environment_alone_is_disabled_and_explicit_gate_requires_target() {
 assert_eq!(request(None,Some(OsStr::new("not-even-absolute"))).unwrap(),None);
 for gate in ["","0","true","yes","01"] {
  assert_eq!(request(Some(OsStr::new(gate)),Some(OsStr::new("invalid"))).unwrap(),None);
 }
 let error=request(Some(OsStr::new("1")),None).unwrap_err();
 assert_eq!((error.code,error.stage),("missing_target","config"));
}

#[test]
fn explicit_request_uses_fixed_sibling_namespace_and_rejects_relative_target() {
 #[cfg(windows)]let original=Path::new("E:\\owned\\directory-timing.jsonl");
 #[cfg(not(windows))]let original=Path::new("/owned/directory-timing.jsonl");
 let requested=request(Some(OsStr::new("1")),Some(original.as_os_str())).unwrap().unwrap();
 assert_eq!(requested,original.with_file_name("directory-timing.jsonl.bounded-v1"));
 assert_eq!(request(Some(OsStr::new("1")),Some(OsStr::new("relative.jsonl"))).unwrap_err().code,"invalid_target");
 assert_eq!(SLOT_COUNT,4);assert_eq!(FILE_BYTES,8*1024*1024);assert_eq!(SESSION_BYTES,16*1024*1024);
}

#[test]
fn complete_utf8_plus_lf_budget_is_counted_before_any_slot_or_write() {
 let value=serde_json::json!({"message":"\u{6587}\u{4ef6}\n\"quoted\""});
 let bytes=expected(&value).len()as u64;
 assert_eq!(measure(&value,bytes).unwrap(),bytes);
 assert_eq!(measure(&value,bytes-1).unwrap_err().code,"record_budget");
 let (mut session,shared)=memory(Limits{file:bytes-1,session:bytes*10});
 session.write_value(&value);
 assert_eq!(failure(&session).code,"record_budget");assert_eq!(count_calls(&shared),(0,0,0));
 assert_eq!(session.status.session_reserved_bytes,0);
}

#[test]
fn rotation_uses_at_most_four_unused_slots_and_keeps_whole_records() {
 let value=serde_json::json!({"n":1});let bytes=expected(&value).len()as u64;
 let (mut session,shared)=memory(Limits{file:bytes*2,session:bytes*100});
 for _ in 0..9{session.write_value(&value);}
 assert_eq!(failure(&session).code,"slot_budget");assert_eq!(session.status.records_written,8);
 assert_eq!(session.status.session_reserved_bytes,bytes*8);assert_eq!(session.status.files_created,4);
 let state=shared.borrow();assert_eq!(state.creates,4);assert_eq!(state.flushes,8);
 for file in &state.files {
  let file=file.as_ref().unwrap();assert_eq!(file.len()as u64,bytes*2);
  assert_eq!(lines(file),vec![value.clone(),value.clone()]);
 }
 assert_eq!(state.files.iter().flatten().map(Vec::len).sum::<usize>()as u64,bytes*8);
}

#[test]
fn new_session_never_reopens_existing_partial_or_complete_slots() {
 let value=serde_json::json!({"new":true});
 let (session,shared)=memory(LIMITS);drop(session);
 let old=b"{partial-old-prefix".to_vec();let complete=expected(&serde_json::json!({"old":true}));
 {let mut state=shared.borrow_mut();state.files[0]=Some(old.clone());state.files[1]=Some(complete.clone());}
 let mut session=Session::new(MemorySlots(shared.clone()),LIMITS);session.write_value(&value);session.close();
 let state=shared.borrow();assert_eq!(state.files[0].as_ref().unwrap(),&old);
 assert_eq!(state.files[1].as_ref().unwrap(),&complete);
 assert_eq!(state.files[2].as_ref().unwrap(),&expected(&value));assert!(state.files[3].is_none());
 assert_eq!(state.creates,1);assert_eq!(session.status.records_written,1);
}

#[test]
fn all_old_slots_are_preserved_when_no_unused_name_remains() {
 let (mut session,shared)=memory(LIMITS);
 let old=std::array::from_fn::<_,SLOT_COUNT,_>(|index|Some(format!("old-{index}").into_bytes()));
 shared.borrow_mut().files=old.clone();session.write_value(&serde_json::json!({"new":true}));
 assert_eq!(failure(&session).code,"slot_budget");assert_eq!(count_calls(&shared),(0,0,0));
 assert_eq!(shared.borrow().files,old);
}

#[test]
fn session_cap_is_reserved_whole_and_stops_at_complete_boundary() {
 let value=serde_json::json!({"n":1});let bytes=expected(&value).len()as u64;
 let (mut exact,shared)=memory(Limits{file:bytes*8,session:bytes*2});
 exact.write_value(&value);exact.write_value(&value);
 assert_eq!(failure(&exact).code,"session_budget");assert_eq!(exact.status.records_written,2);
 assert_eq!(exact.status.session_reserved_bytes,bytes*2);
 let calls=count_calls(&shared);exact.write_value(&value);assert_eq!(count_calls(&shared),calls);
 assert_eq!(lines(shared.borrow().files[0].as_ref().unwrap()),vec![value.clone(),value.clone()]);

 let (mut partial,shared)=memory(Limits{file:bytes*8,session:bytes*2-1});
 partial.write_value(&value);partial.write_value(&value);
 assert_eq!(failure(&partial).code,"session_budget");assert_eq!(partial.status.records_written,1);
 assert_eq!(partial.status.session_reserved_bytes,bytes);
 assert_eq!(shared.borrow().files[0].as_ref().unwrap(),&expected(&value));
}

#[test]
fn a_single_record_larger_than_session_cap_creates_no_empty_slot() {
 let value=serde_json::json!({"n":1});let bytes=expected(&value).len()as u64;
 let (mut session,shared)=memory(Limits{file:bytes*8,session:bytes-1});
 session.write_value(&value);assert_eq!(failure(&session).code,"session_budget");
 assert_eq!(count_calls(&shared),(0,0,0));assert_eq!(session.status.session_reserved_bytes,0);
}

#[test]
fn interrupted_and_legal_short_writes_complete_with_standard_retry_semantics() {
 let value=numeric_frame();let (mut session,shared)=memory(LIMITS);
 {let mut state=shared.borrow_mut();state.interruptions=2;state.max_accept=7;}
 session.write_value(&value);assert_eq!(session.status.mode,DiagnosticMode::Ready);
 assert_eq!(session.status.records_written,1);assert!(session.status.first_failure.is_none());
 let state=shared.borrow();assert_eq!(state.interruptions,0);
 assert_eq!(state.files[0].as_ref().unwrap(),&expected(&value));assert_eq!(state.flushes,1);
 assert!(state.writes>state.files[0].as_ref().unwrap().len()/8);
}

#[test]
fn partial_error_preserves_first_os_evidence_and_never_appends_or_retries_on_drop() {
 let value=numeric_frame();let (mut session,shared)=memory(LIMITS);
 {let mut state=shared.borrow_mut();state.fail_after=Some(37);state.raw_error=Some(5);}
 session.write_value(&value);
 let error=failure(&session).clone();assert_eq!(error.stage,"write");assert_eq!(error.raw_os_error,Some(5));
 assert_eq!(error.io_kind,Some(io::Error::from_raw_os_error(5).kind()));
 assert_eq!(session.status.records_written,0);assert_eq!(session.status.session_reserved_bytes,expected(&value).len()as u64);
 assert_eq!(shared.borrow().files[0].as_ref().unwrap(),&expected(&value)[..37]);
 let calls=count_calls(&shared);assert_eq!(calls,(2,0,1));
 session.write_value(&serde_json::json!({"later":true}));session.close();
 assert_eq!(session.status.first_failure,Some(error));drop(session);
 assert_eq!(count_calls(&shared),calls,"no retry, append, next slot, or flush after a terminal error");
}

#[test]
fn zero_write_halts_once_and_does_not_flush_or_open_a_replacement_slot() {
 let (mut session,shared)=memory(LIMITS);shared.borrow_mut().write_zero=true;
 session.write_value(&serde_json::json!({"n":1}));
 assert_eq!(failure(&session).io_kind,Some(io::ErrorKind::WriteZero));assert_eq!(count_calls(&shared),(1,0,1));
 let calls=count_calls(&shared);session.write_value(&serde_json::json!({"n":2}));drop(session);
 assert_eq!(count_calls(&shared),calls);
}

#[test]
fn flush_failure_preserves_evidence_and_complete_prefix_is_not_followed_by_new_records() {
 let value=serde_json::json!({"n":1});let (mut session,shared)=memory(LIMITS);shared.borrow_mut().fail_flush=true;
 session.write_value(&value);assert_eq!(failure(&session).stage,"flush");
 assert_eq!(session.status.records_written,0);assert_eq!(shared.borrow().files[0].as_ref().unwrap(),&expected(&value));
 assert_eq!(count_calls(&shared),(1,1,1));let calls=count_calls(&shared);
 session.write_value(&value);session.close();drop(session);assert_eq!(count_calls(&shared),calls);
}

#[test]
fn slot_creation_failure_is_reported_once_without_reserving_bytes_or_writing() {
 let (mut session,shared)=memory(LIMITS);shared.borrow_mut().fail_create=true;
 session.write_value(&serde_json::json!({"n":1}));
 assert_eq!(failure(&session).stage,"create_slot");assert_eq!(failure(&session).raw_os_error,Some(5));
 assert_eq!(session.status.session_reserved_bytes,0);assert_eq!(count_calls(&shared),(0,0,0));
}

#[test]
fn shutdown_is_terminal_and_completed_records_need_no_drop_flush() {
 let value=serde_json::json!({"n":1});let (mut session,shared)=memory(LIMITS);
 session.write_value(&value);let calls=count_calls(&shared);assert_eq!(calls,(1,1,1));
 session.close();assert_eq!(session.status.mode,DiagnosticMode::Closed);
 assert!(session.status.first_failure.is_none());assert!(session.status.active_slot.is_none());
 session.write_value(&value);session.close();drop(session);assert_eq!(count_calls(&shared),calls);
 assert_eq!(shared.borrow().files[0].as_ref().unwrap(),&expected(&value));
}

#[test]
fn failure_notice_preserves_codes_without_exposing_private_message_and_supports_short_writes() {
 let error=DiagnosticFailure{code:"io_error",stage:"create_slot",io_kind:Some(io::ErrorKind::PermissionDenied),
  raw_os_error:Some(5),message:"E:\\private-user-root\\secret.jsonl".into()};
 let mut output=CountingWrite{max_accept:3,..Default::default()};
 write_failure_notice(&mut output,&error).unwrap();
 let notice=std::str::from_utf8(&output.bytes).unwrap();
 assert!(notice.contains("code=io_error stage=create_slot"));assert!(notice.contains("raw_os_error=Some(5)"));
 assert!(!notice.contains("private-user-root"));assert!(!notice.contains("secret.jsonl"));assert!(!notice.contains("E:"));
 assert_eq!(notice.lines().count(),1);
}
