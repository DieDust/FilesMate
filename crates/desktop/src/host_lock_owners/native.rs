//! Exact file-owner requests and bounded handle scans for captured directories.
use super::{process, volume236_model as model, volume236_native};
use fm_contracts::{Cancel, LocatedFile};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    fs::OpenOptions,
    os::windows::{fs::{MetadataExt, OpenOptionsExt}, io::AsRawHandle},
    path::Path,
    time::{Duration, Instant},
};

#[repr(C)]
struct IoStatus { status: usize, information: usize }

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationFile(handle: process::Handle, status: *mut IoStatus, out: *mut c_void, len: u32, class: u32) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetDriveTypeW(path: *const u16) -> u32;
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Owner {
    pub pid: u32,
    pub created: u64,
    pub image: String,
    #[serde(default)]
    pub image_file: Option<LocatedFile>,
    pub can_end: bool,
    pub files: Vec<LocatedFile>,
    pub references: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
}

impl Owner {
    pub(super) fn key(&self) -> (u32, u64) {
        (self.pid, self.created)
    }

    pub(super) fn name(&self) -> String {
        if self.image == "Process details unavailable" {
            fm_settings::localization::tr("lock.owner.unknown_process").to_owned()
        } else {
            Path::new(&self.image).file_name().unwrap_or_default().to_string_lossy().into_owned()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub owners: Vec<Owner>,
    pub targets: Vec<LocatedFile>,
    pub scanned: usize,
    pub partial: bool,
    pub cancelled: bool,
    pub notices: Vec<String>,
    pub coverage: model::Coverage,
}

pub(super) fn check_local_drive(path: &Path) -> Result<(), String> {
    let drive = path.as_os_str().to_string_lossy();
    let wide: Vec<_> = drive[..3].encode_utf16().chain(Some(0)).collect();
    if !matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 6) {
        return Err("Unsupported or unavailable local drive; no network query was attempted".into());
    }
    Ok(())
}

fn target_error(error: std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => "Owner target changed".into(),
        std::io::ErrorKind::PermissionDenied => "Owner access denied".into(),
        _ => error.to_string(),
    }
}

fn normalized(file: &LocatedFile) -> Result<(LocatedFile, bool, bool), String> {
    let (path, root) = super::path_policy::normalize(&file.path)?;
    check_local_drive(&path)?;
    for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if std::fs::symlink_metadata(ancestor).map_err(target_error)?.file_attributes() & 0x400 != 0 {
            return Err("Reparse paths are not followed by owner queries".into());
        }
    }
    // Determine kind and validate the captured identity on the same
    // no-follow handle. The query also checks its own handle before use.
    let entry = fm_platform_windows::inspect(&path).map_err(target_error)?;
    if entry.file.id != file.id {
        return Err("Owner target changed".into());
    }
    if entry.is_link {
        return Err("Reparse paths are not followed by owner queries".into());
    }
    Ok((entry.file, root, entry.is_dir))
}

fn owners(file: &LocatedFile) -> Result<Vec<u32>, String> {
    let handle = OpenOptions::new().access_mode(0).share_mode(7).custom_flags(0x02200000)
        .open(&file.path).map_err(|error| error.to_string())?;
    if fm_platform_windows::identity(&handle).map_err(|error| error.to_string())? != file.id {
        return Err("File identity changed before owner query".into());
    }
    let mut buffer = vec![0usize; 8192];
    let mut status = IoStatus { status: 0, information: 0 };
    // FileProcessIdsUsingFileInformation. Drivers may report it as unsupported.
    let result = unsafe { NtQueryInformationFile(handle.as_raw_handle(), &mut status,
        buffer.as_mut_ptr().cast(), (buffer.len() * size_of::<usize>()) as u32, 47) };
    if result < 0 { return Err(format!("Owner query unavailable (NTSTATUS 0x{:08x})", result as u32)); }
    let count = (buffer[0] & 0xffff_ffff) as usize;
    if count >= buffer.len() || (count + 1) * size_of::<usize>() > status.information {
        return Err("Invalid owner-query response".into());
    }
    buffer[1..1 + count].iter().map(|&pid| u32::try_from(pid).map_err(|_| "Invalid owner PID".into())).collect()
}

pub(super) fn file_pids(files: &[LocatedFile]) -> Option<std::collections::BTreeSet<u32>> {
    let mut pids = std::collections::BTreeSet::new();
    for file in files {
        let (bound, false, false) = normalized(file).ok()? else { return None; };
        pids.extend(owners(&bound).ok()?.into_iter().filter(|pid| *pid != std::process::id()));
    }
    Some(pids)
}

fn inspect_process(pid: u32) -> Owner {
    let unknown = || "Process details unavailable".to_owned();
    if let Ok(handle) = process::open(pid, 0) {
        let image = process::image(handle.0, &mut vec![0; 512]).unwrap_or_else(|_| unknown());
        let mut owner = process::owner(handle.0, pid, image);
        owner.can_end = process::available(&owner);
        owner
    } else {
        Owner {
            pid,
            created: 0,
            image: unknown(),
            image_file: None,
            can_end: false,
            files: vec![],
            references: vec![],
            modules: vec![],
        }
    }
}

pub fn query(roots: &[LocatedFile], cancel: &Cancel) -> Result<Report, String> {
    if roots.is_empty() || roots.len() > 64 {
        return Err("Owner query requires 1-64 captured items".into());
    }
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut report = Report { targets: roots.to_vec(), ..Default::default() };
    for file in roots {
        if cancel.is_cancelled() {
            return Ok(Report { partial: true, cancelled: true, ..report });
        }
        let (bound, drive, folder) = normalized(file)?;
        if drive && roots.len() == 1 {
            return volume236_native::query(&bound, cancel);
        }
        if folder { folders.push(bound); } else { files.push(bound); }
    }
    if !folders.is_empty() {
        let scanned = volume236_native::query_folders(&folders, false, cancel)?;
        report.coverage = scanned.coverage;
        report.owners = scanned.owners;
        report.scanned = scanned.scanned;
        report.partial |= scanned.partial;
        report.cancelled = scanned.cancelled;
        report.notices = scanned.notices;
    }
    let mut found = std::mem::take(&mut report.owners).into_iter()
        .map(|owner| (owner.pid, owner)).collect::<BTreeMap<_, _>>();
    let mut used: usize = found.values().map(|owner| owner.image.len()
        + owner.references.iter().chain(&owner.modules).map(String::len).sum::<usize>()).sum();
    let stop_at = Instant::now() + Duration::from_secs(1);
    for file in files {
        if cancel.is_cancelled() || Instant::now() >= stop_at {
            report.partial = true;
            report.cancelled = cancel.is_cancelled();
            report.coverage.truncated |= !report.cancelled;
            break;
        }
        report.scanned += 1;
        let pids = match owners(&file) {
            Ok(pids) => pids,
            Err(error) => {
                report.partial = true;
                if report.notices.len() < 8 { report.notices.push(error); }
                continue;
            }
        };
        for pid in pids.into_iter().filter(|pid| *pid != std::process::id()) {
            if !found.contains_key(&pid) && found.len() >= 256 {
                report.partial = true;
                report.coverage.truncated = true;
                break;
            }
            let owner = found.entry(pid).or_insert_with(|| inspect_process(pid));
            if owner.created == 0 { report.partial = true; }
            let path_size = file.path.as_os_str().len();
            if owner.files.len() < model::MAX_REFERENCES_PER_OWNER && used.saturating_add(path_size) <= model::MAX_REFERENCES_BYTES {
                if !owner.files.contains(&file) {
                    used += path_size;
                    owner.files.push(file.clone());
                }
            } else {
                report.coverage.references_limited = true;
            }
        }
    }
    report.owners = found.into_values().collect();
    Ok(report)
}

pub fn capture_drive(path: &Path) -> Result<LocatedFile, String> {
    let (path, root) = super::path_policy::normalize(path)?;
    if !root { return Err("Expected an explicit local drive root".into()); }
    check_local_drive(&path)?;
    fm_platform_windows::locate(&path).map_err(target_error)
}

#[cfg(test)]
mod target_tests {
    use super::*;

    #[test]
    fn a_reused_path_or_missing_target_cannot_silently_replace_the_captured_item() {
        let dir = std::env::temp_dir().join(format!("fm-owners-id-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("確認.txt");
        std::fs::write(&path, b"original").unwrap();
        let captured = fm_platform_windows::locate(&path).unwrap();
        assert_eq!(normalized(&captured).unwrap(), (captured.clone(), false, false));
        std::fs::rename(&path, dir.join("old.txt")).unwrap();
        assert_eq!(normalized(&captured).unwrap_err(), "Owner target changed");
        std::fs::write(&path, b"replacement").unwrap();
        assert_eq!(normalized(&captured).unwrap_err(), "Owner target changed");
        assert!(file_pids(std::slice::from_ref(&captured)).is_none());
        let cancelled = Cancel::default();
        cancelled.cancel();
        assert!(query(&[captured], &cancelled).unwrap().cancelled);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
