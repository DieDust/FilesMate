//! A negative answer for one literal filename search. This does not populate
//! the catalog, retire expansion work or certify watcher coverage. The normal
//! scan still owns those, including error reporting and future live updates.
use super::*;

#[derive(Clone)]
pub(crate) struct NameCheck {
    generation: u64,
    watch: u64,
    text: String,
}

impl NameCheck {
    pub(crate) fn start(
        options: &ViewOptions,
        generation: u64,
        registration: Option<(u64, Option<bool>)>,
    ) -> Option<Self> {
        if !options.query_subtree || !crate::local_filter::literal(options) {
            return None;
        }
        let (watch, Some(true)) = registration? else { return None };
        let text = options.query.as_ref().filter(|s| !s.is_empty())?.clone();
        Some(Self { generation, watch, text })
    }

    pub(crate) fn current(
        &self,
        options: &ViewOptions,
        generation: u64,
        registration: Option<(u64, Option<bool>)>,
    ) -> bool {
        self.generation == generation && registration == Some((self.watch, Some(true)))
            && options.query_subtree && crate::local_filter::literal(options)
            && options.query.as_ref() == Some(&self.text)
    }

    #[cfg(not(windows))]
    pub(super) fn absent(&self, _: &Entry, _: &Cancel) -> bool { false }

    #[cfg(windows)]
    pub(super) fn absent(&self, root: &Entry, cancel: &Cancel) -> bool {
        use fm_platform_windows::directory_snapshot::Reader;
        // Only spend a bounded amount of an existing worker's time. Every
        // uncertain case falls back to the full scan, including *any* name
        // hit before hidden-file, extension and other filters are applied.
        let end = Instant::now() + Duration::from_millis(230);
        let key = self.text.to_lowercase();
        // scan_for_query already holds a recursive ReadGuard for the root.
        // Reuse the same buffer. Each reopen checks the volume, file ID and
        // reparse attribute on the directory handle before it is read.
        let Ok(mut reader) = Reader::open(root, cancel) else { return false };
        let mut pending = Vec::new();
        let mut queued_bytes = 0usize;
        loop {
            if cancel.is_cancelled() || Instant::now() >= end { return false; }
            loop {
                if cancel.is_cancelled() || Instant::now() >= end { return false; }
                let Ok(row) = reader.next() else { return false };
                let Some(row) = row else { break };
                if row.name.to_lowercase().contains(&key) { return false; }
                if row.is_dir && !row.is_link {
                    queued_bytes += row.path.as_os_str().len() + row.name.len();
                    if pending.len() >= 2048 || queued_bytes > 2 * 1024 * 1024 { return false; }
                    pending.push(LocatedFile { path: row.path, id: row.id });
                }
            }
            if reader.verify_root().is_err() || cancel.is_cancelled() { return false; }
            let Some(next) = pending.pop() else { break };
            #[cfg(test)]
            if super::SCAN_FAULTS.get().is_some_and(|faults| {
                faults.lock().unwrap().contains_key(&next.path)
            }) { return false; }
            if reader.reopen_directory(next).is_err() { return false; }
        }
        !cancel.is_cancelled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_healthy_matching_literal_request_can_use_a_negative_result() {
        let mut options = ViewOptions {
            query_subtree: true,
            query: Some("abc".into()),
            ..Default::default()
        };
        let healthy = Some((2, Some(true)));
        let check = NameCheck::start(&options, 7, healthy).unwrap();
        assert!(NameCheck::start(&options, 7, None).is_none());
        assert!(NameCheck::start(&options, 7, Some((2, None))).is_none());
        assert!(check.current(&options, 7, healthy));
        assert!(!check.current(&options, 8, healthy));
        assert!(!check.current(&options, 7, Some((3, Some(true)))));
        assert!(!check.current(&options, 7, Some((2, Some(false)))));
        options.query_path = true;
        assert!(NameCheck::start(&options, 7, healthy).is_none());
        assert!(!check.current(&options, 7, healthy));
        options.query_path = false;
        options.query = Some("xyz".into());
        assert!(!check.current(&options, 7, healthy));
    }
}
