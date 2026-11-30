// Inert GPUI field/context adapter. No HWND, prompt, filesystem or registry I/O.
use std::{cell::{RefCell,Ref},rc::Rc,path::PathBuf,time::Duration,future::Future,pin::Pin,ops::AsyncFnOnce};
use fm_contracts::LocatedFile;
type WorkFuture=Pin<Box<dyn Future<Output=()>>>;
#[derive(Clone)] struct Host(Rc<RefCell<Browser>>);
struct Task<T>(std::marker::PhantomData<T>);
struct Context<T>{host:Host,tasks:Rc<RefCell<Vec<WorkFuture>>>,marker:std::marker::PhantomData<T>}
struct AsyncContext{tasks:Rc<RefCell<Vec<WorkFuture>>>}
struct EntityId;impl EntityId{fn as_u64(&self)->u64{1}}
impl<T> Context<T>{
 fn entity_id(&self)->EntityId{EntityId}
 fn notify(&mut self){}
 fn spawn<F>(&mut self,f:F)->Task<()> where F:for<'a> AsyncFnOnce(Host,&'a mut AsyncContext)->()+'static {
  let host=self.host.clone();let tasks=self.tasks.clone();
  self.tasks.borrow_mut().push(Box::pin(async move{let mut cx=AsyncContext{tasks};f(host,&mut cx).await}));Task(std::marker::PhantomData)
 }
 fn prompt_for_paths(&mut self,_:PathPromptOptions)->std::future::Ready<Result<Result<Option<Vec<PathBuf>>,()>,()>>{
  PROMPTS.with(|n|n.set(n.get()+1));std::future::ready(Ok(Ok(Some(vec![PathBuf::from(r"C:\inert\picked")]))))
 }
}
impl Host{
 fn update<R>(&self,cx:&mut AsyncContext,f:impl FnOnce(&mut Browser,&mut Context<Browser>)->R)->Result<R,()> {
  let mut context=Context{host:self.clone(),tasks:cx.tasks.clone(),marker:std::marker::PhantomData};Ok(f(&mut self.0.borrow_mut(),&mut context))
 }
}
struct Timer;impl Timer{async fn after(_:Duration){std::thread::sleep(Duration::from_millis(1));}}
struct PathPromptOptions{files:bool,directories:bool,multiple:bool,prompt:Option<String>}
struct OperationHub{user_operations:bool}
struct Entity<T>(T);impl<T> Entity<T>{fn read<C>(&self,_:&C)->&T{&self.0}}
struct Prefs{sidebar:fm_settings::sidebar::Sidebar}
struct PreferenceState{prefs:Prefs,revision:u64,writes:usize}
impl PreferenceState{
 fn sidebar_writable(&self)->bool{true}
 fn replace_sidebar(&mut self,next:fm_settings::sidebar::Sidebar,_:&mut Context<Browser>)->Result<(),String>{self.prefs.sidebar=next;self.revision+=1;self.writes+=1;Ok(())}
}
struct Preferences(RefCell<PreferenceState>);
impl Preferences{
 fn read<C>(&self,_:&C)->Ref<'_,PreferenceState>{self.0.borrow()}
 fn update<R>(&self,cx:&mut Context<Browser>,f:impl FnOnce(&mut PreferenceState,&mut Context<Browser>)->R)->R{f(&mut self.0.borrow_mut(),cx)}
}
struct Session{id:u64} #[derive(Clone,Copy)] struct Ticket{generation:u64}struct Tab{session:Session,directory_ticket:Option<Ticket>}
struct WorkspacePolicy{cloud:State}
struct Browser{
 is_primary:bool,operations:Entity<OperationHub>,preferences:Preferences,workspace_policy:WorkspacePolicy,
 tabs:Vec<Tab>,active:usize,native_handle:isize,session_closing:Option<()>,navigations:usize,
}
impl Browser{fn route_verified_directory(&mut self,_:usize,_:LocatedFile,_:Option<()>,_:&mut Context<Self>){self.navigations+=1;}}
fn record(_:serde_json::Value){}
thread_local!{static PROMPTS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
fn fixture(user:bool,primary:bool)->(Host,Context<Browser>,std::sync::Arc<catalog::Spy>){
 let (catalog,spy)=catalog::fixture();
 let folders=vec![fm_settings::sidebar::CloudFolder{id:1,label:"saved".into(),directory:catalog::file(2)}];
 let host=Host(Rc::new(RefCell::new(Browser{
  is_primary:primary,operations:Entity(OperationHub{user_operations:user}),
  preferences:Preferences(RefCell::new(PreferenceState{prefs:Prefs{sidebar:fm_settings::sidebar::Sidebar{cloud_folders:folders,next_cloud_id:2,..Default::default()}},revision:1,writes:0})),
  workspace_policy:WorkspacePolicy{cloud:State{catalog,..Default::default()}},
  tabs:vec![Tab{session:Session{id:7},directory_ticket:Some(Ticket{generation:3})}],active:0,native_handle:99,session_closing:None,navigations:0,
 })));
 let cx=Context{host:host.clone(),tasks:Rc::new(RefCell::new(Vec::new())),marker:std::marker::PhantomData};(host,cx,spy)
}
fn invoke(h:&Host,cx:&mut Context<Browser>,f:impl FnOnce(&mut Browser,&mut Context<Browser>)){f(&mut h.0.borrow_mut(),cx)}
fn drive(cx:&mut Context<Browser>){
 struct Wake;impl std::task::Wake for Wake{fn wake(self:std::sync::Arc<Self>) {}}
 let waker=std::task::Waker::from(std::sync::Arc::new(Wake));let mut taskcx=std::task::Context::from_waker(&waker);
 let until=std::time::Instant::now()+Duration::from_secs(3);
 loop{let pending=std::mem::take(&mut *cx.tasks.borrow_mut());if pending.is_empty(){break}
  for mut task in pending{loop{match task.as_mut().poll(&mut taskcx){std::task::Poll::Ready(())=>break,std::task::Poll::Pending=>assert!(std::time::Instant::now()<until)}}}
  assert!(std::time::Instant::now()<until,"inert executor bound");
 }
}
