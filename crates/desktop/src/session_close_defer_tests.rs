//! Authored real GPUI effect/Store/Coordinator regression. Run alone in a fresh
//! process with an explicitly owned fixture; no physical-input or G02-trace claim.
use crate::*;
use std::{cell::{Cell,RefCell},rc::Rc,sync::Arc};
thread_local!{static DEFERRED:Cell<usize>=const{Cell::new(0)};}
pub(super) fn observe_defer(){DEFERRED.with(|n|n.set(n.get()+1));}

#[test]
#[ignore="requires explicit fresh FM_G02_EXIT_ROOT, isolated process and bounded real GPUI controller"]
fn compact_session_memory_defer_keeps_last_window_until_real_drained(){
    use fm_application::compact_runtime::{Config,Capacity,Limits,Decision,RebuildPolicy};
    use fm_settings::profile_paths::{Request,RequestedMode};
    let base=PathBuf::from(std::env::var_os("FM_G02_EXIT_ROOT").expect("explicit fresh owned fixture"));
    assert!(base.is_absolute()&&base.is_dir());
    assert!(base.starts_with(PathBuf::from("C:/FilesMate-QA/development")));
    for name in ["source","target","profile","registry","directory","data"]{std::fs::create_dir(base.join(name)).unwrap();}
    let root=base.join("source");std::fs::write(root.join("kept.txt"),b"owned").unwrap();
    fm_application::configure_data_directory(&base.join("data")).unwrap();
    #[cfg(feature = "experimental-compact-index")]
    let directory_owner = crate::compact_product_startup::start_external().unwrap();
    let profile=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&Request{mode:RequestedMode::Auto,data_override:Some(base.join("data")),settings_override:Some(base.join("profile")),local_app_data:None}).unwrap();
    let primary=match fm_settings::single_instance::coordinate(&profile,false).unwrap(){fm_settings::single_instance::Launch::Primary(p)=>Arc::new(p),_=>panic!("fresh fixture unexpectedly activated another process")};
    let(store,mut loaded)=fm_settings::Store::open(base.join("profile"),None).unwrap();
    loaded.snapshot.preferences.navigation.initialized=true;loaded.snapshot.preferences.navigation.restore=false;
    loaded.snapshot.preferences.use_system_file_icons=false;loaded.snapshot.preferences.view.default_recursive=false;
    loaded.snapshot.preferences.sidebar.retracted=true;loaded.snapshot.preferences.runtime.background_after_close=false;
    loaded.snapshot.preferences.validate().unwrap();
    let config=Config{binding:fm_settings::compact_registry::Binding{profile:fm_platform_windows::locate(&base.join("profile")).unwrap(),namespace:fm_platform_windows::locate(&base.join("registry")).unwrap()},root:fm_platform_windows::locate(&root).unwrap(),authority:fm_application::ReadScope::ordinary().binding(),directory_cache:base.join("directory"),new_child:"store-00000000000000000000000000000001".into(),decision:Decision::ExplicitRebuild,limits:Limits{capacity:Capacity::Explicit(256*1024*1024),max_batch_bytes:1024*1024},rebuild:RebuildPolicy{max_children:3,max_retained_bytes:512*1024*1024,build_reserve_bytes:64*1024*1024,free_floor_bytes:64*1024*1024},exclusions:Default::default(),native_notifications:false};
    let result:Rc<RefCell<Option<Result<(),String>>>>=Default::default();let final_result=result.clone();
    let observed_wait=Rc::new(Cell::new(false));let waited=observed_wait.clone();
    Application::new().with_assets(ui_icons::Assets).run(move|cx|{
        let theme=cx.new(|_|loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        if let Err(e)=crate::compact_owner::install(cx,store,loaded,theme.clone(),Some(config)){*final_result.borrow_mut()=Some(Err(e.error));cx.quit();return}
        let on_close=final_result.clone();let waited_close=waited.clone();
        cx.on_window_closed(move|cx|{
            if !cx.windows().is_empty(){return}
            let valid=waited_close.get()&&matches!(crate::compact_owner::exit_status(cx),Some(crate::compact_owner::ExitStatus::Drained));
            *on_close.borrow_mut()=Some(if valid{Ok(())}else{Err(format!("window removed before proven deferred wait + actual Drained: {:?}",crate::compact_owner::exit_status(cx)))});
            if !valid{crate::compact_owner::emergency_cancel(cx);cx.quit();}
        }).detach();
        cx.spawn(async move |cx|{
            let deadline=Instant::now()+Duration::from_secs(90);
            let mut browser:Option<Entity<Browser>>=None;
            let mut window:Option<WindowHandle<Browser>>=None;
            let mut producer=None;
            let mut activation=Some(primary);
            loop{
                Timer::after(Duration::from_millis(10)).await;
                let step=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||cx.update(|cx|->Result<(),String>{
                    if Instant::now()>=deadline{return Err("real GPUI close fixture deadline".into())}
                    crate::compact_owner::poll(cx);
                    if let Some(crate::compact_owner::ExitStatus::Failed(e))=crate::compact_owner::exit_status(cx){return Err(format!("real owner failed: {e}"))}
                    if browser.is_none(){
                        if !crate::compact_owner::is_installed(cx){return Ok(())}
                        let handle=crate::compact_owner::handle(cx).ok_or("installed owner handle")?;
                        producer=Some(handle.preferences().map_err(|e|e.to_string())?.ok_or("ready preferences sender")?);
                        let ops=cx.new(|cx|OperationHub::new(vec![root.clone()],false,cx));
                        let directories=DirectoryRuntime::new().map_err(|e|e.to_string())?;
                        let initial=fm_platform_windows::locate(&root).map_err(|e|e.to_string())?;
                        let host=cx.new(|cx|Browser::for_tab_gpui_fixture(root.clone(),root.clone(),base.join("target"),theme.clone(),ops.clone(),None,true,None,Some(directories),Some(initial),cx));
                        let mounted=host.clone();let w=cx.open_window(WindowOptions{focus:false,show:true,..Default::default()},move|_,_|mounted).map_err(|e|e.to_string())?;
                        w.update(cx,|s,w,cx|{s.session_window=Some(w.window_handle());s.native_handle=host_search::native_window_handle(w);}).map_err(|e|e.to_string())?;
                        crate::app_lifecycle::install(ops,activation.take(),false,cx);
                        let hwnd=host.read(cx).native_handle;crate::app_lifecycle::register(w.into(),hwnd,cx);
                        browser=Some(host);window=Some(w);
                        crate::app_lifecycle::request_exit_until(cx,deadline);
                        return Ok(())
                    }
                    // Exercise the actual session-memory caller and queued GPUI
                    // effect, not a policy-only approximation or invented Clean.
                    let host=browser.as_ref().unwrap();host.update(cx,|s,cx|{s.prepare_session_close(cx);s.memory_tick(cx);});
                    if matches!(crate::compact_owner::exit_status(cx),Some(crate::compact_owner::ExitStatus::Draining))&&!waited.get(){
                        if !host.read(cx).session_close_ready||!DEFERRED.with(|n|n.get()>0){return Ok(())}
                        assert!(cx.windows().contains(&window.unwrap().into()),"real defer must retain window while producer prevents Drained");
                        assert!(producer.is_some());waited.set(true);
                        // Only now release the actual Owner producer. Coordinator
                        // must wait for its real Disconnected/drain receipt to quit.
                        drop(producer.take());
                    }
                    Ok(())
                })));
                match step{Ok(Ok(Ok(())))=>{},other=>{
                    let error=match other{Ok(Ok(Err(e)))=>e,Ok(Err(e))=>e.to_string(),Err(_)=>"assertion/panic in real GPUI close fixture".into(),_=>unreachable!()};
                    let _=cx.update(|cx|{crate::compact_owner::emergency_cancel(cx);*final_result.borrow_mut()=Some(Err(error));cx.quit();});break;
                }}
            }
        }).detach();
    });
    fm_application::shutdown_index_background();
    #[cfg(feature = "experimental-compact-index")]
    directory_owner.shutdown(Duration::from_secs(30)).unwrap();
    assert!(observed_wait.get(),"never reached actual session-memory defer with real Draining");
    result.borrow_mut().take().expect("real window-close callback required").unwrap();
}
