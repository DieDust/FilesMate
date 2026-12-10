//! Independent startup polling before Shared/OperationHub/Coordinator exist.
//! A cancelled startup cannot reinstall. Worker return is not a native-release ACK.
use gpui::{*,prelude::*};
use std::{cell::Cell,rc::Rc,time::Duration};
struct Starting { message:String }
impl Render for Starting {
 fn render(&mut self,_:&mut Window,_:&mut Context<Self>)->impl IntoElement {
  div().p_4().child(self.message.clone())
 }
}
/// Call only after the one Store has transferred to compact_owner::install.
/// The continuation constructs the original Browser after Shared is installed.
pub(crate) fn start(cx:&mut App,ready:impl FnOnce(&mut App)->Result<(),String>+'static)->Result<(),String>{
 let cancelled=Rc::new(Cell::new(false));let close=cancelled.clone();
 let window=cx.open_window(WindowOptions{
  window_bounds:Some(WindowBounds::Windowed(Bounds::centered(None,size(px(560.),px(180.)),cx))),
  titlebar:Some(TitlebarOptions{title:Some("FilesMate experimental startup".into()),..Default::default()}),
  ..Default::default()
 },move |window,cx|{
  crate::ui_scale::observe(window, cx);
  window.on_window_should_close(cx,move |_,cx|{close.set(true);crate::compact_owner::emergency_cancel(cx);false});
  cx.new(|_|Starting{message:"Opening the explicitly selected source. Close to cancel.".into()})
 }).map_err(|e|{crate::compact_owner::emergency_cancel(cx);e.to_string()})?;
 cx.spawn(async move |cx|{
  let mut ready=Some(ready);
  loop {
   Timer::after(Duration::from_millis(16)).await;
   let done=cx.update(|cx|{
    
    if cancelled.get(){
     let _=window.update(cx,|s,_,cx|{s.message="Cancelling startup. This does not register Clean or authorize reopening this profile.".into();cx.notify();});
     if crate::compact_owner::worker_returned(cx){cx.quit();return true}
     return false
    }
    crate::compact_owner::poll(cx);
    if crate::compact_owner::is_installed(cx){
     // Construct the real Browser before removing the last startup window.
     if let Some(ready)=ready.take(){if let Err(error)=ready(cx){
      crate::compact_owner::emergency_cancel(cx);
      let _=window.update(cx,|s,_,cx|{s.message=format!("Browser startup failed: {error}\nClose to exit. No fallback owner will be created.");cx.notify();});
      return false
     }} else {return false}
     let _=window.update(cx,|_,w,_|w.remove_window());return true
    }
    if let Some(error)=crate::compact_owner::failure(cx){
     let _=window.update(cx,|s,_,cx|{s.message=format!("Startup failed: {error}\nClose to exit. No fallback owner will be created.");cx.notify();});
    }
    false
   });
   match done{Ok(false)=>{},_=>break}
  }
 }).detach();
 Ok(())
}

struct ExitPolicy(Duration);
impl Global for ExitPolicy{}
pub(crate) fn set_exit_policy(cx:&mut App,timeout:Duration)->Result<(),String>{
 if !(Duration::from_millis(1000)..=Duration::from_millis(300000)).contains(&timeout){return Err("explicit exit_timeout_ms must be 1000..=300000".into())}
 if cx.try_global::<ExitPolicy>().is_some(){return Err("experimental exit policy already installed".into())}
 cx.set_global(ExitPolicy(timeout));Ok(())
}
/// Called on an actual exit request, not at application startup. Repeated calls
/// cannot extend an already admitted one-way close deadline in compact_owner.
pub(crate) fn exit_deadline(cx:&App)->Result<std::time::Instant,String>{
 let timeout=cx.try_global::<ExitPolicy>().ok_or("explicit experimental exit policy missing")?.0;
 std::time::Instant::now().checked_add(timeout).ok_or_else(||"experimental exit deadline overflow".into())
}
