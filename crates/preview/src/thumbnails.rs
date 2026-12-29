//! Direct-child discovery and the existing decoder's isolated thumbnail entry point.
#[path = "folder_occupancy.rs"]
mod folder_occupancy;
pub use folder_occupancy::FolderOccupancy;
use folder_occupancy::Observation;
#[path = "folder_representatives.rs"]
mod folder_representatives;
use folder_representatives::Representatives;
pub use folder_representatives::bundled_file_kind;
use crate::Pixels;
use fm_contracts::{Cancel, Entry, LocatedFile};
use std::{
    io::{self, BufReader},
    path::PathBuf,
    time::{Duration, Instant},
};

pub const COVER_IMAGES: usize = 3;
pub const DISCOVERY_SLICE_ENTRIES: usize = 256;
pub const DISCOVERY_SLICE_TIME: Duration = Duration::from_millis(8);
pub const PIXEL_BYTES: usize = 1_000_000;

#[path = "cad_preview.rs"]
mod cad_preview;
#[path = "thumbnail_sources.rs"]
mod sources;
pub use sources::{Source, can_read, is_cad, is_image, is_video, source, supports_file};
pub fn same_entry(a: &Entry, b: &Entry) -> bool {
    a.file == b.file
        && a.size == b.size
        && a.modified_ms == b.modified_ms
        && a.is_dir == b.is_dir
        && a.is_link == b.is_link
}
/// Directory enumeration timestamps may lag the handle snapshot. Bind the folder
/// by its no-follow identity, then capture the version when discovery actually opens.
/// Files keep strict content-version comparison through `same_entry`.
pub fn same_source(a: &Entry, b: &Entry) -> bool {
    if a.is_dir && b.is_dir {
        a.file == b.file && a.is_link == b.is_link
    } else { same_entry(a,b) }
}
fn check(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "thumbnail cancelled",
        ))
    } else {
        Ok(())
    }
}
/// Up to three ordinary file families in natural filename order, or directory inserts for a directory-only folder.
/// No child paths, file handles, shell icons or contents are retained.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderFileTypes {
    suffixes: [[u8; 16]; COVER_IMAGES],
    directories: u8,
    count: u8,
}
impl FolderFileTypes {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.suffixes[..usize::from(self.count)].iter().map(|bytes| {
            let end = bytes.iter().position(|&v| v == 0).unwrap_or(bytes.len());
            std::str::from_utf8(&bytes[..end]).unwrap_or("")
        })
    }
    /// Directory identity is an enumeration attribute, independent of its suffix.
    pub fn entries(&self) -> impl Iterator<Item = (bool, &str)> {
        self.iter().enumerate().map(|(i, suffix)| (self.directories & (1 << i) != 0, suffix))
    }

}
#[derive(Clone)]
pub struct DiscoveryBatch {
    pub candidates: Vec<Entry>,
    pub complete: bool,
    pub scanned: usize,
    pub occupancy: FolderOccupancy,
    pub file_types: FolderFileTypes,
    pub folder_video: Option<PathBuf>,
}
/// Native enumeration encounter order chooses at most three distinct media files; only those
/// selected files are name-sorted. This is not a global lexical top-three query.
pub struct DiscoveryCursor {
    entry: Entry,
    children: Box<dyn Iterator<Item = io::Result<(PathBuf, Option<bool>)>> + Send>,
    guard: Option<fm_contracts::ReadGuard>,
    candidates: Vec<Entry>,
    scanned: usize,
    complete: bool,
    occupancy: Observation,
    representatives: Representatives,
}
impl DiscoveryCursor {
    pub fn open(entry: &Entry, cancel: &Cancel) -> io::Result<Self> {
        check(cancel)?;
        let current = fm_platform_windows::inspect(&entry.file.path)?;
        if !entry.is_dir
            || entry.is_link
            || !same_source(entry, &current)
        {
            return Err(io::Error::other("thumbnail discovery root changed"));
        }
        // The bounded idle cursor can resume across short viewport cancellation. Mutation
        // admission still cancels its own guard, and the actor releases it on owner close.
        let guard = fm_contracts::file_reads()
            .enter(&entry.file.path, true, &Cancel::default())
            .map_err(io::Error::other)?;
        let children =
            std::fs::read_dir(&entry.file.path)?.map(|child| child.map(|child| {
                // On Windows DirEntry metadata comes from the enumeration record.
                #[cfg(windows)]
                let directory = {
                    use std::os::windows::fs::MetadataExt;
                    child.metadata().ok().and_then(|m| {
                        (m.file_attributes() & 0x400 == 0 && (m.is_file() || m.is_dir()))
                            .then_some(m.is_dir())
                    })
                };
                #[cfg(not(windows))]
                let directory = child.file_type().ok().and_then(|t| (t.is_file() || t.is_dir()).then_some(t.is_dir()));
                (child.path(), directory)
            }));
        check(cancel)?;
        Ok(Self {
            entry: current,
            children: Box::new(children),
            guard: Some(guard),
            candidates: vec![],
            scanned: 0,
            complete: false,
            occupancy: Observation::default(),
            representatives: Representatives::default(),
        })
    }
    pub fn is_cancelled(&self) -> bool {
        self.guard.as_ref().is_some_and(|g| g.cancel.is_cancelled())
    }
    pub fn step(&mut self, cancel: &Cancel) -> io::Result<DiscoveryBatch> {
        self.step_with_budget(cancel, DISCOVERY_SLICE_ENTRIES, DISCOVERY_SLICE_TIME)
    }
    fn step_with_budget(
        &mut self,
        cancel: &Cancel,
        budget: usize,
        time: Duration,
    ) -> io::Result<DiscoveryBatch> {
        check(cancel)?;
        if self.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "thumbnail cursor cancelled",
            ));
        }
        let started = Instant::now();
        for _ in 0..budget {
            check(cancel)?;
            if self.is_cancelled() {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "thumbnail cursor cancelled",
                ));
            }
            if self.complete || started.elapsed() >= time {
                break;
            }
            let Some(child) = self.children.next() else {
                self.complete = true;
                self.occupancy.eof();
                break;
            };
            self.scanned = self.scanned.saturating_add(1);
            let path = match child {
                Ok((path, directory)) => {
                    self.occupancy.entry();
                    self.representatives.observe(&path, directory);
                    if directory == Some(true) { continue; }
                    path
                }
                Err(error) => { self.occupancy.entry_error(); return Err(error); }
            };
            if self.candidates.len() == COVER_IMAGES || !is_image(&path) {
                continue;
            }
            let Ok(candidate) = fm_platform_windows::inspect(&path) else {
                continue;
            };
            if candidate.is_dir
                || !can_read(&candidate)
                || self
                    .candidates
                    .iter()
                    .any(|e| e.file.id == candidate.file.id)
            {
                continue;
            }
            self.candidates.push(candidate);
            if self.candidates.len() >= COVER_IMAGES && self.scanned >= 256 {
                // Already found all cover photos; avoid scanning 100k+ entries
                // in giant image folders just for redundant representative metadata.
                self.complete = true;
                break;
            }
        }
        if !self.complete && self.scanned >= 8192 {
            // Bound discovery work on massive non-image folders (e.g. node_modules)
            // while still reaching late images past 2,048 entries.
            self.complete = true;
        }
        check(cancel)?;
        if !same_entry(
            &self.entry,
            &fm_platform_windows::inspect(&self.entry.file.path)?,
        ) {
            return Err(io::Error::other(
                "thumbnail directory changed during discovery",
            ));
        }
        let mut candidates = self.candidates.clone();
        candidates.sort_by(candidate_order);
        Ok(DiscoveryBatch {
            candidates,
            complete: self.complete,
            scanned: self.scanned,
            occupancy: self.occupancy.state(),
            // An unseen earlier family can still displace any provisional representative.
            folder_video: if self.complete {
                self.representatives.video_name().map(|name| self.entry.file.path.join(name))
            } else { None },
            file_types: if self.complete { self.representatives.finish() } else { FolderFileTypes::default() },
        })
    }
}
pub fn candidate_order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.name.cmp(&b.name))
        .then_with(|| a.file.id.volume.cmp(&b.file.id.volume))
        .then_with(|| a.file.id.object.cmp(&b.file.id.object))
        .then_with(|| a.file.path.cmp(&b.file.path))
}
/// Blocking compatibility entry point for background callers. The application actor uses
/// DiscoveryCursor::step instead, yielding after each slice and publishing partial covers.
pub fn discover(entry: &Entry, cancel: &Cancel) -> io::Result<Vec<Entry>> {
    check(cancel)?;
    let current = fm_platform_windows::inspect(&entry.file.path)?;
    if !same_source(entry, &current) || entry.is_link {
        return Err(io::Error::other("thumbnail source changed or is a link"));
    }
    if !entry.is_dir {
        return Ok(if supports_file(&entry.file.path) {
            vec![entry.clone()]
        } else {
            vec![]
        });
    }
    let mut cursor = DiscoveryCursor::open(entry, cancel)?;
    loop {
        let batch = cursor.step(cancel)?;
        if batch.complete || batch.candidates.len() == COVER_IMAGES {
            return Ok(batch.candidates);
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumbnail_discovery_video_children_are_bounded_and_nonrecursive() {
        let root = std::env::temp_dir().join(format!("thumbnail-video-{}", std::process::id()));
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("nested/only-nested.mp4"), b"owned discovery fixture").unwrap();
        std::fs::write(root.join("audio.mp3"), b"owned unsupported media").unwrap();
        for name in ["A.mp4", "B.MKV", "C.mov", "D.webm"] {
            std::fs::write(root.join(name), b"owned discovery fixture").unwrap();
        }
        std::fs::hard_link(root.join("A.mp4"), root.join("A-copy.mp4")).unwrap();
        let entry = fm_platform_windows::inspect(&root).unwrap();
        let found = discover(&entry, &Cancel::default()).unwrap();
        assert!(found.is_empty(), "folder discovery must not schedule video decoding");
        let mut cursor = DiscoveryCursor::open(&entry, &Cancel::default()).unwrap();
        loop {
            let batch = cursor.step(&Cancel::default()).unwrap();
            if batch.complete {
                assert!(batch.folder_video.as_ref().is_some_and(|p|p.parent()==Some(root.as_path())));
                assert_eq!(batch.file_types.iter().filter(|s|bundled_file_kind(s)=="video").count(), 1);
                break;
            }
        }
    }
    #[test]
    fn thumbnail_discovery_slices_and_deduplicates_hardlinks() {
        let root = std::env::temp_dir().join(format!("thumbnail-discovery-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for name in ["A.png", "B.png", "C.png", "D.png"] {
            image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 80, 160, 255]))
                .save(root.join(name))
                .unwrap();
        }
        std::fs::hard_link(root.join("A.png"), root.join("A-copy.png")).unwrap();
        let entry = fm_platform_windows::inspect(&root).unwrap();
        let mut cursor = DiscoveryCursor::open(&entry, &Cancel::default()).unwrap();
        let first = cursor
            .step_with_budget(&Cancel::default(), 1, Duration::from_secs(1))
            .unwrap();
        assert!(!first.complete);
        assert_eq!(first.candidates.len(), 1);
        let candidates = discover(&entry, &Cancel::default()).unwrap();
        assert_eq!(candidates.len(), 3);
        let ids: std::collections::HashSet<_> = candidates.iter().map(|e| e.file.id).collect();
        assert_eq!(ids.len(), 3);
        // The owned small fixture is retained under the test runner's E: TEMP directory.
    }
    #[test]
    fn native_cursor_distinguishes_empty_unsupported_children_and_error() {
        let root = std::env::temp_dir().join(format!("thumbnail-occupancy-{}", std::process::id()));
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::create_dir_all(root.join("text-only")).unwrap();
        std::fs::write(root.join("text-only/note.txt"), b"fixture").unwrap();
        let cancel = Cancel::default();
        for (name, expected) in [("empty", FolderOccupancy::Empty), ("text-only", FolderOccupancy::Nonempty)] {
            let entry = fm_platform_windows::inspect(&root.join(name)).unwrap();
            let mut cursor = DiscoveryCursor::open(&entry, &cancel).unwrap();
            let batch = cursor.step_with_budget(&cancel, 8, Duration::from_secs(1)).unwrap();
            assert!(batch.complete);
            assert_eq!(batch.occupancy, expected);
            assert!(batch.candidates.is_empty());
        }
        let entry = fm_platform_windows::inspect(&root.join("empty")).unwrap();
        let mut cursor = DiscoveryCursor::open(&entry, &cancel).unwrap();
        cursor.children = Box::new(std::iter::once(Err(io::Error::from(io::ErrorKind::PermissionDenied))));
        assert!(cursor.step(&cancel).is_err());
        // A resumed cursor cannot convert a prior enumeration error into a verified empty.
        let batch = cursor.step_with_budget(&cancel, 8, Duration::from_secs(1)).unwrap();
        assert!(batch.complete);
        assert!(batch.scanned > 0);
        assert_eq!(batch.occupancy, FolderOccupancy::Unknown);
    }
    #[test]
    fn thumbnail_discovery_reaches_images_after_2048_without_retaining_all_entries() {
        let root = std::env::temp_dir().join(format!("thumbnail-late-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let photo = root.join("late.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([40, 80, 160, 255]))
            .save(&photo)
            .unwrap();
        let entry = fm_platform_windows::inspect(&root).unwrap();
        let skip = root.join("plain.txt");
        let paths = (0..2052).map(move |i| {
            Ok((if i < 2050 {
                skip.clone()
            } else {
                photo.clone()
            }, Some(false)))
        });
        let mut cursor = DiscoveryCursor {
            entry,
            children: Box::new(paths),
            guard: None,
            candidates: vec![],
            scanned: 0,
            complete: false,
            occupancy: Observation::default(),
            representatives: Representatives::default(),
        };
        for _ in 0..8 {
            let batch = cursor
                .step_with_budget(&Cancel::default(), 256, Duration::from_secs(1))
                .unwrap();
            assert!(!batch.complete);
            assert!(batch.candidates.is_empty());
            assert_eq!(cursor.candidates.len(), 0);
        }
        let cancelled = Cancel::default();
        cancelled.cancel();
        let scanned = cursor.scanned;
        assert!(cursor.step(&cancelled).is_err());
        assert_eq!(cursor.scanned, scanned);
        let batch = cursor
            .step_with_budget(&Cancel::default(), 256, Duration::from_secs(1))
            .unwrap();
        assert!(batch.complete);
        assert_eq!(batch.candidates.len(), 1);
        assert_eq!(cursor.candidates.len(), 1);
        assert!(batch.scanned > 2048);
    }
}
pub fn read(file: &LocatedFile, edge: u32, cancel: &Cancel) -> io::Result<Pixels> {
    read_observed(file,edge,cancel,&mut |_| {})
}
pub fn read_observed(file:&LocatedFile,edge:u32,cancel:&Cancel,observe:&mut impl FnMut(crate::decoder::Metrics))->io::Result<Pixels> {
    check(cancel)?;
    let pixels = crate::image_decode::thumbnail(file, edge, cancel, observe)?;
    check(cancel)?;
    validate_pixels(&pixels, edge)?;
    Ok(pixels)
}
pub fn validate_pixels(pixels: &Pixels, edge: u32) -> io::Result<()> {
    let size = pixels.width as u64 * pixels.height as u64 * 4;
    if edge == 0
        || edge > crate::DISPLAY_EDGE
        || pixels.width == 0
        || pixels.height == 0
        || pixels.width > edge
        || pixels.height > edge
        || size > PIXEL_BYTES as u64
        || size != pixels.bgra.len() as u64
    {
        return Err(io::Error::other("thumbnail decoded pixel budget exceeded"));
    }
    Ok(())
}
/// Runs in the existing job-limited decoder. A thumbnail only needs one image.
pub(crate) fn worker_pixels(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    if !(1..=crate::DISPLAY_EDGE).contains(&edge) || !supports_file(&file.path) {
        return Err(io::Error::other("unsupported thumbnail request"));
    }
    let entry = fm_platform_windows::inspect(&file.path)?;
    if entry.file.id != file.id || entry.is_dir || !can_read(&entry) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let source = source(&file.path).ok_or(io::ErrorKind::Unsupported)?;
    let shell = || {
        fm_platform_windows::verify(file)?;
        // The local system thumbnail cache returns content, not a type icon.
        // WinRT covers remote files and handlers that return an encoded stream.
        if let Ok(pixels) = crate::video_thumbnail::read(file, edge) { return Ok(pixels); }
        let bytes = fm_platform_windows::thumbnail_preview::render_at(file, edge)?;
        crate::decode_poster_scaled(&bytes, edge, false)
    };
    let pixels = match source {
        Source::Cad => cad_preview::embedded(file, edge).or_else(|_| shell())?,
        Source::Pdf => fm_platform_windows::pdf_preview::render_sized(file, 0, edge)
            .and_then(|frame| crate::decode_poster_scaled(&frame.png, edge, false))
            .or_else(|_| shell())?,
        Source::Epub => crate::epub::package_thumbnail(file, edge, true)?,
        Source::Office => crate::epub::package_thumbnail(file, edge, false).or_else(|_| shell())?,
        Source::Audio | Source::Video | Source::Registered => shell()?,
        Source::Design => crate::additional_images::thumbnail(file, edge).or_else(|_| shell())?,
        Source::Raster => image_poster(file, edge).or_else(|_| shell())?,
    };
    fm_platform_windows::verify(file)?;
    validate_pixels(&pixels, edge)?;
    Ok(pixels)
}

#[path = "jpeg_thumbnail.rs"]
pub(crate) mod jpeg;

fn image_poster(file: &LocatedFile, edge: u32) -> io::Result<Pixels> {
    let ext = file.path.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
    if matches!(ext.as_str(), "jpg" | "jpeg" | "jfif") {
        return jpeg::thumbnail(file, edge);
    }
    if matches!(ext.as_str(), "png" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif") {
        if let Ok(fit) = crate::image_region::native_fit(file, edge) { return Ok(fit.pixels); }
    }
    let source = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&source)? != file.id || source.metadata()?.len() > crate::IMAGE_FILE_BYTES {
        return Err(io::Error::other("image poster source unavailable"));
    }
    let mut reader = image::ImageReader::new(BufReader::new(source)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let raster = crate::image_decode::thumbnail_rgba(reader.decode().map_err(io::Error::other)?, edge);
    let (width, height) = raster.dimensions();
    let mut bgra = raster.into_raw();
    for pixel in bgra.chunks_exact_mut(4) { pixel.swap(0, 2); }
    fm_platform_windows::verify(file)?;
    Ok(Pixels { width, height, bgra })
}

pub(crate) fn worker_png(file: &LocatedFile, edge: u32) -> io::Result<Vec<u8>> {
    let pixels = worker_pixels(file, edge)?;
    let mut rgba = pixels.bgra;
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(pixels.width, pixels.height, rgba)
        .ok_or_else(|| io::Error::other("invalid thumbnail pixels"))?;
    let image = image::DynamicImage::ImageRgba8(buffer);
    let mut output = io::Cursor::new(Vec::new());
    image
        .write_to(&mut output, image::ImageFormat::Png)
        .map_err(io::Error::other)?;
    let bytes = output.into_inner();
    if bytes.len() > PIXEL_BYTES {
        return Err(io::Error::other("thumbnail encoded budget exceeded"));
    }
    Ok(bytes)
}
