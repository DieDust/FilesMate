use super::codec::{self, Failed, PdfStats, Settings, Trial};
use fm_contracts::{Cancel, FileId, LocatedFile};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Pdf,
    Png,
    Jpeg,
    Webp,
}

impl Kind {
    pub fn detect(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "pdf" => Some(Self::Pdf),
            "png" => Some(Self::Png),
            "jpg" | "jpeg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }

    pub fn default_extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
        }
    }
}

#[derive(Clone)]
pub(super) struct Source {
    pub path: PathBuf,
    pub kind: Option<Kind>,
    id: Option<FileId>,
}

impl Source {
    pub fn new(path: PathBuf) -> Self {
        let kind = Kind::detect(&path);
        Self {
            path,
            kind,
            id: None,
        }
    }
}

impl From<LocatedFile> for Source {
    fn from(file: LocatedFile) -> Self {
        Self {
            id: Some(file.id),
            ..Self::new(file.path)
        }
    }
}

#[derive(Default)]
pub(super) enum FileResult {
    #[default]
    Pending,
    Unsupported,
    Preview(Trial),
    Unchanged {
        before: u64,
        pdf: Option<PdfStats>,
    },
    Saved {
        path: PathBuf,
        before: u64,
        after: u64,
        pdf: Option<PdfStats>,
    },
    Error(Failed),
}

impl FileResult {
    pub fn sizes(&self) -> Option<(u64, u64)> {
        match self {
            Self::Preview(trial) => Some((trial.before(), trial.after)),
            Self::Unchanged { before, .. } => Some((*before, *before)),
            Self::Saved { before, after, .. } => Some((*before, *after)),
            _ => None,
        }
    }

    pub fn pdf(&self) -> Option<PdfStats> {
        match self {
            Self::Preview(trial) => trial.pdf,
            Self::Unchanged { pdf, .. } | Self::Saved { pdf, .. } => *pdf,
            _ => None,
        }
    }

    pub fn process(
        self,
        source: &Source,
        settings: Settings,
        destination: Option<&Destination>,
        cancel: &Cancel,
    ) -> Self {
        if matches!(self, Self::Saved { .. }) || cancel.is_cancelled() {
            return self;
        }
        let trial = match self {
            Self::Preview(trial) if destination.is_some() && trial.settings == settings => {
                Ok(trial)
            }
            unchanged @ Self::Unchanged { .. } if destination.is_some() => return unchanged,
            _ => codec::encode(&source.path, source.id, settings, cancel),
        };
        let trial = match trial {
            Ok(trial) => trial,
            Err(Failed::Cancelled) => return Self::Pending,
            Err(error) => return Self::Error(error),
        };
        let before = trial.before();
        let after = trial.after;
        if after >= before {
            return Self::Unchanged {
                before,
                pdf: trial.pdf,
            };
        }
        let Some(destination) = destination else {
            return Self::Preview(trial);
        };
        match destination.save(&source.path, &trial, cancel) {
            Ok(path) => Self::Saved {
                path,
                before,
                after,
                pdf: trial.pdf,
            },
            Err(Failed::Cancelled) => Self::Pending,
            Err(error) => Self::Error(error),
        }
    }
}

pub(super) fn copy_name(source: &Path, number: usize, extension: &str) -> PathBuf {
    let mut name = source.file_stem().unwrap_or_default().to_os_string();
    name.push("-compressed");
    if number > 1 {
        name.push(format!(" ({number})"));
    }
    let original = source.extension().filter(|old| {
        Kind::detect(source).is_some_and(|kind| {
            kind.default_extension() == extension
                && (kind == Kind::Jpeg || old.eq_ignore_ascii_case(extension))
        })
    });
    name.push(".");
    name.push(original.unwrap_or_else(|| std::ffi::OsStr::new(extension)));
    PathBuf::from(name)
}

#[derive(Clone)]
pub(super) enum Destination {
    Single(PathBuf),
    Batch(Option<PathBuf>),
}

impl Destination {
    fn save(&self, source: &Path, trial: &Trial, cancel: &Cancel) -> Result<PathBuf, Failed> {
        let dir = match self {
            Self::Single(path) => {
                trial.save(source, path, cancel)?;
                return Ok(path.clone());
            }
            Self::Batch(Some(dir)) => dir.as_path(),
            Self::Batch(None) => source.parent().ok_or(Failed::Destination)?,
        };
        for number in 1..=4096 {
            if cancel.is_cancelled() {
                return Err(Failed::Cancelled);
            }
            let path = dir.join(copy_name(source, number, trial.settings.extension()));
            if path.try_exists().map_err(|_| Failed::Destination)? {
                continue;
            }
            match trial.save(source, &path, cancel) {
                Ok(()) => return Ok(path),
                Err(Failed::Exists) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(Failed::Exists)
    }
}
