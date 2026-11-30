use std::{fs::OpenOptions,path::Path,io};
use std::os::windows::{fs::OpenOptionsExt,io::AsRawHandle};
use fm_contracts::{LocatedFile,FileId};
use windows::Win32::{Foundation::HANDLE,Storage::FileSystem::{GetFileInformationByHandle,BY_HANDLE_FILE_INFORMATION}};
fn open_metadata(path:&Path)->io::Result<std::fs::File>{OpenOptions::new().access_mode(0).share_mode(7).custom_flags(0x02000000|0x00200000).open(path)}
fn identity(file:&std::fs::File)->io::Result<FileId>{let mut i=BY_HANDLE_FILE_INFORMATION::default();unsafe{GetFileInformationByHandle(HANDLE(file.as_raw_handle()),&mut i)}.map_err(io::Error::other)?;Ok(FileId{volume:i.dwVolumeSerialNumber as u64,object:((i.nFileIndexHigh as u64)<<32)|i.nFileIndexLow as u64})}
fn previous_inspect(path: &Path) -> io::Result<fm_contracts::Entry> {
    let file = open_metadata(path)?;
    let metadata = file.metadata()?;
    #[cfg(windows)]
    let (is_dir, is_link) = {
        use std::os::windows::fs::MetadataExt;
        (
            metadata.file_attributes() & 0x10 != 0,
            metadata.file_attributes() & 0x400 != 0,
        )
    };
    #[cfg(not(windows))]
    let (is_dir, is_link) = (metadata.is_dir(), metadata.file_type().is_symlink());
    let time = |t: io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| t.as_millis().min(u64::MAX as u128) as u64)
    };
    #[cfg(windows)]
    let attributes = {
        use std::os::windows::fs::MetadataExt;
        Some(metadata.file_attributes())
    };
    #[cfg(not(windows))]
    let attributes = None;
    Ok(fm_contracts::Entry {
        details: fm_contracts::EntryDetails {
            verification: Default::default(),
            created_ms: time(metadata.created()),
            accessed_ms: time(metadata.accessed()),
            attributes,
        },
        file: LocatedFile {
            id: identity(&file)?,
            path: path.to_path_buf(),
        },
        name: path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned(),
        is_dir,
        is_link,
        size: metadata.len(),
        modified_ms: metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|t| t.as_millis().min(u64::MAX as u128) as u64)
            .unwrap_or(0),
    })
}

fn main(){let mut count=0;for root in std::env::args_os().skip(1){let root=std::path::PathBuf::from(root);let mut paths=vec![root.clone()];paths.extend(std::fs::read_dir(root).unwrap().take(48).map(|e|e.unwrap().path()));for path in paths{let before=previous_inspect(&path).unwrap();let after=fm_platform_windows::inspect(&path).unwrap();assert_eq!(serde_json::to_value(&before).unwrap(),serde_json::to_value(&after).unwrap(),"{}",path.display());count+=1;}}println!("{} existing fixture objects: all identity and metadata fields equivalent",count);}
