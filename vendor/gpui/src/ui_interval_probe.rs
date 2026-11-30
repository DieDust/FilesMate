//! Opt-in fixed-size spans; no log IO or JSON on the measured path.
use std::{cell::Cell, marker::PhantomData, rc::Rc,
    sync::{Mutex,OnceLock,atomic::{AtomicU64,AtomicBool,Ordering}},
    time::{Instant,SystemTime,UNIX_EPOCH}};
const LIMIT:u64=65536;
static ENABLED:OnceLock<bool>=OnceLock::new();
static STORE:OnceLock<Store>=OnceLock::new();
struct Store {origin:Instant,utc_us:u128,next:AtomicU64,dropped:AtomicU64,filtered:AtomicU64,full:AtomicBool,rows:Mutex<Vec<Row>>}
#[derive(Clone,Copy)]
struct Row {id:u64,parent:u64,kind:&'static str,hwnd:isize,tag:u32,queued:Option<u64>,start:u64,end:u64}
thread_local! {static CONTEXT:Cell<(u64,isize)>=const {Cell::new((0,0))};}
fn store()->Option<&'static Store>{
    if !*ENABLED.get_or_init(||std::env::var_os("FILESMATE_UI_INTERVAL_PROBE").is_some_and(|v|v=="1")){return None;}
    Some(STORE.get_or_init(||{
        let rows=Mutex::new(Vec::with_capacity(LIMIT as usize));
        let utc_us=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros();
        Store{origin:Instant::now(),utc_us,next:AtomicU64::new(0),dropped:AtomicU64::new(0),filtered:AtomicU64::new(0),full:AtomicBool::new(false),rows}
    }))
}
/// Public only so the host's timer probe can use this EXACT monotonic origin.
pub fn origin()->Option<Instant>{store().map(|s|s.origin)}
pub(crate) fn stamp()->Option<u64>{store().map(|s|s.origin.elapsed().as_micros() as u64)}
pub(crate) struct Span {row:Option<Row>,previous:(u64,isize),_main_thread:PhantomData<Rc<()>>}
impl Span {
    pub(crate) fn new(kind:&'static str,hwnd:isize,tag:u32)->Self{Self::queued(kind,hwnd,tag,None)}
    pub(crate) fn queued(kind:&'static str,hwnd:isize,tag:u32,queued:Option<u64>)->Self{
        let mut span=Self{row:None,previous:(0,0),_main_thread:PhantomData};
        let Some(s)=store() else{return span};
        if s.full.load(Ordering::Relaxed){return span;}
        let id=s.next.fetch_add(1,Ordering::Relaxed);
        let previous=CONTEXT.with(|c|c.get());
        let hwnd=if hwnd==0{previous.1}else{hwnd};
        span.previous=previous;
        span.row=Some(Row{id:id+1,parent:previous.0,kind,hwnd,tag,queued,start:s.origin.elapsed().as_micros() as u64,end:0});
        CONTEXT.with(|c|c.set((id+1,hwnd)));
        span
    }
}
impl Drop for Span {
    fn drop(&mut self){
        let Some(mut row)=self.row.take() else{return};
        let s=STORE.get().unwrap();row.end=s.origin.elapsed().as_micros() as u64;
        CONTEXT.with(|c|c.set(self.previous));
        // Never wait on another thread or formatting IO in a window procedure.
        // Retain slow work OR a delayed runnable; skip idle micro-spans.
        if row.kind != "frame_deferred" && row.end.saturating_sub(row.start)<200 && row.queued.is_none_or(|q|row.start.saturating_sub(q)<200){
            s.filtered.fetch_add(1,Ordering::Relaxed);return;
        }
        match s.rows.try_lock(){
            Ok(mut rows)=>{if rows.len()<LIMIT as usize{rows.push(row);}else{s.full.store(true,Ordering::Relaxed);}},
            Err(_)=>{s.dropped.fetch_add(1,Ordering::Relaxed);}
        }
    }
}
/// The host calls once after App::run; output is not benchmark time.
pub fn flush(){
    let Some(s)=STORE.get() else{return};
    use std::io::Write;
    let stderr=std::io::stderr();
    let mut output=std::io::BufWriter::with_capacity(65536,stderr.lock());
    let rows=match s.rows.lock(){Ok(mut rows)=>std::mem::take(&mut *rows),Err(_)=>return};
    let _ = writeln!(output,"{{\"phase\":\"ui_interval_origin\",\"utc_us\":{},\"clock\":\"shared_process_monotonic_us\"}}",s.utc_us);
    for r in &rows{
        let q=r.queued.map_or_else(||"null".into(),|v|v.to_string());
        let _ = writeln!(output,"{{\"phase\":\"ui_interval\",\"id\":{},\"parent\":{},\"kind\":\"{}\",\"hwnd\":{},\"tag\":{},\"queued_us\":{},\"start_us\":{},\"end_us\":{}}}",r.id,r.parent,r.kind,r.hwnd,r.tag,q,r.start,r.end);
    }
    let issued=s.next.load(Ordering::Relaxed);
    let _ = writeln!(output,"{{\"phase\":\"ui_interval_summary\",\"issued\":{},\"completed\":{},\"dropped_contention\":{},\"filtered_under_200us\":{},\"limit\":{},\"limit_reached\":{}}}",issued,rows.len(),s.dropped.load(Ordering::Relaxed),s.filtered.load(Ordering::Relaxed),LIMIT,s.full.load(Ordering::Relaxed));
}

#[cfg(test)] mod tests{
    use super::*;
    #[test]fn nested_parent_and_window_restore(){
        if store().is_none(){assert!(Span::new("off",1,0).row.is_none());return;}
        let a=Span::new("outer",42,1);let aid=a.row.unwrap().id;
        {let b=Span::new("inner",0,2);assert_eq!(b.row.unwrap().parent,aid);assert_eq!(b.row.unwrap().hwnd,42);}
        assert_eq!(CONTEXT.with(|c|c.get()),(aid,42));drop(a);assert_eq!(CONTEXT.with(|c|c.get()),(0,0));
    }
    #[test]fn queue_and_span_share_clock(){
        let Some(q)=stamp() else{return};let s=Span::queued("runnable",0,0,Some(q));
        let r=s.row.unwrap();assert!(r.start>=q);assert_eq!(r.queued,Some(q));
    }
    #[test]fn contention_drops_without_blocking(){
        let Some(s)=store() else{return};let before=s.dropped.load(Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(1));
        let guard=s.rows.lock().unwrap();drop(Span::queued("contended",0,0,Some(0)));drop(guard);
        assert!(s.dropped.load(Ordering::Relaxed)>before);assert_eq!(CONTEXT.with(|c|c.get()),(0,0));
    }
    // Run this test alone in its own process because the recorder is process-wide.
    #[test]#[ignore]fn capacity_is_hard_and_context_restores(){
        let Some(s)=store() else{return};
        std::thread::sleep(std::time::Duration::from_millis(1));
        for _ in 0..LIMIT+7{drop(Span::queued("cap",0,0,Some(0)));}
        assert!(s.next.load(Ordering::Relaxed)>=LIMIT);
        assert_eq!(s.rows.lock().unwrap().len(),LIMIT as usize);
        assert!(Span::new("after_cap",0,0).row.is_none());
        assert_eq!(CONTEXT.with(|c|c.get()),(0,0));
    }
}
