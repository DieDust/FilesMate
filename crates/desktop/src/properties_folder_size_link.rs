//! A plain child row and its property card share one ordinary directory-size controller.
//! No path-only cache, no import from preview/search/reference, no UI-thread native I/O.
use super::*;
use fm_application::folder_sizes::Mode;
use std::time::{Instant,Duration as StdDuration};

pub(super) struct Shared {
 root:LocatedFile, target:LocatedFile, ticket:Ticket,
 started:bool, retry_partial:bool, pub(super) terminal:bool, owner:Option<Cancel>, waiting_since:Instant,
}
impl Drop for Shared {fn drop(&mut self){if let Some(cancel)=self.owner.take(){cancel.cancel();}}}
fn restricted(file:&LocatedFile)->bool{
 let x=fm_contracts::path_key(&file.path);
 sizes::protected_paths(file).iter().any(|p|{let k=fm_contracts::path_key(p);x==k||x.starts_with(&(k.clone()+"005c"))||k.starts_with(&(x.clone()+"005c"))})
}
impl Browser{
 pub(super) fn property_size_share(&self,current:Option<MenuContext>,files:&[LocatedFile])->Option<Shared>{
  let c=current?;let [file]=files else{return None};let tab=&self.tabs[self.active];let view=tab.view.as_ref()?;
  let binding=self.size_binding(tab.session.id)?;let root=view.root_file.as_ref()?;
  let (_,item)=view.primary.as_ref()?;
  if c.selected!=1||view.selected!=1||c.binding.ticket!=binding.ticket||!item.is_dir||item.is_link||&item.file!=file||
   root.path!=tab.session.directory||file.path.parent()!=Some(root.path.as_path())||tab.root_file.as_ref()!=Some(root)||
   !tab.cache.values().any(|row|row.available&&row.entry.is_dir&&!row.entry.is_link&&&row.entry.file==file)||restricted(file){return None}
  Some(Shared{root:root.clone(),target:file.clone(),ticket:binding.ticket,started:false,retry_partial:true,terminal:false,owner:None,waiting_since:Instant::now()})
 }
 pub(super) fn poll_shared_size(&mut self,cx:&mut Context<Self>){
  let Some(st)=self.properties.as_mut() else{return}; if st.reply.is_some(){return}
  let Some(mut sh)=st.shared.take() else{return};
  if st.error.is_some()||st.entries.len()!=1||!st.entries[0].is_dir||st.entries[0].is_link||st.entries[0].file!=sh.target{return}
  let state=self.step_shared_size(&mut sh,cx);
  if let Some(st)=self.properties.as_mut(){
   match state {Ok(m)=>{sh.terminal=true;sh.started=true;sh.retry_partial=false;sh.owner.take();st.size_label=size_text(&m, true, fm_settings::localization::current());st.shared=Some(sh);},Err((why,false))=>{st.size_label=why.into()},Err((why,true))=>{st.size_label=why.into();st.shared=Some(sh);}}
  }
 }
 fn step_shared_size(&mut self,sh:&mut Shared,cx:&mut Context<Self>)->Result<Measurement,(&'static str,bool)>{
  let tab=&self.tabs[self.active];let session=tab.session.id;let view=tab.view.as_ref().ok_or((fm_settings::localization::tr("目录视图已改变，大小未知"),false))?;
  let bind=self.size_binding(session).filter(|b|b.ticket==sh.ticket).ok_or((fm_settings::localization::tr("目录快照已改变，大小未知"),false))?;
  if view.root_file.as_ref()!=Some(&sh.root)||tab.root_file.as_ref()!=Some(&sh.root)||sh.root.path!=tab.session.directory||view.selected!=1||
   !view.primary.as_ref().is_some_and(|(_,e)|e.file==sh.target&&e.is_dir&&!e.is_link)||
   !tab.cache.values().any(|r|r.available&&r.entry.file==sh.target&&r.entry.is_dir&&!r.entry.is_link){return Err((fm_settings::localization::tr("目录身份已改变，大小未知"),false))}
  let ctl=&self.functionality.sizes;
  if ctl.display_pending(bind,&sh.target){sh.waiting_since=Instant::now();sh.terminal=false;sh.started=true;sh.retry_partial=false;return Err((fm_settings::localization::tr("正在统计文件夹大小…"),true))}
  // Match the row's presentation-only native-continuity bridge for a newer
  // actor epoch. It is never an admission to start, persist, or sort using stale data.
  if let Some((m,false))=ctl.display_measurement(bind,&sh.target){
   // A property opening is an explicit retry of an earlier incomplete estimate,
   // not a timer-driven loop. Never retry just-completed partial/denial/cancel.
   if !sh.retry_partial||m.status!=Status::Partial{return Ok(m.clone())}
  }
  if sh.started{
   // An actor epoch can advance before the row controller consumes the terminal.
   // Missing a sample is not a terminal. Keep a read-only subscription; never
   // restart this request or drop the owned worker merely because presentation lags.
   if sh.terminal||sh.waiting_since.elapsed()>=StdDuration::from_secs(10){
    sh.terminal=true;return Err((fm_settings::localization::tr("统计暂不可确认，大小未知"),true))
   }
   return Err((fm_settings::localization::tr("正在核对目录统计…"),true))
  }
  if ctl.busy(bind){return Err(if sh.waiting_since.elapsed()<StdDuration::from_secs(15){(fm_settings::localization::tr("等待当前目录统计…"),true)}else{(fm_settings::localization::tr("目录正忙，本次未统计"),false)})}
  sh.started=true;sh.retry_partial=false;
  self.begin_property_folder_size(bind,sh.target.clone(),cx);
  let ctl=&self.functionality.sizes;sh.owner=ctl.property_owned_cancel(bind,&sh.target);
  if sh.owner.is_none(){return Err((fm_settings::localization::tr("统计未启动，大小未知"),false))}
  Err((fm_settings::localization::tr("正在统计文件夹大小…"),true))
 }
}


#[cfg(all(test,windows))] mod native_bridge_tests{
 use super::*;use fm_application::folder_sizes::{Binding,Controller,Limits,Mode};use std::path::PathBuf;
 fn bind()->Binding{Binding{ticket:Ticket{session:10191,lane:Lane::Directory,generation:1},revision:4}}
 fn poll(c:&mut Controller,b:Binding){let until=Instant::now()+StdDuration::from_secs(7);while !c.poll(b).unwrap(){assert!(Instant::now()<until);std::thread::sleep(StdDuration::from_millis(2));}}
 #[test]fn exact_row_and_owned_cancel_are_scoped_and_reuse_one_terminal(){
  let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("isolated fixture required")).join(format!("native_property_share_{}",std::process::id()));
  let target=root.join("A");std::fs::create_dir_all(target.join("sub")).unwrap();
  for (i,n) in [256,512,1024,2048].into_iter().enumerate(){std::fs::write(if i==3{target.join("sub")}else{target.clone()}.join(format!("{i}.bin")),vec![42u8;n]).unwrap();}
  let other=root.join("B-empty");std::fs::create_dir(&other).unwrap();
  let a=fm_platform_windows::locate(&target).unwrap();let b=fm_platform_windows::locate(&other).unwrap();let root=fm_platform_windows::locate(&root).unwrap();
  let mut c=Controller::default();let k=bind();c.synchronize(k).unwrap();
  let x=c.begin_in_root(k,Mode::Single,vec![a.clone()],Limits::default(),root.clone()).unwrap();
  assert!(c.pending(k,&a)&&!c.pending(k,&b));assert!(c.property_owned_cancel(k,&a).is_some());assert!(c.property_owned_cancel(k,&b).is_none());
  let newer=Binding{revision:5,..k};assert!(c.property_owned_cancel(newer,&a).is_none());poll(&mut c,k);
  let m=c.measurement(k,&a).unwrap();assert_eq!((m.known_bytes(),m.files,m.directories),(Some(3840),4,2));
  assert!(size_text(m,true,fm_settings::localization::Language::ZhCn).contains("3840 字节"));assert!(!c.pending(k,&a));assert!(c.property_owned_cancel(k,&a).is_none());assert!(c.measurement(k,&b).is_none());
  let mut replaced=a.clone();replaced.id.object+=1;assert!(c.measurement(k,&replaced).is_none());
  let y=c.begin_in_root(k,Mode::Single,vec![b.clone()],Limits::default(),root).unwrap();assert_eq!(y,x+1);poll(&mut c,k);
  assert_eq!(c.measurement(k,&b).and_then(|m|m.known_bytes()),Some(0));assert_eq!(c.display_measurement(k,&a).and_then(|(m,_)|m.known_bytes()),Some(3840));assert!(c.measurement(newer,&a).is_none());
 }
 #[test]fn protected_scope_and_partial_never_become_complete_zero(){
  let f=|s:&str|LocatedFile{id:FileId{volume:1,object:2},path:PathBuf::from(s)};
  assert!(restricted(&f(r"C:\Recovery")));assert!(restricted(&f(r"C:\$RECYCLE.BIN\a")));assert!(!restricted(&f(r"C:\RecoveryQ")));
  let m=Measurement{directory:f(r"C:\owned"),bytes:0,files:0,directories:1,skipped_links:1,issues:0,problems:vec![],status:Status::Partial};
  let txt=size_text(&m,true,fm_settings::localization::Language::ZhCn);assert!(txt.contains("未统计完整")&&txt.contains("链接未跟随"));assert!(!txt.contains("0 字节"));
 }
}

