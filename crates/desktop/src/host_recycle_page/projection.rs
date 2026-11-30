//! Read-only row projection. Native identities, tickets and entries stay untouched.
use fm_recycle_bin::{RecycleEntry, RecycleIdentity, RecycleTicket};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Sort { #[default] Native, Name, Type, Size, Deleted, Location }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Filter { #[default] All, Files, Folders, Unknown }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Options {
    pub sort: Sort,
    pub descending: bool,
    pub filter: Filter,
    pub columns: [bool; 5],
}
impl Default for Options {
    fn default() -> Self { Self { sort: Sort::Native, descending: false, filter: Filter::All, columns: [true; 5] } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub session: u64,
    pub ticket: RecycleTicket,
    pub revision: u64,
    pub presentation: u64,
}
#[derive(Clone)]
pub(super) struct Projection { pub stamp: Stamp, pub sources: Rc<[usize]> }
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Value { Text(String), Number(u64), Missing }
impl Projection {
    pub fn new(stamp: Stamp, entries: &[RecycleEntry], options: Options) -> Self {
        let mut rows = entries.iter().enumerate().filter(|(_, e)| match options.filter {
            Filter::All => true, Filter::Files => e.directory == Some(false),
            Filter::Folders => e.directory == Some(true), Filter::Unknown => e.directory.is_none(),
        }).map(|(i, e)| {
            let value = match options.sort {
                Sort::Native => Value::Missing,
                Sort::Name => Value::Text(e.name.to_lowercase()),
                Sort::Type => match e.directory {
                    Some(true) => Value::Text(String::new()),
                    Some(false) => Value::Text(std::path::Path::new(&e.name).extension()
                        .map(|v| v.to_string_lossy().to_lowercase()).unwrap_or_default()),
                    None => Value::Missing,
                },
                Sort::Size => if e.directory == Some(true) { Value::Missing } else { e.size.map(Value::Number).unwrap_or(Value::Missing) },
                Sort::Deleted => e.deleted_filetime.map(Value::Number).unwrap_or(Value::Missing),
                Sort::Location => e.original_path.as_ref().and_then(|p| p.parent())
                    .map(|p| Value::Text(p.to_string_lossy().to_lowercase())).unwrap_or(Value::Missing),
            };
            (i, value)
        }).collect::<Vec<_>>();
        if options.sort != Sort::Native {
            rows.sort_by(|(a, av), (b, bv)| {
                // Unknown metadata stays last in either direction. Equal labels
                // retain native order; neither label nor path becomes identity.
                let order = match (av, bv) {
                    (Value::Missing, Value::Missing) => std::cmp::Ordering::Equal,
                    (Value::Missing, _) => std::cmp::Ordering::Greater,
                    (_, Value::Missing) => std::cmp::Ordering::Less,
                    _ if options.descending => bv.cmp(av), _ => av.cmp(bv),
                };
                order.then_with(|| a.cmp(b))
            });
        }
        Self { stamp, sources: rows.into_iter().map(|(i, _)| i).collect::<Vec<_>>().into() }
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
    #[test] fn native_order_and_equal_names_keep_distinct_source_rows() {
        let entries = [entry("same.txt", Some(false), Some(9)), entry("A.txt", Some(false), Some(2)), entry("same.txt", Some(false), Some(1))];
        assert_eq!(&*Projection::new(stamp(), &entries, Options::default()).sources, &[0, 1, 2]);
        let p = Projection::new(stamp(), &entries, Options { sort: Sort::Name, ..Options::default() });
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
        let p = Projection::new(stamp(), &entries, Options { sort: Sort::Size, ..Options::default() });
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
        let p = Projection::new(stamp(), &entries, Options { sort: Sort::Size, filter: Filter::Files, ..Options::default() });
        assert_eq!(&*p.sources, &[3, 1]);
        assert_eq!(p.source(stamp(), 0, &entries, None), Some(3));
        let p = Projection::new(stamp(), &entries, Options { sort: Sort::Size, descending: true, ..Options::default() });
        assert_eq!(&*p.sources, &[1, 3, 0, 2]);
    }
    #[test] fn every_binding_component_and_out_of_range_row_reject_stale_routes() {
        let entries = [entry("one", Some(false), None)];
        let p = Projection::new(stamp(), &entries, Options::default());
        let mut stale = [stamp(); 4];
        stale[0].session += 1; stale[1].ticket.generation += 1;
        stale[2].revision += 1; stale[3].presentation += 1;
        for current in stale { assert_eq!(p.source(current, 0, &entries, None), None); }
        assert_eq!(p.source(stamp(), 1, &entries, None), None);
    }
}
