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
        // The original all-items name view already streams its first batch.
        // For a filtered name view, rank only visible entries before publishing.
        let visible_names = options.sort == SortKey::Name && !options.show_hidden;
        if !(visible_names || matches!(options.sort, SortKey::Modified | SortKey::Created))
            || !options.allowed_file_patterns.is_empty()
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
        let group = match self.grouping {
            EntryGrouping::FoldersFirst => b.is_dir.cmp(&a.is_dir),
            EntryGrouping::FilesFirst => a.is_dir.cmp(&b.is_dir),
            EntryGrouping::Mixed => Ordering::Equal,
        };
        if self.field == SortKey::Name {
            return group.then_with(|| {
                let order = crate::catalog::natural(a_key, b_key);
                if self.descending { order.reverse() } else { order }
            });
        }
        let first = self.date(a);
        let second = self.date(b);
        first.is_none().cmp(&second.is_none())
            .then(group)
            .then_with(|| if self.descending { second.cmp(&first) } else { first.cmp(&second) })
            .then_with(|| crate::catalog::natural(a_key, b_key))
            .then_with(|| {
                let base = |entry: &Entry| crate::catalog::raw(Path::new(entry.file.path.file_name().unwrap_or_default()));
                base(a).cmp(&base(b))
            })
    }
}

struct Ranked {
    // A pristine catalog assigns row IDs in native enumeration order.
    ordinal: u64,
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
            .then_with(|| self.ordinal.cmp(&other.ordinal))
    }
}

pub(crate) struct Window {
    order: Order,
    rows: BinaryHeap<Ranked>,
    next: u64,
}

impl Window {
    pub(crate) fn new(order: Order) -> Self {
        Self { order, rows: BinaryHeap::with_capacity(ROWS), next: 0 }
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
        self.rows.push(Ranked { ordinal: self.next, order: self.order, entry: entry.clone(), key: key.to_owned() });
        self.next += 1;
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
    fn mixed_pinyin_first_page_catalog_and_jump_share_the_same_order() {
        use crate::alphabet_jump::{AlphabetPrefix, Scope};
        let fixture = Fixture::new("pinyin-order");
        let mut catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let names = ["上海", "北京", "安徽", "Apple", "广州", "Banana", "重庆", "Beijing2", "北京10"];
        let entries: Vec<_> = names.iter().enumerate().map(|(i, name)| {
            let mut item = entry(i as u64 + 2, fixture.0.join(name), true);
            item.name = name.to_string();
            item.details.attributes = Some(0x10); // Visible directory, independent of the fixture ID.
            item
        }).collect();
        seed(&catalog, &fixture.0, &entries);
        for descending in [false, true] {
            let mut expected = ["安徽", "Apple", "Banana", "北京", "Beijing2", "北京10", "重庆", "广州", "上海"];
            if descending { expected.reverse(); }
            let options = ViewOptions { sort: SortKey::Name, descending, show_hidden: false, ..Default::default() };
            let mut window = Window::new(Order::for_options(&options).unwrap());
            for item in &entries {
                window.observe(item, &item.name.to_lowercase());
            }
            let first = window.take_rows();
            assert_eq!(first.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), expected);
            catalog.project(1, &options, None, 0).unwrap();
            let page = catalog.page(1, 0).unwrap();
            assert_eq!(page.iter().map(|r| r.entry.name.as_str()).collect::<Vec<_>>(), expected);
            let mut prefix = AlphabetPrefix::default();
            catalog.alphabet_slice(1, &mut prefix, || false).unwrap();
            let positions = prefix.positions().unwrap().positions(Scope::Folders);
            assert_eq!(positions[0], Some(if descending { 7 } else { 0 }));
            assert_eq!(positions[1], Some(if descending { 3 } else { 2 }));
            assert_eq!(positions[2], Some(if descending { 2 } else { 6 }));
        }
    }

    #[test]
    fn first_page_matches_catalog_in_both_directions_with_ties_and_hidden_files() {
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
        for sort in [SortKey::Name, SortKey::Modified, SortKey::Created] {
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

    #[test]
    fn first_page_respects_filters_and_native_order_for_equal_name_keys() {
        let mut options = ViewOptions { show_hidden: false, ..Default::default() };
        let mut window = Window::new(Order::for_options(&options).unwrap());
        for name in ["a", "A", "x10", "x2", "hidden"] {
            let mut item = entry(2, Path::new("root").join(name), false);
            item.details.attributes = Some(if name == "hidden" { 2 } else { 32 });
            item.name = name.into();
            window.observe(&item, &name.to_lowercase());
        }
        assert_eq!(window.take_rows().iter().map(|item|item.name.as_str()).collect::<Vec<_>>(),
            ["a", "A", "x2", "x10"]);
        options.allowed_file_patterns.push("*.pdf".into());
        assert!(Order::for_options(&options).is_none());
        options.allowed_file_patterns.clear();
        options.filter = "only".into();
        assert!(Order::for_options(&options).is_none());
        options.filter.clear();
        options.query = Some("find".into());
        assert!(Order::for_options(&options).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn date_first_page_reaches_browsing_before_authoritative_rows_without_marking_metadata_verified() {
        check_native_prefix(ViewOptions { sort: SortKey::Modified, descending: true, ..Default::default() }, "item-159.txt");
    }

    #[cfg(windows)]
    #[test]
    fn visible_names_reach_browsing_before_catalog_commit() {
        check_native_prefix(ViewOptions { show_hidden: false, ..Default::default() }, "安徽.txt");
    }

    #[cfg(windows)]
    fn check_native_prefix(options: ViewOptions, first_name: &str) {
        use crate::service::{Client, Command};
        use fm_contracts::{Cancel, DirectoryUpdate, Lane, Ticket, LoadState};
        use std::{fs, sync::mpsc, time::{Duration, Instant, UNIX_EPOCH}};

        let fixture = Fixture::new("date-native");
        let root = fixture.0.join("source");
        fs::create_dir(&root).unwrap();
        for n in 0..160 {
            // NTFS enumeration order differs from the mixed pinyin view.
            let name = match n {
                0 => "上海.txt".to_owned(),
                1 => "安徽.txt".to_owned(),
                2 => "Apple.txt".to_owned(),
                _ => format!("item-{n:03}.txt"),
            };
            let file = fs::File::create(root.join(name)).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + n))).unwrap();
        }
        let (notify, first_page) = mpsc::sync_channel(4);
        let client = Client::start_for_browsing_notifying(fixture.0.join("catalog"), None, move |session| {
            notify.try_send(session).expect("one wake per browse");
        }).unwrap();
        let (reply, updates) = mpsc::sync_channel(32);
        let ticket = Ticket { session: 41, lane: Lane::Directory, generation: 1 };
        let expected = fm_platform_windows::locate(&root).unwrap().id;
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
                    assert_eq!(expected[0].path.file_name().unwrap(), first_name);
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
