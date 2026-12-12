//! Product intent authorization is independent of process/OS sandbox permissions.
//! There is no drive-wide fallback. Each request leases its exact captured parents.
use super::*;

// Keep the established public path; file and system commands use the same type.
pub use fm_contracts::ExecutionScope;

pub(super) struct Capture {
    pub parents: Vec<LocatedFile>,
    files: Vec<LocatedFile>,
    target: Option<LocatedFile>,
    _leases: Vec<File>,
}

fn real_path(path: &Path, recycle_leaf: bool) -> io::Result<()> {
    if !path.is_absolute()
        || path.components().any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(error("Operation paths must be absolute and cannot contain parent traversal"));
    }
    // A no-follow final handle alone does not protect against ancestor junctions.
    // Only a selected recycling leaf can be a link. All ancestors stay
    // protected and the leaf must still match its captured no-follow ID.
    for ancestor in path.ancestors().skip(usize::from(recycle_leaf)) {
        if is_surrogate_reparse(ancestor, &fs::symlink_metadata(ancestor)?) {
            return Err(error("Reparse paths and ancestors require a separate transfer policy"));
        }
    }
    Ok(())
}

impl Capture {
    fn lease(parents: Vec<LocatedFile>, files: Vec<LocatedFile>, target: Option<LocatedFile>, recycle_leaf: bool) -> io::Result<Self> {
        if parents.is_empty() || parents.len() > DIRECTORY_OPERATION_LIMIT + 1 {
            return Err(error("Captured parent budget exceeded"));
        }
        let mut unique = Vec::<LocatedFile>::new();
        let mut leases = Vec::new();
        let mut leased_paths = BTreeSet::new();
        for parent in parents {
            if unique.iter().any(|p| p == &parent) { continue; }
            real_path(&parent.path, false)?;
            if !fs::symlink_metadata(&parent.path)?.is_dir() {
                return Err(error("Captured parent is not a real directory"));
            }
            let chain: Vec<_> = parent.path.ancestors().collect();
            if chain.len() > 64 { return Err(error("Captured directory exceeds 64 ancestor levels")); }
            for path in chain.into_iter().rev() {
                let key = path_key(path);
                if leased_paths.contains(&key) { continue; }
                if leases.len() >= 8192 { return Err(error("Captured directory lease budget exceeded")); }
                // Real read access participates in NTFS sharing; access-zero metadata
                // handles alone cannot freeze rename. Deny DELETE on the full chain.
                let lease = fs::OpenOptions::new().read(true).share_mode(3)
                    .custom_flags(0x02000000 | 0x00200000).open(path)?;
                if is_surrogate_reparse(path, &lease.metadata()?) { return Err(error("Captured ancestor became a reparse point")); }
                if path == parent.path.as_path() && platform::identity(&lease)? != parent.id {
                    return Err(error("Captured parent identity changed; no operation authorized"));
                }
                leased_paths.insert(key); leases.push(lease);
            }
            platform::verify(&parent)?;
            unique.push(parent);
        }
        for file in &files { real_path(&file.path, recycle_leaf)?; platform::verify(file)?; }
        Ok(Self { parents: unique, files, target, _leases: leases })
    }
    pub fn request(request: &FileRequest) -> io::Result<Self> {
        let mut parents = vec![request.captured.target.clone()];
        for file in &request.captured.sources {
            let parent = file.path.parent().ok_or_else(|| error("Cannot mutate a volume root"))?;
            parents.push(platform::locate(parent)?);
        }
        Self::lease(parents, request.captured.sources.clone(), Some(request.captured.target.clone()),
            matches!(request.command, FileCommand::Recycle))
    }
    pub fn history(tx: &Transaction) -> io::Result<Self> {
        if tx.authority.is_empty() { return Err(error("History lacks captured parent authorization")); }
        let files = tx.inverse.iter().chain(&tx.completed).filter_map(|action| match action {
            Inverse::Remove { file, .. } | Inverse::MoveBack { file, .. }
                | Inverse::MoveBackIdentity { file, .. } | Inverse::RecycleIdentity { file, .. } => Some(file.clone()),
            Inverse::Restore(_) | Inverse::RestoreDirect { .. } => None, // Bin receipts have their own lease and identity checks.
        }).collect();
        Self::lease(tx.authority.clone(), files, None, matches!(tx.command, FileCommand::Recycle))
    }
    pub fn external(files: &[LocatedFile]) -> io::Result<Self> {
        let parents = files
            .iter()
            .map(|f| match f.path.parent() {
                Some(parent) => platform::locate(parent),
                // Allow DirectoryBackground native Shell menus (such as "New -> Folder")
                // directly on a volume root like C:\ or D:\ by leasing the root itself.
                None if fs::symlink_metadata(&f.path)?.is_dir() => Ok(f.clone()),
                None => Err(error("Cannot authorize a volume root")),
            })
            .collect::<io::Result<Vec<_>>>()?;
        Self::lease(parents, files.to_vec(), None, false)
    }
    pub fn selected(&self, file: &LocatedFile) -> bool {
        self.files.iter().any(|f| f.id == file.id && path_key(&f.path) == path_key(&file.path))
    }
    pub fn file(&self, file: &LocatedFile) -> bool {
        self.selected(file)
            || self.target.as_ref().is_some_and(|target| {
                file.path.parent().is_some_and(|p| path_key(p) == path_key(&target.path))
            })
    }
    pub fn parent(&self, parent: &LocatedFile) -> bool {
        self.parents.iter().any(|p| p.id == parent.id && path_key(&p.path) == path_key(&parent.path))
    }
    pub fn stage_parent(&self, path: &Path) -> io::Result<bool> {
        let path = fs::canonicalize(path)?;
        Ok(self.parents.iter().any(|p| fs::canonicalize(&p.path).is_ok_and(|p| path.starts_with(p))))
    }
}

impl Coordinator {
    pub fn new_for_scope(scope: ExecutionScope, journal: &Path) -> io::Result<Self> {
        match scope {
            ExecutionScope::Isolated(roots) => Self::new(roots, journal),
            ExecutionScope::UserCaptured => Self::create(Vec::new(), true, journal),
        }
    }
    pub(super) fn captured_authority(&self) -> Vec<LocatedFile> {
        self.capture.as_ref().map(|c| c.parents.clone()).unwrap_or_default()
    }
    pub(super) fn authorize(&mut self, request: &FileRequest, direction: Option<history::HistoryDirection>) -> io::Result<()> {
        self.capture = None;
        if !self.user_captured { return Ok(()); }
        self.capture = Some(match direction {
            Some(direction) => {
                let tx = match direction {
                    history::HistoryDirection::Undo => self.undo.last(),
                    history::HistoryDirection::Redo => self.redo.last(),
                }.ok_or_else(|| error("No active history transaction"))?;
                Capture::history(tx)?
            }
            None => Capture::request(request)?,
        });
        Ok(())
    }
    pub(super) fn history_read_scope(&self) -> Vec<PathBuf> {
        if self.user_captured {
            self.capture.as_ref().map(|c| c.parents.iter().map(|p| p.path.clone()).collect()).unwrap_or_default()
        } else { self.roots.clone() }
    }
    /// Available-to-caller space (including quota) is an execution constraint, not Undo bytes.
    /// Concurrent writers can consume space afterwards; write failures still keep the source.
    pub(super) fn require_space(&self, parent: &Path, bytes: u64, entries: usize) -> io::Result<()> {
        let required = bytes.checked_add((entries as u64).saturating_mul(4096))
            .and_then(|n| n.checked_add(1024 * 1024)).ok_or_else(|| error("Transfer size overflow"))?;
        #[cfg(test)]
        if let Some(available) = self.available_space { return Self::check_space(required, available); }
        let available = platform::shell_commands::features::home::capacity::read(parent)
            .map_err(|e| error(format!("Cannot verify destination disk capacity: {e:?}; source retained")))?.free_bytes;
        Self::check_space(required, available)
    }
    pub(super) fn check_space(required: u64, available: u64) -> io::Result<()> {
        if available < required {
            return Err(error(format!("Insufficient destination space: need {required} bytes, caller has {available}; no source removal")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod external_capture_tests {
    use super::*;

    #[test]
    fn external_capture_admits_volume_root_and_normal_directory() {
        let root = platform::locate(Path::new(r"C:\")).expect("locate C:\\");
        let capture = Capture::external(&[root.clone()]).expect("volume root external capture");
        assert!(capture.file(&root));
        assert!(capture.parent(&root));

        let temp = std::env::temp_dir();
        let temp_loc = platform::locate(&temp).expect("locate temp dir");
        let temp_cap = Capture::external(&[temp_loc.clone()]).expect("temp dir external capture");
        assert!(temp_cap.file(&temp_loc));

        // If Windows Cloud Files (OneDrive) exists on this host, verify non-surrogate
        // reparse directories are also admitted for native Shell context menus.
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let onedrive = PathBuf::from(profile).join("OneDrive");
            if onedrive.is_dir() {
                if let Ok(od_loc) = platform::locate(&onedrive) {
                    let od_cap = Capture::external(&[od_loc.clone()])
                        .expect("OneDrive non-surrogate reparse external capture");
                    assert!(od_cap.file(&od_loc));
                }
            }
        }
    }
}
