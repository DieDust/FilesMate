//! Pure selection intent adapter. Rows remain opaque identities, never file paths.
use std::{collections::HashSet, hash::Hash};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode { Replace, Add, Toggle }

#[derive(Clone, Debug)]
pub(super) enum Intent {
    One { index: usize, toggle: bool },
    Range { anchor: usize, end: usize, additive: bool },
    Indices { indices: Vec<usize>, mode: Mode },
    All,
    Clear,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Error { Unknown, Limit }

pub(super) fn plan<K: Clone + Eq + Hash>(
    rows: &[Option<K>], base: &[K], intent: Intent, limit: usize,
) -> Result<Vec<K>, Error> {
    let (indices, mode, skip_unavailable) = match intent {
        Intent::One { index, toggle } => (vec![index], if toggle { Mode::Toggle } else { Mode::Replace }, false),
        Intent::Range { anchor, end, additive } => {
            if anchor >= rows.len() || end >= rows.len() { return Err(Error::Unknown); }
            ((anchor.min(end)..=anchor.max(end)).collect(), if additive { Mode::Add } else { Mode::Replace }, true)
        }
        Intent::Indices { indices, mode } => (indices, mode, false),
        Intent::All => ((0..rows.len()).collect(), Mode::Replace, true),
        Intent::Clear => (vec![], Mode::Replace, false),
    };
    let mut indices = indices;
    indices.sort_unstable();
    indices.dedup();
    let mut selected = if mode == Mode::Replace { HashSet::new() } else { base.iter().cloned().collect() };
    for index in indices {
        let Some(row) = rows.get(index) else { return Err(Error::Unknown); };
        let Some(identity) = row else {
            if skip_unavailable { continue; }
            return Err(Error::Unknown);
        };
        if mode != Mode::Toggle || !selected.remove(identity) { selected.insert(identity.clone()); }
        if mode != Mode::Toggle && selected.len() > limit { return Err(Error::Limit); }
    }
    if selected.len() > limit { return Err(Error::Limit); }
    let mut result = Vec::with_capacity(selected.len());
    for identity in rows.iter().flatten() {
        if selected.remove(identity) { result.push(identity.clone()); }
    }
    if !selected.is_empty() { return Err(Error::Unknown); }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROWS: [Option<u8>; 5] = [Some(1), Some(2), None, Some(4), Some(5)];
    #[test] fn icon_toggle_keeps_other_items_and_toggles_off_at_the_limit() {
        assert_eq!(plan(&ROWS, &[1, 4], Intent::One { index: 1, toggle: true }, 3), Ok(vec![1, 2, 4]));
        assert_eq!(plan(&ROWS, &[1, 2, 4], Intent::One { index: 1, toggle: true }, 3), Ok(vec![1, 4]));
        assert_eq!(plan(&ROWS, &[1, 4], Intent::One { index: 4, toggle: true }, 2), Err(Error::Limit));
    }
    #[test] fn replacement_and_shift_range_share_visible_order_without_invalid_rows() {
        assert_eq!(plan(&ROWS, &[1, 4], Intent::One { index: 1, toggle: false }, 3), Ok(vec![2]));
        assert_eq!(plan(&ROWS, &[1], Intent::Range { anchor: 4, end: 1, additive: false }, 3), Ok(vec![2, 4, 5]));
        assert_eq!(plan(&ROWS, &[1], Intent::Range { anchor: 1, end: 3, additive: true }, 3), Ok(vec![1, 2, 4]));
    }
    #[test] fn marquee_is_atomic_and_non_contiguous_toggle_is_applied_once() {
        assert_eq!(plan(&ROWS, &[1, 2], Intent::Indices { indices: vec![4, 0, 0], mode: Mode::Toggle }, 3), Ok(vec![2, 5]));
        assert_eq!(plan(&ROWS, &[1], Intent::Indices { indices: vec![1, 2], mode: Mode::Replace }, 3), Err(Error::Unknown));
        assert_eq!(plan(&ROWS, &[1], Intent::Indices { indices: vec![99], mode: Mode::Add }, 3), Err(Error::Unknown));
    }
    #[test] fn all_and_clear_preserve_the_existing_selectable_identity_limit() {
        assert_eq!(plan(&ROWS, &[], Intent::All, 4), Ok(vec![1, 2, 4, 5]));
        assert_eq!(plan(&ROWS, &[1], Intent::All, 3), Err(Error::Limit));
        assert_eq!(plan(&ROWS, &[1, 2], Intent::Clear, 3), Ok(vec![]));
        assert_eq!(plan(&ROWS, &[9], Intent::Indices { indices: vec![0], mode: Mode::Add }, 3), Err(Error::Unknown));
    }
    #[test] fn equal_labels_cannot_replace_distinct_opaque_identities() {
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        struct Identity { label: &'static str, generation: u64, file: u64 }
        let first = Identity { label: "same.txt", generation: 1, file: 10 };
        let second = Identity { label: "same.txt", generation: 2, file: 20 };
        let rows = [Some(first.clone()), Some(second.clone())];
        assert_eq!(plan(&rows, &[first.clone()], Intent::One { index: 1, toggle: true }, 2), Ok(vec![first.clone(), second.clone()]));
        let replaced = [Some(second)];
        assert_eq!(plan(&replaced, &[first], Intent::Indices { indices: vec![], mode: Mode::Add }, 2), Err(Error::Unknown));
    }
}
