use super::*;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path};
use windows::{Win32::{System::Com::{CoTaskMemFree,CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED,COINIT_DISABLE_OLE1DDE},
    Storage::FileSystem::GetDriveTypeW, UI::Shell::{SHGetKnownFolderPath,
    FOLDERID_Programs, FOLDERID_CommonPrograms, KNOWN_FOLDER_FLAG}}, core::{GUID,PCWSTR}};
pub(super) struct Apartment;
impl Apartment {
    pub(super) fn new()->Result<Self,String> {
        unsafe {CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE).ok()}
            .map_err(|e|shortcut::windows_error("CoInitializeEx(STA)",e))?;Ok(Self)
    }
}
impl Drop for Apartment {fn drop(&mut self) {unsafe {CoUninitialize();}}}

fn known(id: &GUID) -> Result<PathBuf,String> {
    let value=unsafe { SHGetKnownFolderPath(id,KNOWN_FOLDER_FLAG(0),None) }.map_err(|e|e.to_string())?;
    let result=unsafe {
        let mut len=0;
        while len<32768 && *value.0.add(len)!=0 { len+=1; }
        if len==32768 { Err("Program known-folder path exceeds budget".into()) }
        else { Ok(PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(value.0,len)))) }
    };
    unsafe { CoTaskMemFree(Some(value.0.cast())); }
    result
}

pub(super) fn under_user_profile(path: &Path) -> bool {
    known(&windows::Win32::UI::Shell::FOLDERID_Profile)
        .is_ok_and(|root| path != root && path.starts_with(root))
}
pub(super) fn plan(cancel: &Cancel,deadline:Instant) -> Plan {
    let mut plan=Plan::default();
    for (id,source) in [(FOLDERID_Programs,Source::UserPrograms),(FOLDERID_CommonPrograms,Source::CommonPrograms)] {
        if cancel.is_cancelled() || Instant::now()>deadline {plan.scan_incomplete=true;plan.issues.push("Program discovery cancelled or timed out".into());break;}
        match known(&id) { Ok(path) if local_path(&path) => plan.directories.push((path,source)),
            Ok(_) => {plan.scan_incomplete=true;plan.issues.push("Remote or special program folder skipped".into());},
            Err(e) => {plan.scan_incomplete=true;plan.issues.push(e);} }
    }
    registry::append(&mut plan,cancel,deadline);
    plan
}

pub(super) fn start_menu_roots() -> Vec<(PathBuf, Source)> {
    [(FOLDERID_Programs, Source::UserPrograms), (FOLDERID_CommonPrograms, Source::CommonPrograms)]
        .into_iter().filter_map(|(id, owner)| {
            let path = known(&id).ok()?;
            let entry = verified(&path, &Cancel::default()).ok()?;
            (entry.is_dir && !entry.is_link).then_some((path, owner))
        }).collect()
}

pub(crate) fn application_shortcut_path(path: &Path) -> bool {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData};
    let under = |root: &Path| {
        let mut parts = path.components();
        local_path(root) && root.components().all(|root_part| parts.next().is_some_and(|part|
            part.as_os_str().as_encoded_bytes().eq_ignore_ascii_case(root_part.as_os_str().as_encoded_bytes())))
            && parts.next().is_some()
    };
    [FOLDERID_Programs, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_PublicDesktop].iter()
        .any(|id| known(id).is_ok_and(|root| under(&root)))
        || known(&FOLDERID_RoamingAppData).is_ok_and(|root| under(&root.join(
            "Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar")))
}
/// Only explicit drive paths. Do not touch UNC targets, device paths or relative paths.
pub(super) fn local_path(path: &Path) -> bool {
    use std::path::{Component,Prefix};
    let mut parts=path.components();
    matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        && matches!(parts.next(),Some(Component::RootDir))
        && parts.all(|p| matches!(p,Component::Normal(_)))
}
/// Called only after verified() has rejected reparse ancestors. Never follows
/// a mounted folder or asks Shell to resolve a stale link's volume metadata.
pub(super) fn matches_volume_guid(path:&Path,id:&[u8;16],cancel:&Cancel)->bool {
    use std::path::{Component,Prefix};
    if cancel.is_cancelled() || !local_path(path) { return false; }
    let letter=match path.components().next() {
        Some(Component::Prefix(p))=>match p.kind() {
            Prefix::Disk(letter)|Prefix::VerbatimDisk(letter)=>letter,
            _=>return false,
        },
        _=>return false,
    };
    let root=[letter as u16,b':' as u16,b'\\' as u16,0];
    let mut volume=[0u16;64];
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn GetVolumeNameForVolumeMountPointW(root:*const u16,name:*mut u16,length:u32)->i32;
    }
    if unsafe {GetVolumeNameForVolumeMountPointW(root.as_ptr(),volume.as_mut_ptr(),volume.len() as u32)}==0 { return false; }
    let Some(end)=volume.iter().position(|v|*v==0) else { return false; };
    let Ok(actual)=String::from_utf16(&volume[..end]) else { return false; };
    let expected=format!("\\\\?\\Volume{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}\\",
        u32::from_le_bytes(id[..4].try_into().unwrap()),u16::from_le_bytes(id[4..6].try_into().unwrap()),
        u16::from_le_bytes(id[6..8].try_into().unwrap()),id[8],id[9],id[10],id[11],id[12],id[13],id[14],id[15]);
    !cancel.is_cancelled() && actual.eq_ignore_ascii_case(&expected)
}
pub(super) fn verified(path: &Path,cancel:&Cancel) -> Result<Entry,String> {
    if !local_path(path) || path.as_os_str().len()>8192 { return Err("Remote, relative, special or oversized program target skipped".into()); }
    use std::os::windows::ffi::OsStrExt;
    let root=match path.components().next() {
        Some(std::path::Component::Prefix(prefix))=>match prefix.kind() {
            std::path::Prefix::Disk(letter)|std::path::Prefix::VerbatimDisk(letter)=>PathBuf::from(format!("{}:\\",letter as char)),
            _=>return Err("Program drive prefix is unsupported".into()),
        },
        _=>return Err("Program drive prefix is missing".into()),
    };
    let wide:Vec<_>=root.as_os_str().encode_wide().chain(Some(0)).collect();
    if !matches!(unsafe {GetDriveTypeW(PCWSTR(wide.as_ptr()))},2|3|6) {
        return Err("Program source/target is not a local drive".into());
    }
    // Reject reparse ancestors as well as the final item. Do not traverse junctions.
    let mut current=PathBuf::new();
    for (depth,part) in path.components().enumerate() {
        if depth>=64 || cancel.is_cancelled() {return Err("Program path cancelled or exceeds depth budget".into());}
        current.push(part.as_os_str());
        if current.is_absolute() {
            let meta=std::fs::symlink_metadata(&current).map_err(|e|io_diagnostic("program.metadata",&current,e))?;
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return Err("Reparse program path skipped".into()); }
        }
    }
    crate::inspect(path).map_err(|e|io_diagnostic("program.inspect",path,e))
}
fn io_diagnostic(operation:&str,path:&Path,error:std::io::Error)->String {
 let text=path.to_string_lossy();let mut end=text.len().min(1024);while !text.is_char_boundary(end){end-=1;}
 serde_json::json!({"source":"ProgramTarget","stage":operation,"kind":match error.kind(){std::io::ErrorKind::NotFound=>"target_missing",std::io::ErrorKind::PermissionDenied=>"access_denied",_=>"io_error"},"io_kind":format!("{:?}",error.kind()),"raw_os_error":error.raw_os_error(),"path":&text[..end],"path_truncated":end<text.len(),"message":error.to_string()}).to_string()
}
pub(super) struct Native;
impl Provider for Native {
    fn children(&self, directory:&Path, remaining:usize,cancel:&Cancel)->Result<Vec<Node>,String> {
        if !verified(directory,cancel)?.is_dir { return Err("Program source is not a directory".into()); }
        let mut result=Vec::new();
        let mut bytes=0usize;
        for entry in std::fs::read_dir(directory).map_err(|e|e.to_string())? {
            if cancel.is_cancelled() {return Err("Program discovery cancelled".into());}
            if result.len()>=remaining { return Err("Program directory node budget exceeded".into()); }
            let entry=entry.map_err(|e|e.to_string())?;
            bytes=bytes.saturating_add(entry.path().as_os_str().len());
            if bytes>MAX_SOURCE_BYTES {return Err("Program directory byte budget exceeded".into());}
            let metadata=std::fs::symlink_metadata(entry.path()).map_err(|e|e.to_string())?;
            use std::os::windows::fs::MetadataExt;
            result.push(Node {path:entry.path(),directory:metadata.is_dir(),reparse:metadata.file_attributes()&0x400!=0});
        }
        Ok(result)
    }
    fn candidate(&self,path:&Path,source:Source,alias:&str,cancel:&Cancel)->Result<Candidate,String> {
        self.candidate_with_issue(path,source,alias,cancel).map(|(candidate,_)|candidate)
    }
    fn candidate_with_issue(&self,path:&Path,source:Source,alias:&str,cancel:&Cancel)->Result<(Candidate,Option<String>),String> {
        candidate_scoped(path, source, alias, cancel, None)
    }
}

/// Registered Start-menu entries cannot treat hidden OS scaffolding such as
/// AppData as an intentionally hidden application folder. Keep all validation,
/// including all reparse checks, and only scope the display visibility bit.
pub(super) struct LauncherNative<'a> {
    roots: &'a [(PathBuf, Source)],
    startup: Vec<PathBuf>,
}
impl<'a> LauncherNative<'a> {
    pub(super) fn new(roots: &'a [(PathBuf, Source)]) -> Self {
        use windows::Win32::UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup};
        let startup = [FOLDERID_Startup, FOLDERID_CommonStartup].iter()
            .filter_map(|id| known(id).ok()).collect();
        Self { roots, startup }
    }

    fn in_startup(&self, path: &Path) -> bool {
        self.startup.iter().any(|root| path.starts_with(root))
    }
}
impl Provider for LauncherNative<'_> {
    fn children(&self, path: &Path, remaining: usize, cancel: &Cancel) -> Result<Vec<Node>,String> {
        let mut children = Native.children(path, remaining, cancel)?;
        children.retain(|node| !self.in_startup(&node.path));
        Ok(children)
    }
    fn candidate(&self, path: &Path, source: Source, alias: &str, cancel: &Cancel) -> Result<Candidate,String> {
        self.candidate_with_issue(path,source,alias,cancel).map(|(candidate,_)| candidate)
    }
    fn candidate_with_issue(&self, path: &Path, source: Source, alias: &str, cancel: &Cancel) -> Result<(Candidate,Option<String>),String> {
        let start_root = if matches!(source, Source::UserPrograms | Source::CommonPrograms) {
            if self.in_startup(path) { return Err("Startup entry is outside the launcher application list".into()); }
            Some(self.roots.iter().find_map(|(root,owner)| (*owner == source && path != root.as_path() && path.starts_with(root)).then_some(root.as_path()))
                .ok_or("Program entry lies outside its registered Start root")?)
        } else { None };
        candidate_scoped(path, source, alias, cancel, start_root)
    }
}

fn count_hidden_ancestor(parent: &Path, start_root: Option<&Path>) -> bool {
    start_root.is_none_or(|root| parent != root && parent.starts_with(root))
}

fn candidate_scoped(path: &Path, source: Source, alias: &str, cancel: &Cancel,
                    start_root: Option<&Path>) -> Result<(Candidate,Option<String>),String> {
        let entry=verified(path,cancel)?;
        if entry.is_dir || entry.is_link || !supported_extension(path) { return Err("Unsupported program entry".into()); }
        let ext=path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase();
        let (launch,issue)=match ext.as_str() {
            "lnk" => match shortcut::read_shortcut(&entry,cancel,start_root.is_some()) {
                Ok(launch)=>(launch,None),
                Err(error)=>(None,Some(error)),
            },
            "exe"|"com" => (Some(LaunchIdentity {merge_policy:MergePolicy::Verified,target:entry.file.id,target_path:entry.file.path.clone(),
                arguments:String::new(),working_directory:WorkingDirectory::Inherited,show_command:1,hotkey:0}),None),
            _ => (None,None),
        };
        let mut aliases=Vec::new();
        if !alias.is_empty() { aliases.push(alias.to_owned()); }
        if let Some(launch)=&launch {
            if let Some(name)=launch.target_path.file_name().and_then(|s|s.to_str()) { aliases.push(name.to_owned()); }
        }
        aliases.sort(); aliases.dedup();
        use std::os::windows::fs::MetadataExt;
        let mut hidden_parent=false;
        for parent in path.ancestors().skip(1) {
            if cancel.is_cancelled() {return Err("Program discovery cancelled".into());}
            if !parent.is_absolute() {break;}
            let attrs=std::fs::symlink_metadata(parent).map_err(|e|e.to_string())?.file_attributes();
            if attrs&0x400!=0 {return Err("Program ancestor changed to a reparse point".into());}
            hidden_parent |= attrs&2!=0 && count_hidden_ancestor(parent, start_root);
        }
        Ok((Candidate {entry,source,launch,aliases,hidden_parent},issue))
}

#[cfg(test)]
mod launcher_visibility_tests {
    use super::*;
    #[test]
    fn logical_start_root_ignores_os_scaffolding_but_not_explicit_hidden_subfolder() {
        let base = Path::new(r"C:\Users\fixture\AppData");
        let root = base.join(r"Roaming\Microsoft\Windows\Start Menu\Programs");
        let child = root.join("Hidden");
        assert!(!count_hidden_ancestor(base, Some(&root)));
        assert!(!count_hidden_ancestor(&root, Some(&root)));
        assert!(count_hidden_ancestor(&child, Some(&root)));
        assert!(count_hidden_ancestor(base, None));
    }
}
