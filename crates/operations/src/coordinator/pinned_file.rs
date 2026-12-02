//! A plain file with a live read lease excluding concurrent data writers.
use super::*;

pub(super) struct PinnedFile {
    pub(super) input: File,
    facts: source_snapshot::Facts,
}

impl PinnedFile {
    pub(super) fn for_copy(source: &LocatedFile) -> io::Result<Option<Self>> {
        Self::open(source, false)
    }

    pub(super) fn for_recycle(source: &LocatedFile) -> io::Result<Option<Self>> {
        Self::open(source, true)
    }

    fn open(source: &LocatedFile, share_rename: bool) -> io::Result<Option<Self>> {
        const MIN_BYTES: u64 = 4 * 1024 * 1024;
        const SPECIAL: u32 = 0x10 | 0x40 | 0x200 | 0x400 | 0x800 | 0x4000;
        if !source_snapshot::local_fixed_path(&source.path) {
            return Ok(None);
        }
        let facts = source_snapshot::read_path(&source.path)?;
        if facts.bytes < MIN_BYTES || facts.attributes & SPECIAL != 0 {
            return Ok(None);
        }
        let input = if share_rename {
            let Ok(volume) = platform::ntfs::volume(&source.path) else {
                return Ok(None);
            };
            if volume.serial != facts.id.volume || !volume.filesystem.eq_ignore_ascii_case("NTFS") {
                return Ok(None);
            }
            // FILE_SHARE_DELETE permits the Shell to rename this file into the bin.
            fs::OpenOptions::new()
                .read(true)
                .share_mode(5)
                .custom_flags(0x0020_0000)
                .open(&source.path)?
        } else {
            platform::source_lease(&source.path, false)?
        };
        if facts.id != source.id || source_snapshot::read(&input)? != facts {
            return Err(error("captured source changed"));
        }
        if !streams::list(&input)?.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self { input, facts }))
    }

    pub(super) fn bytes(&self) -> u64 {
        self.facts.bytes
    }

    pub(super) fn unchanged(&self) -> io::Result<bool> {
        Ok(source_snapshot::read(&self.input)? == self.facts
            && streams::list(&self.input)?.is_empty())
    }
}
