use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use windows::core::w;

use crate::ownership::{
    self, Channel, Install, LEGACY_UNINSTALLER, MAIN, OwnedFile, Owner, UNINSTALLER, no_reparse,
    relative_path, require_hash, require_separate, sha_bytes, sha_stream, validate_file_table,
    verify_file,
};

use crate::windows_version::VersionInfo;

const EMBEDDED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/PackageManifest.json"));
const OLD_UNINSTALL_HASH: &str = "366b937b48d9995edc45a78e2176977a7a33e3e19ee96ecbdb87952a04ea39c4";
const MAX_FILE: u64 = 512 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
pub(crate) struct Manifest {
    schema: u32,
    pub product_id: String,
    pub version: String,
    pub files: Vec<PackageFile>,
    search_engine: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct PackageFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

pub(crate) struct Package {
    pub manifest: Manifest,
    pub channel: Channel,
    pub root: PathBuf,
}

pub(crate) struct Previous {
    pub owner: Owner,
    pub marker_bytes: Vec<u8>,
    pub tray_exit: bool,
}

impl Package {
    pub(crate) fn uses_native_search(&self) -> bool {
        self.manifest.search_engine.as_deref() == Some("filesmate-native-filename-v1")
    }

    pub(crate) fn load(root: PathBuf) -> Result<Self> {
        no_reparse(&root)?;
        let manifest: Manifest = serde_json::from_slice(EMBEDDED)
            .context("The setup package manifest is missing or invalid")?;
        let channel = Channel::read(&manifest.product_id)?;
        ensure!(
            manifest.schema == 1 && version(&manifest.version).is_some(),
            "Invalid FilesMate package identity"
        );
        validate_file_table(manifest.files.iter().map(|entry| entry.path.as_str()))?;
        let mut total = 0;
        let mut has_main = false;
        for entry in &manifest.files {
            require_hash(&entry.sha256)?;
            let name = entry.path.to_ascii_lowercase();
            ensure!(
                name != UNINSTALLER.to_ascii_lowercase()
                    && name != LEGACY_UNINSTALLER.to_ascii_lowercase(),
                "The application payload contains the setup-owned uninstaller"
            );
            if manifest.search_engine.as_deref() == Some("filesmate-native-filename-v1") {
                ensure!(
                    !name.starts_with("companions/lertaro-live/")
                        && !matches!(
                            name.as_str(),
                            "filesmate.indexaccess.exe" | "filesmate.indexaccess.exe.config"
                        ),
                    "A retired index component is in the native search package"
                );
            }
            has_main |= name == MAIN;
            ensure!(
                entry.size <= MAX_FILE,
                "Payload file is too large: {}",
                entry.path
            );
            total += entry.size;
        }
        ensure!(
            has_main && total <= 2 * 1024 * 1024 * 1024,
            "Invalid application payload"
        );
        Ok(Self {
            manifest,
            channel,
            root,
        })
    }

    fn generated_uninstaller(&self) -> Result<PackageFile> {
        let uninstaller = self.root.join(UNINSTALLER);
        no_reparse(&uninstaller)?;
        let file = fs::File::open(&uninstaller)?;
        let size = file.metadata()?.len();
        ensure!(
            (1024..=16 * 1024 * 1024).contains(&size),
            "Invalid NSIS uninstall executable"
        );
        Ok(PackageFile {
            path: UNINSTALLER.into(),
            size,
            sha256: sha_stream(std::io::BufReader::new(file))?,
        })
    }

    pub(crate) fn verify_payload(&self, install: &Install) -> Result<Vec<(PathBuf, OwnedFile)>> {
        let payload = self.root.join("payload");
        require_separate(&install.target, &self.root)?;
        require_separate(&install.profile, &payload)?;
        no_reparse(&payload)?;
        let mut files = Vec::with_capacity(self.manifest.files.len() + 1);
        for entry in &self.manifest.files {
            let source = payload.join(relative_path(&entry.path)?);
            verify_file(&source, &entry.sha256)?;
            ensure!(
                source.metadata()?.len() == entry.size,
                "Payload file size does not match manifest: {}",
                entry.path
            );
            files.push((
                source,
                OwnedFile {
                    path: entry.path.clone(),
                    sha256: entry.sha256.clone(),
                },
            ));
        }
        let uninstaller = self.generated_uninstaller()?;
        files.push((
            self.root.join(UNINSTALLER),
            OwnedFile {
                path: uninstaller.path,
                sha256: uninstaller.sha256,
            },
        ));
        let expected: BTreeSet<_> = files
            .iter()
            .take(self.manifest.files.len())
            .map(|(path, _)| path.clone())
            .collect();
        ensure_payload_tree(&payload, &expected)?;
        Ok(files)
    }

    pub(crate) fn previous(&self, install: &Install, registered: bool) -> Result<Previous> {
        let (mut owner, marker_bytes) = install.read_owner(self.channel)?;
        require_version(&owner.version, &self.manifest.version, false)?;
        let actual = file_table(&owner.files);
        let mut tray_exit = false;
        let mut registered_tray_exit = false;
        let mut qualified = false;
        if owner.version == self.manifest.version {
            let mut expected: Vec<_> = self
                .manifest
                .files
                .iter()
                .map(|file| OwnedFile {
                    path: file.path.clone(),
                    sha256: file.sha256.clone(),
                })
                .collect();
            qualified = file_table(&expected) == actual;
            expected.push(OwnedFile {
                path: LEGACY_UNINSTALLER.into(),
                sha256: OLD_UNINSTALL_HASH.into(),
            });
            qualified |= file_table(&expected) == actual;
            expected.pop();
            let uninstaller = self.generated_uninstaller()?;
            expected.push(OwnedFile {
                path: uninstaller.path,
                sha256: uninstaller.sha256,
            });
            qualified |= file_table(&expected) == actual;
            tray_exit = qualified;
        }
        for line in include_str!("known-installations.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let mut columns = line.split('\t');
            if columns.next() == Some(&owner.version) {
                let supports_tray = columns.next() == Some("tray");
                registered_tray_exit |= supports_tray;
                if columns.any(|value| value == actual) {
                    qualified = true;
                    tray_exit |= supports_tray;
                }
            }
        }
        if !qualified {
            ensure!(
                registered,
                "Choose the FilesMate installation registered for this product"
            );
            let incoming: BTreeSet<_> = self
                .manifest
                .files
                .iter()
                .map(|file| file.path.to_lowercase())
                .collect();
            // A registered build can have a different payload. Only replace FilesMate
            // paths also owned by this package, and preserve the other old files.
            owner.files.retain(|file| {
                incoming.contains(&file.path.to_lowercase())
                    || file.path.eq_ignore_ascii_case(UNINSTALLER)
                    || (file.path.eq_ignore_ascii_case(LEGACY_UNINSTALLER)
                        && file.sha256.eq_ignore_ascii_case(OLD_UNINSTALL_HASH))
            });
            ensure!(
                owner.files.iter().any(|file| file.path.eq_ignore_ascii_case(MAIN)),
                "The registered FilesMate installation is missing its main executable record"
            );
            tray_exit = registered_tray_exit || owner.version == self.manifest.version;
        }
        for file in &owner.files {
            let path = install.owned_path(file)?;
            if !qualified && file.path.eq_ignore_ascii_case(MAIN) {
                let version = VersionInfo::read(&path)
                    .context("Verifying the registered FilesMate program")?;
                ensure!(
                    version.string(w!("\\StringFileInfo\\040904b0\\ProductName"))? == "FilesMate"
                        && version.string(w!("\\StringFileInfo\\040904b0\\OriginalFilename"))?
                            .eq_ignore_ascii_case(MAIN)
                        && version.string(w!("\\StringFileInfo\\040904b0\\ProductVersion"))? == owner.version,
                    "The registered executable does not match FilesMate version {}",
                    owner.version
                );
            }
        }
        Ok(Previous {
            owner,
            marker_bytes,
            tray_exit,
        })
    }

    pub(crate) fn make_owner(&self, install: &Install, mut files: Vec<OwnedFile>) -> Owner {
        files.sort_by_cached_key(|file| file.path.to_uppercase());
        Owner {
            schema: 2,
            product_id: self.channel.id.into(),
            version: self.manifest.version.clone(),
            install_root: install.target.clone(),
            profile_root: install.profile.clone(),
            manifest_sha256: sha_bytes(EMBEDDED),
            files,
        }
    }
}

fn ensure_payload_tree(root: &Path, expected: &BTreeSet<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        ownership::no_reparse(&path)?;
        if entry.file_type()?.is_dir() {
            ensure!(
                expected.iter().any(|file| file.starts_with(&path)),
                "Unknown payload directory {}",
                path.display()
            );
            ensure_payload_tree(&path, expected)?;
        } else {
            ensure!(
                entry.file_type()?.is_file() && expected.contains(&path),
                "Unknown payload entry {}",
                path.display()
            );
        }
    }
    Ok(())
}

pub(crate) fn require_version(installed: &str, package: &str, strictly_newer: bool) -> Result<()> {
    let current = if strictly_newer {
        version(installed)
    } else {
        legacy_version(installed)
    };
    let order = version(package)
        .zip(current)
        .context("The setup could not compare the installed and requested releases")?;
    ensure!(
        order.0 >= order.1,
        "Downgrade rejected. Installed version {installed}, package version {package}"
    );
    ensure!(
        !strictly_newer || order.0 > order.1,
        "An in-app update requires a newer release"
    );
    Ok(())
}

fn legacy_version(label: &str) -> Option<[u32; 5]> {
    version(match label {
        "0.1.0-startup-p0.20261028" => "0.1.0-test-beta.20261028.polish0",
        "0.1.0-test-beta.20261120.prod36-importfix01" => "0.1.0-test-beta.20261120.polish36",
        "0.1.0-test-beta.20261123.body64" => "0.1.0-test-beta.20261123.polish64",
        "0.1.0-test-beta.20261123.delete65" => "0.1.0-test-beta.20261123.polish65",
        "0.1.0-test-beta.20261125.menu121-pin124" => "0.1.0-test-beta.20261125.polish124",
        "0.1.0-test-beta.20261125.search-card-date126" => "0.1.0-test-beta.20261125.polish126",
        _ => label,
    })
}

fn version(label: &str) -> Option<[u32; 5]> {
    let (semver, suffix) = label.split_once("-test-beta.")?;
    let (date, polish) = suffix.split_once(".polish")?;
    let [major, minor, patch] = semver.split('.').collect::<Vec<_>>().try_into().ok()?;
    if date.len() != 8 {
        return None;
    }
    let mut result = [0u32; 5];
    for (number, part) in result.iter_mut().zip([major, minor, patch, date, polish]) {
        if part.is_empty() || part.len() > 9 || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    let year = result[3] / 10_000;
    let month = result[3] / 100 % 100;
    let day = result[3] % 100;
    let last_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return None,
    };
    (year >= 2000 && (1..=last_day).contains(&day)).then_some(result)
}

fn file_table(files: &[OwnedFile]) -> String {
    let mut lines: Vec<_> = files
        .iter()
        .map(|entry| (entry.path.to_lowercase(), entry.sha256.to_ascii_lowercase()))
        .collect();
    lines.sort_unstable();
    let text: String = lines
        .into_iter()
        .map(|(name, hash)| format!("{name}\t{hash}\n"))
        .collect();
    sha_bytes(text.as_bytes())
}
