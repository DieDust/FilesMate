//! Read only directory listing metadata. Selection still uses the live panel's revision.
use fm_contracts::{Cancel, RowId};
use std::{collections::HashMap, sync::mpsc::SyncSender};

#[derive(Debug)]
pub struct Member {
    pub row: RowId,
    pub name: String,
    pub directory: bool,
    pub link: bool,
    pub size: u64,
    pub modified_ms: u64,
}

pub enum Action {
    Read {
        cancel: Cancel,
        reply: SyncSender<Result<Vec<Member>, String>>,
    },
    Select {
        expected_selection_revision: u64,
        rows: Vec<RowId>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    OnlyHere,
    Different,
    Newer,
    Older,
}

#[derive(Default)]
pub struct Differences {
    pub marks: HashMap<RowId, Mark>,
    pub rows: Vec<RowId>,
}

fn difference(a: &Member, b: &Member) -> Option<[Mark; 2]> {
    use Mark::*;
    if (a.directory, a.link) != (b.directory, b.link) {
        return Some([Different, Different]);
    }
    if a.directory {
        return None;
    }
    // Allow the rounding used by filesystems with two-second timestamps.
    if a.modified_ms > 0 && b.modified_ms > 0 && a.modified_ms.abs_diff(b.modified_ms) > 2_000 {
        return Some(if a.modified_ms > b.modified_ms {
            [Newer, Older]
        } else {
            [Older, Newer]
        });
    }
    (a.size != b.size).then_some([Different, Different])
}

pub fn compare(left: &[Member], right: &[Member], cancel: &Cancel) -> [Differences; 2] {
    let lists = [left, right];
    let mut names = HashMap::<String, [Vec<&Member>; 2]>::new();
    let mut results = [Differences::default(), Differences::default()];
    for (side, list) in lists.into_iter().enumerate() {
        for member in list {
            if cancel.is_cancelled() {
                return Default::default();
            }
            names.entry(member.name.to_lowercase()).or_default()[side].push(member);
        }
    }
    for [left, right] in names.into_values() {
        if cancel.is_cancelled() {
            return Default::default();
        }
        if let ([a], [b]) = (left.as_slice(), right.as_slice()) {
            compare_pair(&mut results, a, b);
            continue;
        }
        // Directories can opt into case sensitivity. Compare exact spellings
        // when a folded name is ambiguous, so every unmatched item stays visible.
        for (side, members) in [&left, &right].into_iter().enumerate() {
            for member in members {
                results[side].marks.insert(member.row, Mark::OnlyHere);
            }
        }
        if left.is_empty() || right.is_empty() {
            continue;
        }
        let exact: HashMap<_, _> = right
            .into_iter()
            .map(|member| (member.name.as_str(), member))
            .collect();
        for a in left {
            if let Some(b) = exact.get(a.name.as_str()) {
                compare_pair(&mut results, a, b);
            }
        }
    }
    for (result, list) in results.iter_mut().zip(lists) {
        result.rows.extend(
            list.iter()
                .filter(|member| result.marks.contains_key(&member.row))
                .map(|member| member.row),
        );
    }
    results
}

fn compare_pair(results: &mut [Differences; 2], left: &Member, right: &Member) {
    let marks = difference(left, right);
    for (side, member) in [left, right].into_iter().enumerate() {
        if let Some(marks) = marks {
            results[side].marks.insert(member.row, marks[side]);
        } else {
            results[side].marks.remove(&member.row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(row: i64, name: &str, size: u64, modified_ms: u64) -> Member {
        Member {
            row: RowId(row),
            name: name.into(),
            directory: false,
            link: false,
            size,
            modified_ms,
        }
    }

    #[test]
    fn compares_case_size_time_and_case_sensitive_collisions() {
        let left = [
            item(1, "readme", 1, 6000),
            item(2, "same", 1, 5000),
            item(3, "Case", 1, 5000),
            item(4, "case", 1, 5000),
            item(5, "Size", 1, 5000),
        ];
        let right = [
            item(6, "README", 1, 3000),
            item(7, "same", 1, 3000),
            item(8, "Case", 1, 5000),
            item(9, "only-right", 1, 5000),
            item(10, "Size", 2, 5000),
        ];
        let [left, right] = compare(&left, &right, &Cancel::default());
        assert_eq!(left.rows, [RowId(1), RowId(4), RowId(5)]);
        assert_eq!(right.rows, [RowId(6), RowId(9), RowId(10)]);
        assert_eq!(left.marks[&RowId(1)], Mark::Newer);
        assert_eq!(right.marks[&RowId(6)], Mark::Older);
        assert_eq!(left.marks[&RowId(4)], Mark::OnlyHere);
        assert_eq!(right.marks[&RowId(10)], Mark::Different);
    }
}
