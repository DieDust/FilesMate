//! Read-only comparison of complete text versions within a fixed preview budget.
use fm_contracts::{
    Cancel, ConflictCandidate, ConflictComparison, ConflictEffect, ConflictObject, LocatedFile,
};
use fm_platform_windows::{source_lease, source_snapshot};
use similar::{Algorithm, DiffTag, capture_diff_slices_deadline};
use std::{
    io::Read,
    ops::Range,
    path::Path,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_LINES: usize = 65_536;
const UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;

pub(crate) struct Row {
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub changed: bool,
}

struct Side {
    text: String,
    ranges: Vec<Range<usize>>,
}

impl Side {
    fn new(text: String) -> Self {
        let mut start = 0;
        let ranges = text
            .split_inclusive('\n')
            .map(|line| {
                let end = start + line.len();
                let range = start..end;
                start = end;
                range
            })
            .collect();
        Self { text, ranges }
    }

    fn line(&self, index: usize) -> &str {
        self.text[self.ranges[index].clone()].trim_end_matches(['\r', '\n'])
    }
}

pub(crate) struct Diff {
    old: Side,
    new: Side,
    pub rows: Vec<Row>,
    pub added: usize,
    pub removed: usize,
}

impl Diff {
    pub fn line(&self, old: bool, index: usize) -> &str {
        if old {
            self.old.line(index)
        } else {
            self.new.line(index)
        }
    }
}

fn text_extension(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|ext| ext.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "txt"
            | "md"
            | "log"
            | "csv"
            | "tsv"
            | "json"
            | "jsonc"
            | "toml"
            | "yaml"
            | "yml"
            | "ini"
            | "xml"
            | "html"
            | "css"
            | "js"
            | "ts"
            | "rs"
            | "py"
            | "ps1"
            | "bat"
            | "cmd"
    )
}

fn read_text(file: &LocatedFile, object: ConflictObject, cancel: &Cancel) -> Option<String> {
    if cancel.is_cancelled() || object.directory || object.bytes > MAX_BYTES {
        return None;
    }
    let handle = source_lease(&file.path, false).ok()?;
    let before = source_snapshot::read(&handle).ok()?;
    let modified_ms = before.modified_100ns.checked_sub(UNIX_EPOCH_100NS)? / 10_000;
    if before.id != file.id
        || before.attributes & 0x410 != 0
        || before.bytes != object.bytes
        || modified_ms != object.modified_ms
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(object.bytes as usize);
    (&handle).take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != object.bytes
        || source_snapshot::read(&handle).ok()? != before
        || cancel.is_cancelled()
    {
        return None;
    }
    fm_preview::decode_plain_text(&bytes)
}

pub(crate) fn preview(
    pair: &ConflictCandidate,
    proof: &ConflictComparison,
    cancel: &Cancel,
) -> Option<Diff> {
    if proof.source.directory
        || proof.existing.directory
        || !proof
            .changes
            .iter()
            .any(|change| change.effect == ConflictEffect::Content)
        || !text_extension(&pair.existing.path)
        || (!proof.generated_source && !text_extension(&pair.source.path))
    {
        return None;
    }
    let existing = read_text(&pair.existing, proof.existing, cancel)?;
    let incoming = read_text(&pair.source, proof.source, cancel)?;
    compare_lines(existing, incoming, cancel)
}

fn compare_lines(existing: String, incoming: String, cancel: &Cancel) -> Option<Diff> {
    let old: Vec<_> = existing.split_inclusive('\n').take(MAX_LINES + 1).collect();
    let new: Vec<_> = incoming.split_inclusive('\n').take(MAX_LINES + 1).collect();
    if old.len().max(new.len()) > MAX_LINES {
        return None;
    }
    let deadline = Instant::now() + Duration::from_millis(900);
    let ops = capture_diff_slices_deadline(Algorithm::Histogram, &old, &new, Some(deadline));
    if Instant::now() >= deadline || cancel.is_cancelled() {
        return None;
    }
    let mut rows = Vec::with_capacity(old.len().max(new.len()));
    let (mut added, mut removed) = (0, 0);
    for op in ops {
        let (tag, old, new) = op.as_tag_tuple();
        let changed = tag != DiffTag::Equal;
        if changed {
            added += new.len();
            removed += old.len();
        }
        rows.extend((0..old.len().max(new.len())).map(|offset| Row {
            old: (offset < old.len()).then_some(old.start + offset),
            new: (offset < new.len()).then_some(new.start + offset),
            changed,
        }));
    }
    (added + removed != 0).then(|| Diff {
        old: Side::new(existing),
        new: Side::new(incoming),
        rows,
        added,
        removed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_original_line_numbers_across_changes() {
        let diff = compare_lines(
            "unchanged\nold\nend\n".into(),
            "unchanged\nnew\nadded\nend\n".into(),
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!((diff.removed, diff.added), (1, 2));
        assert_eq!(
            diff.rows
                .iter()
                .map(|row| (row.old, row.new, row.changed))
                .collect::<Vec<_>>(),
            [
                (Some(0), Some(0), false),
                (Some(1), Some(1), true),
                (None, Some(2), true),
                (Some(2), Some(3), false)
            ]
        );
        assert_eq!(diff.line(false, 3), "end");
    }

    #[test]
    fn includes_all_rows_of_a_large_change() {
        let old = (0..500).map(|index| format!("old {index}\n")).collect();
        let new = (0..530).map(|index| format!("new {index}\n")).collect();
        let diff = compare_lines(old, new, &Cancel::default()).unwrap();
        assert_eq!((diff.rows.len(), diff.removed, diff.added), (530, 500, 530));
        assert_eq!(diff.line(false, 529), "new 529");
    }
}
