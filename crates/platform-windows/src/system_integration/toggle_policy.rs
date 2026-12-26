//! Reversible, finite per-user values. Win32 checked writes are NOT atomic CAS.
//! A persisted before-image precedes every mutation; an incomplete recovery is retained.
use super::policy::LaunchMode;
use std::{borrow::Cow, path::Path};

#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Toggle {Startup,DefaultFolders,RecycleBin}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum State {Off,On,WindowsUnknown,Disabled,Conflict,Recovery,MovedPortable,MovedInstalled,DefaultOnly,Unowned,Repairable}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)] pub enum Gate {Enabled,Disabled,#[default] Unknown}
#[derive(Clone,Debug,PartialEq,Eq)] pub struct Raw {pub kind:u32,pub bytes:Vec<u8>}
impl Raw {pub fn sz(s:&str)->Self{Self{kind:1,bytes:s.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect()}}}
pub const DIRECTORY:&str=r"Software\Classes\Directory\shell";
pub const DIRECTORY_OPEN:&str=r"Software\Classes\Directory\shell\open";
pub const DIRECTORY_OPEN_COMMAND:&str=r"Software\Classes\Directory\shell\open\command";
// "explore" on a filesystem Directory is distinct from the system Folder
// class used by PIDLs, This PC and Control Panel. Never register the latter.
pub const DIRECTORY_EXPLORE:&str=r"Software\Classes\Directory\shell\explore";
pub const DIRECTORY_EXPLORE_COMMAND:&str=r"Software\Classes\Directory\shell\explore\command";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ExploreKeys { Absent, Verb, Command }
pub const FOLDER:&str=r"Software\Classes\Folder\shell";
pub(super) const RECYCLE_BIN: &str = r"Software\Classes\CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell";
pub const RUN:&str=r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const JOURNAL:&str=r"Software\FilesMate\IntegrationV2";
pub const DEFAULT_VERB:&str="FilesMate.DefaultFolder";
// A separate, fixed verb leaves an unowned or extended handler intact.
pub(super) const SECONDARY_VERB:&str="FilesMate.OpenFolder";
#[derive(Clone,Debug)] pub struct Entry {pub key:String,pub name:String,pub value:Raw,pub replaceable:bool}
pub trait Backend {
 fn read(&mut self,key:&str,name:&str)->Result<Option<Raw>,String>;
 /// Compare again immediately before mutation and read back. Not an OS atomic CAS.
 fn checked_write(&mut self,key:&str,name:&str,expected:Option<&Raw>,new:Option<&Raw>)->Result<(),String>;
 fn startup_gate(&mut self)->Result<Gate,String>;
 /// Reject unknown handlers/subkeys and a merged machine-level verb contract.
 fn folder_contract(&mut self,verb_name:&str)->Result<bool,String>;
 /// A Windows delegate may own the literal open verb without preventing a separate default verb.
 fn explicit_open_contract(&mut self)->Result<bool,String> { Ok(true) }
 // None means the merged verb is not an empty slot. Do not take it over.
 fn explore_slot(&mut self)->Result<Option<ExploreKeys>,String> { Ok(None) }
 fn restore_explore_keys(&mut self,_keys:ExploreKeys)->Result<(),String> { Ok(()) }
 fn recycle_contract(&mut self)->Result<bool,String> { Ok(true) }
 fn verified_install(&mut self, _exe: &Path) -> Result<bool, String> { Ok(false) }
 fn installed_target_missing(&mut self, _exe: &Path) -> Result<bool, String> { Ok(false) }
 fn portable_target_missing(&mut self, exe: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(exe) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(error.to_string()),
    }
 }
}
#[derive(Clone,Debug)] pub struct Plan {pub owner:String,pub toggle:Toggle,pub entries:Vec<Entry>,launch:LaunchMode,verb:&'static str}

struct Journal<'a> {
    raw: Raw,
    before: Vec<Option<Raw>>,
    explore: Option<ExploreKeys>,
    registered: Cow<'a, Plan>,
}

impl Plan {
 pub fn new(exe:&str,toggle:Toggle)->Result<Self,String>{
    Self::for_launch(exe, toggle, LaunchMode::Installed)
 }
 pub(super) fn portable_folders(exe: &str) -> Result<Self, String> {
    Self::for_launch(exe, Toggle::DefaultFolders, LaunchMode::Portable)
 }
 pub(super) fn portable_recycle(exe: &str) -> Result<Self, String> {
    Self::for_launch(exe, Toggle::RecycleBin, LaunchMode::Portable)
 }
 fn for_launch(exe: &str, toggle: Toggle, mode: LaunchMode) -> Result<Self, String> {
    Self::with_verb(exe, toggle, mode, DEFAULT_VERB)
 }
 fn with_verb(exe: &str, toggle: Toggle, mode: LaunchMode, verb: &'static str) -> Result<Self, String> {
  if !Path::new(exe).is_absolute() || exe.contains(['"','\0','\r','\n','%']) || !exe.to_ascii_lowercase().ends_with(".exe"){return Err("程序路径不可登记".into());}
  let launch=format!("\"{exe}\" {}", mode.flag());
  let mut entries=Vec::new();
  if toggle==Toggle::Startup {
   if launch.encode_utf16().count()>260{return Err("启动命令过长".into());}
   entries.push(Entry{key:RUN.into(),name:"FilesMate".into(),value:Raw::sz(&launch),replaceable:false});
  } else if toggle == Toggle::RecycleBin {
   let verb = format!(r"{RECYCLE_BIN}\open");
   entries.push(Entry { key: verb.clone(), name: "FilesMate.Owner".into(), value: Raw::sz(exe), replaceable: false });
   entries.push(Entry { key: format!(r"{verb}\command"), name: String::new(),
       value: Raw::sz(&format!("{launch} --open-recycle-bin")), replaceable: false });
   entries.push(Entry { key: RECYCLE_BIN.into(), name: String::new(), value: Raw::sz("open"), replaceable: true });
  }else{
   let command=Raw::sz(&format!("{launch} --open \"%1\""));
   for key in [DIRECTORY,FOLDER]{
    let verb=format!("{key}\\{verb}");
    entries.push(Entry{key:verb.clone(),name:"FilesMate.Owner".into(),value:Raw::sz(exe),replaceable:false});
    entries.push(Entry{key:verb.clone(),name:String::new(),value:Raw::sz("Open in FilesMate"),replaceable:false});
    entries.push(Entry{key:format!("{verb}\\command"),name:String::new(),value:command.clone(),replaceable:false});
   }
   // Publish selectors after the corresponding commands can be read back.
   for key in [DIRECTORY,FOLDER]{entries.push(Entry{key:key.into(),name:String::new(),value:Raw::sz(verb),replaceable:true});}
   // The original receipt is a prefix. Apps can request the literal `open`
   // verb even when they detect a different default verb on Directory.
   if verb==DEFAULT_VERB {
    entries.push(Entry{key:DIRECTORY_OPEN_COMMAND.into(),name:String::new(),value:command.clone(),replaceable:true});
    entries.push(Entry{key:DIRECTORY_EXPLORE_COMMAND.into(),name:String::new(),value:command,replaceable:true});
   }
  }
  if exe.len()>65536||entries.iter().any(|entry|entry.value.bytes.len()>65536){return Err("登记命令超过可恢复的长度限制".into());}
  Ok(Self{owner:exe.into(),toggle,entries,launch:mode,verb})
 }
 // Select a plan while holding the registration lock. Never switch verbs
 // underneath a receipt. Its full owner, keys and commands are validated by journal().
 pub(super) fn resolve_folder(self, b: &mut impl Backend) -> Result<Self,String> {
    if self.toggle != Toggle::DefaultFolders { return Ok(self); }
    let secondary = match b.read(JOURNAL,self.journal_name())? {
        Some(raw) => {
            let (_,mut targets) = receipt_header(&raw)?;
            blob(&mut targets)? == format!(r"{DIRECTORY}\{SECONDARY_VERB}").as_bytes()
        }
        None => self.status(b)? == State::Conflict,
    };
    if secondary { Self::with_verb(&self.owner,self.toggle,self.launch,SECONDARY_VERB) }
    else { Ok(self) }
 }
 pub fn journal_name(&self)->&'static str {match self.toggle{Toggle::Startup=>"Startup",Toggle::DefaultFolders=>"DefaultFolders",Toggle::RecycleBin=>"RecycleBin"}}
 fn values(&self,b:&mut impl Backend)->Result<Vec<Option<Raw>>,String>{self.entries.iter().map(|e|b.read(&e.key,&e.name)).collect()}
 fn journal(&self, b: &mut impl Backend) -> Result<Option<Journal<'_>>, String> {
    let Some(raw) = b.read(JOURNAL, self.journal_name())? else { return Ok(None); };
    let (owner, targets) = receipt_header(&raw)?;
    let registered = if owner == self.owner {
        Cow::Borrowed(self)
    } else if self.launch == LaunchMode::Portable || self.toggle != Toggle::Startup {
        Cow::Owned(Self::with_verb(owner, self.toggle, self.launch, self.verb)?)
    } else {
        return Err("恢复记录属于另一安装路径".into());
    };
    let (before, explore) = registered.decode_targets(targets)?;
    if registered.owner != self.owner {
        let previous = Path::new(&registered.owner);
        match self.launch {
            LaunchMode::Portable if !b.portable_target_missing(previous)? =>
                return Err("原便携版仍可用，请在原位置关闭默认资源管理器".into()),
            LaunchMode::Installed if previous.file_name()!=Path::new(&self.owner).file_name()
                || !b.installed_target_missing(previous)? =>
                return Err("恢复记录属于另一安装路径".into()),
            _ => {}
        }
    }
    Ok(Some(Journal { raw, before, explore, registered }))
 }
 // Only an owned receipt gives the switch a meaningful restore action.
 pub(super) fn control_status(&self,b:&mut impl Backend)->Result<State,String>{
  let state=self.status(b)?;
  #[cfg(windows)]
  if matches!(state,State::Off|State::Conflict) && self.can_repair(b) {return Ok(State::Repairable);}
  if state==State::Conflict && self.journal(b)?.is_none(){return Ok(State::Unowned);}
  Ok(state)
 }
 pub fn status(&self,b:&mut impl Backend)->Result<State,String>{
  if self.toggle==Toggle::DefaultFolders&&!b.folder_contract(self.verb)?{return Ok(State::Conflict);}
  if self.toggle==Toggle::RecycleBin&&!b.recycle_contract()?{return Ok(State::Conflict);}
  let current=self.values(b)?;
  let Some(Journal { before, registered, .. })=self.journal(b)? else {
   return Ok(if current.iter().zip(&self.entries).any(|(v,e)|v.is_some()&&(!e.replaceable||self.toggle!=Toggle::RecycleBin&&v.as_ref()==Some(&e.value))){State::Conflict}else{State::Off});
  };
  if registered.owner != self.owner {
   if self.launch==LaunchMode::Portable { return Ok(State::MovedPortable); }
   // Only offer an explicit relink if the original opted-in values still match.
   if !current.iter().zip(&registered.entries).take(before.len()).all(|(v,e)|v.as_ref()==Some(&e.value)) {
    return Err("恢复记录属于另一安装路径".into());
   }
   return Ok(State::MovedInstalled);
  }
  if current.iter().zip(&self.entries).take(before.len()).all(|(v,e)|v.as_ref()==Some(&e.value)) {
   if self.toggle==Toggle::DefaultFolders && (self.verb==SECONDARY_VERB || self.entries.get(before.len()).is_some_and(|e|e.key==DIRECTORY_OPEN_COMMAND) || !b.explicit_open_contract()?) {
    return Ok(State::DefaultOnly);
   }
   return Ok(if self.toggle==Toggle::Startup {match b.startup_gate()?{Gate::Enabled=>State::On,Gate::Disabled=>State::Disabled,Gate::Unknown=>State::WindowsUnknown}}else{State::On});
  }
  Ok(if current.iter().zip(&before).all(|(a,z)|a==z){State::Recovery}else{State::Conflict})
 }
 pub fn set(&self,b:&mut impl Backend,on:bool)->Result<State,String>{
  if !on{return self.restore(b);}
  if self.journal(b)?.is_some(){
   match self.status(b)? {
    State::MovedInstalled => { self.restore(b)?; }
    s @ (State::On|State::WindowsUnknown|State::Disabled|State::DefaultOnly) => return Ok(s),
    _ => return Err("登记未完成或已变化，请先关闭恢复".into()),
   }
  }
  if self.status(b)?!=State::Off{return Err("已有其他路径或未认领的登记，未覆盖".into());}
  if self.toggle==Toggle::Startup && b.startup_gate()?==Gate::Disabled{return Err("Windows 策略已禁用自启".into());}
  let mut before=self.values(b)?;
  if before.iter().zip(&self.entries).any(|(v,e)|v.is_some()&&(!e.replaceable||self.toggle!=Toggle::RecycleBin&&v.as_ref()==Some(&e.value))){return Err("登记读取期间已变化，未接管".into());}
  // Old receipts are the eight-value selector plan or its nine-value open extension.
  // Only append explore to a complete plan, never to an unowned handler.
  let mut explore = None;
  if let Some(i)=self.entries.iter().position(|e|e.key==DIRECTORY_OPEN_COMMAND) {
    if !b.explicit_open_contract()? {
        before.truncate(i);
    } else if self.entries.len()>i+1 {
        if before[i+1].is_none() { explore=b.explore_slot()?; }
        if explore.is_none() {before.truncate(i+1);}
    }
  }
  let record=self.encode(&before,explore);
  b.checked_write(JOURNAL,self.journal_name(),None,Some(&record))?;
  // The durable record must exist before touching a target, including write-after-error recovery.
  if b.read(JOURNAL,self.journal_name())?.as_ref()!=Some(&record){return Err("恢复记录回读失败".into());}
  let operation:Result<State,String>=(||{
   for (e,old) in self.entries.iter().zip(&before){
    if e.key==DIRECTORY_OPEN_COMMAND && !b.explicit_open_contract()? {
     return Err("文件夹打开方式已由其他程序配置".into());
    }
    if e.key==DIRECTORY_EXPLORE_COMMAND && b.explore_slot()?!=explore {
        return Err("文件夹打开方式已由其他程序配置".into());
    }
    b.checked_write(&e.key,&e.name,old.as_ref(),Some(&e.value))?;
   }
   let state=self.status(b)?;
   if matches!(state,State::On|State::WindowsUnknown|State::Disabled|State::DefaultOnly){Ok(state)}else{Err("写入后状态未确认".into())}
  })();
  match operation {
   Ok(s)=>Ok(s),
   Err(primary)=>{let recovery=self.restore(b);Err(format!("{primary}；{}",match recovery{Ok(_)=>"本次写入已恢复".into(),Err(e)=>format!("恢复未完成：{e}")}))}
  }
 }
 /// Extend an existing opt-in after an upgrade, keeping the original undo data.
 pub(super) fn upgrade_default_folders(&self,b:&mut impl Backend)->Result<bool,String>{
  debug_assert_eq!(self.toggle,Toggle::DefaultFolders);
  // Do not parse a different installation's receipt using this copy's launch flags.
  let Some(raw)=b.read(JOURNAL,self.journal_name())? else {return Ok(false)};
  if receipt_header(&raw)?.0!=self.owner {return Ok(false);}
  let Some(Journal { raw: old_receipt, mut before, registered, .. })=self.journal(b)? else{return Ok(false)};
  if registered.owner != self.owner || before.len()==self.entries.len() {return Ok(false);}
  if !b.explicit_open_contract()? {return Ok(false);}
  let current=self.values(b)?;
  let start=before.len();
  if !current.iter().zip(&self.entries).take(start).all(|(v,e)|v.as_ref()==Some(&e.value)){
   return Ok(false);
  }
  if !b.folder_contract(self.verb)?{return Err("文件夹打开方式已由其他程序配置".into());}
  let mut explore=None;
  for (e,prior) in self.entries[start..].iter().zip(&current[start..]) {
    if e.key==DIRECTORY_EXPLORE_COMMAND {
        if prior.is_some() {break;}
        explore=b.explore_slot()?;
        if explore.is_none() {break;}
    } else if prior.as_ref()==Some(&e.value) {
        return Err("文件夹打开方式缺少归属记录".into());
    }
    before.push(prior.clone());
  }
  if start==before.len(){return Ok(false);}
  let new_receipt=self.encode(&before,explore);
  // Keep the original journal until every new target has a recoverable before-image.
  let extension=&self.entries[start..before.len()];
  let apply=(||{
    b.checked_write(JOURNAL,self.journal_name(),Some(&old_receipt),Some(&new_receipt))?;
    if b.read(JOURNAL,self.journal_name())?.as_ref()!=Some(&new_receipt) {
        return Err("恢复记录回读失败".into());
    }
    for (e,prior) in extension.iter().zip(&before[start..]) {
        let safe=if e.key==DIRECTORY_EXPLORE_COMMAND { b.explore_slot()?==explore }
                 else { b.explicit_open_contract()? };
        if !safe {return Err("文件夹打开方式已由其他程序配置".into());}
        b.checked_write(&e.key,&e.name,prior.as_ref(),Some(&e.value))?;
    }
    Ok(())
  })();
  if let Err(error)=apply {
    if b.read(JOURNAL,self.journal_name())?.as_ref()==Some(&new_receipt) {
        for (e,prior) in extension.iter().zip(&before[start..]).rev() {
            let now=b.read(&e.key,&e.name)?;
            if now==*prior {continue;}
            if now.as_ref()!=Some(&e.value) {return Err(error);}
            b.checked_write(&e.key,&e.name,Some(&e.value),prior.as_ref())?;
        }
        if let Some(shape)=explore { b.restore_explore_keys(shape)?; }
        b.checked_write(JOURNAL,self.journal_name(),Some(&new_receipt),Some(&old_receipt))?;
    }
    return Err(error);
  }
  Ok(true)
 }
 #[cfg(windows)]
 pub(super) fn restore_for_removal(mut self,b:&mut impl Backend)->Result<(),String>{
    self.repair_unowned(b)?;
    self=self.resolve_folder(b)?;
    self.restore_owned_folders(b)?;
    // A new registration can choose a secondary verb. Removal must check both,
    // including Directory\\shell\\open, even if a cleanup utility erased the receipt.
    for verb in [DEFAULT_VERB,SECONDARY_VERB] {
        let shape=Self::with_verb(&self.owner,self.toggle,self.launch,verb)?;
        for e in shape.entries.iter().filter(|e|e.key.ends_with(r"\command")){
            if b.read(&e.key,&e.name)?.as_ref()==Some(&e.value){return Err("integration.repair_review".into());}
        }
        if self.toggle==Toggle::RecycleBin{break;}
    }
    Ok(())
 }
 pub(super) fn restore_owned_folders(&self,b:&mut impl Backend)->Result<(),String>{
  debug_assert!(matches!(self.toggle, Toggle::DefaultFolders | Toggle::RecycleBin));
  let receipt=self.journal(b);
  if matches!(&receipt,Ok(Some(j)) if j.registered.owner==self.owner) {return self.restore(b).map(|_|());}
  // A different installation may own the user's selection. Only refuse
  // removal if an exact command still points at this executable.
  for entry in self.entries.iter().filter(|entry|entry.key.ends_with(r"\command")){
   if b.read(&entry.key,&entry.name)?.as_ref()==Some(&entry.value){
    return Err("无法恢复此安装的文件夹打开方式".into());
   }
  }
  Ok(())
 }
 fn restore(&self,b:&mut impl Backend)->Result<State,String>{
  let Some(Journal { raw: record, before, explore, registered })=self.journal(b)? else {return if self.status(b)?==State::Off{Ok(State::Off)}else{Err("登记不属于本安装路径".into())};};
  let entries=&registered.entries[..before.len()];let mut errors=Vec::new();
  for (e,old) in entries.iter().zip(&before).rev(){
   let result=(||{
    let now=b.read(&e.key,&e.name)?;
    if now==*old{return Ok(());}
    if now.as_ref()!=Some(&e.value){return Err("外部修改已保留".into());}
    b.checked_write(&e.key,&e.name,Some(&e.value),old.as_ref())
   })();
   if let Err(error)=result{errors.push(error);}
  }
  if !errors.is_empty(){return Err(errors.join("；"));}
  for (entry,old) in entries.iter().zip(&before){
   if b.read(&entry.key,&entry.name)?!=*old{return Err("恢复后回读不一致".into());}
  }
  if let Some(shape)=explore {b.restore_explore_keys(shape)?;}
  b.checked_write(JOURNAL,self.journal_name(),Some(&record),None)?;
  Ok(State::Off)
 }
 fn encode(&self,before:&[Option<Raw>],explore:Option<ExploreKeys>)->Raw {
  fn blob(out:&mut Vec<u8>,data:&[u8]){out.extend_from_slice(&(data.len() as u32).to_le_bytes());out.extend_from_slice(data);}
  let mut bytes=b"FM-TGL02".to_vec();blob(&mut bytes,self.owner.as_bytes());
  for (e,old) in self.entries.iter().zip(before){
   blob(&mut bytes,e.key.as_bytes());blob(&mut bytes,e.name.as_bytes());bytes.extend_from_slice(&e.value.kind.to_le_bytes());blob(&mut bytes,&e.value.bytes);
   // A vacant key is different from an absent key. Only this optional entry
   // uses the three shape tags. It never carries a replaceable prior command.
   if e.key==DIRECTORY_EXPLORE_COMMAND {
      bytes.push(match explore.expect("checked empty explore slot") {
          ExploreKeys::Absent=>2, ExploreKeys::Verb=>3, ExploreKeys::Command=>4,
      });
      continue;
   }
   bytes.push(u8::from(old.is_some()));if let Some(old)=old{bytes.extend_from_slice(&old.kind.to_le_bytes());blob(&mut bytes,&old.bytes);}
  }
  Raw{kind:3,bytes}
 }
 fn decode_targets(&self, mut p: &[u8]) -> Result<(Vec<Option<Raw>>,Option<ExploreKeys>), String> {
  let mut explore=None;
  let mut before=Vec::new();
  for e in &self.entries {
   if p.is_empty() && matches!(e.key.as_str(), DIRECTORY_OPEN_COMMAND|DIRECTORY_EXPLORE_COMMAND) { break; }
   if blob(&mut p)?!=e.key.as_bytes()||blob(&mut p)?!=e.name.as_bytes()||number(&mut p)?!=e.value.kind||blob(&mut p)?!=e.value.bytes{return Err("恢复记录目标不匹配".into());}
   if e.key==DIRECTORY_EXPLORE_COMMAND {
      explore=Some(match take(&mut p,1)?[0] {
          2=>ExploreKeys::Absent, 3=>ExploreKeys::Verb, 4=>ExploreKeys::Command,
          _=>return Err("恢复记录标记错误".into()),
      });
      before.push(None);
      continue;
   }
   before.push(match take(&mut p,1)?[0]{0=>None,1=>Some(Raw{kind:number(&mut p)?,bytes:blob(&mut p)?.to_vec()}),_=>return Err("恢复记录标记错误".into())});
  }
  if !p.is_empty(){return Err("恢复记录尾部无效".into());}Ok((before,explore))
 }
}

fn receipt_header(raw: &Raw) -> Result<(&str, &[u8]), String> {
    if raw.kind != 3 || raw.bytes.len() > 1048576 { return Err("恢复记录类型错误".into()); }
    let mut data = raw.bytes.as_slice();
    if take(&mut data, 8)? != b"FM-TGL02" { return Err("恢复记录类型错误".into()); }
    let owner = std::str::from_utf8(blob(&mut data)?).map_err(|_| "恢复记录路径无效")?;
    Ok((owner, data))
}

fn take<'a>(data: &mut &'a [u8], length: usize) -> Result<&'a [u8], String> {
    if length > data.len() { return Err("恢复记录截断".into()); }
    let (value, rest) = data.split_at(length);
    *data = rest;
    Ok(value)
}

fn number(data: &mut &[u8]) -> Result<u32, String> {
    Ok(u32::from_le_bytes(take(data, 4)?.try_into().unwrap()))
}

fn blob<'a>(data: &mut &'a [u8]) -> Result<&'a [u8], String> {
    let length = number(data)? as usize;
    if length > 65536 { return Err("恢复记录越界".into()); }
    take(data, length)
}

#[cfg(windows)] #[path="folder_repair.rs"] pub mod folder_repair;
#[cfg(test)] #[path="toggle_tests.rs"] mod tests;
