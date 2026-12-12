use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const MARKER: &str = ".filesmate-test-beta-owner.json";
pub(crate) const MAIN: &str = "filesmate-rust.exe";
pub(crate) const LEGACY_MAIN: &str = "filesmate_rust.exe";
pub(crate) const LEGACY_LAUNCHER: &str = "Launch-FilesMate-Test-Beta.cmd";
pub(crate) const LEGACY_UNINSTALLER: &str = "Uninstall-FilesMate-Test-Beta.ps1";
pub(crate) const UNINSTALLER: &str = "FilesMate.Uninstall.exe";

#[derive(Copy, Clone)]
pub(crate) struct Channel {
    pub id: &'static str,
    pub display_name: &'static str,
    pub legacy_display_name: Option<&'static str>,
    profile_dir: &'static str,
    program_dir: &'static str,
    legacy_program_dir: &'static str,
}

impl Channel {
    // Keep the launcher display name unchanged when another installation already
    // owns the primary shortcut. Only the single-launcher channel uses this slot.
    pub(crate) fn alternate_menu(self) -> Option<&'static str> {
        self.legacy_display_name.map(|_| "FilesMate (x64)")
    }

    pub(crate) fn read(id: &str) -> Result<Self> {
        match id {
            "FilesMate.TestBeta.StartupP0" => Ok(Self {
                id: "FilesMate.TestBeta.StartupP0",
                display_name: "FilesMate",
                legacy_display_name: Some("FilesMate Startup P0"),
                profile_dir: "FilesMate-Test-Beta-StartupP0",
                program_dir: "FilesMate",
                legacy_program_dir: "FilesMate-Startup-P0-App",
            }),
            "FilesMate.TestBeta.Latest" => Ok(Self {
                id: "FilesMate.TestBeta.Latest",
                display_name: "FilesMate Test Beta",
                legacy_display_name: None,
                profile_dir: "FilesMate-Test-Beta",
                program_dir: "FilesMate Test Beta",
                legacy_program_dir: "FilesMate-Test-Beta-App",
            }),
            _ => anyhow::bail!("Unknown FilesMate installation channel: {id}"),
        }
    }

    pub(crate) fn profile(self, local: &Path) -> PathBuf {
        local.join(self.profile_dir).join("Profile")
    }

    pub(crate) fn default_program(self, local: &Path) -> PathBuf {
        local.join("Programs").join(self.program_dir)
    }

    pub(crate) fn legacy_program(self, local: &Path) -> PathBuf {
        local.join(self.legacy_program_dir)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Owner {
    pub schema: u32,
    pub product_id: String,
    pub version: String,
    pub install_root: PathBuf,
    pub profile_root: PathBuf,
    pub manifest_sha256: String,
    pub files: Vec<OwnedFile>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct OwnedFile {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug)]
pub(crate) struct Install {
    pub target: PathBuf,
    pub profile: PathBuf,
}

impl Install {
    pub(crate) fn new(target: &Path, profile: &Path) -> Result<Self> {
        let target = full_path(target)?;
        let profile = full_path(profile)?;
        ensure!(
            target.parent().is_some(),
            "Choose an installation directory outside the drive root"
        );
        require_separate(&target, &profile)?;
        no_reparse(&target)?;
        no_reparse(&profile)?;
        Ok(Self { target, profile })
    }

    pub(crate) fn read_owner(&self, channel: Channel) -> Result<(Owner, Vec<u8>)> {
        let path = self.target.join(MARKER);
        let bytes = read_limited(&path, 256 * 1024)?;
        let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let owner: Owner =
            serde_json::from_slice(json).context("Reading FilesMate installation ownership")?;
        ensure!(
            owner.schema == 2
                && owner.product_id == channel.id
                && same_path(&full_path(&owner.install_root)?, &self.target)
                && same_path(&full_path(&owner.profile_root)?, &self.profile)
                && !owner.version.trim().is_empty(),
            "The ownership record belongs to a different installation or profile"
        );
        require_hash(&owner.manifest_sha256)?;
        validate_file_table(owner.files.iter().map(|entry| entry.path.as_str()))?;
        let mut has_main = false;
        for entry in &owner.files {
            require_hash(&entry.sha256)?;
            has_main |= entry.path.eq_ignore_ascii_case(MAIN)
                || entry.path.eq_ignore_ascii_case(LEGACY_MAIN);
        }
        ensure!(
            has_main,
            "The installation ownership record is missing its main executable"
        );
        Ok((owner, bytes))
    }

    pub(crate) fn owned_path(&self, entry: &OwnedFile) -> Result<PathBuf> {
        let path = self.target.join(relative_path(&entry.path)?);
        verify_file(&path, &entry.sha256)?;
        Ok(path)
    }
}

pub(crate) fn full_path(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute(),
        "An absolute Windows path is required: {}",
        path.display()
    );
    let expanded = std::path::absolute(path)?;
    let normalized = dunce::simplified(&expanded);
    ensure!(
        matches!(normalized.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(),
            std::path::Prefix::Disk(_) | std::path::Prefix::UNC(..))),
        "Unsupported Windows installation path {}",
        path.display()
    );
    Ok(normalized.components().collect())
}

pub(crate) fn same_path(left: &Path, right: &Path) -> bool {
    left.components().eq(right.components())
        || left.as_os_str().to_string_lossy().to_uppercase()
            == right.as_os_str().to_string_lossy().to_uppercase()
}

pub(crate) fn require_separate(first: &Path, second: &Path) -> Result<()> {
    let shared = first.ancestors().any(|parent| same_path(parent, second))
        || second.ancestors().any(|parent| same_path(parent, first));
    ensure!(
        !shared,
        "Installation and protected paths overlap: {} and {}",
        first.display(),
        second.display()
    );
    Ok(())
}

pub(crate) fn no_reparse(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Reparse point in setup path {}",
                ancestor.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("Checking {}", ancestor.display()));
            }
        }
    }
    Ok(())
}

pub(crate) fn relative_path(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && name.encode_utf16().count() <= 240,
        "Invalid owned path {name:?}"
    );
    let mut path = PathBuf::new();
    for segment in name.split('/') {
        let base = segment
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let device = matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            base.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        ensure!(
            !segment.is_empty()
                && !segment.ends_with([' ', '.'])
                && !device
                && !segment
                    .chars()
                    .any(|character| character.is_control() || r#"<>:"\|?*"#.contains(character)),
            "Invalid Windows file path in the installation record: {name:?}"
        );
        path.push(segment);
    }
    ensure!(
        !path
            .components()
            .next()
            .is_some_and(|item| item.as_os_str().eq_ignore_ascii_case(OsStr::new(MARKER))),
        "An ownership record cannot list itself"
    );
    Ok(path)
}

pub(crate) fn validate_file_table<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut entries = BTreeSet::new();
    for name in names {
        relative_path(name)?;
        ensure!(
            entries.insert(name.to_uppercase()),
            "Duplicate owned file {name}"
        );
        ensure!(
            entries.len() <= 10_000,
            "The installation contains too many owned paths"
        );
    }
    for name in &entries {
        for (offset, _) in name.match_indices('/') {
            ensure!(
                !entries.contains(&name[..offset]),
                "Owned file and directory overlap: {name}"
            );
        }
    }
    Ok(())
}

pub(crate) fn read_limited(path: &Path, bytes: u64) -> Result<Vec<u8>> {
    no_reparse(path)?;
    let mut content = Vec::new();
    File::open(path)
        .with_context(|| format!("Reading {}", path.display()))?
        .take(bytes + 1)
        .read_to_end(&mut content)?;
    ensure!(
        content.len() as u64 <= bytes,
        "File exceeds the setup limit: {}",
        path.display()
    );
    Ok(content)
}

pub(crate) fn sha_stream(mut input: impl Read) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut input, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

pub(crate) fn sha_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn verify_file(path: &Path, expected: &str) -> Result<()> {
    no_reparse(path)?;
    let file =
        File::open(path).with_context(|| format!("Reading owned file {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file()
            && sha_stream(io::BufReader::new(file))?.eq_ignore_ascii_case(expected),
        "An owned file was modified: {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn require_hash(hash: &str) -> Result<()> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|value| value.is_ascii_hexdigit()),
        "Invalid SHA-256 in the ownership record"
    );
    Ok(())
}
