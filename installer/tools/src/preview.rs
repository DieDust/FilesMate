use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Result, ensure};
use clap::Args as ParseArgs;
use serde_json::json;
use zip::ZipArchive;

use crate::{execute, files, repo};

const SEED: &str = "PreviewSettings/settings.json";
const REQUIRED: [&str; 4] = [
    SEED,
    "filesmate-rust.exe",
    "filesmate-native-index.exe",
    "SampleFiles/Trailmark 现场路线.txt",
];

#[derive(ParseArgs)]
pub(crate) struct Args {
    #[arg(long)]
    portable: PathBuf,
    #[arg(long)]
    portable_sha256: String,
    #[arg(long)]
    makensis: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    version: String,
}

pub(crate) fn run(args: Args) -> Result<()> {
    let source = files::existing(&args.portable)?;
    let compiler = files::existing(&args.makensis)?;
    let output = files::output(&args.output)?;
    ensure!(
        files::sha(&source)?.eq_ignore_ascii_case(&args.portable_sha256),
        "The portable preview SHA-256 does not match"
    );
    ensure!(
        output != source
            && output
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "Choose a separate .exe output"
    );
    ensure!(
        !args.version.is_empty()
            && args
                .version
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c)),
        "The version must use a release label"
    );

    let work = tempfile::Builder::new()
        .prefix("native-setup-")
        .tempdir_in(output.parent().unwrap())?;
    let payload = work.path().join("payload");
    let mut archive = ZipArchive::new(File::open(source)?)?;
    let mut names = BTreeSet::new();
    let mut folded = BTreeSet::new();
    let mut bytes = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.into_owned();
        let path = files::relative_name(&name)?;
        let lower = name.to_lowercase();
        ensure!(
            !matches!(lower.split('/').next(), Some("previewdata" | "sampleindex")),
            "Unexpected profile data: {name}"
        );
        ensure!(
            !entry.is_symlink() && folded.insert(lower),
            "Invalid or duplicate payload entry: {name}"
        );
        bytes += files::copy_new(entry, &payload.join(path))?;
        names.insert(name);
    }
    for name in REQUIRED {
        ensure!(names.contains(name), "Missing native preview file {name}");
    }
    let install_list = work.path().join("install.nsh");
    let uninstall_list = work.path().join("uninstall.nsh");
    write_lists(&payload, &names, &install_list, &uninstall_list)?;

    let setup = repo().join("installer");
    let candidate = work.path().join(output.file_name().unwrap());
    execute(
        Command::new(compiler)
            .args(["/INPUTCHARSET", "UTF8", "/V3"])
            .arg(format!("/DOUTPUT={}", candidate.display()))
            .arg(format!("/DRELEASE_NAME={}", args.version))
            .arg(format!(
                "/DAPP_ICON={}",
                setup.join("src").join("filesmate.ico").display()
            ))
            .arg(format!("/DPAYLOAD_INSTALL={}", install_list.display()))
            .arg(format!("/DPAYLOAD_UNINSTALL={}", uninstall_list.display()))
            .arg(format!(
                "/DSETTINGS_SEED={}",
                payload
                    .join("PreviewSettings")
                    .join("settings.json")
                    .display()
            ))
            .arg(format!("/DPAYLOAD_KIB={}", bytes.div_ceil(1024)))
            .arg(setup.join("NativeLauncherPreview.nsi")),
    )?;
    fs::rename(candidate, &output)?;
    println!(
        "{}",
        json!({"path": output, "version": args.version, "bytes": output.metadata()?.len(),
        "sha256": files::sha(&output)?, "payload_files": names.len()})
    );
    Ok(())
}

fn write_lists(
    payload: &Path,
    names: &BTreeSet<String>,
    install: &Path,
    uninstall: &Path,
) -> Result<()> {
    use std::fmt::Write;
    let mut installs = String::from("\u{feff}");
    let mut removes = String::from("\u{feff}");
    let mut directories = BTreeSet::new();
    for name in names.iter().filter(|name| name.as_str() != SEED) {
        let path = Path::new(name);
        let folder = path.parent().unwrap();
        let target = if folder.as_os_str().is_empty() {
            "$INSTDIR".into()
        } else {
            format!("$INSTDIR\\{}", nsis_path(folder))
        };
        writeln!(
            installs,
            "SetOutPath \"{target}\"\nFile \"{}\"",
            nsis_path(&payload.join(path))
        )?;
        writeln!(removes, "Delete \"$INSTDIR\\{}\"", nsis_path(path))?;
        directories.extend(
            path.ancestors()
                .skip(1)
                .filter(|path| !path.as_os_str().is_empty()),
        );
    }
    let mut directories: Vec<_> = directories.into_iter().collect();
    directories.sort_by_cached_key(|path| {
        (
            std::cmp::Reverse(path.components().count()),
            nsis_path(path),
        )
    });
    for folder in directories {
        writeln!(removes, "RMDir \"$INSTDIR\\{}\"", nsis_path(folder))?;
    }
    fs::write(install, installs)?;
    fs::write(uninstall, removes)?;
    Ok(())
}

fn nsis_path(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").replace('$', "$$")
}
