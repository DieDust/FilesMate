//! Mechanically bound production caller regression. Context/theme/preview are inert.
#![allow(dead_code,unused_imports)]
use fm_contracts::*;
use fm_application::{DirectoryClient,DirectoryCommand,Session};
use fm_settings::{Preferences,Snapshot};
use std::{cell::RefCell,rc::Rc,marker::PhantomData,collections::{HashMap,HashSet},path::PathBuf,sync::mpsc::{self,Receiver,SyncSender},time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
#[path="../src/shared_preferences_policy.rs"] mod policy;
#[path="../src/views/header_columns.rs"] mod header_columns;
struct Context<T>{marker:PhantomData<T>}
impl<T> Default for Context<T>{fn default()->Self{Self{marker:PhantomData}}}
impl<T> Context<T>{fn notify(&mut self){}}
type App=Context<Browser>;
fn record(_:serde_json::Value){}
struct State{prefs:Preferences,revision:u64,notice:String,compatibility_pending:Option<Snapshot>,tx:SyncSender<Snapshot>}
impl State{
 fn publish_theme(&self,_:&mut Context<Self>){}
    pub fn change(&mut self, change: impl FnOnce(&mut Preferences), cx: &mut Context<Self>) {
        let _timing=fm_contracts::directory_timing::Span::new("ui_preferences_prepare_queue",std::path::Path::new(""));
        if self.compatibility_pending.is_some() { return; }
        let mut next = self.prefs.clone();
        change(&mut next);
        // Existing callers that select a fixed mode by skin keep their original meaning.
        if next.skin != self.prefs.skin {
            next.set_theme_policy(fm_settings::skin::theme_policy::ThemePolicy::Fixed(next.skin));
        }
        if let Err(e) = next.validate() {
            self.notice = e;
            cx.notify();
            return;
        }
        if !policy::preferences_changed(&self.prefs,&next) { return; }
        fm_settings::localization::apply_preference(next.language);
        self.prefs = next;
        self.revision += 1;
        self.publish_theme(cx);
        let snapshot = Snapshot {
            schema: fm_settings::SCHEMA,
            revision: self.revision,
            preferences: self.prefs.clone(),
        };
        self.notice = match self.tx.try_send(snapshot) {
            Ok(()) => fm_settings::localization::tr("正在保存独立设置").into(),
            Err(e) => fm_settings::localization::format("尚未保存：{e}", &[("e", format!("{}", e))]),
        };
        if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_preferences_queued",std::path::Path::new(""),serde_json::json!({"revision":self.revision}));}
        crate::record(
            serde_json::json!({"event":"settings_changed","revision":self.revision,"preferences":self.prefs}),
        );
        cx.notify();
    }

}
#[derive(Clone)] struct PrefEntity(Rc<RefCell<State>>);
impl PrefEntity{fn update<T,R>(&self,_:&mut Context<T>,f:impl FnOnce(&mut State,&mut Context<State>)->R)->R{f(&mut self.0.borrow_mut(),&mut Context::default())}}
#[derive(Clone,Copy,PartialEq,Eq)] enum TabKind{Directory,Other}
struct Tab{kind:TabKind,options:ViewOptions,depth:u16,directory_ticket:Option<Ticket>,query_generation:u64,session:Session,cache:HashMap<usize,DirectoryRow>,pending_pages:HashSet<usize>,primary:Option<RowId>,preview:String,image:Option<()>,media:Option<()>,search_draft:Option<fm_query::suggestions::SavedSearch>}
impl Tab{fn revoke_memory_restore(&mut self,_:bool,_:&str){}}
struct Runtime{client:DirectoryClient}
struct Browser{tabs:Vec<Tab>,active:usize,preferences:PrefEntity,directories:Runtime,accessibility_epoch:u64}
mod preview_images{use super::*;pub fn replace<T>(v:&mut Option<()>,new:Option<()>,_:&mut Context<T>){*v=new;}}
impl Browser{
 fn refresh_tab_search_ranking(&mut self,_:usize,_:&App){}
    fn apply_options(&mut self, cx: &mut Context<Self>) {
        self.refresh_tab_search_ranking(self.active, cx);
        self.accessibility_epoch += 1;
        let t = &mut self.tabs[self.active];
        let (query, _) = t.session.begin(Lane::Query);
        t.query_generation = query.generation;
        t.revoke_memory_restore(false,"query-replaced");
        t.cache.clear();
        t.pending_pages.clear();
        t.primary = None;
        t.session.begin(Lane::Preview);
        t.preview.clear();
        crate::preview_images::replace(&mut t.image, None, cx);
        t.media = None;
        if let Some(ticket) = t.directory_ticket {
            if let Err(e) = self.directories.client.send(DirectoryCommand::Options {
                ticket,
                query_generation: t.query_generation,
                options: t.options.clone(),
            }) {
                t.preview = e.into();
            }
        }
        cx.notify();
    }

 fn header(&mut self,sort:SortKey,descending:bool,cx:&mut Context<Self>){let s=self;

                                s.preferences.update(cx, |state, cx| {
                                    state.change(
                                        |p| {
                                            p.sort = sort;
                                            p.descending = descending;
                                        },
                                        cx,
                                    )
                                });
                                // A header command owns this tab even when the saved
                                // default is unchanged and publishes no preferences event.
                                let tab = &mut s.tabs[s.active];
                                tab.options.sort = sort;
                                tab.options.descending = descending;
                                s.apply_options(cx);
 }
 fn menu(&mut self,sort:SortKey,cx:&mut Context<Self>){let s=self;
let tab=&mut s.tabs[s.active];tab.options.sort=sort;let key=sort.id();
                if let Some(search)=&mut tab.options.search {search.sort=key.into();}
                if let Some(draft)=&mut tab.search_draft {draft.sort.column=fm_query::ordering::SortColumn::from_id(key).unwrap_or_default();}
                s.apply_options(cx);
 }
 fn observe(&mut self,previous:&Preferences,prefs:&Preferences){let s=self;
                let sort_changed = previous.sort != prefs.sort;
                let order_changed = previous.descending != prefs.descending;
                let grouping_changed = previous.view.grouping != prefs.view.grouping;
                let depth_changed = previous.recursive_depth != prefs.recursive_depth;
                // A changed default applies to new folder contexts. Existing
                // accepted queries and unsubmitted per-query scopes stay owned
                // by their tab instead of being rewritten by preferences.
                for t in &mut s.tabs {
                    if t.kind == TabKind::Directory {
                        if sort_changed {
                            t.options.sort = prefs.sort;
                        }
                        if order_changed {
                            t.options.descending = prefs.descending;
                        }
                        if grouping_changed {
                            t.options.grouping = prefs.view.grouping;
                        }
                        if depth_changed {
                            t.depth = prefs.recursive_depth;
                        }
                        if (sort_changed || order_changed || grouping_changed)
                            && t.directory_ticket.is_some()
                        {
                            let ticket = t.directory_ticket.unwrap();
                            let _ = s.directories.client.send(DirectoryCommand::Options {
                                ticket,
                                query_generation: t.query_generation,
                                options: t.options.clone(),
                            });
                        }
                    }
                }

 }
 fn run_header(&mut self,sort:SortKey){
  let before=self.preferences.0.borrow().prefs.clone();let revision=self.preferences.0.borrow().revision;
  let current=&self.tabs[self.active].options;
  let descending=header_columns::descending_for_click(header_columns::from_id(current.sort.id()),current.descending,header_columns::from_id(sort.id()).unwrap());
  self.header(sort,descending,&mut Context::default());
  let after=self.preferences.0.borrow().prefs.clone();
  if self.preferences.0.borrow().revision!=revision{self.observe(&before,&after);}
 }
}
fn view(rx:&Receiver<DirectoryUpdate>,generation:u64)->ViewSummary{
 let end=Instant::now()+Duration::from_secs(12);
 loop{assert!(Instant::now()<end,"real actor view deadline");match rx.recv_timeout(Duration::from_millis(30)){
  Ok(DirectoryUpdate::View(v)) if v.query_generation==generation&&v.total==2&&v.metadata.pending==0&&matches!(v.state,LoadState::Complete)=>return v,
  Ok(DirectoryUpdate::Error{message,..})=>panic!("actual actor error: {message}"),_=>{}
 }}
}
fn page(client:&DirectoryClient,rx:&Receiver<DirectoryUpdate>,v:&ViewSummary)->Vec<String>{
 client.send(DirectoryCommand::Page{ticket:v.ticket,revision:v.revision,start:0}).unwrap();let end=Instant::now()+Duration::from_secs(5);
 loop{assert!(Instant::now()<end,"real actor page deadline");match rx.recv_timeout(Duration::from_millis(30)){
  Ok(DirectoryUpdate::Page{ticket,revision,rows,..}) if ticket==v.ticket&&revision==v.revision=>return rows.into_iter().map(|r|r.entry.name).collect(),_=>{}
 }}
}
fn regression(sort:SortKey,default_matches:bool){
 use std::os::windows::fs::FileTimesExt;
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned root required"));assert!(base.is_absolute());
 let root=base.join(format!("header-{:?}-{default_matches}-{}",sort,std::process::id()));std::fs::create_dir(&root).unwrap();let files=root.join("files");std::fs::create_dir(&files).unwrap();
 for(name,tick)in[("a-new.txt",30),("z-old.txt",10)]{
  let f=std::fs::File::create(files.join(name)).unwrap();let t=UNIX_EPOCH+Duration::from_secs(1700000000+tick);f.set_times(std::fs::FileTimes::new().set_modified(t).set_created(t)).unwrap();
 }
 let client=DirectoryClient::start_with_index(root.join("cache"),root.join("index"),root.join("must-not-launch-worker.exe")).unwrap();
 let(ticket,_)=Session::new(914,files.clone()).begin(Lane::Directory);let(reply,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
 client.send(DirectoryCommand::Open{ticket,path:files.clone(),expected:None,cancel:Cancel::default(),reply}).unwrap();
 let(tx,_writer_rx)=mpsc::sync_channel(32);let mut prefs=Preferences::default();prefs.sort=if default_matches{sort}else{SortKey::Name};prefs.descending=false;
 let state=State{prefs,revision:1,notice:String::new(),compatibility_pending:None,tx};
 let mut browser=Browser{tabs:vec![Tab{kind:TabKind::Directory,options:ViewOptions::default(),depth:1,directory_ticket:Some(ticket),query_generation:0,session:Session::new(ticket.session,files),cache:HashMap::new(),pending_pages:HashSet::new(),primary:None,preview:String::new(),image:None,media:None,search_draft:None}],active:0,preferences:PrefEntity(Rc::new(RefCell::new(state))),directories:Runtime{client},accessibility_epoch:0};
 // Actual menu callback first establishes the per-tab Name order, independently of defaults.
 browser.menu(SortKey::Name,&mut Context::default());let initial=view(&rx,browser.tabs[0].query_generation);assert_eq!(page(&browser.directories.client,&rx,&initial),["a-new.txt","z-old.txt"]);
 let previous_generation=browser.tabs[0].query_generation;browser.run_header(sort);
 // Snapshot both actual tab state and real actor page before the symptom assertion.
 let changed=browser.tabs[0].options.sort==sort;
 let result=if browser.tabs[0].query_generation!=previous_generation{view(&rx,browser.tabs[0].query_generation)}else if changed{view(&rx,previous_generation)}else{initial};
 let names=page(&browser.directories.client,&rx,&result);
 println!("HEADER_RESULT sort={sort:?} default_matches={default_matches} tab_matches={changed} generation={} names={names:?}",browser.tabs[0].query_generation);
 browser.directories.client.send(DirectoryCommand::Close(ticket.session)).unwrap();drop(browser);drop(rx);
 assert_eq!(names,["z-old.txt","a-new.txt"],"header must reorder actual owned directory even when default preferences already equal requested time sort");
 assert!(changed,"header must update this tab, not only the stored default");
}
#[test]fn registered_folder_entry_keeps_verified_owner_and_legacy_bytes(){
 use fm_settings::{profile_paths as pp,single_instance as si};
 use fm_platform_windows::system_integration::toggle_policy::{Plan as TogglePlan,Toggle};
 let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap());
 let root=base.join("registered-entry");let program=root.join("\u{4e2d}\u{6587} install");let local=root.join("local");
 std::fs::create_dir_all(&program).unwrap();let legacy=local.join("FilesMate");std::fs::create_dir_all(&legacy).unwrap();let legacy_bytes=b"{\"theme\":\"Dark\",\"preserve\":true}";std::fs::write(legacy.join("appearance.json"),legacy_bytes).unwrap();
 let exe=program.join("filesmate_rust.exe");let exe_bytes=b"owned file-fixture host, not executable";std::fs::write(&exe,exe_bytes).unwrap();
 // The runner binds this fixed fixture's digest; the real owner verifier hashes its bytes again.
 let exe_hash=std::env::var("FM_HEADER_FIXTURE_EXE_SHA256").expect("bound fixture SHA required");
 let profile=local.join("FilesMate-Test-Beta/Profile");
 let owner=serde_json::json!({"schema":2,"product_id":"com.filesmate.test-beta","version":"0.1.0-owned423","install_root":program,"profile_root":profile,"manifest_sha256":"a".repeat(64),"files":[{"path":"filesmate_rust.exe","sha256":exe_hash}]});
 std::fs::write(program.join(pp::TEST_INSTALL_OWNER_FILE),serde_json::to_vec(&owner).unwrap()).unwrap();
 let request=|mode|pp::Request{mode,data_override:None,settings_override:None,local_app_data:Some(local.clone())};
 let auto=pp::resolve(&exe,&request(pp::RequestedMode::Auto)).unwrap();let installed=pp::resolve(&exe,&request(pp::RequestedMode::Installed)).unwrap();
 assert_eq!(auto.mode,pp::Mode::TestInstalled);assert_eq!(auto.data_directory,installed.data_directory);assert_eq!(auto.settings_directory,installed.settings_directory);
 let command=TogglePlan::new(exe.to_str().unwrap(),Toggle::DefaultFolders).unwrap();
 let raw=&command.entries.iter().find(|e|e.key.ends_with("\\command")).unwrap().value.bytes;
 let units=raw.chunks_exact(2).map(|p|u16::from_le_bytes([p[0],p[1]])).take_while(|v|*v!=0).collect::<Vec<_>>();
 assert_eq!(String::from_utf16(&units).unwrap(),format!("\"{}\" --installed --open \"%1\"",exe.display()));
 let target=root.join("\u{76ee}\u{5f55} with spaces");std::fs::create_dir(&target).unwrap();installed.admit_startup(None).unwrap();installed.bind_test_install_owner().unwrap();
 std::fs::create_dir_all(&installed.settings_directory).unwrap();let settings=serde_json::to_vec(&Snapshot{schema:fm_settings::SCHEMA,revision:41,preferences:Preferences::default()}).unwrap();std::fs::write(installed.settings_directory.join("settings.json"),&settings).unwrap();
 let si::Launch::Primary(primary)=si::coordinate_open(&installed,Some(&target)).unwrap()else{panic!("owned cold entry must become primary")};
 let secondary=pp::resolve(&exe,&request(pp::RequestedMode::Installed)).unwrap();secondary.admit_startup(None).unwrap();secondary.check_test_install_owner().unwrap();
 let expected=target.clone();let child=std::thread::spawn(move||matches!(si::coordinate_open(&secondary,Some(&expected)).unwrap(),si::Launch::Activated));
 let end=Instant::now()+Duration::from_secs(5);loop{assert!(Instant::now()<end,"owned activation receipt deadline");if let Some(r)=primary.take_request(){assert_eq!(r.target,si::Target::Path(target.clone()));r.complete(true);break;}std::thread::sleep(Duration::from_millis(5));}
 assert!(child.join().unwrap());drop(primary);
 assert_eq!(std::fs::read(installed.settings_directory.join("settings.json")).unwrap(),settings);assert_eq!(std::fs::read(legacy.join("appearance.json")).unwrap(),legacy_bytes);
 let normal=root.join("normal");std::fs::create_dir(&normal).unwrap();let refused=pp::resolve(&normal.join("app.exe"),&request(pp::RequestedMode::Installed)).unwrap();let error=refused.admit_startup(None).unwrap_err();assert!(error.starts_with("Legacy profile detected at "));assert!(!refused.data_directory.exists());
 std::fs::write(program.join(pp::TEST_INSTALL_OWNER_FILE),b"malformed").unwrap();assert!(pp::resolve(&exe,&request(pp::RequestedMode::Installed)).is_err());
 println!("REGISTERED_ENTRY_RESULT verified-owner Auto/Installed same roots; actual cold/hot coordinator; UI acknowledgement inert; legacy intact and no-owner/malformed refused; no registry or GUI execution");
}
#[test]fn header_modified_after_menu_with_matching_default(){regression(SortKey::Modified,true);}
#[test]fn header_created_after_menu_with_matching_default(){regression(SortKey::Created,true);}
#[test]fn header_modified_with_changed_default_control(){regression(SortKey::Modified,false);}
#[test]fn header_created_with_changed_default_control(){regression(SortKey::Created,false);}
fn main(){}
