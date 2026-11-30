//! Real normal Browser event methods + Window.draw, isolated directories; not physical OS input.
use super::*;
use std::{cell::RefCell,rc::Rc};
use ::core::prelude::v1::test;
#[test]#[ignore="new FM_INTERACTION_GPUI_ROOT only"]
fn normal_parent_viewport_and_tree_settings_retention(){
 let base=PathBuf::from(std::env::var_os("FM_INTERACTION_GPUI_ROOT").expect("new owned QA root"));
 assert!(base.starts_with(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility")&&base.is_dir());
 for n in ["sample","target","settings","data"]{std::fs::create_dir(base.join(n)).unwrap();}
 let sample=base.join("sample");
 for i in 0..500{let p=sample.join(format!("owned_{i:04}"));std::fs::create_dir(&p).unwrap();std::fs::write(p.join("owned.txt"),b"QA").unwrap();}
 fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
 fm_application::configure_data_directory(&base.join("data")).unwrap();
 let owner=fm_application::compact_product_owner::Client::start_external_search_only().unwrap();
 fm_application::configure_product_index(owner.clone()).unwrap();
 let directories=DirectoryRuntime::new().unwrap();let initial=fm_platform_windows::locate(&sample).unwrap();
 let(store,mut loaded)=fm_settings::Store::open(base.join("settings"),None).unwrap();
 loaded.snapshot.preferences.navigation.initialized=true;loaded.snapshot.preferences.navigation.restore=false;
 loaded.snapshot.preferences.use_system_file_icons=false;loaded.snapshot.preferences.view.default_recursive=false;
 loaded.snapshot.preferences.view.show_hidden=true;loaded.snapshot.preferences.sidebar.retracted=true;
 loaded.snapshot.preferences.runtime.background_after_close=false;
 let outcome:Rc<RefCell<Option<Result<(),String>>>>=Default::default();let done=outcome.clone();
 Application::new().with_assets(ui_icons::Assets).run(move|cx|{
  let theme=cx.new(|_|loaded.snapshot.preferences.theme(loaded.snapshot.revision));
  let prefs=cx.new(|_|settings::State::new(store,loaded,theme.clone()));cx.set_global(settings::Shared(prefs));
  let ops=cx.new(|cx|OperationHub::new(vec![sample.clone()],false,cx));
  let host=cx.new(|cx|Browser::for_tab_gpui_fixture(sample.clone(),base.clone(),base.join("target"),theme,ops,None,true,None,Some(directories),Some(initial),cx));
  let whost=host.clone();
  let window=cx.open_window(WindowOptions{focus:false,show:false,kind:WindowKind::Normal,window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(40.),px(40.)),size(px(1100.),px(760.))))),..Default::default()},move|_,_|whost).unwrap();
  window.update(cx,|s,w,_|{s.native_handle=host_search::native_window_handle(w);s.session_window=Some(w.window_handle());}).unwrap();
  cx.spawn(async move|cx|{
   let mut phase=0;let mut at=Instant::now();let mut origin=0u64;let mut expected_top=0usize;let mut expected_ratio=0f32;let mut selected:Option<LocatedFile>=None;let mut settle=Instant::now();
   let result:Result<(),String>=loop{
    Timer::after(Duration::from_millis(20)).await;
    let step=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
     cx.update(|cx|AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.draw(cx).clear();})).map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
     host.update(cx,|s,cx|->Result<bool,String>{
      s.drain(cx);if at.elapsed()>Duration::from_secs(20){return Err(format!("interaction retention phase {phase} timeout"))}

      if phase==7 {assert!(s.tabs[s.active].kind==TabKind::Settings);assert!(s.activate_page_host(origin,cx));assert!(s.recursive_view());phase=8;settle=Instant::now();return Ok(false)}
      if phase==9 {assert!(s.tabs[s.active].session.id!=origin);assert!(s.tabs[s.active].kind==TabKind::Home);assert!(s.activate_page_host(origin,cx));phase=10;settle=Instant::now();return Ok(false)}
      let i=s.active;
      if !s.tabs[i].view.as_ref().is_some_and(|v|v.state==LoadState::Complete){return Ok(false)}
      match phase {
       0=>{if s.tabs[i].view.as_ref().unwrap().total!=500||!s.tabs[i].memory_loaded{return Ok(false)}origin=s.tabs[i].session.id;s.tabs[i].scroll.scroll_to_item(120,ScrollStrategy::Top);cx.notify();phase=1;settle=Instant::now();},
       1=>{if settle.elapsed()<Duration::from_millis(400){return Ok(false)}let Some(anchor)=s.tabs[i].live_anchor()else{return Ok(false)};if anchor.top<80{return Err("real scroll did not move viewport".into())}expected_top=anchor.top;expected_ratio=anchor.fractional_offset/s.tabs[i].geometry.band_height;let Some(row)=s.tabs[i].cache.get(&(anchor.top+3))else{return Ok(false)};let f=row.entry.file.clone();selected=Some(f.clone());s.navigate(f.path,cx);phase=2;at=Instant::now();},
       2=>{if s.tabs[i].session.directory==sample{return Ok(false)}s.navigate_parent(cx);phase=3;at=Instant::now();},
       3|5=>{if s.tabs[i].session.directory!=sample||s.tabs[i].sibling_restore.is_some()||s.tabs[i].scroll_restore.is_some(){return Ok(false)}let Some(anchor)=s.tabs[i].live_anchor()else{return Ok(false)};if s.tabs[i].view.as_ref().unwrap().primary.as_ref().map(|(_,e)|&e.file)!=selected.as_ref(){return Ok(false)}assert_eq!(anchor.top,expected_top,"return replaced original viewport with selected folder");let ratio=anchor.fractional_offset/s.tabs[i].geometry.band_height;assert!((ratio-expected_ratio).abs()<0.05,"fractional scroll changed");if phase==3{s.navigate(selected.as_ref().unwrap().path.clone(),cx);phase=4;}else{assert!(s.request_expansion(None,Expansion::Depth(2),cx));phase=6;}at=Instant::now();},
       4=>{if s.tabs[i].session.directory==sample{return Ok(false)}s.history(false,cx);phase=5;at=Instant::now();},
       6=>{if !s.recursive_view()||s.tabs[i].view.as_ref().unwrap().total<=500{return Ok(false)}s.open_settings_category(2,cx);phase=7;at=Instant::now();},
       _=>{}
      }

      if phase==8 && settle.elapsed()>Duration::from_millis(300) {assert!(s.recursive_view());assert!(s.tabs[s.active].view.as_ref().unwrap().total>500);s.new_navigation_tab(cx);phase=9;return Ok(false)}
      if phase==10 && settle.elapsed()>Duration::from_millis(300){assert!(s.recursive_view());assert!(s.tabs[s.active].view.as_ref().unwrap().total>500);eprintln!("INTERACTION Up/Back viewport + settings/tab tree retention; actual normal draw, not OS input");return Ok(true)}
      Ok(false)
     }).map_err(|e|e.to_string())?
    }));
    match step{Ok(Ok(false))=>{},Ok(Ok(true))=>break Ok(()),Ok(Err(e))=>break Err(e),Err(_)=>break Err(format!("interaction retention panic phase {phase}"))}
   };
   eprintln!("INTERACTION_RETENTION {result:?}");
   *done.borrow_mut()=Some(result);
   let _=cx.update(|cx|{let _=AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.remove_window();});cx.quit();});
  }).detach();
 });
 fm_application::shutdown_index_background();let closed=owner.shutdown(Duration::from_secs(30));
 let result=outcome.borrow_mut().take().expect("terminal");
 eprintln!("INTERACTION_OWNER_CLOSE {closed:?}");assert!(closed.is_ok());result.unwrap();
}
