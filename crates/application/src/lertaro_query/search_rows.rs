use fm_contracts::{DirectoryRow, Entry, LoadState, LocatedFile, RowId};
#[cfg(feature = "experimental-native-filename-index")]
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
#[cfg(feature = "experimental-native-filename-index")]
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Rows {
    pub(super) inline: Vec<DirectoryRow>,
    #[cfg(feature = "experimental-native-filename-index")]
    spill: Option<Spill>,
}

pub(super) fn result_row(index: usize, entry: Entry) -> DirectoryRow {
    DirectoryRow {
        tree_lines: None,
        id: RowId(index as i64 + 1),
        entry,
        depth: 0,
        expanded: false,
        selected: false,
        available: true,
        state: LoadState::Complete,
    }
}

impl From<Vec<DirectoryRow>> for Rows {
    fn from(inline: Vec<DirectoryRow>) -> Self {
        Self { inline, ..Self::default() }
    }
}

impl Rows {
    pub fn is_empty(&self) -> bool { self.len() == 0 }

    #[cfg(feature = "experimental-native-filename-index")]
    pub fn is_inline(&self) -> bool { self.spill.is_none() }

    #[cfg(feature = "experimental-native-filename-index")]
    pub fn same_contents(&self, new: &Self) -> bool {
        match (&self.spill, &new.spill) {
            (Some(old), Some(new)) => old.len == new.len && old.digest == new.digest,
            (None, None) => self.inline.len() == new.inline.len()
                && self.inline.iter().zip(&new.inline).all(|(old, new)| old.entry == new.entry),
            _ => false,
        }
    }

    pub fn len(&self) -> usize {
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(spill) = &self.spill {
            return spill.len;
        }
        self.inline.len()
    }

    pub fn clear(&mut self) { *self = Self::default(); }

    pub fn page(&self, start: usize, count: usize) -> Result<Vec<DirectoryRow>, String> {
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(spill) = &self.spill {
            return spill.read(start, count).map_err(|error| error.to_string());
        }
        Ok(self.inline.iter().skip(start).take(count).cloned().collect())
    }

    pub fn at(&self, index: usize) -> Option<DirectoryRow> {
        #[cfg(feature = "experimental-native-filename-index")]
        if self.spill.is_some() {
            return self.page(index, 1).ok()?.pop();
        }
        self.inline.get(index).cloned()
    }

    pub fn find(&self, id: RowId) -> Option<(usize, DirectoryRow)> {
        #[cfg(feature = "experimental-native-filename-index")]
        if self.spill.is_some() {
            let index = usize::try_from(id.0.checked_sub(1)?).ok()?;
            return Some((index, self.at(index)?));
        }
        self.inline.iter().enumerate().find(|(_, row)| row.id == id)
            .map(|(index, row)| (index, row.clone()))
    }

    pub fn file_kind(&self, file: &LocatedFile, viewport_start: usize) -> Option<bool> {
        let matches = |row: &DirectoryRow| row.available && row.entry.file == *file;
        #[cfg(feature = "experimental-native-filename-index")]
        if self.spill.is_some() {
            // Nearby pages come first, without substituting another identity.
            const PAGE: usize = fm_contracts::MAX_PAGE;
            return std::iter::once(viewport_start).chain((0..self.len()).step_by(PAGE))
                .find_map(|start| self.page(start, PAGE).ok().and_then(|rows| {
                    rows.iter().find(|row| matches(row)).map(|row| row.entry.is_dir)
                }));
        }
        let _ = viewport_start;
        self.inline.iter().find(|row| matches(row)).map(|row| row.entry.is_dir)
    }
}

#[cfg(feature = "experimental-native-filename-index")]
const CHECKPOINT: usize = 64;

#[cfg(feature = "experimental-native-filename-index")]
struct Spill {
    reader: Mutex<BufReader<std::fs::File>>,
    offsets: Vec<u64>,
    len: usize,
    digest: [u8; 32],
}

#[cfg(feature = "experimental-native-filename-index")]
impl Spill {
    fn read(&self, start: usize, count: usize) -> io::Result<Vec<DirectoryRow>> {
        if start >= self.len || count == 0 {
            return Ok(Vec::new());
        }
        let mut reader = self.reader.lock().map_err(|_| io::Error::other("Search result cache unavailable"))?;
        let first = start / CHECKPOINT;
        reader.seek(SeekFrom::Start(self.offsets[first]))?;
        let end = self.len.min(start.saturating_add(count));
        let mut line = String::new();
        let mut rows = Vec::with_capacity(end - start);
        for index in first * CHECKPOINT..end {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Err(io::Error::other("Search result cache ended early"));
            }
            if index >= start {
                rows.push(result_row(index, serde_json::from_str(&line)?));
            }
        }
        Ok(rows)
    }
}

#[cfg(feature = "experimental-native-filename-index")]
mod sorting {
    use super::*;
    use fm_contracts::Cancel;
    use sha2::{Digest, Sha256};
    use std::{cmp::Ordering, collections::BinaryHeap, io::{BufWriter, Write}};
    use tempfile::TempPath;

    const RUN_ENTRIES: usize = 4096;
    const MERGE_FAN_IN: usize = 32;
    type Order<'a> = dyn Fn(&Entry, &Entry) -> Ordering + 'a;

    pub(in super::super) struct Sorter<'a> {
        order: &'a Order<'a>,
        entries: Vec<Entry>,
        runs: Vec<TempPath>,
    }

    impl<'a> Sorter<'a> {
        pub fn new(order: &'a Order<'a>) -> Self {
            Self { order, entries: Vec::new(), runs: Vec::new() }
        }

        pub fn push(&mut self, entry: Entry) -> io::Result<()> {
            if self.entries.len() == RUN_ENTRIES {
                self.flush()?;
            }
            self.entries.push(entry);
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.entries.sort_unstable_by(self.order);
            let mut file = tempfile::NamedTempFile::new()?;
            {
                let mut writer = BufWriter::new(file.as_file_mut());
                for entry in self.entries.drain(..) {
                    serde_json::to_writer(&mut writer, &entry)?;
                    writer.write_all(b"\n")?;
                }
                writer.flush()?;
            }
            self.runs.push(file.into_temp_path());
            Ok(())
        }

        pub fn finish(mut self, cancel: &Cancel) -> io::Result<Rows> {
            if self.runs.is_empty() {
                self.entries.sort_unstable_by(self.order);
                let inline = self.entries.into_iter().enumerate().map(|(index, entry)| result_row(index, entry)).collect::<Vec<_>>();
                return Ok(Rows::from(inline));
            }
            self.flush()?;
            while self.runs.len() > MERGE_FAN_IN {
                let mut merged = Vec::new();
                while !self.runs.is_empty() {
                    let group = self.runs.drain(..self.runs.len().min(MERGE_FAN_IN)).collect::<Vec<_>>();
                    let mut file = tempfile::NamedTempFile::new()?;
                    merge(&group, file.as_file_mut(), self.order, cancel, false)?;
                    merged.push(file.into_temp_path());
                }
                self.runs = merged;
            }
            let mut file = tempfile::tempfile()?;
            let (len, offsets, digest) = merge(&self.runs, &mut file, self.order, cancel, true)?;
            Ok(Rows { inline: Vec::new(), spill: Some(Spill {
                reader: Mutex::new(BufReader::new(file)), offsets, len, digest,
            }) })
        }
    }

    struct Cursor {
        reader: BufReader<std::fs::File>,
        line: String,
    }
    impl Cursor {
        fn next(&mut self) -> io::Result<Option<Entry>> {
            self.line.clear();
            if self.reader.read_line(&mut self.line)? == 0 { return Ok(None); }
            Ok(Some(serde_json::from_str(&self.line)?))
        }
    }

    struct Head<'a> {
        cursor: usize,
        entry: Entry,
        order: &'a Order<'a>,
    }
    impl Ord for Head<'_> {
        fn cmp(&self, other: &Self) -> Ordering { (self.order)(&other.entry, &self.entry) }
    }
    impl PartialOrd for Head<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
    }
    impl PartialEq for Head<'_> {
        fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal }
    }
    impl Eq for Head<'_> {}

    fn merge(
        runs: &[TempPath],
        output: &mut std::fs::File,
        order: &Order<'_>,
        cancel: &Cancel,
        checkpoints: bool,
    ) -> io::Result<(usize, Vec<u64>, [u8; 32])> {
        let mut cursors = Vec::with_capacity(runs.len());
        let mut heads = BinaryHeap::with_capacity(runs.len());
        for (cursor, path) in runs.iter().enumerate() {
            let mut source = Cursor { reader: BufReader::new(std::fs::File::open(path)?), line: String::new() };
            if let Some(entry) = source.next()? {
                heads.push(Head { cursor, order, entry });
            }
            cursors.push(source);
        }
        let mut writer = BufWriter::new(output);
        let mut offsets = Vec::new();
        let mut len = 0;
        let mut position = 0;
        let mut buffer = Vec::new();
        let mut digest = Sha256::new();
        while let Some(head) = heads.pop() {
            if cancel.is_cancelled() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "Search cancelled"));
            }
            if checkpoints && len % CHECKPOINT == 0 { offsets.push(position); }
            buffer.clear();
            serde_json::to_writer(&mut buffer, &head.entry)?;
            buffer.push(b'\n');
            writer.write_all(&buffer)?;
            if checkpoints { digest.update(&buffer); }
            position += buffer.len() as u64;
            len += 1;
            if let Some(entry) = cursors[head.cursor].next()? {
                heads.push(Head { entry, ..head });
            }
        }
        writer.flush()?;
        Ok((len, offsets, digest.finalize().into()))
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) use sorting::Sorter;
