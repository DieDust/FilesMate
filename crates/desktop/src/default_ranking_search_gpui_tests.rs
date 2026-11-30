//! Real GPUI entity events and ordinary directory actor; no index/native host, no OS keyboard injection.
//! Real normal Browser event methods + Window.draw, isolated directories; not physical OS input.
use super::*;
use std::{cell::RefCell,rc::Rc};
use ::core::prelude::v1::test;
#[test]#[ignore="new FM_SEARCH_EVENT_GPUI_ROOT only"]
fn normal_directory_default_ranking_input_submit_and_clear(){
 let base=PathBuf::from(std::env::var_os("FM_SEARCH_EVENT_GPUI_ROOT").expect("new owned QA root"));
 assert!(base.starts_with(r"C:\FilesMate-QA\development\Lertaro-upstream-feasibility")&&base.is_dir());
 for n in ["sample","target","settings","data"]{std::fs::create_dir(base.join(n)).unwrap();}
 let sample=base.join("sample");
 std::fs::write(sample.join("needle_visible.txt"),b"QA").unwrap();
 std::fs::write(sample.join("other.txt"),b"QA").unwrap();
 let expected=fm_platform_windows::locate(&sample.join("needle_visible.txt")).unwrap();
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
 loaded.snapshot.preferences.search_scope=fm_settings::SearchScope::Directory;
 // Deliberately retain the fresh profile's real production ranking default.
 assert!(loaded.snapshot.preferences.search.ranking.smart_enabled);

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
   let mut phase=0;let mut at=Instant::now();let mut origin=0u64;
   let result:Result<(),String>=loop{
    Timer::after(Duration::from_millis(20)).await;
    let step=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
     cx.update(|cx|AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.draw(cx).clear();})).map_err(|e|e.to_string())?.map_err(|e|e.to_string())?;
     host.update(cx,|s,cx|->Result<bool,String>{
      s.drain(cx);if at.elapsed()>Duration::from_secs(20){return Err(format!("default ranking event phase {phase} timeout"))}

      let i=s.active;
      assert!(!s.tabs[i].unavailable,"ordinary Directory became unavailable in phase {phase}");
      assert!(!matches!(s.tabs[i].session.state,LoadState::Failed(_)),"Directory failed in phase {phase}");
      assert!(s.tabs[i].kind==TabKind::Directory);
      assert!(s.preferences.read(cx).prefs.search.ranking.smart_enabled,"test must not disable production ranking");
      if !s.tabs[i].view.as_ref().is_some_and(|v|v.state==LoadState::Complete){return Ok(false)}
      match phase {
       0=>{
        if s.tabs[i].view.as_ref().unwrap().total!=2||!s.tabs[i].memory_loaded{return Ok(false)}
        origin=s.tabs[i].session.id;
        assert!(!s.search_panel.read(cx).is_folder_filter(),"direct input must retain default non-filter surface");
        // Real input entity -> SearchPanel subscription -> SearchEvent::Submit -> main filter.
        // No direct submit_structured_search and no bool-only helper in this positive path.
        s.query_input.update(cx,|input,cx|{
         input.buffer.text="needle_visible".into();input.buffer.selection=14..14;
         cx.notify();cx.emit(input::Submitted);
        });
        phase=1;at=Instant::now();
       },
       1=>{
        if s.tabs[i].options.query.as_deref()!=Some("needle_visible")||s.tabs[i].view.as_ref().unwrap().total!=1||s.tabs[i].cache.len()!=1{return Ok(false)}
        assert_eq!(s.tabs[i].session.id,origin);
        assert_eq!(s.tabs[i].cache.get(&0).unwrap().entry.file,expected);
        // A real Window.draw occurred above, and an actor-produced visible row is present.
        eprintln!("DEFAULT_RANKING_INPUT_SUBMIT visible_path={:?}",expected.path);
        s.query_input.update(cx,|input,cx|{input.buffer.text.clear();input.buffer.selection=0..0;cx.notify();});
        s.submit_search_panel(cx);
        phase=2;at=Instant::now();
       },
       2=>{
        if s.tabs[i].options.query.as_ref().is_some_and(|q|!q.is_empty())||s.tabs[i].view.as_ref().unwrap().total!=2{return Ok(false)}
        assert_eq!(s.tabs[i].session.id,origin);
        assert!(s.tabs[i].options.search.is_none(),"clear must restore ordinary directory");
        // Negative boundary: an explicit advanced request must retain its DTO/ranking.
        // Its provider may reject unsupported semantics, but it cannot become plain filtering.
        let mut advanced=fm_query::suggestions::SavedSearch{scope_id:"directory".into(),directory:sample.to_string_lossy().into(),..Default::default()};
        advanced.query.text="needle.*".into();advanced.query.flags.regex=true;
        s.advanced_search=true;
        s.submit_structured_search(advanced,cx);
        assert!(s.tabs[s.active].options.query_regex);
        assert!(s.tabs[s.active].options.search.as_ref().is_some_and(|q|q.ranking.smart_enabled),"advanced request silently downgraded");
        eprintln!("DEFAULT_RANKING_EVENT clear restored 2 rows; explicit advanced DTO preserved");
        return Ok(true)
       },_=>unreachable!()
      }
      Ok(false)
     }).map_err(|e|e.to_string())?
    }));
    match step{Ok(Ok(false))=>{},Ok(Ok(true))=>break Ok(()),Ok(Err(e))=>break Err(e),Err(_)=>break Err(format!("default ranking event panic phase {phase}"))}
   };
   eprintln!("DEFAULT_RANKING_EVENT {result:?}");
   *done.borrow_mut()=Some(result);
   let _=cx.update(|cx|{let _=AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.remove_window();});cx.quit();});
  }).detach();
 });
 fm_application::shutdown_index_background();let closed=owner.shutdown(Duration::from_secs(30));
 let result=outcome.borrow_mut().take().expect("terminal");
 eprintln!("DEFAULT_RANKING_OWNER_CLOSE {closed:?}");assert!(closed.is_ok());result.unwrap();
}
