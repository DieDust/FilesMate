//! Describe a replacement using the proofs already captured by the coordinator.
use super::*;
use std::cmp::Ordering;

/// Read an unprocessed pair for display. The mutation still uses its own current proof.
pub fn preview_conflict(
    candidate: &ConflictCandidate,
    cancel: &Cancel,
) -> io::Result<ConflictComparison> {
    let source = manifest(&candidate.source, cancel)?;
    let existing = manifest(&candidate.existing, cancel)?;
    compare(&source, &existing, cancel)
}

fn object(stamp: &Stamp) -> ConflictObject {
    ConflictObject {
        directory: stamp.directory,
        bytes: stamp.size,
        modified_ms: stamp.modified / 1_000_000,
    }
}

fn change(stamp: &Stamp, effect: ConflictEffect) -> ConflictChange {
    ConflictChange {
        path: stamp.relative.path.clone(),
        effect,
        directory: stamp.directory,
    }
}

pub(super) fn compare(
    source: &[Stamp],
    existing: &[Stamp],
    cancel: &Cancel,
) -> io::Result<ConflictComparison> {
    let (source_root, _) = source
        .split_first()
        .ok_or_else(|| error("missing source proof"))?;
    let (existing_root, _) = existing
        .split_first()
        .ok_or_else(|| error("missing destination proof"))?;
    let mut added = Vec::new();
    let mut modified = Vec::new();
    let mut removed = Vec::new();
    let mut source = source.iter().peekable();
    let mut existing = existing.iter().peekable();
    while source.peek().is_some() || existing.peek().is_some() {
        check(cancel)?;
        match (source.peek(), existing.peek()) {
            (Some(a), Some(b)) if a.relative.path.cmp(&b.relative.path) == Ordering::Equal => {
                if a.directory != b.directory {
                    modified.push(change(a, ConflictEffect::KindChanged));
                } else if a.digest != b.digest || a.size != b.size || a.streams != b.streams {
                    modified.push(change(a, ConflictEffect::Content));
                } else if a.modified != b.modified {
                    modified.push(change(a, ConflictEffect::Timestamp));
                }
                source.next();
                existing.next();
            }
            (Some(a), b) if b.is_none_or(|b| a.relative.path < b.relative.path) => {
                added.push(change(a, ConflictEffect::Added));
                source.next();
            }
            (_, Some(b)) => {
                removed.push(change(b, ConflictEffect::Removed));
                existing.next();
            }
            _ => break,
        }
    }
    let mut summary = ConflictComparison {
        source: object(source_root),
        generated_source: false,
        existing: object(existing_root),
        added: added.len(),
        modified: modified.len(),
        removed: removed.len(),
        changes: added,
    };
    summary.changes.reserve(summary.modified + summary.removed);
    summary.changes.extend(modified);
    summary.changes.extend(removed);
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(relative: &str, directory: bool, digest: u8, time: u64) -> Stamp {
        let path = PathBuf::from(relative);
        let file = LocatedFile {
            id: FileId {
                volume: 1,
                object: 1,
            },
            path,
        };
        Stamp {
            relative: file.clone(),
            file,
            directory,
            size: if directory { 0 } else { 10 },
            modified: time,
            digest: [digest; 32],
            streams: Vec::new(),
        }
    }

    #[test]
    fn nested_changes_include_content_with_equal_size_and_time_and_both_types() {
        let source = [
            stamp("", true, 0, 0),
            stamp("nested", true, 0, 0),
            stamp("nested/new", true, 0, 0),
            stamp("nested/new/file", false, 1, 50),
            stamp("nested/shared", false, 2, 42),
            stamp("same", false, 3, 25),
        ];
        let existing = [
            stamp("", true, 0, 0),
            stamp("nested", true, 0, 0),
            stamp("nested/old", true, 0, 0),
            stamp("nested/old/file", false, 4, 50),
            stamp("nested/shared", false, 5, 42),
            stamp("same", false, 3, 25),
        ];
        let comparison = compare(&source, &existing, &Cancel::default()).unwrap();
        assert_eq!(
            (comparison.added, comparison.modified, comparison.removed),
            (2, 1, 2)
        );
        assert_eq!(comparison.changes[2].path, Path::new("nested/shared"));
        assert_eq!(comparison.changes[2].effect, ConflictEffect::Content);
        assert!(comparison.changes[0].directory && comparison.changes[3].directory);
        assert_eq!(comparison.changes[4].effect, ConflictEffect::Removed);
    }

    #[test]
    fn replacing_a_directory_with_a_file_lists_the_removed_descendants() {
        let comparison = compare(
            &[stamp("", false, 1, 50)],
            &[stamp("", true, 0, 0), stamp("doc", false, 2, 42)],
            &Cancel::default(),
        )
        .unwrap();
        assert!(!comparison.source.directory && comparison.existing.directory);
        assert_eq!(comparison.changes[0].effect, ConflictEffect::KindChanged);
        assert!(comparison.changes[0].path.as_os_str().is_empty());
        assert_eq!(comparison.changes[1].effect, ConflictEffect::Removed);
    }
}
