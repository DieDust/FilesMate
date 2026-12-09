//! User-requested integration only. No caller runs this on application startup.
//! Targets are HKCU value entries, never a default verb/UserChoice/HKLM.
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Kind {Startup,FolderVerb}
#[derive(Clone,Copy,Debug,PartialEq,Eq)] pub enum Status {Absent,Owned,Partial,Conflict}
pub const RUN_KEY:&str=r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const VERB_KEY:&str=r"Software\Classes\Directory\shell\FilesMate.OpenHere";
#[derive(Clone,Debug)] pub struct Value {pub key:&'static str,pub name:&'static str,pub data:String}
#[derive(Clone,Debug)] pub struct Plan {pub kind:Kind,pub values:Vec<Value>}
pub trait Registry {
    fn read(&mut self,key:&str,name:&str)->Result<Option<String>,String>;
    /// Implementations recheck immediately before each mutation and read back.
    fn compare_set(&mut self,key:&str,name:&str,expected:Option<&str>,new:Option<&str>)->Result<(),String>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LaunchMode {
    Installed,
    Portable,
}

impl LaunchMode {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Installed => "--installed",
            Self::Portable => "--portable",
        }
    }

    pub fn folder_launch(args: &[String], portable_marker: bool) -> Option<Self> {
        let mode = if portable_marker { Self::Portable } else { Self::Installed };
        let mut mode_seen = false;
        let mut open_seen = false;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                flag if flag == mode.flag() && !mode_seen => mode_seen = true,
                "--open-recycle-bin" if !open_seen => open_seen = true,
                "--open" if !open_seen && args.next().is_some_and(|path| std::path::Path::new(path).is_absolute()) =>
                    open_seen = true,
                _ => return None,
            }
        }
        Some(mode)
    }
}

/// Legacy entry points apply only to the ordinary installed profile.
pub fn launch_supported(args:&[String],portable_marker:bool)->bool {
    LaunchMode::folder_launch(args, portable_marker) == Some(LaunchMode::Installed)
}
impl Plan {
    pub fn new(exe:&str,kind:Kind)->Result<Self,String> {
        if !std::path::Path::new(exe).is_absolute() || exe.contains(['"','\0','\r','\n','%']) || !exe.to_ascii_lowercase().ends_with(".exe") {
            return Err("系统集成需要绝对、可引用的安装版 EXE 路径".into());
        }
        let launch=format!("\"{exe}\" --installed");
        let values=match kind {
            Kind::Startup=>{
                if launch.encode_utf16().count()>260 {return Err("开机启动命令超过 Windows Run 的 260 字符限制".into());}
                vec![Value{key:RUN_KEY,name:"FilesMate",data:launch}]
            },
            Kind::FolderVerb=>vec![
                Value{key:VERB_KEY,name:"FilesMate.Owner",data:exe.into()},
                Value{key:VERB_KEY,name:"",data:"Open in FilesMate".into()},
                Value{key:concat!(r"Software\Classes\Directory\shell\FilesMate.OpenHere",r"\command"),name:"",data:format!("{launch} --open \"%1\"")},
            ],
        };
        Ok(Self{kind,values})
    }
    fn snapshot(&self,registry:&mut impl Registry)->Result<Vec<Option<String>>,String> {
        self.values.iter().map(|v|registry.read(v.key,v.name)).collect()
    }
    fn classify(&self,current:&[Option<String>])->Status {
        if current.iter().all(Option::is_none){return Status::Absent;}
        if current.iter().zip(&self.values).any(|(old,v)|old.as_ref().is_some_and(|s|*s!=v.data)){return Status::Conflict;}
        if current.iter().all(Option::is_some){Status::Owned}else{Status::Partial}
    }
    pub fn status(&self,registry:&mut impl Registry)->Result<Status,String>{Ok(self.classify(&self.snapshot(registry)?))}
    pub fn apply(&self,registry:&mut impl Registry,enabled:bool)->Result<Status,String> {
        let before=self.snapshot(registry)?;let status=self.classify(&before);
        if status==Status::Conflict || (status==Status::Partial && before[0].as_deref()!=Some(self.values[0].data.as_str())) {
            return Err("系统集成条目属于其他路径或已被外部修改；未覆盖/删除，请先核对原应用".into());
        }
        let desired=if enabled{Status::Owned}else{Status::Absent};
        if status==desired{return Ok(status);}
        let mut changed:Vec<usize>=Vec::new();
        let operation=(|| {
            // Publish ownership first when enabling; revoke the command first
            // when disabling so a partial removal never leaves a live orphan.
            let indexes:Vec<usize>=if enabled {(0..self.values.len()).collect()}else{(0..self.values.len()).rev().collect()};
            for i in indexes {
                let v=&self.values[i];
                let new=enabled.then_some(v.data.as_str());
                if before[i].as_deref()==new {continue;}
                // Include a write-before-error in compensation. Each rollback
                // also compares to our exact desired bytes, never a blind delete.
                changed.push(i);
                registry.compare_set(v.key,v.name,before[i].as_deref(),new)?;
            }
            if self.status(registry)?!=desired{return Err("系统集成回读不一致，未确认成功".into());}
            Ok(desired)
        })();
        if let Err(primary)=operation {
            let mut recovery=Vec::new();
            for i in changed.into_iter().rev(){
                let v=&self.values[i];let our=enabled.then_some(v.data.as_str());
                match registry.read(v.key,v.name) {
                    Ok(value) if value==before[i]=>{},
                    Ok(value) if value.as_deref()==our=>if let Err(e)=registry.compare_set(v.key,v.name,our,before[i].as_deref()){recovery.push(e);},
                    Ok(_)=>recovery.push("外部修改已保留，未强制回退".into()),
                    Err(e)=>recovery.push(e),
                }
            }
            return Err(format!("{primary}；{}",if recovery.is_empty(){"已回退本次写入".into()}else{format!("恢复未完成：{}；请保留现状后重试核对",recovery.join("；"))}));
        }
        operation
    }
}
#[cfg(test)]
#[path="tests.rs"]
mod tests;
