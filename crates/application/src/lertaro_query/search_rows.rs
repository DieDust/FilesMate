use fm_contracts::{DirectoryRow, Entry, LoadState, LocatedFile, RowId};
#[cfg(feature = "experimental-native-filename-index")]
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
#[cfg(feature = "experimental-native-filename-index")]
use std::sync::{Arc, Mutex};
#[cfg(feature = "experimental-native-filename-index")]
mod name_order;

#[derive(Clone, Default)]
pub(super) struct Rows {
    pub(super) inline: Vec<DirectoryRow>,
    #[cfg(feature = "experimental-native-filename-index")]
    spill: Option<Arc<Spill>>,
    #[cfg(feature = "experimental-native-filename-index")]
    names: Option<Arc<name_order::NameOrder>>,
    #[cfg(feature = "experimental-native-filename-index")]
    pub(super) descending: bool,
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
        if self.descending != new.descending { return false; }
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

    #[cfg(feature = "experimental-native-filename-index")]
    pub fn set_name_direction(&mut self, descending: bool) -> bool {
        if self.names.is_none() { return false; }
        self.descending = descending;
        true
    }

    pub fn alphabet_sections(&self) -> fm_directory::alphabet_jump::Sections {
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(names) = &self.names { return names.sections(self.descending); }
        let mut sections = fm_directory::alphabet_jump::Sections::default();
        for (index, row) in self.inline.iter().enumerate() {
            if row.available { sections.add(&row.entry.name, index, row.entry.is_dir); }
        }
        sections
    }

    pub fn page(&self, start: usize, count: usize) -> Result<Vec<DirectoryRow>, String> {
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(names) = self.names.as_ref().filter(|_| self.descending) {
            let end = self.len().min(start.saturating_add(count));
            if let Some(spill) = &self.spill {
                return spill.read_descending(start..end, names).map_err(|error| error.to_string());
            }
            return Ok((start..end).map(|index| self.inline[names.physical_index(index)].clone()).collect());
        }
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(spill) = &self.spill {
            return spill.read(start, count).map_err(|error| error.to_string());
        }
        Ok(self.inline.iter().skip(start).take(count).cloned().collect())
    }

    pub fn at(&self, index: usize) -> Option<DirectoryRow> {
        if index >= self.len() { return None; }
        #[cfg(feature = "experimental-native-filename-index")]
        if self.spill.is_some() || self.descending {
            return self.page(index, 1).ok()?.pop();
        }
        self.inline.get(index).cloned()
    }

    pub fn find(&self, id: RowId) -> Option<(usize, DirectoryRow)> {
        #[cfg(feature = "experimental-native-filename-index")]
        if self.spill.is_some() {
            let physical = usize::try_from(id.0.checked_sub(1)?).ok()?;
            if physical >= self.len() { return None; }
            let index = self.displayed_index(physical);
            return Some((index, self.at(index)?));
        }
        self.inline.iter().enumerate().find(|(_, row)| row.id == id)
            .map(|(index, row)| (self.displayed_index(index), row.clone()))
    }

    /// Spill ids are physical offsets. Reuse a position only after checking
    /// identity, then seek by the existing sort order if an insertion moved it.
    /// No secondary per-file map or full result scan is needed.
    #[cfg(feature = "experimental-native-filename-index")]
    pub fn relocate(&self, old: &DirectoryRow, hint: usize, order: &fm_index::NativeEntryOrder) -> Option<(usize, RowId)> {
        if let Some(row) = self.at(hint).filter(|row| row.entry.file == old.entry.file) {
            return Some((hint, row.id));
        }
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let mid = low + (high - low) / 2;
            let row = self.at(mid)?;
            match order.compare(&row.entry, &old.entry) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return (row.entry.file == old.entry.file).then_some((mid, row.id)),
            }
        }
        None
    }

    fn displayed_index(&self, index: usize) -> usize {
        #[cfg(feature = "experimental-native-filename-index")]
        if let Some(names) = self.names.as_ref().filter(|_| self.descending) {
            return names.displayed_index(index);
        }
        index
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
    fn read_descending(&self, range: std::ops::Range<usize>, names: &name_order::NameOrder) -> io::Result<Vec<DirectoryRow>> {
        let mut requested: Vec<_> = range.enumerate()
            .map(|(display, index)| (names.physical_index(index), display)).collect();
        requested.sort_unstable();
        let mut output = vec![None; requested.len()];
        // An inverse page normally occupies a contiguous interval on disk.
        for span in requested.chunk_by(|a, b| a.0 + 1 == b.0) {
            for ((_, display), row) in span.iter().zip(self.read(span[0].0, span.len())?) {
                output[*display] = Some(row);
            }
        }
        output.into_iter().map(|row| row.ok_or_else(|| io::Error::other("Search result cache ended early"))).collect()
    }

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
    use fm_index::NativeEntryOrder;
    use sha2::{Digest, Sha256};
    use std::{cmp::Ordering, collections::{BinaryHeap, VecDeque}, io::{BufWriter, Write}};
    use tempfile::TempPath;

    fn sort_run() -> io::Result<tempfile::NamedTempFile> {
        if let Some(path) = super::super::SEARCH_SCRATCH.get()
            && let Ok(file) = tempfile::NamedTempFile::new_in(path) {
            return Ok(file);
        }
        tempfile::NamedTempFile::new()
    }

    fn result_file() -> io::Result<std::fs::File> {
        if let Some(path) = super::super::SEARCH_SCRATCH.get()
            && let Ok(file) = tempfile::tempfile_in(path) {
            return Ok(file);
        }
        tempfile::tempfile()
    }

    const RUN_ENTRIES: usize = 4096;
    const MERGE_FAN_IN: usize = 64;
    const WRITE_BUFFER: usize = 64 * 1024;

    // Each intermediate merge of n runs saves n - 1 readers. Start with
    // the short tail so a single overflow run doesn't rewrite every row.
    // The remaining passes are full and older runs are consumed first.
    fn merge_width(count: usize) -> usize {
        debug_assert!(count > MERGE_FAN_IN);
        2 + (count - 2) % (MERGE_FAN_IN - 1)
    }

    fn check_active(cancel: &Cancel) -> io::Result<()> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "Search cancelled"));
        }
        Ok(())
    }
    pub(in super::super) struct Sorter<'a> {
        order: &'a NativeEntryOrder,
        entries: Vec<Entry>,
        runs: Vec<TempPath>,
    }

    impl<'a> Sorter<'a> {
        pub fn new(order: &'a NativeEntryOrder) -> Self {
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
            self.order.sort_for_storage(&mut self.entries);
            let mut file = sort_run()?;
            {
                let mut writer = BufWriter::with_capacity(WRITE_BUFFER, file.as_file_mut());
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
            check_active(cancel)?;
            let descending = self.order.name_direction();
            if self.runs.is_empty() {
                self.order.sort_for_storage(&mut self.entries);
                let names = descending.map(|_| {
                    let mut builder = name_order::Builder::default();
                    let mut previous = None;
                    for entry in &self.entries {
                        builder.push(entry, previous, self.order);
                        previous = Some(entry);
                    }
                    Arc::new(builder.finish())
                });
                let inline = self.entries.into_iter().enumerate().map(|(index, entry)| result_row(index, entry)).collect::<Vec<_>>();
                return Ok(Rows { inline, names, descending: descending.unwrap_or(false), ..Rows::default() });
            }
            self.flush()?;
            let mut runs = VecDeque::from(self.runs);
            while runs.len() > MERGE_FAN_IN {
                check_active(cancel)?;
                let width = merge_width(runs.len());
                let mut group = runs.split_off(runs.len() - width);
                let mut file = sort_run()?;
                merge(group.make_contiguous(), file.as_file_mut(), self.order, cancel, false)?;
                runs.push_front(file.into_temp_path());
            }
            check_active(cancel)?;
            let mut file = result_file()?;
            let merged = merge(runs.make_contiguous(), &mut file, self.order, cancel, true)?;
            Ok(Rows { inline: Vec::new(), spill: Some(Arc::new(Spill {
                reader: Mutex::new(BufReader::new(file)), offsets: merged.offsets,
                len: merged.len, digest: merged.digest,
            })), names: merged.names.map(Arc::new), descending: descending.unwrap_or(false) })
        }
    }

    #[cfg(test)]
    mod merge_tests {
        use super::*;
        use fm_contracts::{FileId, SearchSnapshot, ViewOptions};
        use fm_query::conditions::SearchQuery;

        #[test]
        fn short_tail_joins_only_enough_runs_to_fit_the_last_pass() {
            assert_eq!(merge_width(MERGE_FAN_IN + 1), 2);
            assert_eq!(merge_width(MERGE_FAN_IN * 2 - 1), MERGE_FAN_IN);
            for n in MERGE_FAN_IN + 1..=MERGE_FAN_IN * 5 {
                let first = merge_width(n);
                assert!((2..=MERGE_FAN_IN).contains(&first));
                let mut pending = n - first + 1;
                while pending > MERGE_FAN_IN {
                    assert_eq!(merge_width(pending), MERGE_FAN_IN);
                    pending -= MERGE_FAN_IN - 1;
                }
                assert_eq!(pending, MERGE_FAN_IN);
            }
        }

        #[test]
        fn overflow_keeps_exact_order_pages_and_ties_and_drops_cancelled_runs() {
            let options = ViewOptions { search: Some(SearchSnapshot::default()), ..Default::default() };
            let query = SearchQuery { text: "report".into(), ..Default::default() };
            let order = fm_index::native_entry_order(&options, &query).unwrap();
            let mut expected = Vec::new();
            let mut sorter = Sorter::new(&order);
            for i in (0..MERGE_FAN_IN * 2 + 3).rev() {
                let name = format!("测試-report-{}.md", i % 29);
                let entry = Entry {
                    file: LocatedFile { id: FileId { volume: 7, object: i as u64 },
                        path: format!(r"C:\report\{i}\{name}").into() },
                    name, is_dir: false, is_link: false, size: i as u64, modified_ms: 0,
                    details: Default::default(),
                };
                sorter.push(entry.clone()).unwrap();
                if i > 0 { sorter.flush().unwrap(); }
                expected.push(entry);
            }
            expected.sort_by(|a, b| order.compare(a, b));
            let rows = sorter.finish(&Cancel::default()).unwrap();
            assert_eq!(rows.len(), expected.len());
            for (i, chunk) in expected.chunks(17).enumerate() {
                let page = rows.page(i * 17, chunk.len()).unwrap();
                assert!(page.iter().map(|row| &row.entry).eq(chunk));
            }
            let mut cancelled = Sorter::new(&order);
            cancelled.push(expected[0].clone()).unwrap();
            cancelled.flush().unwrap();
            let temp = cancelled.runs[0].to_path_buf();
            let stop = Cancel::default();
            stop.cancel();
            assert!(matches!(cancelled.finish(&stop), Err(e) if e.kind() == io::ErrorKind::Interrupted));
            assert!(!temp.exists());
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
            if !self.line.ends_with('\n') {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Incomplete search result record"));
            }
            Ok(Some(serde_json::from_str(&self.line)?))
        }
    }

    struct Head<'a> {
        cursor: usize,
        entry: Entry,
        order: &'a NativeEntryOrder,
        key: fm_index::NativeStorageKey,
    }
    impl<'a> Head<'a> {
        fn new(cursor: usize, order: &'a NativeEntryOrder, entry: Entry) -> Self {
            Self { cursor, order, key: order.storage_key(&entry), entry }
        }
    }
    impl Ord for Head<'_> {
        fn cmp(&self, other: &Self) -> Ordering {
            self.order.compare_storage_keys(&other.entry, &other.key, &self.entry, &self.key)
        }
    }
    impl PartialOrd for Head<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
    }
    impl PartialEq for Head<'_> {
        fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal }
    }
    impl Eq for Head<'_> {}

    struct Merged {
        len: usize,
        offsets: Vec<u64>,
        digest: [u8; 32],
        names: Option<name_order::NameOrder>,
    }

    fn merge(
        runs: &[TempPath],
        output: &mut std::fs::File,
        order: &NativeEntryOrder,
        cancel: &Cancel,
        checkpoints: bool,
    ) -> io::Result<Merged> {
        let mut cursors = Vec::with_capacity(runs.len());
        let mut heads = BinaryHeap::with_capacity(runs.len());
        for (cursor, path) in runs.iter().enumerate() {
            check_active(cancel)?;
            let mut source = Cursor { reader: BufReader::new(std::fs::File::open(path)?), line: String::new() };
            if let Some(entry) = source.next()? {
                heads.push(Head::new(cursor, order, entry));
            }
            cursors.push(source);
        }
        let mut writer = BufWriter::with_capacity(WRITE_BUFFER, output);
        let mut offsets = Vec::new();
        let mut len = 0;
        let mut position = 0;
        let mut digest = Sha256::new();
        let mut names = (checkpoints && order.name_direction().is_some()).then(name_order::Builder::default);
        let mut previous = None;
        while let Some(mut head) = heads.peek_mut() {
            check_active(cancel)?;
            if checkpoints && len % CHECKPOINT == 0 { offsets.push(position); }
            // Each cursor holds exactly one decoded head and its original
            // newline-terminated record. Forward those bytes before advancing.
            let cursor = head.cursor;
            let record = cursors[cursor].line.as_bytes();
            writer.write_all(record)?;
            if checkpoints { digest.update(record); }
            position += record.len() as u64;
            len += 1;
            // Replacing the minimum repairs the heap once instead of twice.
            let emitted = match cursors[cursor].next()? {
                Some(next) => std::mem::replace(&mut *head, Head::new(cursor, order, next)),
                None => std::collections::binary_heap::PeekMut::pop(head),
            };
            if let Some(names) = &mut names {
                names.push(&emitted.entry, previous.as_ref(), order);
                previous = Some(emitted.entry);
            }
        }
        writer.flush()?;
        Ok(Merged { len, offsets, digest: digest.finalize().into(), names: names.map(name_order::Builder::finish) })
    }
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) use sorting::Sorter;

#[cfg(all(test, feature = "experimental-native-filename-index"))]
mod tests {
    use super::*;
    use fm_contracts::{Cancel, EntryGrouping, FileId, SearchSnapshot, ViewOptions};
    use fm_directory::alphabet_jump::Scope;
    use fm_query::conditions::SearchQuery;

    #[test]
    fn cached_merge_keys_preserve_non_name_order_and_ties() {
        let query = SearchQuery { text: "report".into(), ..Default::default() };
        let mut search = SearchSnapshot::default();
        search.sort = "size".into();
        search.descending = true;
        search.ranking.smart_enabled = true;
        let options = ViewOptions { search: Some(search), grouping: EntryGrouping::Mixed, ..Default::default() };
        let order = fm_index::native_entry_order(&options, &query).unwrap();
        let mut sorter = Sorter::new(&order);
        let mut entries = Vec::new();
        for i in 0u64..8217 {
            let name = ["Report2.md", "Report10.md", "資料.md"][(i % 3) as usize];
            let entry = Entry {
                file: LocatedFile { id: FileId { volume: 7, object: i },
                    path: format!(r"C:\資料\{i}\{name}").into() },
                name: name.into(), is_dir: false, is_link: false, size: i % 17,
                modified_ms: 0, details: Default::default(),
            };
            sorter.push(entry.clone()).unwrap();
            entries.push(entry);
        }
        entries.sort_by(|a, b| order.compare(a, b));
        let rows = sorter.finish(&Cancel::default()).unwrap();
        assert_eq!(rows.len(), entries.len());
        for (page, expected) in entries.chunks(97).enumerate() {
            let got = rows.page(page * 97, 97).unwrap();
            assert!(got.iter().map(|row| &row.entry).eq(expected.iter()));
        }
    }

    #[test]
    fn cached_name_keys_match_the_merge_order_across_runs_and_ties() {
        let query = SearchQuery { text: "report".into(), ..Default::default() };
        let names = ["Report2", "REPORT2", "Report02", "Report12", "财务", "資料", "見積書", "ΩΣ", "İ"];
        let entries: Vec<_> = (0..4127).map(|i| {
            let name = names[i * 17 % names.len()];
            Entry {
                file: LocatedFile { id: FileId { volume: 7, object: i as u64 },
                    path: format!(r"C:\batch\{i}\{name}").into() },
                name: name.into(), is_dir: i % 5 == 0, is_link: false, size: (i % 7) as u64,
                modified_ms: 0, details: Default::default(),
            }
        }).collect();
        let mut search = SearchSnapshot::default();
        search.sort = "name".into();
        search.ranking.smart_enabled = true;
        search.ranking.secondary_sort = Some("size".into());
        search.ranking.secondary_descending = true;
        let options = ViewOptions { search: Some(search), grouping: EntryGrouping::FilesFirst, ..Default::default() };
        let order = fm_index::native_entry_order(&options, &query).unwrap();
        let mut sorter = Sorter::new(&order);
        for entry in &entries { sorter.push(entry.clone()).unwrap(); }
        let mut rows = sorter.finish(&Cancel::default()).unwrap();
        for descending in [false, true] {
            let mut options = options.clone();
            options.search.as_mut().unwrap().descending = descending;
            let order = fm_index::native_entry_order(&options, &query).unwrap();
            let mut expected = entries.clone();
            expected.sort_by(|a, b| order.compare(a, b));
            assert!(rows.set_name_direction(descending));
            // A row number from an earlier snapshot is not a file identity.
            for index in [0, 61, 2012, expected.len() - 1] {
                let original = rows.at(index).unwrap();
                let mut old = original.clone();
                old.id = RowId(77777);
                assert_eq!(rows.relocate(&old, index + 20, &order), Some((index, original.id)));
                old.entry.file.id.object += 50000;
                assert!(rows.relocate(&old, index, &order).is_none());
            }
            for (i, page) in expected.chunks(137).enumerate() {
                let found = rows.page(i * 137, page.len()).unwrap();
                assert!(found.iter().map(|r| &r.entry).eq(page));
            }
        }
    }

    #[test]
    fn mixed_pinyin_search_reverses_names_without_changing_folder_identity() {
        let options = ViewOptions {
            search: Some(SearchSnapshot::default()), grouping: EntryGrouping::FoldersFirst,
            ..Default::default()
        };
        let order = fm_index::native_entry_order(&options, &SearchQuery::default()).unwrap();
        let mut sorter = Sorter::new(&order);
        for (index, name) in ["上海", "北京", "Apple", "安徽", "Banana", "北京10", "Beijing2", "A.txt"]
            .into_iter().enumerate()
        {
            sorter.push(Entry {
                file: LocatedFile { path: format!(r"C:\qa\{name}").into(),
                    id: FileId { volume: 1, object: index as u64 } },
                name: name.into(), is_dir: !name.ends_with(".txt"), is_link: false,
                size: 0, modified_ms: 0, details: Default::default(),
            }).unwrap();
        }
        let mut rows = sorter.finish(&Cancel::default()).unwrap();
        for descending in [false, true] {
            assert!(rows.set_name_direction(descending));
            let mut expected = ["安徽", "Apple", "Banana", "北京", "Beijing2", "北京10", "上海", "A.txt"];
            if descending { expected[..7].reverse(); }
            let page = rows.page(0, 8).unwrap();
            assert_eq!(page.iter().map(|row| row.entry.name.as_str()).collect::<Vec<_>>(), expected);
            assert_eq!(rows.alphabet_sections().positions(Scope::Folders)[1],
                Some(if descending { 1 } else { 2 }));
            assert_eq!(rows.alphabet_sections().positions(Scope::Files)[0], Some(7));
        }
    }

    #[test]
    fn descending_name_keeps_folder_order_and_equal_name_ties() {
        let entries: Vec<Entry> = [
            ("Alpha.txt", "a", false, 1), ("alpha.txt", "b", false, 5),
            ("Zulu.txt", "c", false, 3), ("照片313.txt", "d", false, 4),
            ("Alpha", "e", true, 0), ("Zulu", "f", true, 0),
        ].into_iter().enumerate().map(|(index, (name, dir, is_dir, size))| Entry {
            file: LocatedFile { path: format!(r"C:\qa\{dir}\{name}").into(),
                id: FileId { volume: 1, object: index as u64 } },
            name: name.into(), is_dir, is_link: false, size, modified_ms: 0, details: Default::default(),
        }).collect();
        let mut search = SearchSnapshot::default();
        search.ranking.secondary_sort = Some("size".into());
        search.ranking.secondary_descending = true;
        let mut options = ViewOptions { search: Some(search), grouping: EntryGrouping::FoldersFirst, ..Default::default() };
        let query = SearchQuery::default();
        let asc = fm_index::native_entry_order(&options, &query).unwrap();
        let mut sorter = Sorter::new(&asc);
        for entry in &entries { sorter.push(entry.clone()).unwrap(); }
        let mut rows = sorter.finish(&Cancel::default()).unwrap();
        let ascending = rows.page(0, entries.len()).unwrap();
        options.search.as_mut().unwrap().descending = true;
        let desc = fm_index::native_entry_order(&options, &query).unwrap();
        let mut expected = entries.clone();
        expected.sort_by(|a, b| desc.compare(a, b));

        assert!(rows.set_name_direction(true));
        let descending = rows.page(0, entries.len()).unwrap();
        assert_eq!(descending.iter().map(|row| row.entry.clone()).collect::<Vec<_>>(), expected);
        for row in ascending {
            let (index, found) = rows.find(row.id).unwrap();
            assert_eq!(found.entry.file, row.entry.file);
            assert_eq!(descending[index].entry.file, row.entry.file);
        }
        assert_eq!(rows.alphabet_sections().positions(Scope::Folders)[25], Some(0));
        assert_eq!(rows.alphabet_sections().positions(Scope::Files)[25],
            expected.iter().position(|entry| !entry.is_dir && fm_directory::alphabet_jump::group(&entry.name) == 25));
    }
}
