//! Identity and request ownership for the one Inspector, independent of GPUI layout.
use fm_contracts::{Entry, LocatedFile, Ticket};

#[derive(Default)]
pub(crate) struct Request {
    pub entry: Option<Entry>,
    ticket: Option<Ticket>,
    pending: bool,
}
impl Request {
    pub fn same_entry(&self, entry: &Entry) -> bool {
        self.entry.as_ref().is_some_and(|old| {
            old.file == entry.file
                && old.size == entry.size
                && old.modified_ms == entry.modified_ms
                && old.is_dir == entry.is_dir
                && old.is_link == entry.is_link
        })
    }
    pub fn matches(&self, entry: &Entry) -> bool { self.same_entry(entry) && self.ticket.is_some() }
    /// Revoke work/fulfilled payload admission while preserving identity/version.
    /// Resume can reload the same entry after its retained image was released.
    pub fn invalidate(&mut self) -> bool {
        let changed = self.ticket.take().is_some() || self.pending;
        self.pending = false;
        changed
    }
    pub fn begin(&mut self, entry: Entry, ticket: Ticket) {
        self.entry = Some(entry);
        self.ticket = Some(ticket);
        self.pending = true;
    }
    /// The owning actor supplies its current selection and session acceptance as well.
    /// A requestId from another pane/session or an old file can never complete this request.
    pub fn complete(&mut self, ticket: Ticket, current: Option<&LocatedFile>, live: bool) -> bool {
        if !live
            || !self.pending
            || self.ticket != Some(ticket)
            || self.entry.as_ref().map(|e| &e.file) != current
        {
            return false;
        }
        self.pending = false;
        true
    }
    pub fn suspend(&mut self) -> bool {
        self.invalidate()
    }
    pub fn ticket(&self) -> Option<Ticket> {
        self.ticket
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{FileId, Lane};
    fn entry() -> Entry {
        Entry { file: LocatedFile { id: FileId { volume: 7, object: 11 }, path: "owned.pdf".into() },
            name: "owned.pdf".into(), is_dir: false, is_link: false, size: 42, modified_ms: 100,
            details: Default::default() }
    }
    fn ticket(generation: u64) -> Ticket { Ticket { session: 9, lane: Lane::Preview, generation } }
    #[test]
    fn fulfilled_payload_invalidation_preserves_entry_but_resume_requires_a_new_ticket() {
        let entry = entry(); let mut request = Request::default();
        request.begin(entry.clone(), ticket(1));
        assert!(request.complete(ticket(1), Some(&entry.file), true));
        assert!(request.matches(&entry));
        assert!(request.invalidate());
        assert!(request.same_entry(&entry)); assert!(!request.matches(&entry));
        assert!(!request.complete(ticket(1), Some(&entry.file), true));
        request.begin(entry.clone(), ticket(2));
        assert!(!request.complete(ticket(1), Some(&entry.file), true));
        assert!(request.complete(ticket(2), Some(&entry.file), true));
    }
    #[test]
    fn same_path_with_a_changed_identity_or_file_version_is_a_new_document() {
        let entry = entry(); let mut request = Request::default(); request.begin(entry.clone(), ticket(1));
        for field in 0..3 {
            let mut changed = entry.clone();
            match field { 0 => changed.size += 1, 1 => changed.modified_ms += 1, _ => changed.file.id.object += 1 }
            assert!(!request.same_entry(&changed)); assert!(!request.matches(&changed));
        }
        assert!(request.same_entry(&entry));
    }
    #[test]
    fn suspended_pending_request_cannot_complete_after_selection_or_liveness_changes() {
        let entry = entry(); let mut request = Request::default(); request.begin(entry.clone(), ticket(1));
        assert!(!request.complete(ticket(1), None, true));
        assert!(!request.complete(ticket(1), Some(&entry.file), false));
        assert!(request.suspend()); assert!(request.same_entry(&entry));
        assert!(!request.complete(ticket(1), Some(&entry.file), true));
        assert!(!request.suspend());
    }
}
