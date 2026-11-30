//! Bounded literal UTF-8 search. No file access, regex, GUI or global workers.
use std::{ops::Range,sync::{Arc,Condvar,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
pub const MAX_BYTES:usize=8*1024*1024;
pub const MAX_QUERY_BYTES:usize=1024;
pub const MAX_MATCHES:usize=4096;
const CHUNK:usize=32*1024;
pub const CONTROL_EDGE:f32=28.;
pub const COUNT_WIDTH:f32=66.;
pub const RAIL_WIDTH:f32=12.;
pub const SEARCH_GAP:f32=6.;
pub const QUERY_BASIS:f32=120.;
pub const QUERY_MIN:f32=80.;
pub const COUNT_MIN:f32=24.;
pub const CONTROLS_BASIS:f32=COUNT_WIDTH+3.*CONTROL_EDGE+3.*SEARCH_GAP;
pub const CONTROLS_MIN:f32=COUNT_MIN+3.*CONTROL_EDGE+3.*SEARCH_GAP;
pub(crate) fn toolbar_budget(width:f32,gap:f32,popup:bool)->f32{(width-CONTROL_EDGE-if popup{gap*0.5}else{0.}).max(0.)}
#[derive(Clone,Debug,PartialEq,Eq)]pub(crate) struct EditKey{pub bytes:usize,pub prefix:Arc<str>,pub composing:bool}
pub(crate) fn edit_key(text:&str,composing:bool)->EditKey{let mut end=text.len().min(MAX_QUERY_BYTES+4);while !text.is_char_boundary(end){end-=1;}EditKey{bytes:text.len(),prefix:Arc::from(&text[..end]),composing}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub(crate) enum Limit {Bytes,Matches,Time}
#[derive(Clone,Debug)] pub(crate) struct Result {pub document:u64,pub revision:u64,pub hits:Vec<Range<usize>>,pub scanned:usize,pub total:usize,pub limited:Option<Limit>,pub cancelled:bool,pub invalid:bool}
#[derive(Clone)] pub(crate) struct Request {pub document:u64,pub revision:u64,pub text:Arc<str>,pub query:Arc<str>,pub cancel:Arc<AtomicBool>}
pub(crate) fn scan(request:&Request,budget:Duration)->Result {
 let mut result=Result{document:request.document,revision:request.revision,hits:Vec::new(),scanned:0,total:request.text.len(),limited:None,cancelled:false,invalid:false};
 if request.query.len()>MAX_QUERY_BYTES || request.query.chars().count()>256 {result.invalid=true;return result;}
 if request.query.is_empty(){return result;}
 let started=Instant::now();let text=request.text.as_ref();let query=request.query.as_ref();let mut maximum=text.len().min(MAX_BYTES);
 while !text.is_char_boundary(maximum){maximum-=1;}
 let mut start=0;
 while start<maximum {
  if request.cancel.load(Ordering::Acquire){result.cancelled=true;return result;}
  if started.elapsed()>=budget {result.limited=Some(Limit::Time);return result;}
  let mut end=(start+CHUNK).min(maximum);while !text.is_char_boundary(end){end-=1;}
  let mut lookahead=(end+query.len().saturating_sub(1)).min(maximum);while !text.is_char_boundary(lookahead){lookahead-=1;}
  let mut offset=start;
  while offset<end {
   let Some(relative)=text[offset..lookahead].find(query)else{break;};let found=offset+relative;if found>=end{break;}
   result.hits.push(found..found+query.len());
   if result.hits.len()>=MAX_MATCHES {result.scanned=found+query.len();result.limited=Some(Limit::Matches);return result;}
   offset=found+query.len();
  }
  result.scanned=end;start=end.max(offset);
 }
 result.scanned=maximum;if maximum<text.len(){result.limited=Some(Limit::Bytes);}result
}
#[derive(Default)] struct Mailbox {pending:Option<Request>,result:Option<Result>,current:Option<Arc<AtomicBool>>,stop:bool}
struct Shared {mailbox:Mutex<Mailbox>,wake:Condvar,exited:AtomicBool}
pub(crate) struct Worker {shared:Arc<Shared>,thread:Option<thread::JoinHandle<()>>}
impl Worker {
 pub fn new()->Self {Self{shared:Arc::new(Shared{mailbox:Mutex::new(Mailbox::default()),wake:Condvar::new(),exited:AtomicBool::new(true)}),thread:None}}
 pub fn finished(&self)->bool{self.thread.as_ref().is_some_and(|thread|thread.is_finished())}
 pub fn submit(&mut self,request:Request)->std::io::Result<()> {
  if self.finished(){self.cancel();if let Some(thread)=self.thread.take(){let _=thread.join();}}
  if self.thread.is_none(){let shared=self.shared.clone();shared.exited.store(false,Ordering::Release);self.thread=Some(thread::Builder::new().name("text-find".into()).spawn(move||{
   loop {
    let request={let mut box_=shared.mailbox.lock().unwrap_or_else(|e|e.into_inner());while box_.pending.is_none()&&!box_.stop {box_=shared.wake.wait(box_).unwrap_or_else(|e|e.into_inner());}if box_.stop{break;}box_.pending.take().unwrap()};
    let result=scan(&request,Duration::from_millis(200));let mut box_=shared.mailbox.lock().unwrap_or_else(|e|e.into_inner());
    if !box_.stop&&!request.cancel.load(Ordering::Acquire)&&box_.current.as_ref().is_some_and(|token|Arc::ptr_eq(token,&request.cancel)){box_.result=Some(result);}
   }
   shared.exited.store(true,Ordering::Release);
  })?);}
  let mut box_=self.shared.mailbox.lock().unwrap_or_else(|e|e.into_inner());if let Some(old)=box_.current.take(){old.store(true,Ordering::Release);}if let Some(old)=box_.pending.take(){old.cancel.store(true,Ordering::Release);}box_.result=None;box_.current=Some(request.cancel.clone());box_.pending=Some(request);self.shared.wake.notify_one();Ok(())
 }
 pub fn cancel(&self){let mut b=self.shared.mailbox.lock().unwrap_or_else(|e|e.into_inner());if let Some(old)=b.current.take(){old.store(true,Ordering::Release);}if let Some(old)=b.pending.take(){old.cancel.store(true,Ordering::Release);}b.result=None;}
 pub fn take(&self)->Option<Result>{self.shared.mailbox.lock().unwrap_or_else(|e|e.into_inner()).result.take()}
}
impl Drop for Worker {fn drop(&mut self){self.cancel();self.shared.mailbox.lock().unwrap_or_else(|e|e.into_inner()).stop=true;self.shared.wake.notify_one();/* Never wait on a worker from the UI thread. */}}
pub(crate) fn accepts(result:&Result,document:u64,revision:u64)->bool{result.document==document&&result.revision==revision&&!result.cancelled&&!result.invalid}
pub(crate) fn next(active:Option<usize>,count:usize,forward:bool)->Option<usize>{if count==0{return None;}Some(match active{None=>if forward{0}else{count-1},Some(i)=>if forward{(i+1)%count}else{(i+count-1)%count}})}
#[derive(Debug,PartialEq,Eq)]pub(crate) struct Segment {pub range:Range<usize>,pub syntax:Option<usize>,pub hit:Option<usize>,pub selected:bool,pub link:Option<usize>}
/// Disjoint spans let selection, links, search backgrounds and syntax colors coexist.
pub(crate) fn segments(length:usize,syntax:&[Range<usize>],hits:&[Range<usize>],selected:Option<&Range<usize>>,links:&[Range<usize>])->Vec<Segment>{
 let mut events=vec![(0,4,0,true),(length,4,0,false)];
 for(kind,ranges)in[(0,syntax),(1,hits),(3,links)]{for(index,r)in ranges.iter().enumerate(){if r.start<r.end&&r.end<=length{events.push((r.start,kind,index,true));events.push((r.end,kind,index,false));}}}
 if let Some(r)=selected.filter(|r|r.start<r.end&&r.end<=length){events.push((r.start,2,0,true));events.push((r.end,2,0,false));}
 events.sort_unstable();let mut active:[std::collections::BTreeSet<usize>;5]=std::array::from_fn(|_|std::collections::BTreeSet::new());let mut i=0;let mut result=Vec::new();
 while i<events.len(){let start=events[i].0;while i<events.len()&&events[i].0==start{let(_,kind,index,add)=events[i];if add{active[kind].insert(index);}else{active[kind].remove(&index);}i+=1;}
  if let Some(next)=events.get(i){if start<next.0{result.push(Segment{range:start..next.0,syntax:active[0].first().copied(),hit:active[1].first().copied(),selected:!active[2].is_empty(),link:active[3].first().copied()});}}
 }result
}
#[cfg(test)]mod tests {
 use super::*;
 fn request(text:&str,q:&str)->Request{Request{document:1,revision:2,text:Arc::from(text),query:Arc::from(q),cancel:Arc::new(AtomicBool::new(false))}}
 #[test]fn chinese_emoji_and_crlf_return_original_byte_ranges(){let r=scan(&request("甲😀\r\n甲😀尾","甲😀"),Duration::from_secs(1));assert_eq!(r.hits,vec![0..7,9..16]);for h in r.hits{assert_eq!(&"甲😀\r\n甲😀尾"[h],"甲😀");}}
 #[test]fn chunk_boundary_match_is_neither_lost_nor_duplicated(){let s="x".repeat(CHUNK-1)+"中文END";let r=scan(&request(&s,"中文END"),Duration::from_secs(1));assert_eq!(r.hits,vec![CHUNK-1..CHUNK+8]);}
 #[test]fn literal_not_regex_and_nonoverlapping(){assert_eq!(scan(&request("a.* a.*","a.*"),Duration::from_secs(1)).hits,vec![0..3,4..7]);assert_eq!(scan(&request("aaaaa","aa"),Duration::from_secs(1)).hits,vec![0..2,2..4]);}
 #[test]fn empty_invalid_cancelled_and_timed_results_are_distinct(){let r=scan(&request("a",""),Duration::from_secs(1));assert!(r.hits.is_empty()&&!r.invalid);assert!(scan(&request("a",&"中".repeat(257)),Duration::from_secs(1)).invalid);let x=request("a","a");x.cancel.store(true,Ordering::Release);assert!(scan(&x,Duration::from_secs(1)).cancelled);assert_eq!(scan(&request("a","a"),Duration::ZERO).limited,Some(Limit::Time));}
 #[test]fn byte_and_match_budgets_are_reported(){let r=scan(&request(&"x".repeat(MAX_BYTES+10),"no"),Duration::from_secs(2));assert_eq!(r.scanned,MAX_BYTES);assert_eq!(r.limited,Some(Limit::Bytes));let r=scan(&request(&"a".repeat(MAX_MATCHES+2),"a"),Duration::from_secs(1));assert_eq!(r.hits.len(),MAX_MATCHES);assert_eq!(r.limited,Some(Limit::Matches));}
 #[test]fn stale_document_query_and_cancelled_results_cannot_publish(){let r=scan(&request("中文","中文"),Duration::from_secs(1));assert!(accepts(&r,1,2));assert!(!accepts(&r,2,2));assert!(!accepts(&r,1,3));}
 #[test]fn navigation_wraps_in_both_directions_and_empty_stays_empty(){assert_eq!(next(None,0,true),None);assert_eq!(next(None,3,true),Some(0));assert_eq!(next(None,3,false),Some(2));assert_eq!(next(Some(2),3,true),Some(0));assert_eq!(next(Some(0),3,false),Some(2));}
 #[test]fn syntax_and_search_overlap_become_disjoint_ranges(){assert_eq!(segments(12,&[0..6,8..12],&[3..10],None,&[]),vec![Segment{range:0..3,syntax:Some(0),hit:None,selected:false,link:None},Segment{range:3..6,syntax:Some(0),hit:Some(0),selected:false,link:None},Segment{range:6..8,syntax:None,hit:Some(0),selected:false,link:None},Segment{range:8..10,syntax:Some(1),hit:Some(0),selected:false,link:None},Segment{range:10..12,syntax:Some(1),hit:None,selected:false,link:None}]);}
 #[test]fn selection_and_link_spans_compose_with_search_and_syntax(){let selected=4..8;assert_eq!(segments(12,&[0..6],&[3..10],Some(&selected),&[8..12]),vec![Segment{range:0..3,syntax:Some(0),hit:None,selected:false,link:None},Segment{range:3..4,syntax:Some(0),hit:Some(0),selected:false,link:None},Segment{range:4..6,syntax:Some(0),hit:Some(0),selected:true,link:None},Segment{range:6..8,syntax:None,hit:Some(0),selected:true,link:None},Segment{range:8..10,syntax:None,hit:Some(0),selected:false,link:Some(0)},Segment{range:10..12,syntax:None,hit:None,selected:false,link:Some(0)}]);}
 #[test]fn caret_focus_notifications_are_not_new_queries_but_ime_commit_is(){let a=edit_key("中文",false);assert_eq!(a,edit_key("中文",false));assert_ne!(a,edit_key("中文",true));assert_ne!(a,edit_key("中文新",false));let huge=edit_key(&"中".repeat(100_000),false);assert_eq!(huge.bytes,300_000);assert!(huge.prefix.len()<=MAX_QUERY_BYTES+4);}
 #[test]fn latest_request_wins_and_drop_stops_owned_worker(){let mut w=Worker::new();let shared=w.shared.clone();for i in 0..20{let mut r=request("甲乙甲","甲");r.revision=i;w.submit(r).unwrap();}let end=Instant::now()+Duration::from_secs(2);let r=loop{if let Some(r)=w.take(){break r;}assert!(Instant::now()<end);thread::yield_now();};assert_eq!(r.revision,19);assert_eq!(r.hits,vec![0..3,6..9]);drop(w);while !shared.exited.load(Ordering::Acquire){assert!(Instant::now()<end);thread::yield_now();}}
}
