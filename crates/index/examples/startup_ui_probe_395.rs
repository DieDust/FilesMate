//! Finite component execution of exact desktop caller bodies. No GUI is created.
//! Context/visibility and transport are explicit inert adapters, not another controller.
extern crate self as fm_application;
pub use fm_index::*;
mod tag_projection{pub(crate) const ENV:&str="FM_TAG_DATA_ROOT";}
#[path="startup_ui_395/native.rs"]mod native;
pub type IndexAction=fm_index::management::Action;
pub type IndexReply=fm_index::management::Reply;
pub type IndexStatus=fm_index::management::Status;
pub use fm_index::ipc::broker::{StartupWitness as IndexStartup,StartupPhase as IndexStartupPhase,StartupKey as IndexStartupKey};
#[path="../../application/src/index_management_flow.rs"]
pub mod index_management_flow;
#[path="../../desktop/src/index_management_policy.rs"]
mod policy;
mod caller_fixture {
use super::*;
use index_management_flow::{Controller,ReadPhase};
use fm_contracts::{FileId,LocatedFile};
use std::{cell::RefCell,collections::HashMap,marker::PhantomData,rc::Rc,sync::{mpsc,atomic::{AtomicU64,Ordering}},time::{Instant,Duration}};
static NEXT:AtomicU64=AtomicU64::new(39500);
fn next()->u64{NEXT.fetch_add(1,Ordering::Relaxed)}
fn record(value:serde_json::Value){native::event("actual_desktop_record",value);}
#[derive(Default,Clone,Debug)]struct UiText(String);
impl UiText{fn message(s:&str)->Self{Self(s.into())}}
impl From<String> for UiText{fn from(s:String)->Self{Self(s)}}
impl From<&str> for UiText{fn from(s:&str)->Self{Self(s.into())}}
struct Context<T>{notifies:usize,_type:PhantomData<T>}
type App=Context<Browser>;
impl<T> Context<T>{fn notify(&mut self){self.notifies+=1;}}
#[derive(Clone,Copy,PartialEq,Eq)]enum TabKind{Settings,Directory}
struct Session{id:u64}
struct Tab{kind:TabKind,session:Session,workspace_settings:Option<WorkspaceSettings>,search_page:Option<SearchBinding>}
struct Preferences{category:usize}
impl Preferences{fn read<T>(&self,_:&Context<T>)->&Self{self}}
struct State{
    flow:Controller,tx:mpsc::SyncSender<IndexReply>,rx:mpsc::Receiver<IndexReply>,status:Option<IndexStatus>,
    selected:Option<LocatedFile>,root_nodes:HashMap<FileId,u64>,notice:UiText,last:Instant,pid:u32,opening:bool,was_visible:bool,
}
impl std::ops::Deref for State{type Target=Controller;fn deref(&self)->&Controller{&self.flow}}
impl std::ops::DerefMut for State{fn deref_mut(&mut self)->&mut Controller{&mut self.flow}}
struct Sent{id:u64,action:IndexAction,deadline:Option<Instant>,tx:mpsc::SyncSender<IndexReply>}
#[derive(Default)]struct SyntheticTransport{pid:u32,opening:bool,sent:Vec<Sent>,startup:Option<IndexStartup>,real:Option<native::Client>}
#[derive(Clone)]struct Facade(Rc<RefCell<SyntheticTransport>>);
impl Default for Facade{fn default()->Self{Self(Rc::new(RefCell::new(SyntheticTransport{startup:Some(IndexStartup{key:IndexStartupKey{client:395,generation:0},phase:IndexStartupPhase::Dormant}),..Default::default()})))}}
impl Facade{
    fn index_pid(&self)->u32{let t=self.0.borrow();t.real.as_ref().map_or(t.pid,|c|c.metrics().pid)}
    fn index_opening(&self)->bool{let t=self.0.borrow();t.real.as_ref().map_or(t.opening,|c|c.metrics().opening)}
    fn manage_index(&self,id:u64,action:IndexAction,tx:mpsc::SyncSender<IndexReply>)->Result<(),String>{
        let mut t=self.0.borrow_mut();t.sent.push(Sent{id,action:action.clone(),deadline:None,tx:tx.clone()});
        if let Some(c)=&t.real{return c.send(fm_index::Command::Manage{request:id,action,reply:native::reply_sender(id,tx)});}Ok(())
    }
    fn index_startup(&self)->Option<IndexStartup>{let t=self.0.borrow();if let Some(c)=&t.real{native::startup(c)}else{t.startup}}
    fn reconcile_index_before(&self,id:u64,tx:mpsc::SyncSender<IndexReply>,deadline:Instant,owner:IndexStartupKey)->Result<(),String>{
        let real=self.0.borrow().real.clone();
        if let Some(c)=real {let result=native::bound(&c,id,native::reply_sender(id,tx.clone()),deadline,owner);if result.is_ok(){self.0.borrow_mut().sent.push(Sent{id,action:IndexAction::Inspect,deadline:Some(deadline),tx});}return result;}
        if !self.index_startup().is_some_and(|s|s.key==owner&&matches!(s.phase,IndexStartupPhase::Connected{..})){return Err("stale component witness".into());}
        self.inspect_index_before(id,tx,deadline)
    }
    fn inspect_index_before(&self,id:u64,tx:mpsc::SyncSender<IndexReply>,deadline:Instant)->Result<(),String>{
        let mut t=self.0.borrow_mut();
        if let Some(c)=&t.real{let result=c.inspect_before(id,native::reply_sender(id,tx.clone()),deadline);if result.is_ok(){t.sent.push(Sent{id,action:IndexAction::Inspect,deadline:Some(deadline),tx});}return result;}
        if let Some(s)=t.startup.as_mut(){if s.phase==IndexStartupPhase::Dormant{s.key.generation+=1;s.phase=IndexStartupPhase::Opening{started:deadline-Duration::from_secs(10)};t.opening=true;}}
        t.sent.push(Sent{id,action:IndexAction::Inspect,deadline:Some(deadline),tx});Ok(())
    }
    fn ready_after_deadline(&self){let mut t=self.0.borrow_mut();let deadline=t.sent[0].deadline.unwrap();t.pid=39501;t.opening=false;let s=t.startup.as_mut().unwrap();s.phase=IndexStartupPhase::Connected{started:deadline-Duration::from_secs(10),at:deadline+Duration::from_secs(1)};}
}
struct Directories{client:Facade}
struct Browser{index_management:State,directories:Directories,tabs:Vec<Tab>,active:usize,preferences:Preferences,show_history:bool,session_closing:Option<()>,functionality:Functionality}
impl Browser{
    fn close_operation_details(&mut self,_:Option<()>,_:&mut Context<Self>){}
    fn exclusion_receive(&mut self,_:&IndexReply)->bool{false}
    fn exclusion_expire(&mut self,_:u64)->bool{false}
}
include!("startup_ui_395/caller.rs");
fn fixture()->(Browser,Context<Browser>){let(tx,rx)=mpsc::sync_channel(4);(Browser{index_management:State{flow:Controller::default(),tx,rx,status:None,selected:None,root_nodes:HashMap::new(),notice:UiText::default(),last:Instant::now(),pid:0,opening:false,was_visible:true},directories:Directories{client:Facade::default()},tabs:vec![Tab{kind:TabKind::Settings,session:Session{id:39501},workspace_settings:None,search_page:None}],active:0,preferences:Preferences{category:2},show_history:false,session_closing:None,functionality:Functionality{system_toggles:SystemToggles{advanced:false}}},Context{notifies:0,_type:PhantomData})}
fn success(id:u64)->IndexReply{IndexReply{request:id,result:Ok(IndexStatus{schema:fm_index::INDEX_SCHEMA,database_bytes:0,budget_bytes:1,storage:None,roots:vec![],exclusions:Default::default()})}}
fn retire_cold(b:&mut Browser,cx:&mut Context<Browser>)->u64{
    b.submit_index_request(IndexAction::Inspect,false,cx);
    let id=b.directories.client.0.borrow().sent[0].id;
    *b.index_management.flow.pending.get_mut(&id).unwrap()=Instant::now()-Duration::from_secs(11);
    b.poll_index_management(cx);assert_eq!(b.index_management.read_phase,ReadPhase::Failed);assert!(b.index_management.pending.is_empty());id
}
fn cold_timeout_then_late_connection_issues_one_new_read(){
    let(mut b,mut cx)=fixture();let old=retire_cold(&mut b,&mut cx);
    b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
    assert_eq!(b.directories.client.0.borrow().sent.len(),2,"same-window late strict connection must schedule one NEW Inspect");
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];assert_ne!(old,fresh.id);assert!(matches!(fresh.action,IndexAction::Inspect));assert!(fresh.deadline.is_some());
    assert_eq!(b.index_management.pending.len(),1);assert!(!b.index_management.flow.can_write(),"connection alone must not unlock write");
    t.sent[0].tx.send(success(old)).unwrap();fresh.tx.send(success(fresh.id)).unwrap();drop(t);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Ready);assert!(b.index_management.pending.is_empty());
    b.poll_index_management(&mut cx);assert_eq!(b.directories.client.0.borrow().sent.len(),2);
}
fn explicit_refresh_still_accepts_only_current_terminal(){
    let(mut b,mut cx)=fixture();let old=retire_cold(&mut b,&mut cx);b.submit_index_request(IndexAction::Inspect,false,&mut cx);
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];t.sent[0].tx.send(success(old)).unwrap();drop(t);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.pending.len(),1);
    let t=b.directories.client.0.borrow();let fresh=&t.sent[1];fresh.tx.send(success(fresh.id)).unwrap();drop(t);
    b.poll_index_management(&mut cx);assert_eq!(b.index_management.read_phase,ReadPhase::Ready);
}
include!("startup_ui_395/cases.rs");
include!("startup_ui_395/route_cases.rs");
include!("startup_ui_395/route_caller.rs");
include!("startup_ui_395/natural404.rs");
use self::category::Category;
pub fn run(){let mode=std::env::args().nth(1).expect("exact component case");match mode.as_str(){"natural404"=>natural_entry404(),"entry"=>entry_before_first_read(),"entry-combined"=>combined_navigation_before_first_poll(),"cold"=>cold_timeout_then_late_connection_issues_one_new_read(),"explicit"=>explicit_refresh_still_accepts_only_current_terminal(),"controls"=>refusal_controls(),"native"=>native_journey(),"workspace"=>workspace_page_uses_actual_category_and_recovers(),"navigation"=>transient_navigation_revokes_before_next_poll(),_=>panic!("unknown case")};println!("PASS {mode}");}
}
fn main(){caller_fixture::run();}
