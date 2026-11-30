//! Actual normal Browser add/remove + draw geometry. Synthetic GPUI pointer hover; not system OLE or physical visual smoothness.
use super::*;use std::{cell::RefCell,rc::Rc,collections::BTreeMap};use ::core::prelude::v1::test;
thread_local! {static BOUNDS:RefCell<BTreeMap<(u8,u64),(f32,f32,f32,f32)>>=RefCell::new(BTreeMap::new());}
pub(crate) fn measure(surface:u8,id:u64,b:Bounds<Pixels>){BOUNDS.with(|v|{v.borrow_mut().insert((surface,id),(f32::from(b.origin.x),f32::from(b.origin.y),f32::from(b.size.width),f32::from(b.size.height)));});}
#[test]#[ignore="new FM_REFERENCE_GPUI_ROOT owned fixture only"]
fn normal_reference_add_remove_keeps_retained_geometry(){
 let base=PathBuf::from(std::env::var_os("FM_REFERENCE_GPUI_ROOT").unwrap());assert!(base.starts_with(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility")&&base.is_dir());
 for n in ["sample","target","settings","data"]{std::fs::create_dir(base.join(n)).unwrap();}let sample=base.join("sample");let mut files=Vec::new();for i in 0..3{let p=sample.join(format!("owned_{i}"));std::fs::create_dir(&p).unwrap();std::fs::write(p.join("owned.txt"),b"QA").unwrap();files.push(fm_platform_windows::locate(&p).unwrap());}
 fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
 fm_application::configure_data_directory(&base.join("data")).unwrap();
 let owner=fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
 fm_application::configure_product_index(owner.clone()).unwrap();
 let directories=DirectoryRuntime::new().unwrap();let initial=fm_platform_windows::locate(&sample).unwrap();
 let(store,mut loaded)=fm_settings::Store::open(base.join("settings"),None).unwrap();
 loaded.snapshot.preferences.navigation.initialized=true;loaded.snapshot.preferences.navigation.restore=false;
 loaded.snapshot.preferences.use_system_file_icons=false;loaded.snapshot.preferences.view.default_recursive=false;
 loaded.snapshot.preferences.view.show_hidden=true;loaded.snapshot.preferences.sidebar.retracted=false;loaded.snapshot.preferences.bookmark_bar_visible=true;
 loaded.snapshot.preferences.runtime.background_after_close=false;
 let outcome:Rc<RefCell<Option<Result<(),String>>>>=Default::default();let done=outcome.clone();
 Application::new().with_assets(ui_icons::Assets).run(move|cx|{
  let theme=cx.new(|_|loaded.snapshot.preferences.theme(loaded.snapshot.revision));
  let prefs=cx.new(|_|settings::State::new(store,loaded,theme.clone()));cx.set_global(settings::Shared(prefs));
  let ops=cx.new(|cx|OperationHub::new(vec![sample.clone()],false,cx));
  let host=cx.new(|cx|Browser::for_tab_gpui_fixture(sample.clone(),base.clone(),base.join("target"),theme,ops,None,true,None,Some(directories),Some(initial),cx));
  let whost=host.clone();
  let window=cx.open_window(WindowOptions{focus:true,show:true,kind:WindowKind::Normal,window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(40.),px(40.)),size(px(1100.),px(760.))))),..Default::default()},move|_,_|whost).unwrap();
  window.update(cx,|s,w,_|{s.native_handle=host_search::native_window_handle(w);s.session_window=Some(w.window_handle());}).unwrap();
  cx.spawn(async move|cx|{
   let mut phase=0;let at=Instant::now();let mut cycle=0;let mut saved=None;let mut settling=Instant::now();let mut hover_surface=0u8;let mut hover_frames=0u8;
   let result:Result<(),String>=loop{
    Timer::after(Duration::from_millis(20)).await;
    let step=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
     cx.update(|cx|AnyWindowHandle::from(window).update(cx,|_,w,cx|{BOUNDS.with(|b|b.borrow_mut().clear());w.draw(cx).clear();})).map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;

     if phase==4||phase==5 {
      cx.update(|cx|AnyWindowHandle::from(window).update(cx,|_,w,cx|{
       assert!(w.is_window_active(),"owned window not naturally active; no external activation attempted");
       let surface=if hover_surface==0{fm_settings::bookmarks::Surface::Bar}else{fm_settings::bookmarks::Surface::Sidebar};
       let ids=host.read(cx).preferences.read(cx).prefs.navigation.references(surface).iter().map(|p|p.id).collect::<Vec<_>>();
       let bounds=BOUNDS.with(|b|b.borrow().clone());let a=*bounds.get(&(hover_surface,ids[0])).unwrap();let b=*bounds.get(&(hover_surface,ids[1])).unwrap();
       let from=point(px(a.0+a.2/2.),px(a.1+a.3/2.));let to=point(px(b.0+b.2/2.),px(b.1+b.3/2.));
       if phase==4 {assert!(!cx.has_active_drag());w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position:from,modifiers:Modifiers::default(),click_count:1,first_mouse:false}),cx);w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:point(from.x+px(12.),from.y+px(12.)),pressed_button:Some(MouseButton::Left),modifiers:Modifiers::default()}),cx);assert!(cx.has_active_drag(),"actual pin drag closure did not start");saved=Some(bounds);phase=5;hover_frames=0;}
       w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:to,pressed_button:Some(MouseButton::Left),modifiers:Modifiers::default()}),cx);BOUNDS.with(|b|b.borrow_mut().clear());w.draw(cx).clear();
       let after=BOUNDS.with(|b|b.borrow().clone());for id in &ids{let key=(hover_surface,*id);assert!(after.contains_key(&key),"reference absent from current draw");assert_eq!(saved.as_ref().unwrap().get(&key),after.get(&key),"drag hover changed actual reference geometry");}
       hover_frames+=1;if hover_frames==12{host.update(cx,|s,cx|{assert!(s.cancel_pointer_gestures("owned_reference_geometry",w,cx));});assert!(!cx.has_active_drag());if hover_surface==0{hover_surface=1;phase=4;}else{phase=6;}}
      })).map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
      return Ok(phase==6)
     }
     host.update(cx,|s,cx|->Result<bool,String>{
      s.drain(cx);if at.elapsed()>Duration::from_secs(20){return Err(format!("folder size phase {phase} timeout"))}

      use fm_settings::bookmarks::{Surface,Command};
      if !s.tabs[s.active].view.as_ref().is_some_and(|v|v.state==LoadState::Complete){return Ok(false)}
      if phase==0 {for surface in [Surface::Bar,Surface::Sidebar]{for f in &files{assert!(s.apply_reference(surface,Command::Add{directory:f.clone(),label:f.path.file_name().unwrap().to_string_lossy().into_owned()},cx));}}phase=1;settling=Instant::now();return Ok(false)}
      if settling.elapsed()<Duration::from_millis(250){return Ok(false)}
      let ids=s.preferences.read(cx).prefs.navigation.references(Surface::Bar).iter().map(|p|p.id).collect::<Vec<_>>();
      let side=s.preferences.read(cx).prefs.navigation.references(Surface::Sidebar).iter().map(|p|p.id).collect::<Vec<_>>();
      let geometry=BOUNDS.with(|b|b.borrow().clone());
      if !ids.iter().all(|id|geometry.contains_key(&(0,*id)))||!side.iter().all(|id|geometry.contains_key(&(1,*id))){return Ok(false)}
      match phase {
       1=>{saved=Some(geometry);phase=2;settling=Instant::now();},
       2=>{let old=saved.as_ref().unwrap();for key in [(0,ids[0]),(1,side[0])]{assert_eq!(old.get(&key),geometry.get(&key),"unchanged saved references changed layout");}for surface in [Surface::Bar,Surface::Sidebar]{let id=s.preferences.read(cx).prefs.navigation.references(surface).last().unwrap().id;assert!(s.apply_reference(surface,Command::Remove(id),cx));}phase=3;settling=Instant::now();},
       3=>{let old=saved.as_ref().unwrap();for key in [(0,ids[0]),(1,side[0])]{assert_eq!(old.get(&key),geometry.get(&key),"removing trailing item moved retained item");}for surface in [Surface::Bar,Surface::Sidebar]{assert!(s.apply_reference(surface,Command::Add{directory:files[2].clone(),label:"owned_2".into()},cx));}cycle+=1;if cycle==4{phase=4;return Ok(false)}phase=1;settling=Instant::now();},_=>unreachable!()
      }
      Ok(false)
     }).map_err(|e|e.to_string())?
    }));
    match step{Ok(Ok(false))=>{},Ok(Ok(true))=>break Ok(()),Ok(Err(e))=>break Err(e),Err(_)=>break Err(format!("folder size panic phase {phase}"))}
   };
   eprintln!("REFERENCE_MOTION {result:?}");
   *done.borrow_mut()=Some(result);
   let _=cx.update(|cx|{let _=AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.remove_window();});cx.quit();});
  }).detach();
 });
 fm_application::shutdown_index_background();let closed=owner.shutdown(Duration::from_secs(30));
 let result=outcome.borrow_mut().take().expect("terminal");
 eprintln!("REFERENCE_OWNER_CLOSE {closed:?}");assert!(closed.is_ok());result.unwrap();
}
