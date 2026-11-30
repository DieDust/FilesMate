//! Stable installed/portable/explicit profile routing. Resolution never creates a directory.
use std::{
    fs,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use std::collections::HashSet;
use sha2::{Digest, Sha256};

pub const PORTABLE_MARKER: &str = ".filesmate-portable";
const MARKER_CONTENT: &str = "FilesMate portable v1";
/// Owner record written beside the host by the test-channel installer.
pub const TEST_INSTALL_OWNER_FILE: &str = ".filesmate-test-beta-owner.json";
const TEST_PROFILE_OWNER_FILE: &str = ".filesmate-test-profile-owner.json";
const TEST_INSTALL_OWNER_SCHEMA: u64 = 2;
const TEST_PROFILE_OWNER_SCHEMA: u64 = 1;
const MAX_TEST_INSTALL_OWNER_BYTES: u64 = 256 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestedMode {
    Auto,
    Installed,
    Portable,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Installed,
    TestInstalled,
    Portable,
    Explicit,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub mode: RequestedMode,
    pub data_override: Option<PathBuf>,
    pub settings_override: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
}
#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: Mode,
    pub data_directory: PathBuf,
    pub settings_directory: PathBuf,
    pub legacy_candidates: Vec<PathBuf>,
    test_install_owner: Option<TestInstallOwner>,
}
#[derive(Clone, Debug)]
struct TestInstallOwner {
    product_id: String,
    version: String,
    install_root: PathBuf,
    profile_root: PathBuf,
    manifest_sha256: String,
}
fn absolute(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("Profile paths must be absolute and contain no parent traversal".into());
    }
    Ok(())
}
fn reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
fn check_existing_ancestors(path: &Path) -> Result<(), String> {
    absolute(path)?;
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if reparse(&metadata) => {
                return Err("Profile path contains a link/reparse point".into());
            }
            Ok(metadata) if ancestor != path && !metadata.is_dir() => {
                return Err("Profile ancestor is not a directory".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}
fn path_key(path: &Path) -> String {
    let mut value = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    while value.len() > 3 && value.ends_with('\\') {
        value.pop();
    }
    value
}
fn same_path(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}
fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = path_key(left);
    let right = path_key(right);
    left == right
        || left.starts_with(&(right.clone() + "\\"))
        || right.starts_with(&(left + "\\"))
}
fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}
fn portable_marker_present(program: &Path) -> Result<bool, String> {
    let marker = program.join(PORTABLE_MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(metadata) => {
            if !metadata.is_file() || reparse(&metadata) || metadata.len() > 64 {
                return Err("Portable marker is not a valid owned marker file".into());
            }
            let bytes = crate::read(&marker)?;
            if std::str::from_utf8(&bytes)
                .map_err(|error| error.to_string())?
                .trim()
                != MARKER_CONTENT
            {
                return Err("Portable marker has an unsupported version".into());
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}
fn test_install_owner(
    executable: &Path,
    program: &Path,
    local_app_data: Option<&Path>,
) -> Result<Option<TestInstallOwner>, String> {
    let marker = program.join(TEST_INSTALL_OWNER_FILE);
    let metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() || reparse(&metadata) || metadata.len() > MAX_TEST_INSTALL_OWNER_BYTES {
        return Err("Test installation owner record is not a valid owned file".into());
    }
    let value: serde_json::Value = serde_json::from_slice(&crate::read(&marker)?)
        .map_err(|error| format!("Test installation owner record is invalid JSON: {error}"))?;
    if value.get("schema").and_then(serde_json::Value::as_u64)
        != Some(TEST_INSTALL_OWNER_SCHEMA)
    {
        return Err("Test installation owner record has an unsupported schema".into());
    }
    let canonical_program = fs::canonicalize(program).map_err(|error| error.to_string())?;
    if !canonical_program.is_dir() {
        return Err("Test installation root is not a directory".into());
    }
    let product_id = value
        .get("product_id")
        .and_then(serde_json::Value::as_str)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 128
                && value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
                })
        })
        .ok_or("Test installation owner record has an invalid product_id")?
        .to_owned();
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 64)
        .ok_or("Test installation owner record has an invalid version")?
        .to_owned();
    let install_root = value
        .get("install_root")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .ok_or("Test installation owner record is missing install_root")?;
    absolute(&install_root)?;
    let canonical_marker_root = fs::canonicalize(&install_root)
        .map_err(|error| format!("Test installation install_root cannot be resolved: {error}"))?;
    if !same_path(&canonical_marker_root, &canonical_program) {
        return Err("Test installation install_root does not match the executable directory".into());
    }
    let local_app_data = local_app_data
        .ok_or("LOCALAPPDATA is unavailable; test profile routing cannot continue")?;
    absolute(local_app_data)?;
    // Keep the startup repair test channel separate from an existing beta install.
    let profile_folder = if product_id == "FilesMate.TestBeta.StartupP0" {
        "FilesMate-Test-Beta-StartupP0"
    } else {
        "FilesMate-Test-Beta"
    };
    let expected_profile_root = local_app_data
        .join(profile_folder)
        .join("Profile");
    let profile_root = value
        .get("profile_root")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from)
        .ok_or("Test installation owner record is missing profile_root")?;
    absolute(&profile_root)?;
    if !same_path(&profile_root, &expected_profile_root) {
        return Err("Test installation profile_root is not the isolated FilesMate-Test-Beta profile".into());
    }
    if paths_overlap(&profile_root, &canonical_program) {
        return Err("Test installation profile_root overlaps install_root".into());
    }
    check_existing_ancestors(&profile_root)?;
    let manifest_sha256 = value
        .get("manifest_sha256")
        .and_then(serde_json::Value::as_str)
        .filter(|value| valid_sha256(value))
        .ok_or("Test installation owner record has an invalid manifest_sha256")?
        .to_owned();
    let files = value
        .get("files")
        .and_then(serde_json::Value::as_array)
        .filter(|files| !files.is_empty() && files.len() <= 512)
        .ok_or("Test installation owner record has an invalid files list")?;
    let canonical_executable = fs::canonicalize(executable)
        .map_err(|error| format!("Test installation executable cannot be resolved: {error}"))?;
    let executable_relative = canonical_executable
        .strip_prefix(&canonical_program)
        .map_err(|_| "Executable is outside the declared test installation root")?;
    let mut seen_paths = HashSet::new();
    let mut listed_executable = false;
    for entry in files {
        let relative = entry
            .get("path")
            .and_then(serde_json::Value::as_str)
            .filter(|path| !path.is_empty() && path.len() <= 4096)
            .map(PathBuf::from)
            .ok_or("Test installation owner record has an invalid file path")?;
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, Component::Normal(_)))
        {
            return Err("Test installation file paths must be relative and traversal-free".into());
        }
        let key = path_key(&relative);
        if !seen_paths.insert(key.clone()) {
            return Err("Test installation owner record contains duplicate file paths".into());
        }
        let hash = entry
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .filter(|hash| valid_sha256(hash))
            .ok_or("Test installation owner record has an invalid file sha256")?;
        if key == path_key(executable_relative) {
            listed_executable = true;
            let actual_hash = sha256_file(&canonical_executable)?;
            if !actual_hash.eq_ignore_ascii_case(hash) {
                return Err("Test installation host hash does not match its owner record".into());
            }
        }
    }
    if !listed_executable {
        return Err("Test installation owner record does not list the running executable".into());
    }
    Ok(Some(TestInstallOwner {
        product_id,
        version,
        install_root: canonical_program,
        profile_root,
        manifest_sha256,
    }))
}
pub fn resolve(executable: &Path, request: &Request) -> Result<Plan, String> {
    absolute(executable)?;
    let program = executable.parent().ok_or("Executable has no parent")?;
    #[cfg(filesmate_private61)]
    {
        let marker = program.join(".filesmate-private61");
        check_existing_ancestors(&marker)?;
        let owns_private_root = fs::metadata(&marker).is_ok_and(|meta| meta.is_file() && meta.len() == 20)
            && fs::read(&marker).is_ok_and(|bytes| bytes == b"FilesMate Private 61");
        if !owns_private_root || !portable_marker_present(program)?
            || request.mode == RequestedMode::Installed || request.data_override.is_some()
            || request.settings_override.is_some() || program.join(TEST_INSTALL_OWNER_FILE).exists()
        {
            return Err("This private build requires its own intact portable folder.".into());
        }
        check_existing_ancestors(&program.join("FilesMateData").join("settings-v1"))?;
    }
    let (mode, data_directory, test_install_owner) = if let Some(directory) = &request.data_override {
        if request.mode != RequestedMode::Auto {
            return Err("Explicit data root conflicts with installed/portable mode".into());
        }
        absolute(directory)?;
        (Mode::Explicit, directory.clone(), None)
    } else {
        let (test_install_owner, portable) = match request.mode {
            RequestedMode::Portable => (None, true),
            RequestedMode::Installed => (
                test_install_owner(executable, program, request.local_app_data.as_deref())?,
                false,
            ),
            RequestedMode::Auto => {
                let test_install_owner = test_install_owner(
                    executable,
                    program,
                    request.local_app_data.as_deref(),
                )?;
                let portable = portable_marker_present(program)?;
                if test_install_owner.is_some() && portable {
                    return Err("Conflicting portable and test installation markers".into());
                }
                (test_install_owner, portable)
            }
        };
        if let Some(owner) = test_install_owner {
            (
                Mode::TestInstalled,
                owner.profile_root.join("data"),
                Some(owner),
            )
        } else if portable {
            (Mode::Portable, program.join("FilesMateData"), None)
        } else {
            let local = request
                .local_app_data
                .as_ref()
                .ok_or("LOCALAPPDATA is unavailable; no implicit profile fallback")?;
            absolute(local)?;
            (
                Mode::Installed,
                local
                    .join("FilesMate")
                    .join("profiles")
                    .join("native-default"),
                None,
            )
        }
    };
    let settings_directory = request
        .settings_override
        .clone()
        .unwrap_or_else(|| {
            test_install_owner
                .as_ref()
                .map(|owner| owner.profile_root.join("settings-v1"))
                .unwrap_or_else(|| data_directory.join("settings-v1"))
        });
    absolute(&settings_directory)?;
    // Explicit QA routing must not bypass old-data protection if an operator
    // accidentally points it at an existing legacy profile.
    let mut legacy_candidates = vec![data_directory.clone(), settings_directory.clone()];
    if let Some(owner) = &test_install_owner {
        legacy_candidates.push(owner.profile_root.clone());
    }
    if mode != Mode::Explicit {
        // A portable profile belongs to the executable directory. Global legacy
        // data is unrelated; local legacy data must still be protected below.
        if mode == Mode::Installed {
            if let Some(local) = &request.local_app_data {
                legacy_candidates.push(local.join("FilesMate"));
            }
        }
        legacy_candidates.push(program.join("Data"));
        legacy_candidates.push(program.join("preview-data"));
    }
    Ok(Plan {
        mode,
        data_directory,
        settings_directory,
        legacy_candidates,
        test_install_owner,
    })
}

const LEGACY_FILES: &[&str] = &[
    "appearance.json",
    "explorer.json",
    "favorites.json",
    "pinned-locations.json",
    "window-session.json",
    "metadata.db",
    "metadata.db-wal",
    "metadata.db-shm",
    "shortcuts.json",
    "search-index.json",
    "folder-customizations.json",
    "file-shelf.json",
    "settings.json",
    "settings-v1/settings.json",
    "sessions-v1",
    "settings-v1/sessions-v1",
    "undo-backups",
];

#[cfg(test)]
thread_local! {
    static AFTER_MISSING_SETTINGS: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}
#[cfg(test)]
fn after_missing_settings() {
    let action = AFTER_MISSING_SETTINGS.with(|slot| slot.borrow_mut().take());
    if let Some(action) = action { action(); }
}
#[cfg(test)]
#[path = "profile_admission_race_tests.rs"]
mod admission_race_tests;

impl Plan {
    /// Validate settings/session closure for an explicitly prepared generation.
    /// Does not admit the profile or publish its readiness report.
    pub fn validate_prepared_settings(&self) -> Result<crate::Snapshot, String> {
        check_existing_ancestors(&self.settings_directory)?;
        let settings = self.settings_directory.join("settings.json");
        check_existing_ancestors(&settings)?;
        // A Python JSON rehearsal is not proof of the native serde/validation contract.
        // Validate prepared output before lifecycle/Store can create any active state.
        let snapshot: crate::Snapshot =
            serde_json::from_value(crate::json(&crate::read(&settings)?)?).map_err(
                |error| format!("Prepared native settings type validation failed: {error}"),
            )?;
        if !(1..=crate::SCHEMA).contains(&snapshot.schema) {
            return Err("Prepared native settings schema is unsupported".into());
        }
        snapshot.preferences.validate()?;
        // A JSON-valid prepared profile can still reference absent or
        // semantically invalid view snapshots. Check every native reference
        // before Store/lifecycle can create locks or write active state.
        // This repository is read-only and never follows paths in ViewMemory.
        let sessions = crate::SessionRepository::new(&self.settings_directory, false);
        let mut references = snapshot.preferences.navigation.referenced_views();
        references.extend(snapshot.preferences.search_navigation.referenced_views());
        for key in references {
            sessions.load(&crate::ViewReference {
                key: Some(key.clone()),
                notice: None,
            }).map_err(|error| format!(
                "Prepared native session {key} is unavailable or invalid: {error}"
            ))?;
        }
        Ok(snapshot)
    }
    /// Read-only startup admission. Never initialize a fresh writable profile over
    /// detected old data, and never import directly from the legacy live location.
    pub fn admit_startup(&self, direct_legacy: Option<&Path>) -> Result<(), String> {
        self.admit_startup_once(direct_legacy, true)
    }
    fn admit_startup_once(&self, direct_legacy: Option<&Path>, allow_native_recheck: bool) -> Result<(), String> {
        if direct_legacy.is_some() {
            return Err(
                "Direct legacy import is disabled; prepare and review a verified cold-copy migration first".into(),
            );
        }
        check_existing_ancestors(&self.data_directory)?;
        check_existing_ancestors(&self.settings_directory)?;
        let settings = self.settings_directory.join("settings.json");
        check_existing_ancestors(&settings)?;
        let report = self.data_directory.join("migration-report.json");
        let mut prepared = false;
        match fs::symlink_metadata(&report) {
            Ok(metadata) => {
                if reparse(&metadata) || !metadata.is_file() || metadata.len() > crate::LIMIT {
                    return Err("Invalid migration admission report".into());
                }
                let bytes = crate::read(&report)?;
                let report: serde_json::Value =
                    serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
                if report["schemaVersion"] != 1
                    || report["readyForNativeValidation"].as_bool() != Some(true)
                {
                    return Err(
                        "Prepared profile needs migration review; existing legacy data remains untouched".into(),
                    );
                }
                prepared = true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if settings.exists() {
            if !settings.is_file() {
                return Err("Native settings path is not a file".into());
            }
            if prepared {
                self.validate_prepared_settings()?;
            }
            return Ok(());
        }
        #[cfg(test)]
        after_missing_settings();
        if prepared {
            return Err(
                "Prepared profile is missing native settings; defaults were not created".into(),
            );
        }
        let mut concurrent_native = None;
        for candidate in &self.legacy_candidates {
            for relative in LEGACY_FILES {
                match fs::symlink_metadata(candidate.join(relative)) {
                    Ok(_) => {
                        let detected = candidate.join(relative);
                        // Defer only this plan's native evidence. Keep scanning so
                        // a genuine old-format marker anywhere still rejects admission.
                        if allow_native_recheck && (detected == settings
                            || detected == self.settings_directory.join("sessions-v1"))
                        {
                            check_existing_ancestors(&detected)?;
                            concurrent_native = Some(candidate.clone());
                            continue;
                        }
                        return Err(format!(
                            "Legacy profile detected at {}; use an explicit verified cold-copy migration",
                            candidate.display()
                        ));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.to_string()),
                }
            }
        }
        if let Some(candidate) = concurrent_native {
            if !settings.exists() {
                return Err(format!("Legacy profile detected at {}; native settings are absent", candidate.display()));
            }
            check_existing_ancestors(&settings)?;
            let snapshot: crate::Snapshot = serde_json::from_value(
                crate::json(&crate::read(&settings)?)?
            ).map_err(|error| error.to_string())?;
            if snapshot.schema != crate::SCHEMA {
                return Err("Concurrent native settings schema is unsupported".into());
            }
            snapshot.preferences.validate()?;
            // Re-read report/paths through the ordinary prepared validation.
            // This second pass cannot retry. Admission itself writes nothing.
            return self.admit_startup_once(None, false);
        }
        Ok(())
    }

    /// Binds the beta profile to one install root. Updates in the same install
    /// directory keep the profile; a second directory cannot claim it.
    pub fn bind_test_install_owner(&self) -> Result<(), String> {
        self.test_profile_owner(true)
    }
    /// The secondary must pass the same ownership gate without creating a binding.
    pub fn check_test_install_owner(&self) -> Result<(), String> {
        self.test_profile_owner(false)
    }
    fn test_profile_owner(&self, bind: bool) -> Result<(), String> {
        let Some(owner) = &self.test_install_owner else {
            return Ok(());
        };
        let root = &owner.profile_root;
        let owner_file = root.join(TEST_PROFILE_OWNER_FILE);
        check_existing_ancestors(root)?;
        let root_existed = root.exists();
        if bind { fs::create_dir_all(root).map_err(|error| error.to_string())?; }
        check_existing_ancestors(root)?;
        check_existing_ancestors(&owner_file)?;

        let verify_existing = || -> Result<(), String> {
            let metadata = fs::symlink_metadata(&owner_file).map_err(|error| error.to_string())?;
            if !metadata.is_file() || reparse(&metadata) || metadata.len() > 16 * 1024 {
                return Err("Test profile owner record is not a valid owned file".into());
            }
            let value: serde_json::Value = serde_json::from_slice(&crate::read(&owner_file)?)
                .map_err(|error| format!("Test profile owner record is invalid: {error}"))?;
            let stored_install = value
                .get("install_root")
                .and_then(serde_json::Value::as_str)
                .map(PathBuf::from)
                .ok_or("Test profile owner record is missing install_root")?;
            if value.get("schema").and_then(serde_json::Value::as_u64)
                != Some(TEST_PROFILE_OWNER_SCHEMA)
                || value.get("product_id").and_then(serde_json::Value::as_str)
                    != Some(owner.product_id.as_str())
                || !same_path(&stored_install, &owner.install_root)
            {
                return Err(
                    "Test profile is already owned by another install; refusing profile sharing".into(),
                );
            }
            Ok(())
        };

        match fs::symlink_metadata(&owner_file) {
            Ok(_) => return verify_existing(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if root_existed && fs::read_dir(root).map_err(|error| error.to_string())?.next().is_some() {
            return Err(
                "Test profile contains unowned files; refusing to adopt or migrate it".into(),
            );
        }
        if !bind { return Ok(()); }
        let binding = serde_json::json!({
            "schema": TEST_PROFILE_OWNER_SCHEMA,
            "product_id": owner.product_id,
            "version": owner.version,
            "install_root": owner.install_root,
            "manifest_sha256": owner.manifest_sha256,
        });
        let bytes = serde_json::to_vec(&binding).map_err(|error| error.to_string())?;
        let mut file = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&owner_file)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return verify_existing();
            }
            Err(error) => return Err(error.to_string()),
        };
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(local: PathBuf) -> Request {
        Request {
            mode: RequestedMode::Auto,
            data_override: None,
            settings_override: None,
            local_app_data: Some(local),
        }
    }
    #[test]
    fn single_instance_owner_admission_is_read_only() {
        let root=std::env::var_os("FM_REPEAT_TEST_ROOT").map(PathBuf::from)
            .map(|base|base.join(format!("owner-gate-{}",std::process::id())))
            .unwrap_or_else(||unique_fixture("repeat-launch-owner-admission"));
        let local=root.join("local");let program=root.join("program");
        let executable=install_test_owner(&program,&local,"0.1.0");
        let plan=resolve(&executable,&request(local.clone())).unwrap();
        plan.check_test_install_owner().unwrap();
        assert!(!local.join("FilesMate-Test-Beta/Profile").exists());
        plan.bind_test_install_owner().unwrap();
        let owner=local.join("FilesMate-Test-Beta/Profile").join(TEST_PROFILE_OWNER_FILE);
        let mut value:serde_json::Value=serde_json::from_slice(&fs::read(&owner).unwrap()).unwrap();
        value["install_root"]=serde_json::json!(root.join("unrelated-install"));
        let bytes=serde_json::to_vec(&value).unwrap();fs::write(&owner,&bytes).unwrap();
        assert!(plan.check_test_install_owner().is_err());
        assert_eq!(fs::read(owner).unwrap(),bytes);
    }
    #[test]
    fn fixture_installed_profile_is_independent_of_executable_version_directory() {
        let root = std::env::temp_dir().join("fm-path-policy-synthetic");
        let request = request(root.join("local"));
        let first = resolve(&root.join("program-v1/App.exe"), &request).unwrap();
        let second = resolve(&root.join("program-v2/App.exe"), &request).unwrap();
        assert_eq!(first.data_directory, second.data_directory);
        assert_eq!(first.mode, Mode::Installed);
        assert!(!first.data_directory.exists());
    }
    #[test]
    fn fixture_explicit_roots_keep_test_profiles_and_portable_cannot_silently_fallback() {
        let root = std::env::temp_dir().join("fm-path-policy-synthetic");
        let mut request = request(root.join("local"));
        request.data_override = Some(root.join("private"));
        assert_eq!(
            resolve(&root.join("app/App.exe"), &request).unwrap().mode,
            Mode::Explicit
        );
        request.mode = RequestedMode::Portable;
        assert!(resolve(&root.join("app/App.exe"), &request).is_err());
        request.data_override = None;
        let portable = resolve(&root.join("app/App.exe"), &request).unwrap();
        assert_eq!(portable.data_directory, root.join("app/FilesMateData"));
        request.mode = RequestedMode::Installed;
        request.local_app_data = None;
        assert!(resolve(&root.join("app/App.exe"), &request).is_err());
    }
    #[test]
    fn fixture_startup_rejects_unreviewed_invalid_and_missing_prepared_output_without_writes() {
        let root = std::env::temp_dir().join(format!(
            "fm-profile-admission-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data = root.join("prepared");
        let settings = data.join("settings-v1");
        fs::create_dir_all(&settings).unwrap();
        let mut request = request(root.join("local"));
        request.data_override = Some(data.clone());
        let plan = resolve(&root.join("program/App.exe"), &request).unwrap();
        let path = settings.join("settings.json");
        let valid = br#"{"schema":13,"revision":1,"preferences":{"font":"Fixture Font"}}"#;
        fs::write(&path, valid).unwrap();
        let report = data.join("migration-report.json");
        fs::write(
            &report,
            br#"{"schemaVersion":1,"readyForNativeValidation":false}"#,
        )
        .unwrap();
        assert!(plan.admit_startup(None).is_err());
        assert_eq!(fs::read(&path).unwrap(), valid);
        fs::write(
            &report,
            br#"{"schemaVersion":1,"readyForNativeValidation":true}"#,
        )
        .unwrap();
        assert!(plan.admit_startup(None).is_ok());
        assert!(!settings.join("owner.lock").exists());
        fs::write(
            &path,
            br#"{"schema":13,"revision":1,"preferences":{"name_size":200}}"#,
        )
        .unwrap();
        let invalid = fs::read(&path).unwrap();
        assert!(plan.admit_startup(None).is_err());
        assert_eq!(fs::read(&path).unwrap(), invalid);
        fs::rename(&path, settings.join("invalid-original.json")).unwrap();
        assert!(plan.admit_startup(None).is_err());
        assert!(!path.exists());
        assert!(!settings.join("owner.lock").exists());
    }
    #[test]
    fn fixture_legacy_detection_never_initializes_defaults_or_imports_live() {
        let root = std::env::temp_dir().join(format!(
            "fm-profile-legacy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("appearance.json"), br#"{"theme":"Dark"}"#).unwrap();
        let mut request = request(root.join("local"));
        request.data_override = Some(root.clone());
        let plan = resolve(&root.join("program/App.exe"), &request).unwrap();
        assert!(plan.admit_startup(None).is_err());
        assert!(!root.join("settings-v1").exists());
        assert!(plan.admit_startup(Some(&root)).is_err());
        assert_eq!(
            fs::read(root.join("appearance.json")).unwrap(),
            br#"{"theme":"Dark"}"#
        );
    }

    fn unique_fixture(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "fm-profile-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn fixture_portable_ignores_global_legacy_but_preserves_local_legacy_guard() {
        let root = unique_fixture("portable-legacy-isolation");
        let local = root.join("local");
        let legacy = local.join("FilesMate");
        let program = root.join("portable");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(&program).unwrap();
        let old_bytes = br#"{"theme":"Dark","preserve":true}"#;
        fs::write(legacy.join("appearance.json"), old_bytes).unwrap();
        fs::write(program.join(PORTABLE_MARKER), MARKER_CONTENT).unwrap();
        for mode in [RequestedMode::Auto, RequestedMode::Portable] {
            let mut req = request(local.clone());
            req.mode = mode;
            let plan = resolve(&program.join("filesmate_rust.exe"), &req).unwrap();
            assert_eq!(plan.mode, Mode::Portable);
            assert!(!plan.legacy_candidates.contains(&legacy));
            assert!(plan.admit_startup(None).is_ok());
            assert!(!plan.data_directory.exists());
            // Even without LOCALAPPDATA portable mode has no global dependency.
            req.local_app_data = None;
            assert!(resolve(&program.join("filesmate_rust.exe"), &req)
                .unwrap().admit_startup(None).is_ok());
        }
        assert_eq!(fs::read(legacy.join("appearance.json")).unwrap(), old_bytes);
        for relative in ["FilesMateData", "Data", "preview-data"] {
            let candidate = program.join(relative);
            fs::create_dir_all(&candidate).unwrap();
            fs::write(candidate.join("appearance.json"), old_bytes).unwrap();
            let plan = resolve(&program.join("filesmate_rust.exe"), &request(local.clone())).unwrap();
            assert!(plan.admit_startup(None).is_err());
            assert_eq!(fs::read(candidate.join("appearance.json")).unwrap(), old_bytes);
            // Only remove the fixture created by this test so each guard is exercised.
            fs::remove_file(candidate.join("appearance.json")).unwrap();
        }
    }

    #[test]
    fn fixture_startup_p0_install_has_separate_profile_and_validates_binding() {
        let root = unique_fixture("startup-p0-isolation");
        let local = root.join("local");
        let program = root.join("repair-install");
        let executable = install_test_owner(&program, &local, "0.1.0-startup-p0");
        let marker = program.join(TEST_INSTALL_OWNER_FILE);
        let mut owner: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        owner["product_id"] = serde_json::json!("FilesMate.TestBeta.StartupP0");
        // A repair-channel marker cannot claim the existing beta profile.
        fs::write(&marker, serde_json::to_vec(&owner).unwrap()).unwrap();
        assert!(resolve(&executable, &request(local.clone())).is_err());
        let repair_profile = local.join("FilesMate-Test-Beta-StartupP0/Profile");
        owner["profile_root"] = serde_json::json!(repair_profile);
        fs::write(&marker, serde_json::to_vec(&owner).unwrap()).unwrap();
        let original = local.join("FilesMate-Test-Beta/Profile");
        fs::create_dir_all(&original).unwrap();
        fs::write(original.join("keep.json"), b"original beta profile").unwrap();
        let plan = resolve(&executable, &request(local.clone())).unwrap();
        assert_eq!(plan.data_directory, repair_profile.join("data"));
        assert_eq!(plan.settings_directory, repair_profile.join("settings-v1"));
        assert!(plan.admit_startup(None).is_ok());
        plan.bind_test_install_owner().unwrap();
        assert_eq!(fs::read(original.join("keep.json")).unwrap(), b"original beta profile");
        // A second repair install still cannot share this repair profile.
        let second_program = root.join("second-install");
        fs::create_dir_all(&second_program).unwrap();
        let second_executable = second_program.join("filesmate_rust.exe");
        fs::copy(&executable, &second_executable).unwrap();
        owner["install_root"] = serde_json::json!(second_program);
        fs::write(second_program.join(TEST_INSTALL_OWNER_FILE), serde_json::to_vec(&owner).unwrap()).unwrap();
        assert!(resolve(&second_executable, &request(local)).unwrap().bind_test_install_owner().is_err());
    }

    fn install_test_owner(program: &Path, local: &Path, version: &str) -> PathBuf {
        fs::create_dir_all(program).unwrap();
        let executable = program.join("filesmate_rust.exe");
        let exe_bytes = b"synthetic candidate test host";
        fs::write(&executable, exe_bytes).unwrap();
        let exe_hash = format!("{:x}", Sha256::digest(exe_bytes));
        let owner = serde_json::json!({
            "schema": TEST_INSTALL_OWNER_SCHEMA,
            "product_id": "com.filesmate.test-beta",
            "version": version,
            "install_root": program,
            "profile_root": local.join("FilesMate-Test-Beta").join("Profile"),
            "manifest_sha256": "a".repeat(64),
            "files": [{"path": "filesmate_rust.exe", "sha256": exe_hash}],
        });
        fs::write(
            program.join(TEST_INSTALL_OWNER_FILE),
            serde_json::to_vec(&owner).unwrap(),
        )
        .unwrap();
        executable
    }

    #[test]
    fn fixture_test_install_avoids_existing_official_legacy_profile_without_touching_it() {
        let root = unique_fixture("test-install-legacy-isolation");
        let local = root.join("local");
        let old_profile = local.join("FilesMate");
        let old_appearance = old_profile.join("appearance.json");
        fs::create_dir_all(&old_profile).unwrap();
        let old_bytes: &[u8] = br#"{"theme":"Dark","preserve":true}"#;
        fs::write(&old_appearance, old_bytes).unwrap();

        let program = root.join("install-test");
        let executable = install_test_owner(&program, &local, "0.1.0");
        let plan = resolve(&executable, &request(local.clone())).unwrap();

        assert_eq!(plan.mode, Mode::TestInstalled);
        let profile_root = local.join("FilesMate-Test-Beta").join("Profile");
        assert_eq!(plan.data_directory, profile_root.join("data"));
        assert_eq!(plan.settings_directory, profile_root.join("settings-v1"));
        assert!(!plan.legacy_candidates.contains(&old_profile));
        assert!(plan.admit_startup(None).is_ok());
        assert!(!plan.data_directory.exists());
        plan.bind_test_install_owner().unwrap();
        assert!(profile_root.join(TEST_PROFILE_OWNER_FILE).is_file());
        assert!(!plan.data_directory.exists());
        assert_eq!(fs::read(&old_appearance).unwrap().as_slice(), old_bytes);

        // A normal install without the marker still follows the legacy guard.
        let normal_program = root.join("install-normal");
        fs::create_dir_all(&normal_program).unwrap();
        let normal = resolve(
            &normal_program.join("filesmate_rust.exe"),
            &request(local),
        )
        .unwrap();
        assert_eq!(normal.mode, Mode::Installed);
        assert!(normal.admit_startup(None).is_err());
        assert_eq!(fs::read(&old_appearance).unwrap().as_slice(), old_bytes);
    }

    #[test]
    fn fixture_test_profile_reuses_same_install_but_refuses_a_second_install_root() {
        let root = unique_fixture("test-install-owner-binding");
        let local = root.join("local");
        let first_program = root.join("install-one");
        let second_program = root.join("install-two");
        let first_exe = install_test_owner(&first_program, &local, "0.1.0");
        let second_exe = install_test_owner(&second_program, &local, "0.1.0");

        let first = resolve(&first_exe, &request(local.clone())).unwrap();
        let first_again = resolve(&first_exe, &request(local.clone())).unwrap();
        assert_eq!(first.data_directory, first_again.data_directory);
        assert_eq!(first.settings_directory, first_again.settings_directory);
        assert!(first.admit_startup(None).is_ok());
        first.bind_test_install_owner().unwrap();

        // Updating in place keeps the same profile even if package version changes.
        install_test_owner(&first_program, &local, "0.2.0");
        let update = resolve(&first_exe, &request(local.clone())).unwrap();
        update.bind_test_install_owner().unwrap();

        // A second directory with the same ProductId points at the same named
        // beta profile, so it must fail closed instead of sharing/overwriting it.
        let second = resolve(&second_exe, &request(local.clone())).unwrap();
        assert_eq!(second.data_directory, first.data_directory);
        assert_eq!(second.settings_directory, first.settings_directory);
        assert!(second.admit_startup(None).is_ok());
        assert!(second.bind_test_install_owner().is_err());
        let owner: serde_json::Value = serde_json::from_slice(
            &fs::read(local.join("FilesMate-Test-Beta").join("Profile").join(TEST_PROFILE_OWNER_FILE)).unwrap(),
        )
        .unwrap();
        assert!(same_path(
            Path::new(owner["install_root"].as_str().unwrap()),
            &fs::canonicalize(first_program).unwrap()
        ));
    }

    #[test]
    fn fixture_explicit_cli_profile_precedes_test_marker_and_bad_marker_fails_closed() {
        let root = unique_fixture("test-install-explicit-priority");
        let local = root.join("local");
        let program = root.join("install-test");
        let executable = install_test_owner(&program, &local, "0.1.0");
        let explicit_data = root.join("explicit-data");
        let explicit_settings = root.join("explicit-settings");
        let mut explicit_request = request(local.clone());
        explicit_request.data_override = Some(explicit_data.clone());
        explicit_request.settings_override = Some(explicit_settings.clone());
        let explicit = resolve(&executable, &explicit_request).unwrap();
        assert_eq!(explicit.mode, Mode::Explicit);
        assert_eq!(explicit.data_directory, explicit_data);
        assert_eq!(explicit.settings_directory, explicit_settings);

        let bad_program = root.join("install-bad-marker");
        fs::create_dir_all(&bad_program).unwrap();
        fs::write(
            bad_program.join(TEST_INSTALL_OWNER_FILE),
            b"unexpected marker",
        )
        .unwrap();
        assert!(resolve(
            &bad_program.join("filesmate_rust.exe"),
            &request(local),
        )
        .is_err());
    }

    #[test]
    fn fixture_test_owner_rejects_wrong_install_root_or_profile_root() {
        let root = unique_fixture("test-install-owner-path-validation");
        let local = root.join("local");
        let program = root.join("install-test");
        let executable = install_test_owner(&program, &local, "0.1.0");
        let marker_path = program.join(TEST_INSTALL_OWNER_FILE);
        let original: serde_json::Value =
            serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();

        let mut wrong_install = original.clone();
        wrong_install["install_root"] = serde_json::json!(root.join("other-install"));
        fs::write(&marker_path, serde_json::to_vec(&wrong_install).unwrap()).unwrap();
        assert!(resolve(&executable, &request(local.clone())).is_err());

        let mut wrong_profile = original;
        wrong_profile["profile_root"] = serde_json::json!(local.join("FilesMate"));
        fs::write(&marker_path, serde_json::to_vec(&wrong_profile).unwrap()).unwrap();
        assert!(resolve(&executable, &request(local)).is_err());
    }
}
