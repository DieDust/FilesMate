//! Read-only row projection. Native identities, tickets and entries stay untouched.
use fm_recycle_bin::{RecycleEntry, RecycleIdentity, RecycleTicket};
use fm_contracts::{EntryGrouping, SortKey, ViewOptions};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub session: u64,
    pub ticket: RecycleTicket,
    pub revision: u64,
    pub presentation: u64,
}
#[derive(Clone)]
pub(super) struct Projection { pub stamp: Stamp, pub sources: Rc<[usize]>, entry_count: usize }
enum Value { Text(String), Number(u64), Missing }

impl Projection {
    pub fn new(stamp: Stamp, entries: &[RecycleEntry], options: &ViewOptions, filter: Option<&fm_index::EntryPredicate>) -> Self {
        let mut rows = entries.iter().enumerate().filter(|(_, entry)| {
            filter.is_none_or(|filter| filter.matches_metadata(&entry.name, entry.original_path.as_deref(),
                entry.directory, entry.size, super::render::deleted_unix_ms(entry.deleted_filetime)))
        }).map(|(index, entry)| {
            let value = match options.sort {
                SortKey::Name => Value::Text(entry.name.to_lowercase()),
                SortKey::Type => match entry.directory {
                    Some(true) => Value::Text(String::new()),
                    Some(false) => Value::Text(std::path::Path::new(&entry.name).extension()
                        .map(|value| value.to_string_lossy().to_lowercase()).unwrap_or_default()),
                    None => Value::Missing,
                },
                SortKey::Size => entry.size.filter(|_| entry.directory != Some(true))
                    .map(Value::Number).unwrap_or(Value::Missing),
                SortKey::Modified => entry.deleted_filetime.map(Value::Number).unwrap_or(Value::Missing),
                SortKey::Location => entry.original_path.as_ref().and_then(|path| path.parent())
                    .map(|path| Value::Text(path.to_string_lossy().to_lowercase())).unwrap_or(Value::Missing),
                _ => Value::Missing,
            };
            (index, value)
        }).collect::<Vec<_>>();
        rows.sort_by(|(a, first), (b, second)| {
            use std::cmp::Ordering;
            let group = |directory: Option<bool>| match options.grouping {
                EntryGrouping::FoldersFirst => match directory { Some(true) => 0, Some(false) => 1, None => 2 },
                EntryGrouping::FilesFirst => match directory { Some(false) => 0, Some(true) => 1, None => 2 },
                EntryGrouping::Mixed => 0,
            };
            group(entries[*a].directory).cmp(&group(entries[*b].directory)).then_with(|| {
                let order = match (first, second) {
                    (Value::Missing, Value::Missing) => return Ordering::Equal,
                    (Value::Missing, _) => return Ordering::Greater,
                    (_, Value::Missing) => return Ordering::Less,
                    (Value::Text(a), Value::Text(b)) => fm_application::compare_natural_names(a, b),
                    (Value::Number(a), Value::Number(b)) => a.cmp(b),
                    _ => Ordering::Equal,
                };
                if options.descending { order.reverse() } else { order }
            }).then(a.cmp(b))
        });
        Self { stamp, sources: rows.into_iter().map(|(index, _)| index).collect::<Vec<_>>().into(),
            entry_count: entries.len() }
    }
    pub fn retag(&mut self, stamp: Stamp, entry_count: usize) -> bool {
        // List batches append entries and terminal removal changes the count.
        // A selection-only revision keeps this ordering, while new row events
        // still require the current ticket and revision.
        if self.stamp.ticket != stamp.ticket || self.stamp.session != stamp.session
            || self.stamp.presentation != stamp.presentation || self.entry_count != entry_count
        { return false; }
        self.stamp = stamp;
        true
    }
    pub fn source(&self, current: Stamp, index: usize, entries: &[RecycleEntry], expected: Option<&RecycleIdentity>) -> Option<usize> {
        if self.stamp != current { return None; }
        let source = *self.sources.get(index)?;
        let entry = entries.get(source)?;
        if expected.is_some_and(|id| entry.identity.as_ref() != Some(id)) { return None; }
        Some(source)
    }
    pub fn position(&self, entries: &[RecycleEntry], identity: &RecycleIdentity) -> Option<usize> {
        self.sources.iter().position(|i| entries.get(*i).and_then(|e| e.identity.as_ref()) == Some(identity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp() -> Stamp { Stamp { session: 1, ticket: RecycleTicket { session: 1, generation: 1, operation: 1 }, revision: 2, presentation: 3 } }
    fn entry(name: &str, directory: Option<bool>, size: Option<u64>) -> RecycleEntry {
        RecycleEntry { identity: None, name: name.into(), original_path: None, deleted_filetime: None, size, directory, errors: vec![] }
    }
    #[test] fn natural_order_and_equal_names_keep_distinct_source_rows() {
        let entries = [entry("same.txt", Some(false), Some(9)), entry("A.txt", Some(false), Some(2)), entry("same.txt", Some(false), Some(1))];
        let p = Projection::new(stamp(), &entries, &ViewOptions { sort: SortKey::Name, ..Default::default() }, None);
        assert_eq!(&*p.sources, &[1, 0, 2]);
        assert_eq!(p.source(stamp(), 2, &entries, None), Some(2));
    }
    #[test] fn equal_labels_validate_the_exact_opaque_identity_after_projection() {
        let identity = |object| RecycleIdentity {
            parsing_name: vec![object as u16], file_id: fm_contracts::FileId { volume: 1, object },
            deleted_filetime: object, original_path: std::path::PathBuf::from("C:/same.txt"),
        };
        let mut entries = [entry("same.txt", Some(false), Some(9)), entry("same.txt", Some(false), Some(1))];
        entries[0].identity = Some(identity(1)); entries[1].identity = Some(identity(2));
        let p = Projection::new(stamp(), &entries, &ViewOptions { sort: SortKey::Size, ..Default::default() }, None);
        assert_eq!(p.source(stamp(), 0, &entries, entries[1].identity.as_ref()), Some(1));
        assert_eq!(p.source(stamp(), 0, &entries, entries[0].identity.as_ref()), None);
        assert_eq!(p.position(&entries, &identity(1)), Some(1));
        assert_eq!(p.position(&entries, &identity(3)), None);
        let rows = p.sources.iter().map(|i| entries[*i].identity.as_ref()).collect::<Vec<_>>();
        let selected = super::super::selection::plan(&rows, &[],
            super::super::selection::Intent::Range { anchor: 0, end: 1, additive: false }, 256)
            .unwrap().into_iter().cloned().collect::<Vec<_>>();
        assert_eq!(selected, vec![identity(2), identity(1)]);
    }
    #[test] fn filtering_and_sorting_share_the_same_visible_source_mapping() {
        let entries = [entry("folder", Some(true), None), entry("large", Some(false), Some(9)), entry("unknown", None, None), entry("small", Some(false), Some(1))];
        let mut query = fm_query::conditions::SearchQuery::default();
        query.conditions.size = ">0".into();
        let all = fm_query::categories::Category::defaults().remove(0);
        let filter = fm_index::EntryPredicate::new(&query, &all).unwrap();
        let p = Projection::new(stamp(), &entries, &ViewOptions { sort: SortKey::Size, ..Default::default() }, Some(&filter));
        assert_eq!(&*p.sources, &[3, 1]);
        assert_eq!(p.source(stamp(), 0, &entries, None), Some(3));
        let p = Projection::new(stamp(), &entries, &ViewOptions { sort: SortKey::Size, descending: true, grouping: EntryGrouping::Mixed, ..Default::default() }, None);
        assert_eq!(&*p.sources, &[1, 3, 0, 2]);
    }
    #[test] fn every_binding_component_and_out_of_range_row_reject_stale_routes() {
        let entries = [entry("one", Some(false), None)];
        let p = Projection::new(stamp(), &entries, &ViewOptions::default(), None);
        let mut stale = [stamp(); 4];
        stale[0].session += 1; stale[1].ticket.generation += 1;
        stale[2].revision += 1; stale[3].presentation += 1;
        for current in stale { assert_eq!(p.source(current, 0, &entries, None), None); }
        assert_eq!(p.source(stamp(), 1, &entries, None), None);
    }
}
