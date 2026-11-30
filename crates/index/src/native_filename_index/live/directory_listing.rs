//! Stream names and attributes from one ordinary directory handle.
use super::physical_directory;
use std::{
    ffi::{OsString, c_void},
    fs::{self, File, OpenOptions, ReadDir},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};

const BUFFER_WORDS: usize = 8 * 1024;
const MAX_BUFFERS: usize = 16;
const FILE_ATTRIBUTE_TAG_INFO: i32 = 9;
const FILE_FULL_DIRECTORY_INFO: i32 = 14;
const FILE_FULL_DIR_INFO_NAME_OFFSET: usize = 68;
const NO_MORE_FILES: i32 = 18;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: i32,
        buffer: *mut c_void,
        size: u32,
    ) -> i32;
}

pub(super) struct Buffers {
    available: Vec<Box<[u64]>>,
    remaining: usize,
}

impl Buffers {
    pub(super) fn new(batched: bool) -> Self {
        Self {
            available: Vec::new(),
            remaining: if batched { MAX_BUFFERS } else { 0 },
        }
    }

    fn take(&mut self) -> Option<Box<[u64]>> {
        self.available.pop().or_else(|| {
            self.remaining = self.remaining.checked_sub(1)?;
            Some(vec![0; BUFFER_WORDS].into_boxed_slice())
        })
    }
}

pub(super) struct Listing(ListingKind);

enum ListingKind {
    Standard(ReadDir),
    Batched(Batched),
}

pub(super) enum Row {
    Standard(fs::DirEntry),
    Batched { name: OsString, attributes: u32 },
}

impl Row {
    pub(super) fn into_parts(self) -> (OsString, io::Result<u32>) {
        let (name, attributes) = match self {
            Self::Standard(entry) => (
                entry.file_name(),
                entry.metadata().map(|m| m.file_attributes()),
            ),
            Self::Batched { name, attributes } => (name, Ok(attributes)),
        };
        super::io_budget::read(96 + name.encode_wide().count() * 2);
        (name, attributes)
    }
}

impl Listing {
    pub(super) fn open(path: &Path, buffers: &mut Buffers) -> io::Result<Self> {
        if let Some(mut buffer) = buffers.take() {
            match Batched::open(path, &mut buffer) {
                Ok((file, has_rows)) => {
                    return Ok(Self(ListingKind::Batched(Batched {
                        file,
                        buffer,
                        offset: has_rows.then_some(0),
                        finished: !has_rows,
                    })));
                }
                Err(_) => buffers.available.push(buffer),
            }
        }
        // Preserve enumeration on filesystems and handles that do not offer
        // the bulk data class. Both paths inspect the leaf without following it.
        require_directory(fs::symlink_metadata(path)?.file_attributes())?;
        fs::read_dir(path).map(|reader| Self(ListingKind::Standard(reader)))
    }

    pub(super) fn close(self, buffers: &mut Buffers) {
        if let ListingKind::Batched(listing) = self.0 {
            buffers.available.push(listing.buffer);
        }
    }

    pub(super) fn identity(&self) -> Option<fm_contracts::FileId> {
        match &self.0 {
            ListingKind::Batched(listing) => fm_platform_windows::identity(&listing.file).ok(),
            ListingKind::Standard(_) => None,
        }
    }
}

impl Iterator for Listing {
    type Item = io::Result<Row>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            ListingKind::Standard(entries) => entries.next().map(|entry| entry.map(Row::Standard)),
            ListingKind::Batched(entries) => match entries.next_row() {
                Ok(row) => row.map(Ok),
                Err(error) => {
                    entries.finished = true;
                    Some(Err(error))
                }
            },
        }
    }
}

struct Batched {
    file: File,
    buffer: Box<[u64]>,
    offset: Option<usize>,
    finished: bool,
}

impl Batched {
    fn open(path: &Path, buffer: &mut [u64]) -> io::Result<(File, bool)> {
        const LIST_DIRECTORY: u32 = 1;
        const SHARE_ALL: u32 = 1 | 2 | 4;
        const READ_ATTRIBUTES: u32 = 0x80;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let file = OpenOptions::new()
            .access_mode(LIST_DIRECTORY | READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
            .open(path)?;
        let mut tag = [0u32; 2];
        // Only the attributes are needed to reject a replaced/reparse
        // directory. Avoid the size, times and identity queries of metadata().
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(), FILE_ATTRIBUTE_TAG_INFO, tag.as_mut_ptr().cast(),
                size_of::<[u32; 2]>() as u32,
            )
        } == 0 { return Err(io::Error::last_os_error()); }
        require_directory(tag[0])?;
        let has_rows = Self::read_page(&file, buffer)?;
        Ok((file, has_rows))
    }

    fn read_page(file: &File, buffer: &mut [u64]) -> io::Result<bool> {
        // The initialized, aligned buffer is exclusively borrowed for this
        // synchronous Win32 call and remains alive through record decoding.
        if unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_FULL_DIRECTORY_INFO,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(buffer) as u32,
            )
        } != 0
        {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(NO_MORE_FILES) {
            Ok(false)
        } else {
            Err(error)
        }
    }

    fn next_row(&mut self) -> io::Result<Option<Row>> {
        while !self.finished {
            if self.offset.is_none() {
                if !Self::read_page(&self.file, &mut self.buffer)? {
                    self.finished = true;
                    break;
                }
                self.offset = Some(0);
            }
            let offset = self.offset.unwrap();
            let (row, next) = decode(&self.buffer, offset)?;
            self.offset = next;
            if let Some(row) = row {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
}

fn require_directory(attributes: u32) -> io::Result<()> {
    if !physical_directory(attributes) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Directory replaced or redirected",
        ));
    }
    Ok(())
}

fn decode(buffer: &[u64], offset: usize) -> io::Result<(Option<Row>, Option<usize>)> {
    const NAME: usize = FILE_FULL_DIR_INFO_NAME_OFFSET;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid directory listing record",
        )
    };
    // A u64 slice is initialized and aligned for all byte and UTF-16 views.
    let page = unsafe {
        std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), std::mem::size_of_val(buffer))
    };
    let record = page
        .get(offset..)
        .filter(|row| row.len() >= NAME && offset.is_multiple_of(8))
        .ok_or_else(invalid)?;
    let field = |start| u32::from_le_bytes(record[start..start + 4].try_into().unwrap());
    let step = field(0) as usize;
    if step != 0 && (step < NAME || step > record.len() - NAME || !step.is_multiple_of(8)) {
        return Err(invalid());
    }
    let size = field(60) as usize;
    let bound = if step == 0 { record.len() } else { step };
    if size == 0 || !size.is_multiple_of(2) || size > bound - NAME {
        return Err(invalid());
    }
    let name =
        unsafe { std::slice::from_raw_parts(record[NAME..].as_ptr().cast::<u16>(), size / 2) };
    let next = (step != 0).then_some(offset + step);
    let row = (name != [46] && name != [46, 46]).then(|| Row::Batched {
        name: OsString::from_wide(name),
        attributes: field(56),
    });
    Ok((row, next))
}
