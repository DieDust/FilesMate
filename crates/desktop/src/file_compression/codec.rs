//! Trial output stays on disk until the user saves it or edits the parameters.
mod pdf;
mod raster;

use fm_contracts::{Cancel, FileId};
use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, ErrorKind, Read, Write},
    path::Path,
    time::SystemTime,
};
use tempfile::{NamedTempFile, TempPath};

pub(super) const MAX_EDGE: u32 = 18_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ImageSettings {
    pub quality: u8,
    pub edge: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PngEffort {
    Fast,
    Balanced,
    Small,
    Indexed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PdfProfile {
    Balanced,
    Small,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Settings {
    Pdf(Option<ImageSettings>),
    PdfPreset(PdfProfile),
    Png(PngEffort),
    Jpeg(ImageSettings),
    Webp(ImageSettings),
}

impl Settings {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf(_) | Self::PdfPreset(_) => "pdf",
            Self::Png(_) => "png",
            Self::Jpeg(_) => "jpg",
            Self::Webp(_) => "webp",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PdfStats {
    pub images: usize,
    pub changed: usize,
    pub ghostscript: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failed {
    Size,
    DecodeBudget,
    UnsupportedVariant,
    Invalid,
    Destination,
    Exists,
    SourceChanged,
    Temporary,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SourceStamp {
    id: FileId,
    length: u64,
    modified: SystemTime,
}

fn open_source(path: &Path) -> Result<(File, SourceStamp), Failed> {
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        open.share_mode(1); // FILE_SHARE_READ
    }
    let file = open.open(path).map_err(|_| Failed::Invalid)?;
    let metadata = file.metadata().map_err(|_| Failed::Invalid)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(Failed::Invalid);
    }
    let stamp = SourceStamp {
        id: fm_platform_windows::identity(&file).map_err(|_| Failed::Invalid)?,
        length: metadata.len(),
        modified: metadata.modified().map_err(|_| Failed::Invalid)?,
    };
    Ok((file, stamp))
}

pub(super) struct Trial {
    pub settings: Settings,
    source: SourceStamp,
    pub after: u64,
    pub pdf: Option<PdfStats>,
    output: TempPath,
}

impl Trial {
    pub fn before(&self) -> u64 {
        self.source.length
    }

    pub fn save(&self, source: &Path, destination: &Path, cancel: &Cancel) -> Result<(), Failed> {
        check_cancel(cancel)?;
        let (_input, stamp) = open_source(source).map_err(|_| Failed::SourceChanged)?;
        if stamp != self.source {
            return Err(Failed::SourceChanged);
        }
        let directory = destination.parent().ok_or(Failed::Destination)?;
        // Stage beside the destination for an atomic, non-overwriting commit.
        let mut staged = NamedTempFile::new_in(directory).map_err(|_| Failed::Destination)?;
        let mut encoded = File::open(&self.output).map_err(|_| Failed::Temporary)?;
        {
            let mut spool = [0; 64 * 1024];
            loop {
                check_cancel(cancel)?;
                let count = encoded.read(&mut spool).map_err(|_| Failed::Temporary)?;
                if count == 0 {
                    break;
                }
                staged
                    .write_all(&spool[..count])
                    .map_err(|_| Failed::Destination)?;
            }
        }
        staged
            .as_file()
            .sync_all()
            .map_err(|_| Failed::Destination)?;
        check_cancel(cancel)?;
        staged.persist_noclobber(destination).map_err(|error| {
            if error.error.kind() == ErrorKind::AlreadyExists {
                Failed::Exists
            } else {
                Failed::Destination
            }
        })?;
        Ok(())
    }
}

pub(super) fn encode(
    source: &Path,
    expected: Option<FileId>,
    settings: Settings,
    cancel: &Cancel,
) -> Result<Trial, Failed> {
    check_cancel(cancel)?;
    let (input, stamp) = open_source(source)?;
    if expected.is_some_and(|id| stamp.id != id) {
        return Err(Failed::SourceChanged);
    }
    let mut output = tempfile::Builder::new()
        .prefix("FilesMate-compression-")
        .tempfile()
        .map_err(|_| Failed::Temporary)?;
    let mut buffer = BufWriter::new(output.as_file_mut());
    let (pages, pdf) = match settings {
        Settings::Pdf(images) => {
            let (pages, stats) = pdf::write(input, &mut buffer, images, cancel)?;
            (Some(pages), stats)
        }
        Settings::PdfPreset(profile) => {
            let (pages, stats) = pdf::write_profile(source, input, &mut buffer, profile, cancel)?;
            (Some(pages), Some(stats))
        }
        Settings::Png(effort) => {
            raster::write_png(input, &mut buffer, effort, cancel)?;
            (None, None)
        }
        Settings::Jpeg(options) => {
            raster::write_jpeg(input, &mut buffer, options, cancel)?;
            (None, None)
        }
        Settings::Webp(options) => {
            raster::write_webp(input, &mut buffer, options, cancel)?;
            (None, None)
        }
    };
    buffer.flush().map_err(|_| Failed::Temporary)?;
    drop(buffer);
    check_cancel(cancel)?;
    let after = output
        .as_file()
        .metadata()
        .map_err(|_| Failed::Temporary)?
        .len();
    if after == 0 {
        return Err(Failed::Invalid);
    }
    if let Some(pages) = pages
        && pdf::load(output.reopen().map_err(|_| Failed::Temporary)?)?
            .get_pages()
            .len()
            != pages
    {
        return Err(Failed::Invalid);
    }
    check_cancel(cancel)?;
    Ok(Trial {
        settings,
        source: stamp,
        after,
        pdf,
        output: output.into_temp_path(),
    })
}

fn check_cancel(cancel: &Cancel) -> Result<(), Failed> {
    if cancel.is_cancelled() {
        Err(Failed::Cancelled)
    } else {
        Ok(())
    }
}
