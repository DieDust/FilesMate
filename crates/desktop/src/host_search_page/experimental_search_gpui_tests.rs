//! Actual Browser event/stage/commit path. Isolated, explicitly gated real GPUI.
//! Not a physical gesture test; no claim that G02's unseen cancellation caller was captured.
use super::*;
use std::{cell::RefCell,rc::Rc};
use ::core::prelude::v1::test;
#[test]
#[ignore="requires fresh FM_G02_SEARCH_ROOT and isolated bounded real GPUI process"]
fn search_editor_preserves_old_projection_until_real_commit_and_reports_refusal(){
 use fm_application::compact_runtime::{Config,Capacity,Limits,Decision,RebuildPolicy};
 let base=PathBuf::from(std::env::var_os("FM_G02_SEARCH_ROOT").expect("explicit fresh owned fixture"));
 assert!(base.is_absolute()&&base.is_dir());assert!(base.starts_with(PathBuf::from("C:/FilesMate-QA/development")));
 for name in ["source","target","profile","registry","directory","data"]{std::fs::create_dir(base.join(name)).unwrap();}
 let root=base.join("source");for name in ["alpha-1.txt","alpha-2.txt","beta.txt"]{std::fs::write(root.join(name),b"owned").unwrap();}
 fm_application::configure_data_directory(&base.join("data")).unwrap();
 #[cfg(feature = "experimental-compact-index")]
 let directory_owner = crate::compact_product_startup::start_external().unwrap();
 let(store,mut loaded)=fm_settings::Store::open(base.join("profile"),None).unwrap();
 loaded.snapshot.preferences.navigation.initialized=true;loaded.snapshot.preferences.navigation.restore=false;
 loaded.snapshot.preferences.use_system_file_icons=false;loaded.snapshot.preferences.view.default_recursive=false;
 loaded.snapshot.preferences.sidebar.retracted=true;loaded.snapshot.preferences.runtime.background_after_close=false;
 let config=Config{binding:fm_settings::compact_registry::Binding{profile:fm_platform_windows::locate(&base.join("profile")).unwrap(),namespace:fm_platform_windows::locate(&base.join("registry")).unwrap()},root:fm_platform_windows::locate(&root).unwrap(),authority:fm_application::ReadScope::ordinary().binding(),directory_cache:base.join("directory"),new_child:"store-00000000000000000000000000000002".into(),decision:Decision::ExplicitRebuild,limits:Limits{capacity:Capacity::Automatic,max_batch_bytes:1024*1024},rebuild:RebuildPolicy{max_children:3,max_retained_bytes:1024*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},exclusions:Default::default(),native_notifications:false};
 let outcome:Rc<RefCell<Option<Result<(),String>>>>=Default::default();let result=outcome.clone();
 Application::new().with_assets(ui_icons::Assets).run(move|cx|{
  let theme=cx.new(|_|loaded.snapshot.preferences.theme(loaded.snapshot.revision));
  if let Err(e)=crate::compact_owner::install_with_create_default(cx,store,loaded,theme.clone(),Some(config),true){*result.borrow_mut()=Some(Err(e.error));cx.quit();return}
  cx.spawn(async move|cx|{
   let end=Instant::now()+Duration::from_secs(90);let mut host:Option<Entity<Browser>>=None;let mut step=0;
   let mut original:Option<(Ticket,u64,ViewOptions,PathBuf)>=None;
   loop{
    Timer::after(Duration::from_millis(10)).await;
    let action=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||cx.update(|cx|->Result<bool,String>{
     if Instant::now()>=end{return Err(format!("Search actual Browser stage {step} deadline"))}
     crate::compact_owner::poll(cx);
     if let Some(crate::compact_owner::ExitStatus::Failed(e))=crate::compact_owner::exit_status(cx){return Err(e.to_string())}
     if host.is_none(){
      if !crate::compact_owner::is_installed(cx){return Ok(false)}
      assert!(!settings::entity(cx).read(cx).prefs.search.ranking.smart_enabled,"Create persisted visible default before Shared");
      let ops=cx.new(|cx|OperationHub::new(vec![root.clone()],false,cx));let directories=DirectoryRuntime::new().map_err(|e|e.to_string())?;
      let initial=fm_platform_windows::locate(&root).map_err(|e|e.to_string())?;
      let b=cx.new(|cx|Browser::for_tab_gpui_fixture(root.clone(),root.clone(),base.join("target"),theme.clone(),ops,None,true,None,Some(directories),Some(initial),cx));
      let mounted=b.clone();let w=cx.open_window(WindowOptions{focus:false,show:true,..Default::default()},move|_,_|mounted).map_err(|e|e.to_string())?;
      w.update(cx,|s,w,_|{s.session_window=Some(w.window_handle());s.native_handle=host_search::native_window_handle(w);}).map_err(|e|e.to_string())?;host=Some(b);return Ok(false)
     }
     if step==6 {
      if matches!(crate::compact_owner::exit_status(cx),Some(crate::compact_owner::ExitStatus::Drained)){return Ok(true)}
      crate::compact_owner::try_begin_shutdown(cx,end)?;return Ok(false)
     }
     host.as_ref().unwrap().update(cx,|s,cx|->Result<(),String>{
      let i=s.active;
      match step {
       0=>{
        if !s.tabs[i].view.as_ref().is_some_and(|v|matches!(v.state,LoadState::Complete)){return Ok(())}
        let mut q=SavedSearch{scope_id:"directory".into(),directory:root.to_string_lossy().into_owned(),..Default::default()};q.query.text="alpha".into();
        s.open_search_page(PageOpenRequest::Query(q),cx);step=1;
       },
       1=>{
        if s.tabs[i].kind!=TabKind::Search{return Ok(())}
        let Some(v)=s.tabs[i].view.as_ref().filter(|v|matches!(v.state,LoadState::Complete)&&v.total==2)else{return Ok(())};
        crate::pane_dispatch::send(s.tabs[i].experimental.as_ref().unwrap().pane,DirectoryCommand::Select{ticket:v.ticket,revision:v.revision,selection:SelectionCommand::All,primary:None},cx)?;step=2;
       },
       2=>{
        let Some(v)=s.tabs[i].view.as_ref().filter(|v|v.selected==2)else{return Ok(())};
        original=Some((v.ticket,v.query_generation,s.tabs[i].options.clone(),s.tabs[i].session.directory.clone()));
        let editor=s.tabs[i].search_page.as_ref().unwrap().editor.clone();let mut draft=s.tabs[i].search_draft.clone().unwrap();draft.query.text="beta".into();
        editor.read(cx).panel().update(cx,|p,cx|p.restore(draft.clone(),cx));
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Edited)},cx);
        let(t,q,options,path)=original.as_ref().unwrap();assert!(s.tabs[i].session.accepts(*t));assert_eq!(s.tabs[i].query_generation,*q);assert_eq!(&s.tabs[i].options,options);assert_eq!(&s.tabs[i].session.directory,path);assert_eq!(s.tabs[i].view.as_ref().unwrap().selected,2);
        draft.scope_id="global".into();s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Submit(draft))},cx);step=3;
       },
       3=>{
        let editor=s.tabs[i].search_page.as_ref().unwrap().editor.clone();let Some(error)=editor.read(cx).admission_error_value()else{return Ok(())};
        assert!(error.contains("Unsupported"),"{error}");
        let(t,q,options,path)=original.as_ref().unwrap();assert!(s.tabs[i].session.accepts(*t));assert_eq!(s.tabs[i].query_generation,*q);assert_eq!(&s.tabs[i].options,options);assert_eq!(&s.tabs[i].session.directory,path);assert_eq!(s.tabs[i].view.as_ref().unwrap().selected,2);assert!(!matches!(s.tabs[i].session.state,LoadState::Cancelled));
        let mut accepted=s.tabs[i].search_draft.clone().unwrap();accepted.query.text="beta".into();
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Submit(accepted.clone()))},cx);
        assert!(s.tabs[i].experimental.as_ref().unwrap().busy());assert!(s.tabs[i].session.accepts(*t));
        // A second intent is synchronously Busy; no replacement of the already staged DTO.
        let mut later=accepted;later.query.text="gamma".into();
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Submit(later.clone()))},cx);
        assert!(editor.read(cx).admission_error_value().unwrap().contains("pending navigation"));
        editor.read(cx).panel().update(cx,|p,cx|p.restore(later,cx));
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Edited)},cx);assert!(s.tabs[i].session.accepts(*t));step=4;
       },
       4=>{
        let old=original.as_ref().unwrap();let Some(v)=s.tabs[i].view.as_ref().filter(|v|v.ticket!=old.0&&matches!(v.state,LoadState::Complete)&&v.total==1)else{return Ok(())};
        assert!(v.query_generation>old.1);assert_eq!(s.tabs[i].options.query.as_deref(),Some("beta"));assert_eq!(s.tabs[i].search_draft.as_ref().unwrap().query.text,"beta");
        let editor=s.tabs[i].search_page.as_ref().unwrap().editor.clone();assert_eq!(editor.read(cx).panel().read(cx).snapshot(cx).query.text,"gamma");
        let mut next=s.tabs[i].search_draft.clone().unwrap();next.query.text="alpha".into();
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Submit(next))},cx);
        s.search_page_event(SearchPageEvent{session:s.tabs[i].session.id,action:SearchPageAction::Search(search_ui::SearchEvent::Cancel)},cx);step=5;
       },
       5=>{
        if s.tabs[i].experimental.is_some(){return Ok(())}
        assert!(matches!(s.tabs[i].session.state,LoadState::Cancelled));assert!(!s.tabs[i].session.accepts(s.tabs[i].directory_ticket.unwrap()));
        step=6;
       },_=>unreachable!()
      };Ok(())
     })?;Ok(false)
    })));
    match action{Ok(Ok(Ok(false)))=>{},Ok(Ok(Ok(true)))=>{let _=cx.update(|cx|{*result.borrow_mut()=Some(Ok(()));cx.quit();});break},other=>{
     let error=match other{Ok(Ok(Err(e)))=>e,Ok(Err(e))=>e.to_string(),Err(_)=>"actual Browser assertion/panic".into(),_=>unreachable!()};
     let _=cx.update(|cx|{crate::compact_owner::emergency_cancel(cx);*result.borrow_mut()=Some(Err(error));cx.quit();});break;
    }}
   }
  }).detach();
 });
 fm_application::shutdown_index_background();
 #[cfg(feature = "experimental-compact-index")]
 directory_owner.shutdown(Duration::from_secs(30)).unwrap();
 outcome.borrow_mut().take().expect("real UI test terminal").unwrap();
}
