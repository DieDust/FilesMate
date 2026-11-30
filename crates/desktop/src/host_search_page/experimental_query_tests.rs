//! Real UI SavedSearch adapter -> real application Runtime, not a handmade default DTO.
use super::*;
use fm_application::compact_runtime::{Search,Error};
use fm_application::compact_desktop_owner::{self as owner,OpenDirectory,Status};
use std::{sync::mpsc,time::{Instant,Duration}};
fn until<T>(label:&str,mut f:impl FnMut()->Option<T>)->T{
 let end=Instant::now()+Duration::from_secs(45);
 loop{if let Some(v)=f(){return v}assert!(Instant::now()<end,"{label}");std::thread::sleep(Duration::from_millis(2));}
}
#[test]
fn ui_query_dto_keeps_explicit_ranking_and_real_runtime_refusal_keeps_old_route(){
 use crate::compact_launch_args::{LaunchArgs,Mode};
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root"))
  .join(format!("s9-g02-ui-dto-{}",std::process::id()));
 assert!(!base.exists());std::fs::create_dir(&base).unwrap();
 let args=LaunchArgs{root:base.join("source"),namespace:base.join("namespace"),settings:base.join("profile"),data:base.join("data"),policy:base.join("policy.json"),mode:Mode::Create};
 for p in [&args.root,&args.namespace,&args.settings,&args.data]{std::fs::create_dir(p).unwrap();}
 std::fs::write(args.root.join("alpha.txt"),b"alpha").unwrap();
 std::fs::write(&args.policy,br#"{"version":1,"exit_timeout_ms":10000,"rebuild":{"max_children":3,"max_retained_bytes":1073741824,"build_reserve_bytes":67108864,"free_floor_bytes":67108864},"exclusions":{"schema":1,"revision":0,"rules":[]}}"#).unwrap();
 let profile=fm_settings::profile_paths::resolve(&std::env::current_exe().unwrap(),&fm_settings::profile_paths::Request{mode:fm_settings::profile_paths::RequestedMode::Auto,data_override:Some(args.data.clone()),settings_override:Some(args.settings.clone()),local_app_data:None}).unwrap();
 let(store,loaded)=fm_settings::Store::open(args.settings.clone(),None).unwrap();
 let mut config=crate::compact_launch_config::prepare(&args,&profile,&loaded,&fm_application::ReadScope::ordinary(),&Cancel::default()).unwrap().config;
 config.native_notifications=false;let root=config.root.clone();
 let(handle,_port)=owner::start(store,Some(config)).unwrap();until("actual supervisor startup",||match handle.status(){Status::Ready=>Some(()),Status::Failed(e)=>panic!("{e}"),_=>None});
 let ticket=Ticket{session:8801,lane:Lane::Directory,generation:1};
 let(tx,rx)=mpsc::sync_channel(32);
 let mut pending=handle.open_directory(OpenDirectory{ticket,path:root.path.clone(),expected:Some(root.id),cancel:Cancel::default(),reply:tx,query_generation:0,options:ViewOptions::default()}).unwrap();
 let old=until("actual original directory commit",||pending.poll().unwrap()).expect("original directory accepted");
 let old_view=until("original directory View",||{match rx.try_recv(){Ok(DirectoryUpdate::View(v)) if v.ticket==ticket&&matches!(v.state,LoadState::Complete)=>Some(v),Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>None}});
 let mut saved=SavedSearch{scope_id:"directory".into(),directory:root.path.to_string_lossy().into_owned(),..Default::default()};saved.query.text="alpha".into();
 let mut original_prefs=SearchPreferences::default();original_prefs.ranking.secondary_sort=Some("size".into());assert!(original_prefs.ranking.smart_enabled,"legacy default must not change");
 let unsupported=PreparedQuery::new(&saved,&original_prefs).unwrap().page_options(&saved,&ViewOptions::default());
 assert!(unsupported.search.as_ref().unwrap().ranking.smart_enabled);
 let proposed=Ticket{generation:2,..ticket};let(tx2,rx2)=mpsc::sync_channel(32);
 let mut pending=handle.search(Search{ticket:proposed,path:root.path.clone(),expected:Some(root.id),scope:SearchScope::Directory,options:unsupported,query_generation:1,cancel:Cancel::default(),reply:tx2}).unwrap();
 let error=until("actual Unsupported terminal",||match pending.poll(){Err(e)=>Some(e),Ok(None)=>None,Ok(Some(_))=>panic!("unsupported query was admitted")});
 assert!(matches!(error,owner::Error::Runtime(Error::Unsupported(_))),"must be typed Unsupported, never Cancel/Full");
 assert!(rx2.try_recv().is_err());
 let mut page_admission=handle.send(&old,DirectoryCommand::Page{ticket,revision:old_view.revision,start:0}).unwrap();until("old Page admitted",||page_admission.poll().unwrap());
 let page=until("old route remains readable after refusal",||{match rx.try_recv(){Ok(DirectoryUpdate::Page{ticket:t,revision,rows,..}) if t==ticket&&revision==old_view.revision=>Some(rows),Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>None}});assert_eq!(page.len(),1);
 let mut visible_prefs=original_prefs.clone();visible_prefs.ranking.secondary_sort=None;
 let supported=PreparedQuery::new(&saved,&visible_prefs).unwrap().page_options(&saved,&ViewOptions::default());
 assert_eq!(supported.search.as_ref().unwrap().ranking,visible_prefs.ranking);
 let(tx3,rx3)=mpsc::sync_channel(32);
 let mut pending=handle.search(Search{ticket:proposed,path:root.path.clone(),expected:Some(root.id),scope:SearchScope::Directory,options:supported,query_generation:1,cancel:Cancel::default(),reply:tx3}).unwrap();
 let new=until("actual destination-ready promotion",||pending.poll().unwrap());assert_eq!(new.ticket(),proposed);
 let view=until("actual UI DTO search View",||{match rx3.try_recv(){Ok(DirectoryUpdate::View(v)) if v.ticket==proposed&&v.query_generation==1&&matches!(v.state,LoadState::Complete)=>Some(v),Ok(DirectoryUpdate::Error{message,..})=>panic!("{message}"),_=>None}});assert_eq!(view.total,1);
 let mut pending=handle.close_panel(&new).unwrap();until("retire actual panel",||pending.poll().unwrap());
 let mut pending=handle.begin_close().unwrap();until("actual close acknowledgement",||pending.poll().unwrap());until("actual Clean",||matches!(handle.status(),Status::Clean).then_some(()));let mut pending=handle.begin_drain().unwrap();until("drain accepted",||pending.poll().unwrap());until("actual Drained",||match handle.status(){Status::Drained(r)=>Some(r),Status::Failed(e)=>panic!("{e}"),_=>None});
}
