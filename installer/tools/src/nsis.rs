use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::PathBuf,
    process::Command,
};

use anyhow::{Context, Result, ensure};
use clap::Args as ParseArgs;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Version, execute, files, makensis, repo};

pub(crate) const NATIVE_SEARCH: &str = "filesmate-native-filename-v1";
pub(crate) const HOST: &str = "filesmate-rust.exe";

#[derive(ParseArgs)]
pub(crate) struct Args {
    #[arg(long)]
    pub package: PathBuf,
    #[arg(long)]
    pub setup_source: Option<PathBuf>,
    #[arg(long)]
    pub makensis: Option<PathBuf>,
    #[arg(long)]
    pub output: PathBuf,
    #[arg(long)]
    pub qa_root: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Manifest {
    pub schema: u32,
    pub product_id: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_engine: Option<String>,
    pub files: Vec<PayloadFile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_roles: BTreeMap<String, String>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct PayloadFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Receipt {
    pub startup_smoke_passed: bool,
    pub normal_exit_passed: bool,
    pub profile_isolation_verified: bool,
    #[serde(default)]
    pub native_index_smoke_passed: bool,
    pub candidate_version: String,
    pub main_exe_sha256: String,
    pub package_manifest_sha256: String,
}

fn legacy_index_path(name: &str) -> bool {
    name.starts_with("companions/lertaro-live/")
        || matches!(
            name,
            "filesmate.indexaccess.exe" | "filesmate.indexaccess.exe.config"
        )
}

pub(crate) fn run(args: Args) -> Result<()> {
    let package = files::existing(&args.package)?;
    let original = package.join("setup/PackageManifest.json");
    let manifest_bytes = files::read(&original)?;
    let manifest: Manifest =
        serde_json::from_slice(&manifest_bytes).context("Reading package manifest")?;
    let receipt: Receipt = files::json(&package.join("setup/HostReceipt.json"))?;
    let manifest_sha = files::sha_bytes(&manifest_bytes);
    let native_search = manifest.search_engine.as_deref() == Some(NATIVE_SEARCH);
    ensure!(
        manifest_sha == receipt.package_manifest_sha256
            && manifest.version == receipt.candidate_version
            && receipt.startup_smoke_passed
            && receipt.normal_exit_passed
            && receipt.profile_isolation_verified,
        "Manifest and verified desktop receipt disagree"
    );
    ensure!(
        !native_search || receipt.native_index_smoke_passed,
        "The native search installer requires a verified filesystem search smoke test"
    );

    let version = Version::parse(&manifest.version)?;
    let compiler = makensis(args.makensis)?;
    let default_setup = repo().join("installer");
    let requested_setup = args.setup_source.unwrap_or_else(|| default_setup.clone());
    let setup = files::existing(if requested_setup.join("setup/Cargo.toml").is_file() {
        &requested_setup
    } else {
        &default_setup
    })?;
    ensure!(
        matches!(
            manifest.product_id.as_str(),
            "FilesMate.TestBeta.StartupP0" | "FilesMate.TestBeta.Latest"
        ),
        "Unknown FilesMate installer product"
    );
    let output = files::output(&args.output)?;
    let qa_root = args.qa_root.as_deref().map(files::existing).transpose()?;
    if let Some(qa_root) = &qa_root {
        let boundary = files::existing(&package.join("qa"))?;
        ensure!(
            qa_root != &boundary && qa_root.starts_with(&boundary) && output.starts_with(&boundary),
            "QA fixture and installer must stay within the package's QA directory"
        );
    }

    let work = tempfile::Builder::new()
        .prefix("filesmate-nsis-")
        .tempdir()?;
    let frozen_manifest = work.path().join("PackageManifest.json");
    fs::write(&frozen_manifest, manifest_bytes)?;
    let payload = work.path().join("payload");
    let mut seen = HashSet::new();
    for file in &manifest.files {
        let relative = files::relative_name(&file.path)?;
        let lower = file.path.to_lowercase();
        ensure!(
            seen.insert(lower.clone()),
            "Duplicate package path {}",
            file.path
        );
        ensure!(
            !native_search || !legacy_index_path(&lower),
            "The native search payload contains a retired engine component: {}",
            file.path
        );
        let staged = payload.join(&relative);
        let origin = fs::File::open(package.join("application").join(relative))
            .with_context(|| format!("Opening payload file {}", file.path))?;
        let size = files::copy_new(origin, &staged)?;
        ensure!(
            size == file.size && files::sha(&staged)? == file.sha256,
            "Package file does not match manifest: {}",
            file.path
        );
    }
    let host_sha = files::sha(&payload.join(HOST))?;
    ensure!(
        host_sha == receipt.main_exe_sha256,
        "The desktop executable differs from the verified build"
    );

    let source = setup.join("src");
    let worker = work.path().join("FilesMate.Setup.Worker.exe");
    let compiler_manifest = setup.join("setup").join("Cargo.toml");
    let target_dir = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(directory) => std::path::absolute(PathBuf::from(directory))?,
        None => repo().join("installer/tools/target"),
    };
    let scope = qa_root
        .as_deref()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    let cache = target_dir
        .join("setup-worker")
        .join(&files::sha_bytes(format!("{manifest_sha}\n{scope}").as_bytes())[..20]);
    let mut cargo = Command::new("cargo");
    cargo
        .args([
            "build",
            "--locked",
            "--release",
            "--target",
            "x86_64-pc-windows-msvc",
        ])
        .arg("--manifest-path")
        .arg(compiler_manifest)
        .arg("--target-dir")
        .arg(&cache)
        .env("FILESMATE_SETUP_PACKAGE_MANIFEST", &frozen_manifest)
        .env_remove("FILESMATE_SETUP_QA_ROOT");
    if let Some(root) = &qa_root {
        cargo.env("FILESMATE_SETUP_QA_ROOT", root);
    }
    execute(&mut cargo)?;
    fs::copy(
        cache
            .join("x86_64-pc-windows-msvc")
            .join("release")
            .join("filesmate-setup-worker.exe"),
        &worker,
    )?;

    let mut nsis = Command::new(compiler);
    nsis.args(["/V2", "/INPUTCHARSET", "UTF8"])
        .arg(format!("/DOUTPUT={}", output.display()))
        .arg(format!("/DWORKER={}", worker.display()))
        .arg(format!("/DPAYLOAD={}", payload.display()))
        .arg(format!(
            "/DAPP_ICON={}",
            source.join("filesmate.ico").display()
        ))
        .arg(format!("/DRELEASE_NAME={}", manifest.version))
        .arg(format!("/DFILE_VERSION={}", version.file_version()));
    if native_search {
        nsis.arg("/DNATIVE_FILENAME_INDEX");
    }
    nsis.arg(format!("/DRUST_UNINSTALL_WORKER={}", worker.display()));
    nsis.arg(format!("/DPRODUCT_ID={}", manifest.product_id));
    execute(nsis.arg(setup.join("FilesMate.nsi")))?;

    println!(
        "{}",
        json!({"path": output, "version": manifest.version, "bytes": output.metadata()?.len(),
        "sha256": files::sha(&output)?, "payload_files": seen.len(), "desktop_sha256": host_sha,
        "isolated_qa": qa_root.is_some()})
    );
    Ok(())
}
