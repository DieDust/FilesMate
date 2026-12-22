//! Load bounded bytes into an in-memory Shell link. Never Resolve, Save or execute.
use super::*;
use std::{fs::OpenOptions, io::Read, os::windows::{fs::OpenOptionsExt,io::AsRawHandle}, path::Path};
use windows::{core::Interface, Win32::{Foundation::HANDLE,
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle},
    System::Com::{CoCreateInstance,CLSCTX_INPROC_SERVER,IPersistStream},
    UI::Shell::{IShellLinkW,ShellLink,SHCreateMemStream}}};
const MAX_BYTES:usize=64*1024;
#[cfg(test)]
#[path = "native_fixture.rs"]
mod native_fixture;
fn u32_at(bytes:&[u8],at:usize)->Option<u32> { Some(u32::from_le_bytes(bytes.get(at..at+4)?.try_into().ok()?)) }
/// Accept only the SDK's single System.VolumeId property. The captured volume
/// must also match the verified target before the link can be deduplicated.
fn volume_property(block:&[u8])->Option<[u8;16]> {
    const FORMAT_ID:[u8;16]=[0xb1,0x16,0x6d,0x44,0xad,0x8d,0x70,0x48,0xa7,0x48,0x40,0x2e,0xa4,0x3d,0x78,0x8c];
    if block.len()!=69 || u32_at(block,0)?!=69 || u32_at(block,4)?!=0xa0000009
        || u32_at(block,8)?!=57 || u32_at(block,12)?!=0x53505331
        || block.get(16..32)?!=FORMAT_ID || u32_at(block,32)?!=29
        || u32_at(block,36)?!=104 || block[40]!=0
        || block.get(41..45)?!=[0x48,0,0,0] || block.get(61..69)?!=[0;8] { return None; }
    block.get(45..61)?.try_into().ok()
}
#[path = "shortcut_format.rs"]
mod format;
pub(crate) fn icon_location(bytes: &[u8]) -> Option<(String, i32)> {
    format::icon_location(bytes)
}
pub(crate) fn relative_icon_target(source: &Path, bytes: &[u8]) -> Option<PathBuf> {
    format::relative_icon_target(source, bytes)
}
pub(crate) fn icon_target(bytes: &[u8]) -> Option<PathBuf> {
    format::icon_target(bytes)
}
#[cfg(test)]
fn ordinary(bytes:&[u8])->Option<(i32,u16,Option<[u8;16]>)> {Some(format::parse(bytes)?.header)}
/// Compare all bounded PIDL interpretations against the current filesystem root.
/// This validates observations only; it never grants permission to merge links.
fn folder_snapshot(parsed:&format::Parsed<'_>,cancel:&Cancel)->Result<Option<(FileId,PathBuf)>,String> {
    use windows::Win32::{System::Com::CoTaskMemFree,UI::Shell::{SHGetKnownFolderIDList,
        SHGetKnownFolderPath,SHGetPathFromIDListEx,ILGetSize,FOLDERID_Documents,KF_FLAG_DONT_VERIFY,GPFIDL_FLAGS}};
    let Some((data,offset))=parsed.folder else {return Ok(None);};
    let Some(raw)=parsed.raw_path.as_ref() else {return Ok(None);};
    let folder_id = match parsed.folder_id {
        5 => FOLDERID_Documents,
        38 => windows::Win32::UI::Shell::FOLDERID_ProgramFiles,
        42 => windows::Win32::UI::Shell::FOLDERID_ProgramFilesX86,
        _ => return Ok(None),
    };
    let value=unsafe {SHGetKnownFolderPath(&folder_id,KF_FLAG_DONT_VERIFY,None)}
        .map_err(|e|windows_error("SHGetKnownFolderPath(shortcut)",e))?;
    let root=unsafe {
        let mut len=0;while len<32768 && *value.0.add(len)!=0 {len+=1;}
        let result=if len<32768 {String::from_utf16(std::slice::from_raw_parts(value.0,len)).ok().map(PathBuf::from)} else {None};
        CoTaskMemFree(Some(value.0.cast()));result
    };
    let Some(root)=root else {return Ok(None);};
    let Ok(root_entry)=native::verified(&root,cancel) else {return Ok(None);};
    if !root_entry.is_dir || !raw.starts_with(&root) {return Ok(None);}
    let pidl=unsafe {SHGetKnownFolderIDList(&folder_id,0,None)}
        .map_err(|e|windows_error("SHGetKnownFolderIDList(shortcut)",e))?;
    let current=unsafe {
        let size=ILGetSize(Some(pidl)) as usize;
        let result=if (22..=MAX_BYTES).contains(&size) {Some(std::slice::from_raw_parts(pidl.cast::<u8>(),size).to_vec())} else {None};
        CoTaskMemFree(Some(pidl.cast()));result
    };
    let Some(current)=current else {return Ok(None);};
    Ok((|| {
    if data.get(..20)!=current.get(..20) {return None;}
    let convert=|bytes:&[u8]|->Option<PathBuf> {
        let mut path=vec![0u16;32768];
        if !unsafe {SHGetPathFromIDListEx(bytes.as_ptr().cast(),&mut path,GPFIDL_FLAGS(0))}.as_bool() {return None;}
        let path=PathBuf::from(string(&path).ok()?);
        native::local_path(&path).then_some(path)
    };
    let mut prefix=data.get(..offset)?.to_vec();prefix.extend_from_slice(&[0;2]);
    let prefix=convert(&prefix)?;
    if drive_spelling(&prefix)!=drive_spelling(&root) || native::verified(&prefix,cancel).ok()?.file.id!=root_entry.file.id {return None;}
    let mut translated=current.get(..current.len()-2)?.to_vec();translated.extend_from_slice(data.get(offset..)?);
    for path in [convert(data)?,convert(&translated)?] {
        if drive_spelling(&path)!=drive_spelling(raw) || native::verified(&path,cancel).ok()?.file.id!=native::verified(raw,cancel).ok()?.file.id {return None;}
    }
    Some((root_entry.file.id,root))
    })())
}
fn string(buffer:&[u16])->Result<String,String> {
    let end=buffer.iter().position(|v|*v==0).ok_or("Shortcut string exceeds budget")?;
    if end==buffer.len()-1 { return Err("Shortcut string may be truncated".into()); }
    String::from_utf16(&buffer[..end]).map_err(|_|"Shortcut string is invalid UTF-16".into())
}
pub(super) fn windows_error(operation:&str,error:windows::core::Error)->String {
    // Error Display may contain a user path or property text. Keep structured
    // operation/code diagnostics without echoing untrusted COM descriptions.
    format!("{operation} failed (HRESULT 0x{:08X}): system error",error.code().0 as u32)
}
#[cfg(test)]
fn read(entry: &Entry, cancel: &Cancel) -> Result<Option<LaunchIdentity>, String> {
    read_shortcut(entry, cancel, false)
}
pub(super) fn read_shortcut(entry:&Entry,cancel:&Cancel,registered:bool)->Result<Option<LaunchIdentity>,String> {
    let file=OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(&entry.file.path).map_err(|e|format!("Open shortcut: {e}"))?;
    let mut info=BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()),&mut info) }.map_err(|e|windows_error("GetFileInformationByHandle(shortcut)",e))?;
    let id=FileId {volume:info.dwVolumeSerialNumber as u64,object:((info.nFileIndexHigh as u64)<<32)|info.nFileIndexLow as u64};
    let size=((info.nFileSizeHigh as u64)<<32)|info.nFileSizeLow as u64;
    let ticks=((info.ftLastWriteTime.dwHighDateTime as u64)<<32)|info.ftLastWriteTime.dwLowDateTime as u64;
    let modified=ticks.checked_sub(116_444_736_000_000_000).map(|v|v/10_000).unwrap_or(0);
    if id!=entry.file.id || size!=entry.size || modified!=entry.modified_ms || info.dwFileAttributes&0x400!=0 { return Err("Shortcut identity or metadata changed".into()); }
    let mut bytes=Vec::new(); (&file).take(MAX_BYTES as u64+1).read_to_end(&mut bytes).map_err(|e|format!("Read shortcut: {e}"))?;
    if bytes.len()>MAX_BYTES { return Err("Shortcut exceeds byte budget".into()); }
    let Some(parsed)=format::parse_shortcut(&bytes, registered) else {return Ok(None);};
    if parsed.user_files && !parsed.raw_path.as_deref().is_some_and(native::under_user_profile) {
        return Ok(None);
    }
    let (show_command,hotkey,volume)=parsed.header;
    let raw_target=parsed.raw_path.as_ref().map(|path|native::verified(path,cancel)
        .map_err(|e|format!("Verify shortcut target: {e}"))).transpose()?;
    if raw_target.as_ref().is_some_and(|v|v.is_dir || v.is_link) {return Ok(None);}
    let _apartment=native::Apartment::new()?;
    let folder_before=if parsed.folder.is_some() {let Some(root)=folder_snapshot(&parsed,cancel)? else {return Ok(None);};Some(root)} else {None};
    let (path,args,directory)=unsafe {
        let link:IShellLinkW=CoCreateInstance(&ShellLink,None,CLSCTX_INPROC_SERVER).map_err(|e|windows_error("CoCreateInstance(ShellLink)",e))?;
        let stream=SHCreateMemStream(Some(&bytes)).ok_or("Cannot allocate shortcut stream")?;
        let persistence:IPersistStream=link.cast().map_err(|e|windows_error("QueryInterface(IPersistStream)",e))?;
        persistence.Load(&stream).map_err(|e|windows_error("IPersistStream::Load",e))?;
        let mut path=vec![0u16;32768]; let mut args=vec![0u16;32768]; let mut dir=vec![0u16;32768];
        link.GetPath(&mut path,std::ptr::null_mut(),4).map_err(|e|windows_error("IShellLinkW::GetPath",e))?; // SLGP_RAWPATH
        link.GetArguments(&mut args).map_err(|e|windows_error("IShellLinkW::GetArguments",e))?;
        link.GetWorkingDirectory(&mut dir).map_err(|e|windows_error("IShellLinkW::GetWorkingDirectory",e))?;
        (PathBuf::from(string(&path).map_err(|e|format!("IShellLinkW::GetPath value: {e}"))?),
            string(&args).map_err(|e|format!("IShellLinkW::GetArguments value: {e}"))?,
            string(&dir).map_err(|e|format!("IShellLinkW::GetWorkingDirectory value: {e}"))?)
    };
    let target=native::verified(&path,cancel).map_err(|e|format!("Verify shortcut target: {e}"))?;
    if let Some(raw)=&raw_target {
        if raw.file.id!=target.file.id || drive_spelling(&raw.file.path)!=drive_spelling(&path)
            || folder_snapshot(&parsed,cancel)?!=folder_before {return Ok(None);}
    }
    if target.is_dir || target.is_link || !path.extension().and_then(|s|s.to_str()).is_some_and(|s|["exe","com"].iter().any(|x|s.eq_ignore_ascii_case(x))) { return Ok(None); }
    if volume.is_some_and(|id| !native::matches_volume_guid(&path,&id,cancel)) { return Ok(None); }
    let working_directory=if directory.is_empty() { WorkingDirectory::Inherited } else {
        let directory=PathBuf::from(directory); let verified=native::verified(&directory,cancel).map_err(|e|format!("Verify shortcut working directory: {e}"))?;
        if !verified.is_dir { return Ok(None); }
        WorkingDirectory::Verified {id:verified.file.id,path:directory}
    };
    Ok(Some(LaunchIdentity {merge_policy:if parsed.entry_only {MergePolicy::EntryOnly} else {MergePolicy::Verified},target:target.file.id,target_path:path,arguments:args,working_directory,show_command,hotkey}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn windows_errors_preserve_operation_and_hresult() {
        for code in [0x80040154u32,0x80010106u32] {
            let error=windows::core::Error::from_hresult(windows::core::HRESULT(code as i32));
            let diagnostic=windows_error("CoCreateInstance(ShellLink)",error);
            assert!(diagnostic.starts_with(&format!("CoCreateInstance(ShellLink) failed (HRESULT 0x{code:08X}): ")));
        }
        let error=windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32),
            "C:\\Users\\private name\\sensitive.lnk S-1-5-21-private");
        let diagnostic=windows_error("IPersistStream::Load",error);
        assert_eq!(diagnostic,"IPersistStream::Load failed (HRESULT 0x80004005): system error");
        assert!(!diagnostic.contains("private"));
    }
    #[test] fn unknown_flags_and_blocks_are_never_mergeable() {
        let mut bytes=vec![0;80];bytes[0]=76;bytes[60]=1;
        bytes[4..20].copy_from_slice(&[1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70]);
        assert_eq!(ordinary(&bytes),Some((1,0,None)));
        bytes[22]=0x20; assert_eq!(ordinary(&bytes),None);
        bytes[22]=0; bytes[76]=8; assert_eq!(ordinary(&bytes),None);
    }
    #[test] fn malformed_lengths_fail_closed() {
        let mut bytes=vec![0;80];bytes[0]=76;bytes[20]=1;bytes[76]=255;bytes[77]=255;
        bytes[4..20].copy_from_slice(&[1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70]);
        assert!(ordinary(&bytes).is_none());
        assert!(ordinary(&bytes[..10]).is_none());
    }
    #[test] fn only_exact_single_volume_property_is_understood() {
        let mut block=vec![0u8;69];
        for (at,value) in [(0,69u32),(4,0xa0000009),(8,57),(12,0x53505331),(32,29),(36,104)] {
            block[at..at+4].copy_from_slice(&value.to_le_bytes());
        }
        block[16..32].copy_from_slice(&[0xb1,0x16,0x6d,0x44,0xad,0x8d,0x70,0x48,0xa7,0x48,0x40,0x2e,0xa4,0x3d,0x78,0x8c]);
        block[41]=0x48;block[45..61].copy_from_slice(&[7;16]);
        assert_eq!(volume_property(&block),Some([7;16]));
        for at in [0,4,8,12,16,32,36,40,41,43,61,65] {
            let mut altered=block.clone();altered[at]^=1;
            assert_eq!(volume_property(&altered),None,"byte {at}");
        }
        assert_eq!(volume_property(&block[..68]),None);
        let mut bytes=vec![0;76];bytes[0]=76;bytes[60]=1;
        bytes[4..20].copy_from_slice(&[1,20,2,0,0,0,0,0,192,0,0,0,0,0,0,70]);
        bytes.extend_from_slice(&block);bytes.extend_from_slice(&[0;4]);
        assert_eq!(ordinary(&bytes),Some((1,0,Some([7;16]))));
        bytes.splice(76..76,block);assert_eq!(ordinary(&bytes),None);
    }
}
