//! Adapter for the locally installed pdfwrite engine.
use super::{Failed, PdfProfile, check_cancel, load};
use fm_contracts::Cancel;
use lopdf::{Document, Object};
use std::{
    ffi::OsString,
    fs::{self, File},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

pub(super) struct Engine {
    executable: PathBuf,
    resources: OsString,
}

impl Engine {
    fn from_installation(root: &Path) -> Option<Self> {
        if !root.is_absolute() {
            return None;
        }
        let resolved = root.canonicalize().ok()?;
        let executable = root.join("bin/gswin64c.exe").canonicalize().ok()?;
        if !executable.starts_with(&resolved) || !root.join("bin/gsdll64.dll").is_file() {
            return None;
        }
        // Ghostscript resolves font resources through its own path parser.
        // Keep the installation spelling here so it receives normal DOS paths.
        let resources = std::env::join_paths(
            ["Resource/Init", "Resource", "lib"]
                .into_iter()
                .map(|leaf| root.join(leaf))
                .filter(|path| path.is_dir()),
        )
        .ok()?;
        Some(Self {
            executable,
            resources,
        })
    }
}

pub(super) fn installed() -> Option<&'static Engine> {
    static ENGINE: OnceLock<Option<Engine>> = OnceLock::new();
    ENGINE.get_or_init(discover).as_ref()
}

fn discover() -> Option<Engine> {
    for key in ["ProgramW6432", "ProgramFiles"] {
        let Some(path) = std::env::var_os(key) else {
            continue;
        };
        let Ok(versions) = fs::read_dir(PathBuf::from(path).join("gs")) else {
            continue;
        };
        let mut locations: Vec<_> = versions
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let version = name
                    .to_str()?
                    .strip_prefix("gs")?
                    .split('.')
                    .map(str::parse::<u16>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                (version.first().copied()? >= 10).then(|| (version, entry.path()))
            })
            .collect();
        locations.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        if let Some(engine) = locations
            .iter()
            .find_map(|(_, root)| Engine::from_installation(root))
        {
            return Some(engine);
        }
    }
    let apps = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
    ["FS PDF Compressor", "FS-PDF-Compressor"]
        .iter()
        .find_map(|name| Engine::from_installation(&apps.join(name).join("_internal/ghostscript")))
}

pub(super) fn can_rewrite(document: &Document) -> bool {
    document.catalog().is_ok_and(|catalog| {
        ![
            b"AcroForm".as_slice(),
            b"Collection",
            b"StructTreeRoot",
            b"AF",
        ]
        .iter()
        .any(|key| catalog.has(key))
            && !catalog
                .get_deref(b"Names", document)
                .is_ok_and(|names| names.as_dict().is_ok_and(|dict| dict.has(b"EmbeddedFiles")))
    })
}

pub(super) struct Candidate {
    _directory: tempfile::TempDir,
    path: PathBuf,
}

impl Candidate {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) fn compress(
    engine: &Engine,
    source: &Path,
    original: &Document,
    profile: PdfProfile,
    cancel: &Cancel,
) -> Result<Candidate, Failed> {
    check_cancel(cancel)?;
    let directory = tempfile::Builder::new()
        .prefix("FilesMate-pdfwrite-")
        .tempdir()
        .map_err(|_| Failed::Temporary)?;
    let path = directory.path().join("candidate.pdf");
    let mut output = OsString::from("-sOutputFile=");
    output.push(path.as_os_str());
    let mut process = Command::new(&engine.executable);
    process
        .creation_flags(0x08000000)
        .current_dir(engine.executable.parent().ok_or(Failed::Invalid)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("GS_OPTIONS")
        .env_remove("GS_FONTPATH")
        .env_remove("GS_LIB");
    if !engine.resources.is_empty() {
        process.env("GS_LIB", &engine.resources);
    }
    let preset = match profile {
        PdfProfile::Balanced => "-dPDFSETTINGS=/ebook",
        PdfProfile::Small => "-dPDFSETTINGS=/screen",
    };
    let mut child = process
        .args([
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dQUIET",
            "-sDEVICE=pdfwrite",
            "-dCompatibilityLevel=1.7",
            "-dPrinted=false",
            "-dWantsOptionalContent=true",
            "-dPreserveMarkedContent=true",
            preset,
            "-sColorConversionStrategy=LeaveColorUnchanged",
        ])
        .arg(output)
        .arg("-f")
        .arg(source)
        .spawn()
        .map_err(|_| Failed::Invalid)?;
    let start = Instant::now();
    loop {
        if cancel.is_cancelled() || start.elapsed() >= Duration::from_secs(180) {
            let _ = child.kill();
            let _ = child.wait();
            return if cancel.is_cancelled() {
                Err(Failed::Cancelled)
            } else {
                Err(Failed::Invalid)
            };
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(Failed::Invalid),
            Ok(None) => thread::sleep(Duration::from_millis(35)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failed::Invalid);
            }
        }
    }
    let file = File::open(&path).map_err(|_| Failed::Invalid)?;
    let before = fs::metadata(source)
        .map_err(|_| Failed::SourceChanged)?
        .len();
    let after = file.metadata().map_err(|_| Failed::Invalid)?.len();
    if after == 0 || after >= before {
        return Err(Failed::Invalid);
    }
    let rewritten = load(file)?;
    let pages = original.get_pages().len() as u32;
    if rewritten.get_pages().len() != pages as usize
        || outline_titles(original) != outline_titles(&rewritten)
    {
        return Err(Failed::Invalid);
    }
    for page in [1, pages.div_ceil(2), pages] {
        check_cancel(cancel)?;
        if let Ok(before) = original.extract_text(&[page])
            && !before.trim().is_empty()
        {
            let after = rewritten
                .extract_text(&[page])
                .map_err(|_| Failed::Invalid)?;
            if before.split_whitespace().ne(after.split_whitespace()) {
                return Err(Failed::Invalid);
            }
        }
    }
    Ok(Candidate {
        _directory: directory,
        path,
    })
}

fn outline_titles(document: &Document) -> Vec<Vec<u8>> {
    let mut titles: Vec<_> = document
        .objects
        .values()
        .filter_map(|object| {
            let dict = object.as_dict().ok()?;
            if !dict.has(b"Parent") || !(dict.has(b"A") || dict.has(b"Dest") || dict.has(b"First"))
            {
                return None;
            }
            dict.get_deref(b"Title", document)
                .ok()
                .and_then(|title| match title {
                    Object::String(title, _) => Some(title.clone()),
                    _ => None,
                })
        })
        .collect();
    titles.sort();
    titles
}
