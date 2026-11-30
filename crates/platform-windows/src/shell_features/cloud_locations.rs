//! Local sync-folder discovery, not a cloud account or transfer client.
//!
//! Call `capture_inputs` and `scan` on an owned background job, never during rendering.
//! The scan only opens candidate directory metadata; it does not enumerate children,
//! read file contents, create folders, launch providers, or persist user preferences.
//! Keep the previous snapshot while scanning and discard results if cancelled.
use fm_contracts::{Cancel, Entry, FileId, LocatedFile, path_key};
use std::{
    collections::HashSet,
    io,
    path::{Component, Path, PathBuf, Prefix},
};
use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_Profile};

pub const CANDIDATE_LIMIT: usize = 14;

/// Captured explicitly so fixtures never need to modify process environment or user folders.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub one_drive_commercial: Option<PathBuf>,
    pub one_drive_consumer: Option<PathBuf>,
    pub one_drive: Option<PathBuf>,
    pub profile: Option<PathBuf>,
    pub documents: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub id: &'static str,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    pub id: &'static str,
    pub label: String,
    pub directory: LocatedFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    InvalidLocalPath,
    NotDirectory,
    MetadataUnavailable,
}

#[derive(Clone, Debug)]
pub struct Unavailable {
    pub candidate: Candidate,
    pub reason: UnavailableReason,
    pub os_error: Option<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub roots: Vec<Root>,
    pub unavailable: Vec<Unavailable>,
    pub cancelled: bool,
}

/// KnownFolder lookup preserves redirected Documents. A failed lookup is reported,
/// not replaced with a guessed USERPROFILE/Documents path.
pub fn capture_inputs() -> (Inputs, Vec<String>) {
    let mut warnings = Vec::new();
    let mut known = |id, name| match super::known_folder(id) {
        Ok(path) => Some(path),
        Err(error) => {
            warnings.push(format!("{name}: {error}"));
            None
        }
    };
    let profile = known(&FOLDERID_Profile, "Profile location unavailable");
    let documents = known(&FOLDERID_Documents, "Documents location unavailable");
    let environment = |key| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    (
        Inputs {
            one_drive_commercial: environment("OneDriveCommercial"),
            one_drive_consumer: environment("OneDriveConsumer"),
            one_drive: environment("OneDrive"),
            profile,
            documents,
        },
        warnings,
    )
}

/// Matches the legacy automatic candidate set. These names are observations to probe,
/// not evidence that a provider is installed, connected, online, or synchronized.
pub fn candidates(inputs: &Inputs) -> Vec<Candidate> {
    let mut out = Vec::with_capacity(CANDIDATE_LIMIT);
    for (id, path) in [
        ("cloud:OneDriveCommercial", &inputs.one_drive_commercial),
        ("cloud:OneDriveConsumer", &inputs.one_drive_consumer),
        ("cloud:OneDrive", &inputs.one_drive),
    ] {
        if let Some(path) = path {
            out.push(Candidate {
                id,
                path: path.clone(),
            });
        }
    }
    if let Some(profile) = &inputs.profile {
        for (id, name) in [
            ("cloud:GoogleDrive", "Google Drive"),
            ("cloud:GoogleDriveDesktop", "Google Drive for desktop"),
            ("cloud:MyDrive", "My Drive"),
            ("cloud:Dropbox", "Dropbox"),
            ("cloud:iCloudDrive", "iCloudDrive"),
            ("cloud:iCloudDriveSpaced", "iCloud Drive"),
            ("cloud:WpsCloud", "WPS Cloud"),
            ("cloud:WpsYunPan", "WPS\u{4e91}\u{76d8}"),
            ("cloud:WpsYunDocs", "WPS\u{4e91}\u{6587}\u{6863}"),
        ] {
            out.push(Candidate {
                id,
                path: profile.join(name),
            });
        }
    }
    if let Some(documents) = &inputs.documents {
        for (id, name) in [
            ("cloud:WpsCloudDocuments", "WPS Cloud"),
            ("cloud:WpsYunDocuments", "WPS\u{4e91}\u{76d8}"),
        ] {
            out.push(Candidate {
                id,
                path: documents.join(name),
            });
        }
    }
    out
}

fn valid_local_path(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let units: Vec<_> = path.as_os_str().encode_wide().collect();
    if units.is_empty() || units.len() > 32767 || units.contains(&0) || !path.is_absolute() {
        return false;
    }
    let mut components = path.components();
    matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && components.all(|c| match c {
            Component::RootDir => true,
            Component::Normal(name) => !name
                .encode_wide()
                .any(|u| [34, 42, 58, 60, 62, 63, 124].contains(&u)),
            _ => false,
        })
        && units.iter().all(|u| *u >= 32)
}

pub fn scan(inputs: &Inputs, cancel: &Cancel) -> Snapshot {
    scan_with(inputs, cancel, crate::inspect)
}

fn scan_with(
    inputs: &Inputs,
    cancel: &Cancel,
    mut inspect: impl FnMut(&Path) -> io::Result<Entry>,
) -> Snapshot {
    let mut result = Snapshot::default();
    let mut paths = HashSet::new();
    let mut identities = HashSet::<FileId>::new();
    for candidate in candidates(inputs) {
        if cancel.is_cancelled() {
            result.cancelled = true;
            break;
        }
        if !valid_local_path(&candidate.path) {
            result.unavailable.push(Unavailable {
                candidate,
                reason: UnavailableReason::InvalidLocalPath,
                os_error: None,
            });
            continue;
        }
        if !paths.insert(path_key(&candidate.path)) {
            continue;
        }
        let observation = inspect(&candidate.path);
        if cancel.is_cancelled() {
            result.cancelled = true;
            break;
        }
        match observation {
            Ok(entry) if entry.is_dir => {
                if identities.insert(entry.file.id) {
                    let label = candidate
                        .path
                        .file_name()
                        .unwrap_or(candidate.path.as_os_str())
                        .to_string_lossy()
                        .into_owned();
                    result.roots.push(Root {
                        id: candidate.id,
                        label,
                        directory: entry.file,
                    });
                }
            }
            Ok(_) => result.unavailable.push(Unavailable {
                candidate,
                reason: UnavailableReason::NotDirectory,
                os_error: None,
            }),
            Err(error) => result.unavailable.push(Unavailable {
                candidate,
                reason: UnavailableReason::MetadataUnavailable,
                os_error: error.raw_os_error(),
            }),
        }
    }
    if result.cancelled {
        result.roots.clear();
    }
    result
}

/// Activation must retain the displayed identity, then use the existing navigation
/// request's own identity verification. Never silently open a replacement at this path.
/// User-selected local directories share the same path rules as discovered roots.
pub fn capture_local_directory(path: &Path) -> Result<LocatedFile, String> {
    if !valid_local_path(path) { return Err("请选择本机上的绝对目录路径".into()); }
    let entry=crate::inspect(path).map_err(|error|format!("目录不可用：{error}"))?;
    if !entry.is_dir { return Err("所选路径不是目录".into()); }
    Ok(entry.file)
}
pub fn verify_root(root: &Root) -> Result<LocatedFile, String> {
    if !valid_local_path(&root.directory.path) {
        return Err("Cloud folder path is not a supported local absolute path".into());
    }
    let current = super::home::capture_directory(&root.directory.path)?;
    if current.id != root.directory.id {
        return Err("Cloud folder identity changed; refresh the location list".into());
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(a: &str, b: &str) -> Inputs {
        Inputs {
            one_drive_commercial: Some(a.into()),
            one_drive: Some(b.into()),
            ..Default::default()
        }
    }
    fn entry(path: &Path, object: u64) -> Entry {
        Entry {
            file: LocatedFile {
                id: FileId { volume: 7, object },
                path: path.into(),
            },
            name: "fixture".into(),
            is_dir: true,
            is_link: false,
            size: 0,
            modified_ms: 0,
            details: Default::default(),
        }
    }
    #[test]
    fn automatic_candidates_are_bounded_and_use_redirected_documents() {
        let inputs = Inputs {
            one_drive_commercial: Some(r"C:\business".into()),
            one_drive_consumer: Some(r"C:\personal".into()),
            one_drive: Some(r"C:\alias".into()),
            profile: Some(r"C:\profile".into()),
            documents: Some(r"D:\redirected-docs".into()),
        };
        let found = candidates(&inputs);
        assert_eq!(found.len(), CANDIDATE_LIMIT);
        assert_eq!(
            found.iter().map(|x| x.id).collect::<HashSet<_>>().len(),
            found.len()
        );
        assert!(found.iter().any(|x| x.id == "cloud:WpsYunDocuments"
            && x.path == PathBuf::from("D:\\redirected-docs\\WPS\u{4e91}\u{76d8}")));
        assert!(candidates(&Inputs::default()).is_empty());
    }
    #[test]
    fn path_aliases_probe_once_and_identity_aliases_produce_one_root() {
        let mut probes = 0;
        let same_path = scan_with(&inputs(r"C:\sync", "c:/sync/"), &Cancel::default(), |p| {
            probes += 1;
            Ok(entry(p, 1))
        });
        assert_eq!(probes, 1);
        assert_eq!(same_path.roots.len(), 1);
        let aliases = scan_with(&inputs(r"C:\sync", r"D:\alias"), &Cancel::default(), |p| {
            Ok(entry(p, 1))
        });
        assert_eq!(aliases.roots.len(), 1);
        assert_eq!(aliases.roots[0].id, "cloud:OneDriveCommercial");
    }
    #[test]
    fn missing_file_and_access_failure_are_not_fake_available_entries() {
        let found = scan_with(
            &inputs(r"C:\plain-file", r"C:\denied"),
            &Cancel::default(),
            |p| {
                if p == Path::new(r"C:\plain-file") {
                    let mut e = entry(p, 1);
                    e.is_dir = false;
                    Ok(e)
                } else {
                    Err(io::Error::from_raw_os_error(5))
                }
            },
        );
        assert!(found.roots.is_empty());
        assert_eq!(found.unavailable[0].reason, UnavailableReason::NotDirectory);
        assert_eq!(
            found.unavailable[1].reason,
            UnavailableReason::MetadataUnavailable
        );
        assert_eq!(found.unavailable[1].os_error, Some(5));
    }
    #[test]
    fn network_device_relative_and_parent_paths_are_not_probed() {
        for path in [
            r"\\server\share\sync",
            r"\\?\UNC\server\share",
            r"\\.\C:\sync",
            r"C:relative",
            r"C:\sync\..\other",
            r"C:\sync:stream",
            r"C:\wild*",
            "C:\\nul\0",
        ] {
            let found = scan_with(
                &Inputs {
                    one_drive: Some(path.into()),
                    ..Default::default()
                },
                &Cancel::default(),
                |_| panic!("Invalid candidate must not reach filesystem"),
            );
            assert!(found.roots.is_empty());
            assert_eq!(
                found.unavailable[0].reason,
                UnavailableReason::InvalidLocalPath
            );
        }
        assert!(valid_local_path(Path::new(r"\\?\C:\sync")));
    }
    #[test]
    fn cancellation_drops_partial_roots_and_stops_probing() {
        let cancel = Cancel::default();
        let mut probes = 0;
        let result = scan_with(&inputs(r"C:\first", r"C:\second"), &cancel, |p| {
            probes += 1;
            cancel.cancel();
            Ok(entry(p, 1))
        });
        assert_eq!(probes, 1);
        assert!(result.cancelled && result.roots.is_empty());
        let result = scan_with(&inputs(r"C:\first", r"C:\second"), &cancel, |_| {
            panic!("Cancelled scan must not probe")
        });
        assert!(result.cancelled);
    }
    #[test]
    fn real_local_root_can_navigate_but_replaced_identity_is_rejected() {
        use fm_contracts::{
            CommandOrigin, SYSTEM_COMMAND_SCHEMA, SystemCommand, SystemOutcome, SystemRequest,
        };
        let base = std::env::temp_dir().canonicalize().unwrap();
        let owned = base.join(format!(
            "fm-cloud-discovery-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&owned).unwrap();
        let path = owned.join("sync");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("retained.txt"), b"owned fixture content").unwrap();
        let inputs = Inputs {
            one_drive: Some(path.clone()),
            ..Default::default()
        };
        let found = scan(&inputs, &Cancel::default());
        assert_eq!(found.roots.len(), 1);
        let missing = scan(
            &Inputs {
                one_drive: Some(owned.join("missing")),
                ..Default::default()
            },
            &Cancel::default(),
        );
        assert!(missing.roots.is_empty());
        assert_eq!(
            missing.unavailable[0].reason,
            UnavailableReason::MetadataUnavailable
        );
        let captured = verify_root(&found.roots[0]).unwrap();
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: 1,
            origin: CommandOrigin::Sidebar,
            session: 9,
            command: SystemCommand::Open,
            files: vec![captured.clone()],
        };
        let execute = || crate::shell_commands::execute(0, &request, &[], &Cancel::default());
        assert!(matches!(execute(), SystemOutcome::Navigate(file) if file == captured));
        let retained = owned.join("retained-original");
        assert!(
            path.starts_with(&owned)
                && retained.starts_with(&owned)
                && owned.parent() == Some(base.as_path())
        );
        std::fs::rename(&path, &retained).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(verify_root(&found.roots[0]).is_err());
        assert!(matches!(execute(), SystemOutcome::Failed(_)));
        assert_eq!(
            std::fs::read(retained.join("retained.txt")).unwrap(),
            b"owned fixture content"
        );
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        // Retain the uniquely owned fixture; no user/cloud configuration was opened.
    }
}
