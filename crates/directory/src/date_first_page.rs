//! Sort the visible prefix of a complete native enumeration. These are display
//! values, and the entries still require normal verification for file operations.
use fm_contracts::{Entry, EntryGrouping, SortKey, ViewOptions};
use std::{cmp::Ordering, collections::BinaryHeap, path::Path};

pub(crate) const ROWS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Order {
    field: SortKey,
    descending: bool,
    grouping: EntryGrouping,
    show_hidden: bool,
}

impl Order {
    pub(crate) fn for_options(options: &ViewOptions) -> Option<Self> {
        if !matches!(options.sort, SortKey::Modified | SortKey::Created)
            || options.query.is_some()
            || options.query_subtree
            || options.search.is_some()
            || options.index_directory.is_some()
            || !options.filter.is_empty()
        {
            return None;
        }
        Some(Self {
            field: options.sort,
            descending: options.descending,
            grouping: options.grouping,
            show_hidden: options.show_hidden,
        })
    }

    fn date(self, entry: &Entry) -> Option<u64> {
        if self.field == SortKey::Created { entry.details.created_ms } else { Some(entry.modified_ms) }
    }

    pub(crate) fn compare(self, a: &Entry, a_key: &str, b: &Entry, b_key: &str) -> Ordering {
        let first = self.date(a);
        let second = self.date(b);
        first.is_none().cmp(&second.is_none())
            .then_with(|| match self.grouping {
                EntryGrouping::FoldersFirst => b.is_dir.cmp(&a.is_dir),
                EntryGrouping::FilesFirst => a.is_dir.cmp(&b.is_dir),
                EntryGrouping::Mixed => Ordering::Equal,
            })
            .then_with(|| if self.descending { second.cmp(&first) } else { first.cmp(&second) })
            .then_with(|| crate::catalog::natural(a_key, b_key))
            .then_with(|| {
                let base = |entry: &Entry| crate::catalog::raw(Path::new(entry.file.path.file_name().unwrap_or_default()));
                base(a).cmp(&base(b))
            })
    }
}

struct Ranked {
    order: Order,
    entry: Entry,
    key: String,
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool { self.cmp(other) == Ordering::Equal }
}
impl Eq for Ranked {}
impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> { Some(self.cmp(other)) }
}
impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        debug_assert_eq!(self.order, other.order);
        self.order.compare(&self.entry, &self.key, &other.entry, &other.key)
    }
}

pub(crate) struct Window {
    order: Order,
    rows: BinaryHeap<Ranked>,
}

impl Window {
    pub(crate) fn new(order: Order) -> Self {
        Self { order, rows: BinaryHeap::with_capacity(ROWS) }
    }

    pub(crate) fn observe(&mut self, entry: &Entry, key: &str) {
        if !self.order.show_hidden && entry.details.attributes.is_some_and(|flags| flags & 2 != 0) {
            return;
        }
        if self.rows.len() == ROWS {
            let last = self.rows.peek().expect("full first page");
            if self.order.compare(entry, key, &last.entry, &last.key) != Ordering::Less {
                return;
            }
            self.rows.pop();
        }
        self.rows.push(Ranked { order: self.order, entry: entry.clone(), key: key.to_owned() });
    }

    pub(crate) fn take_rows(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.rows).into_sorted_vec().into_iter().map(|ranked| ranked.entry).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, sort_metadata_tests::{Fixture, entry, seed}};
    use fm_contracts::EntryVerification;

    #[test]
    fn date_first_page_matches_catalog_in_both_directions_with_ties_and_hidden_files() {
        let fixture = Fixture::new("date-prefix");
        let mut catalog = Catalog::open(Path::new(":memory:")).unwrap();
        catalog.native_date_display = true;
        let entries: Vec<_> = (0..195).map(|n| {
            let name = if n % 2 == 0 { format!("ITEM-{n:02}.txt") } else { format!("item-{n}.txt") };
            let mut item = entry(n + 2, fixture.0.join(&name), n % 3 == 0);
            item.name = name;
            item.modified_ms = n % 7;
            item.details.created_ms = (n % 5 != 0).then_some(n % 11);
            item.details.attributes = Some(if n % 4 == 0 { 2 } else { 32 });
            item.details.verification = EntryVerification::DirectorySnapshot;
            item
        }).collect();
        seed(&catalog, &fixture.0, &entries);
        for sort in [SortKey::Modified, SortKey::Created] {
            for grouping in [EntryGrouping::FoldersFirst, EntryGrouping::Mixed, EntryGrouping::FilesFirst] {
                for descending in [false, true] {
                    let options = ViewOptions { sort, descending, grouping, show_hidden: false, ..Default::default() };
                    let mut window = Window::new(Order::for_options(&options).unwrap());
                    for item in entries.iter().rev() {
                        window.observe(item, &item.name.to_lowercase());
                    }
                    catalog.project(1, &options, None, 0).unwrap();
                    let expected: Vec<_> = catalog.page(1, 0).unwrap().into_iter().take(ROWS).map(|row|row.entry.file).collect();
                    let actual: Vec<_> = window.take_rows().into_iter().map(|item|item.file).collect();
                    assert_eq!(actual, expected, "{options:?}");
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn date_first_page_reaches_browsing_before_authoritative_rows_without_marking_metadata_verified() {
        use crate::service::{Client, Command};
        use fm_contracts::{Cancel, DirectoryUpdate, Lane, Ticket, LoadState};
        use std::{fs, sync::mpsc, time::{Duration, Instant, UNIX_EPOCH}};

        let fixture = Fixture::new("date-native");
        let root = fixture.0.join("source");
        fs::create_dir(&root).unwrap();
        for n in 0..160 {
            let file = fs::File::create(root.join(format!("item-{n:03}.txt"))).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + n))).unwrap();
        }
        let (notify, first_page) = mpsc::sync_channel(4);
        let client = Client::start_for_browsing_notifying(fixture.0.join("catalog"), None, move |session| {
            notify.try_send(session).expect("one wake per browse");
        }).unwrap();
        let (reply, updates) = mpsc::sync_channel(32);
        let ticket = Ticket { session: 41, lane: Lane::Directory, generation: 1 };
        let expected = fm_platform_windows::locate(&root).unwrap().id;
        let options = ViewOptions { sort: SortKey::Modified, descending: true, ..Default::default() };
        assert!(client.open_configured(ticket, root, Some(expected), Cancel::default(), reply, 3, options).unwrap());
        let until = Instant::now() + Duration::from_secs(8);
        let mut prefix = None;
        loop {
            match updates.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap() {
                DirectoryUpdate::ProvisionalRows { rows, query_generation: 3, .. } => {
                    assert_eq!(rows.len(), ROWS);
                    assert!(rows.iter().all(|r| r.id.0 < 0 && r.entry.details.verification.pending()));
                    assert_eq!(first_page.recv_timeout(Duration::from_secs(1)).unwrap(), ticket.session);
                    prefix = Some(rows.into_iter().map(|row|row.entry.file).collect::<Vec<_>>());
                }
                DirectoryUpdate::View(view) if view.total == 160 && matches!(view.state, LoadState::Complete) => {
                    let expected: Vec<_> = view.cached_rows.iter().take(ROWS).map(|(_, row)| row.entry.file.clone()).collect();
                    assert_eq!(prefix.expect("native screen before complete view"), expected);
                    assert_eq!(expected[0].path.file_name().unwrap(), "item-159.txt");
                    assert!(view.cached_rows.iter().all(|(_, row)|row.entry.details.verification.pending()));
                    assert!(first_page.try_recv().is_err());
                    break;
                }
                DirectoryUpdate::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        client.send(Command::Close(ticket.session)).unwrap();
    }
}
