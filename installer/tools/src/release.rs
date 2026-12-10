use std::path::PathBuf;

use anyhow::Result;
use clap::Args as ParseArgs;

#[derive(ParseArgs)]
pub(crate) struct Args {
    #[arg(long)]
    source: PathBuf,
    #[arg(long)]
    cargo_output: PathBuf,
    #[arg(long)]
    vc_runtime: PathBuf,
    #[arg(long)]
    makensis: Option<PathBuf>,
    #[arg(long)]
    stage: PathBuf,
    #[arg(long)]
    out: PathBuf,
    #[arg(long)]
    version: String,
    /// Use the installer filename supported by older in-app updaters.
    #[arg(long)]
    update_channel: bool,
    /// Build the installer without preparing a portable ZIP.
    #[arg(long)]
    installer_only: bool,
    #[arg(long)]
    pdfium_archive: Option<PathBuf>,
    /// Run desktop interactions through an installed CUA Driver CLI.
    #[arg(long)]
    cua_driver: Option<PathBuf>,
}

#[cfg(windows)]
pub(crate) use windows_release::run;

#[cfg(not(windows))]
pub(crate) fn run(_: Args) -> Result<()> {
    anyhow::bail!("Release staging and its desktop checks require Windows")
}

#[cfg(windows)]
mod windows_release {
    use std::{
        collections::BTreeMap,
        fs::{self, File},
        io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
        path::{Path, PathBuf},
        process::Command,
    };

    use anyhow::{Context, ensure};
    use flate2::read::GzDecoder;
    use serde::{Deserialize, Serialize};
    use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

    use super::{Args, Result};
    use crate::{Version, execute, files, nsis, repo, windows};

    const FEATURES: &str =
        "native-search-default,experimental-compact-hot-display,c-folder-cover-v4";
    const TARGET: &str = "x86_64-pc-windows-msvc";
    const EXECUTABLES: [&str; 3] = [
        nsis::HOST,
        "fm-shell-menu-host.exe",
        "filesmate-ntfs-service.exe",
    ];
    const OFFICE_WORKERS: [(&str, &str, u16); 2] = [
        (TARGET, "filesmate-office-preview-x64.exe", 0x8664),
        (
            "i686-pc-windows-msvc",
            "filesmate-office-preview-x86.exe",
            0x014c,
        ),
    ];
    const PREVIEW_WORKER: &str = "filesmate-preview-worker.exe";
    const PORTABLE_MARKER: &str = ".filesmate-portable";
    const PORTABLE_CONTENTS: &[u8] = b"FilesMate portable v1\n";
    const PDFIUM_LIMIT: u64 = 16 * 1024 * 1024;

    #[derive(Deserialize)]
    struct PreviewSupport {
        files: BTreeMap<String, String>,
        pdfium: Pdfium,
    }

    #[derive(Deserialize, Serialize)]
    struct Pdfium {
        version: String,
        url: String,
        archive_sha256: String,
        dll_sha256: String,
    }

    #[derive(Deserialize)]
    struct CargoMetadata {
        packages: Vec<Package>,
    }

    #[derive(Deserialize)]
    struct Package {
        name: String,
        version: String,
        source: Option<String>,
        license: Option<String>,
        repository: Option<String>,
        manifest_path: PathBuf,
        license_file: Option<PathBuf>,
    }

    pub(crate) fn run(args: Args) -> Result<()> {
        let version = Version::parse(&args.version)?;
        let source = files::existing(&args.source)?;
        let stage = files::output(&args.stage)?;
        let out = files::output(&args.out)?;
        let compiler = crate::makensis(args.makensis)?;
        let cua = args
            .cua_driver
            .as_deref()
            .map(files::existing)
            .transpose()?;
        fs::create_dir(&stage).with_context(|| format!("Creating {}", stage.display()))?;
        fs::create_dir(&out).with_context(|| format!("Creating {}", out.display()))?;
        let mut runtime = source.join("installer/runtime");
        if !runtime.join("preview-support.json").is_file() {
            runtime = repo().join("installer/runtime");
        }
        let spec: PreviewSupport = files::json(&runtime.join("preview-support.json"))?;
        let application = stage.join("application");
        fs::create_dir(&application)?;
        let has_preview_worker = source
            .join("crates/preview/src/bin/filesmate-preview-worker.rs")
            .is_file();
        let preview_or_index_worker = if has_preview_worker { PREVIEW_WORKER } else { "filesmate-index-worker.exe" };
        let executables = EXECUTABLES.into_iter().chain([preview_or_index_worker]);
        for filename in executables.clone() {
            fs::copy(args.cargo_output.join(filename), application.join(filename))
                .with_context(|| format!("Staging {filename}"))?;
        }
        for (name, expected) in &spec.files {
            let relative = files::relative_name(name)?;
            let destination = application.join(&relative);
            files::copy_new(File::open(runtime.join(relative))?, &destination)?;
            ensure!(
                &files::sha(&destination)? == expected,
                "Unexpected SHA-256 for {name}"
            );
        }
        let office_from_source = source
            .join("crates/office-preview-worker/Cargo.toml")
            .is_file();
        if office_from_source {
            stage_office_workers(&source, &application)?;
        }
        fs::copy(&args.vc_runtime, application.join("vcruntime140.dll"))?;
        stage_pdfium(
            &spec.pdfium,
            &application,
            &stage,
            args.pdfium_archive.as_deref(),
        )?;
        stage_licenses(&source, &application)?;

        let exe = application.join(nsis::HOST);
        let reported = windows::product_version(&exe)?;
        ensure!(
            reported == args.version,
            "The staged executable reports {reported}, expected {}",
            args.version
        );
        let payload = payload_files(&application)?;
        let runtime_roles = executables
            .chain(spec.files.keys().map(String::as_str))
            .chain(
                OFFICE_WORKERS
                    .iter()
                    .filter(|_| office_from_source)
                    .map(|&(_, name, _)| name),
            )
            .chain(["pdf-engine/pdfium.dll", "vcruntime140.dll"])
            .map(|name| {
                let file = payload
                    .iter()
                    .find(|file| file.path == name)
                    .with_context(|| format!("Missing runtime role {name}"))?;
                Ok((name.to_owned(), file.sha256.clone()))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let host_sha = runtime_roles[nsis::HOST].clone();
        let manifest = nsis::Manifest {
            schema: 1,
            product_id: "FilesMate.TestBeta.StartupP0".to_owned(),
            version: args.version.clone(),
            search_engine: Some(nsis::NATIVE_SEARCH.to_owned()),
            files: payload,
            runtime_roles,
        };
        let setup = stage.join("setup");
        fs::create_dir(&setup)?;
        let manifest_path = setup.join("PackageManifest.json");
        files::write_json(&manifest_path, &manifest)?;
        windows::verify(&exe, &stage, false, cua.as_deref())?;
        files::write_json(
            &setup.join("HostReceipt.json"),
            &nsis::Receipt {
                startup_smoke_passed: true,
                normal_exit_passed: true,
                profile_isolation_verified: true,
                native_index_smoke_passed: true,
                candidate_version: args.version.clone(),
                main_exe_sha256: host_sha,
                package_manifest_sha256: files::sha(&manifest_path)?,
            },
        )?;

        let polish = version.polish;
        let installer = out.join(if args.update_channel {
            format!("FilesMate-Rust-Polish{polish}-Upgrade-x64.exe")
        } else {
            format!("FilesMate-Polish{polish}-Setup-x64.exe")
        });
        let portable = (!args.installer_only)
            .then(|| out.join(format!("FilesMate-Polish{polish}-Portable-x64.zip")));
        if let Some(portable) = &portable {
            build_portable(
                &application,
                &manifest.files,
                portable,
                &stage,
                cua.as_deref(),
            )?;
        }
        nsis::run(nsis::Args {
            package: stage,
            setup_source: Some(source.join("installer")),
            makensis: Some(compiler),
            output: installer.clone(),
            qa_root: None,
        })?;
        let mut checksums = File::create_new(out.join("SHA256SUMS.txt"))?;
        for asset in std::iter::once(&installer).chain(portable.as_ref()) {
            writeln!(
                checksums,
                "{}  {}",
                files::sha(asset)?,
                asset.file_name().unwrap().to_string_lossy()
            )?;
        }
        Ok(())
    }

    fn stage_office_workers(source: &Path, application: &Path) -> Result<()> {
        let target_dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::absolute)
            .transpose()?
            .unwrap_or_else(|| repo().join("installer/tools/target"))
            .join("office-workers");
        for (target, name, machine) in OFFICE_WORKERS {
            execute(
                Command::new("cargo")
                    .args(["rustc", "--locked", "--release", "--target", target])
                    .arg("--manifest-path")
                    .arg(source.join("Cargo.toml"))
                    .arg("--target-dir")
                    .arg(&target_dir)
                    .args([
                        "-p",
                        "fm-office-preview",
                        "--bin",
                        "filesmate-office-preview",
                        "--",
                        "-C",
                        "target-feature=+crt-static",
                        "-C",
                        "opt-level=s",
                        "-C",
                        "strip=symbols",
                    ]),
            )
            .with_context(|| format!("Building the Office preview worker for {target}"))?;
            let path = target_dir
                .join(target)
                .join("release/filesmate-office-preview.exe");
            let mut worker = File::open(path)?;
            let mut header = [0u8; 64];
            worker.read_exact(&mut header)?;
            ensure!(&header[..2] == b"MZ", "{name} has no executable header");
            let pe_offset = u32::from_le_bytes(header[60..64].try_into().unwrap());
            worker.seek(SeekFrom::Start(u64::from(pe_offset)))?;
            let mut pe = [0u8; 6];
            worker.read_exact(&mut pe)?;
            ensure!(
                &pe[..4] == b"PE\0\0" && u16::from_le_bytes([pe[4], pe[5]]) == machine,
                "{name} was built for the wrong architecture"
            );
            worker.rewind()?;
            files::copy_new(worker, &application.join(name))?;
        }
        Ok(())
    }

    fn stage_pdfium(
        spec: &Pdfium,
        application: &Path,
        stage: &Path,
        local: Option<&Path>,
    ) -> Result<()> {
        let download = tempfile::Builder::new()
            .prefix("pdfium-")
            .tempdir_in(stage)?;
        let downloaded = download.path().join("pdfium-win-x64.tgz");
        let archive = if let Some(local) = local {
            local
        } else {
            execute(
                Command::new("curl.exe")
                    .args([
                        "--disable",
                        "--fail",
                        "--silent",
                        "--show-error",
                        "--location",
                        "--proto",
                        "=https",
                        "--proto-redir",
                        "=https",
                        "--max-filesize",
                        "16777216",
                        "--max-time",
                        "50",
                        "--user-agent",
                        "FilesMate release build",
                        "--output",
                    ])
                    .arg(&downloaded)
                    .arg(&spec.url),
            )?;
            &downloaded
        };
        ensure!(
            archive.metadata()?.len() <= PDFIUM_LIMIT,
            "Unexpected size for the pinned PDFium archive"
        );
        ensure!(
            files::sha(archive)? == spec.archive_sha256,
            "PDFium archive SHA-256 mismatch"
        );
        let output = application.join("pdf-engine");
        let notices = output.join("notices");
        fs::create_dir_all(&notices)?;
        let mut release = tar::Archive::new(GzDecoder::new(BufReader::new(File::open(archive)?)));
        for member in release.entries()? {
            let member = member?;
            let name = member.path()?;
            let name = name.to_str().context("PDFium member path is not UTF-8")?;
            let name = name.strip_prefix("./").unwrap_or(name);
            if name.is_empty() && member.header().entry_type().is_dir() {
                continue;
            }
            let relative = files::relative_name(name.trim_end_matches('/'))?;
            if !member.header().entry_type().is_file() {
                continue;
            }
            if name == "bin/pdfium.dll" {
                files::copy_new(member, &output.join("pdfium.dll"))?;
            } else if relative.starts_with("licenses")
                || matches!(
                    relative.file_name().and_then(|name| name.to_str()),
                    Some("LICENSE" | "VERSION" | "args.gn")
                )
            {
                files::copy_new(member, &notices.join(relative))?;
            }
        }
        ensure!(
            files::sha(&output.join("pdfium.dll"))? == spec.dll_sha256,
            "PDFium DLL SHA-256 mismatch"
        );
        let provenance = serde_json::to_string_pretty(spec)?.replace('\n', "\r\n");
        fs::write(notices.join("PROVENANCE.json"), format!("{provenance}\r\n"))?;
        Ok(())
    }

    fn stage_licenses(source: &Path, application: &Path) -> Result<()> {
        let license_dir = application.join("licenses");
        fs::create_dir(&license_dir)?;
        for (destination, origin) in [
            ("LICENSE", "LICENSE"),
            ("NOTICE", "NOTICE"),
            ("THIRD-PARTY-NOTICES.md", "THIRD-PARTY-NOTICES.md"),
            ("NSIS-COPYING.txt", "installer/NSIS-COPYING.txt"),
            ("gpui-LICENSE-APACHE", "vendor/gpui/LICENSE-APACHE"),
            (
                "accesskit_windows-LICENSE-APACHE",
                "vendor/accesskit_windows/LICENSE-APACHE",
            ),
            (
                "accesskit_windows-LICENSE-MIT",
                "vendor/accesskit_windows/LICENSE-MIT",
            ),
            (
                "Unicode-Pinyin-Data.txt",
                "crates/directory/UNICODE-ALPHABET-LICENSE.txt",
            ),
            (
                "Document-Content-MIT.txt",
                "crates/desktop/src/body_content/LICENSE.txt",
            ),
            (
                "Kubai-Icons.txt",
                "crates/desktop/assets/kubai-tag-icons/LICENSE",
            ),
        ] {
            fs::copy(source.join(origin), license_dir.join(destination))?;
        }
        let metadata = Command::new("cargo")
            .current_dir(source)
            .args([
                "metadata",
                "--format-version",
                "1",
                "--locked",
                "--filter-platform",
                TARGET,
                "--features",
                FEATURES,
            ])
            .output()?;
        ensure!(
            metadata.status.success(),
            "Cargo metadata failed: {}",
            String::from_utf8_lossy(&metadata.stderr)
        );
        let CargoMetadata { mut packages } = serde_json::from_slice(&metadata.stdout)?;
        packages.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
        let mut notices = BufWriter::new(File::create(license_dir.join("Rust-crate-notices.txt"))?);
        let license_prefixes = ["LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"];
        for package in packages
            .into_iter()
            .filter(|package| package.source.is_some())
        {
            writeln!(
                notices,
                "{} {} | {}",
                package.name,
                package.version,
                package
                    .license
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("See package license")
            )?;
            writeln!(
                notices,
                "{}",
                package
                    .repository
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| format!("https://crates.io/crates/{}", package.name))
            )?;
            let root = package
                .manifest_path
                .parent()
                .context("Missing crate directory")?;
            let mut paths = BTreeMap::new();
            for entry in fs::read_dir(root)? {
                let path = entry?.path();
                let name = path.file_name().unwrap().to_string_lossy().to_uppercase();
                if license_prefixes
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                    && path.is_file()
                {
                    paths.insert(path.to_string_lossy().to_lowercase(), path);
                }
            }
            if let Some(path) = package.license_file {
                let path = root.join(path);
                paths.insert(path.to_string_lossy().to_lowercase(), path);
            }
            for path in paths.into_values() {
                let contents = files::read(&path)?;
                let text = String::from_utf8_lossy(
                    contents.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&contents),
                );
                writeln!(
                    notices,
                    "\n{}\n{}",
                    path.file_name().unwrap().to_string_lossy(),
                    text.replace("\r\n", "\n").replace('\r', "\n")
                )?;
            }
            writeln!(notices)?;
        }
        notices.flush()?;
        Ok(())
    }

    fn payload_files(application: &Path) -> Result<Vec<nsis::PayloadFile>> {
        fn collect(directory: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    collect(&entry.path(), paths)?;
                } else if entry.file_type()?.is_file() {
                    paths.push(entry.path());
                }
            }
            Ok(())
        }
        let mut paths = Vec::new();
        collect(application, &mut paths)?;
        paths.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
        paths
            .into_iter()
            .map(|path| {
                let relative = path
                    .strip_prefix(application)?
                    .to_str()
                    .context("Package paths must use Unicode")?
                    .replace('\\', "/");
                Ok(nsis::PayloadFile {
                    path: relative,
                    size: path.metadata()?.len(),
                    sha256: files::sha(&path)?,
                })
            })
            .collect()
    }

    fn build_portable(
        application: &Path,
        payload: &[nsis::PayloadFile],
        archive: &Path,
        stage: &Path,
        cua: Option<&Path>,
    ) -> Result<()> {
        let mut zip = ZipWriter::new(BufWriter::new(File::create_new(archive)?));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .compression_level(Some(6));
        zip.start_file(PORTABLE_MARKER, options)?;
        zip.write_all(PORTABLE_CONTENTS)?;
        for file in payload {
            zip.start_file(&file.path, options)?;
            io::copy(
                &mut BufReader::new(File::open(application.join(&file.path))?),
                &mut zip,
            )?;
        }
        zip.finish()?.flush()?;

        let workspace = tempfile::Builder::new()
            .prefix("portable-")
            .tempdir_in(stage)?;
        let extracted = workspace.path().join("FilesMate Portable");
        let mut bundle = ZipArchive::new(BufReader::new(File::open(archive)?))?;
        ensure!(
            bundle.len() == payload.len() + 1,
            "The portable ZIP contains unexpected files"
        );
        for file in payload {
            let path = extracted.join(files::relative_name(&file.path)?);
            let count = files::copy_new(bundle.by_name(&file.path)?, &path)?;
            ensure!(
                count == file.size && files::sha(&path)? == file.sha256,
                "Portable payload differs from the manifest: {}",
                file.path
            );
        }
        let marker = extracted.join(PORTABLE_MARKER);
        files::copy_new(bundle.by_name(PORTABLE_MARKER)?, &marker)?;
        ensure!(
            files::read(&marker)? == PORTABLE_CONTENTS,
            "Invalid portable profile marker"
        );
        windows::verify(&extracted.join(nsis::HOST), stage, true, cua)
    }
}
