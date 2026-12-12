//! Current normal Browser regression; only small owned folders, no index registration.
use super::*;
use std::{cell::RefCell,rc::Rc};
use ::core::prelude::v1::test;
use fm_application::folder_sizes::{Binding,Status};
fn value(s:&Browser,b:Binding,f:&LocatedFile,bytes:u64)->Result<(),String>{
 let (m,stale)=s.functionality.sizes.display_measurement(b,f).ok_or("measured value disappeared")?;
 eprintln!("SORT_MEASUREMENT binding={b:?} invalidations={} name={:?} status={:?} stale={} fresh={} issues={} problems={:?}",fm_application::folder_sizes::invalidation_revision(),f.path.file_name(),m.status,stale,s.functionality.sizes.measurement(b,f).is_some(),m.issues,m.problems);
 if m.bytes!=bytes||!matches!(m.status,Status::Complete|Status::Partial){return Err(format!("unexpected measurement bytes={} status={:?}",m.bytes,m.status))}
 let row=s.tabs[s.active].cache.values().find(|r|&r.entry.file==f).ok_or("visible row missing")?;
 if s.folder_size_label(&row.entry).is_none(){return Err("visible size label missing".into())}Ok(())
}
fn begin(s:&mut Browser,b:Binding,f:&LocatedFile,cx:&mut Context<Browser>)->Result<(),String>{
 let row=s.tabs[s.active].cache.values().find(|r|&r.entry.file==f).cloned().ok_or("owned row unavailable")?;
 s.measure_folder_size_cell(b,row.id,&row.entry,cx);
 if !s.functionality.sizes.busy(b){return Err("manual request not admitted".into())}Ok(())
}
#[test]#[ignore="explicit new FM_FOLDER_SORT_GPUI_ROOT, ordinary owned fixture only"]
fn normal_three_manual_sizes_actor_order_ascending_descending(){
 let base=PathBuf::from(std::env::var_os("FM_FOLDER_SORT_GPUI_ROOT").expect("new owned QA root"));
 assert!(base.starts_with(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility")&&base.is_dir());
 for n in ["sample","target","settings","data"]{std::fs::create_dir(base.join(n)).unwrap();}
 let sample=base.join("sample");let mut files=Vec::new();
 for (name,data,attrs) in [("Hidden",vec![7u8;4096],0x12u32),("Large",vec![8u8;65536],0x10u32),("Small",vec![9u8;17],0x10u32)]{
  let p=sample.join(name);std::fs::create_dir(&p).unwrap();std::fs::create_dir(p.join("child")).unwrap();
  let child=p.join("child");
  std::fs::write(child.join("owned.txt"),&data).unwrap();
  // Finish fixture creation before testing exact order on a settled tree.
  // The first enumeration of a newly written NTFS child can itself deliver
  // a late Modify notification. That must still retire its watch proof.
  let entries=std::fs::read_dir(&child).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
  assert_eq!(entries.len(),1);
  assert_eq!(entries[0].metadata().unwrap().len(),data.len() as u64);
  use std::os::windows::ffi::OsStrExt;
  #[link(name="kernel32")]unsafe extern "system"{fn SetFileAttributesW(p:*const u16,a:u32)->i32;}
  let wide:Vec<u16>=p.as_os_str().encode_wide().chain(Some(0)).collect();
  assert_ne!(unsafe{SetFileAttributesW(wide.as_ptr(),attrs)},0);
  files.push(fm_platform_windows::locate(&p).unwrap());
 }
 fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary()).unwrap();
 fm_application::configure_data_directory(&base.join("data")).unwrap();
 let owner=crate::compact_product_startup::start_external().unwrap();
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
   let mut phase=0;let mut at=Instant::now();let mut stable:Option<(Binding,Instant)>=None;let mut requested_query=0;
   let result:Result<(),String>=loop{
    Timer::after(Duration::from_millis(20)).await;
    let step=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
     cx.update(|cx|AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.draw(cx).clear();})).map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
     host.update(cx,|s,cx|->Result<bool,String>{
      s.drain(cx);if at.elapsed()>Duration::from_secs(20){return Err(format!("folder size phase {phase} timeout rows={:?}",s.tabs[s.active].cache.values().map(|r|r.entry.name.clone()).collect::<Vec<_>>()))}
      let session=s.tabs[s.active].session.id;
      let Some(b)=s.size_binding(session)else{return Ok(false)};
      if !s.tabs[s.active].view.as_ref().is_some_and(|v|v.state==LoadState::Complete){return Ok(false)}
      if stable.is_none_or(|(old,_)|old!=b){stable=Some((b,Instant::now()));}
      match phase{
       0 if stable.is_some_and(|(_,t)|t.elapsed()>Duration::from_millis(600))=>{begin(s,b,&files[0],cx)?;phase=1;at=Instant::now();},
       1 if !s.functionality.sizes.busy(b)=>{value(s,b,&files[0],4096)?;begin(s,b,&files[1],cx)?;phase=2;at=Instant::now();},
       2 if !s.functionality.sizes.busy(b)=>{value(s,b,&files[1],65536)?;begin(s,b,&files[2],cx)?;phase=3;at=Instant::now();},
       3 if !s.functionality.sizes.busy(b)=>{
        value(s,b,&files[2],17)?;value(s,b,&files[0],4096)?;value(s,b,&files[1],65536)?;
        let root=s.tabs[s.active].view.as_ref().unwrap().root_file.as_ref().unwrap();
        let values=s.functionality.sizes.ordering_values(b,root);
        eprintln!("SORT_PRODUCER {:?}",values.iter().map(|v|(v.file().path.file_name().unwrap().to_string_lossy().to_string(),v.signature().1)).collect::<Vec<_>>());
        if values.len()!=3{return Err(format!("three display measurements but {} exact ordering values",values.len()))}
        s.tabs[s.active].capture_sort_viewport();s.tabs[s.active].options.sort=SortKey::Size;s.tabs[s.active].options.descending=false;s.apply_options(cx);
        requested_query=s.tabs[s.active].query_generation;phase=4;at=Instant::now();
       },
       4|5=>{
        let tab=&s.tabs[s.active];
        if tab.query_generation!=requested_query||tab.view.as_ref().unwrap().query_generation!=requested_query{return Ok(false)}
        let confirmed=s.functionality.test_size_order_confirmed_count(session,b,requested_query);
        let names=tab.cache.values().map(|r|r.entry.name.as_str()).collect::<Vec<_>>();
        if confirmed!=Some(3)||names.len()!=3{return Ok(false)}
        let expected=if phase==4{vec!["Small","Hidden","Large"]}else{vec!["Large","Hidden","Small"]};
        if names!=expected{return Ok(false)} // Receipt may precede its View message; wait for full current ordered projection.
        eprintln!("SORT_COMMITTED query={requested_query} exact_values=3 names={names:?}");
        if phase==5{
         // A genuine later change must remove only its own sorting authority.
         std::fs::write(files[2].path.join("child/owned.txt"),[1u8;99]).unwrap();
         phase=6;at=Instant::now();return Ok(false)
        }
        s.tabs[s.active].capture_sort_viewport();s.tabs[s.active].options.descending=true;s.apply_options(cx);requested_query=s.tabs[s.active].query_generation;phase=5;at=Instant::now();
       },
       6=>{
        let root=s.tabs[s.active].view.as_ref().unwrap().root_file.as_ref().unwrap();
        let values=s.functionality.sizes.ordering_values(b,root);
        if values.len()==2 && files[..2].iter().all(|f|values.iter().any(|v|v.file()==f)) {
         eprintln!("SORT_INVALIDATED only the changed sibling retired");return Ok(true)
        }
       },_=>{}
      }Ok(false)
     }).map_err(|e|e.to_string())?
    }));
    match step{Ok(Ok(false))=>{},Ok(Ok(true))=>break Ok(()),Ok(Err(e))=>break Err(e),Err(_)=>break Err(format!("folder size panic phase {phase}"))}
   };
   eprintln!("FOLDER_SIZE_NORMAL_REFRESH {result:?}");
   *done.borrow_mut()=Some(result);
   let _=cx.update(|cx|{let _=AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.remove_window();});cx.quit();});
  }).detach();
 });
 fm_application::shutdown_index_background();let closed=owner.shutdown(Duration::from_secs(30));
 let result=outcome.borrow_mut().take().expect("terminal");
 eprintln!("FOLDER_SIZE_OWNER_CLOSE {closed:?}");assert!(closed.is_ok());result.unwrap();
}
