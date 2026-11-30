//! Bounded display-only labels. Identity is FileId (volume + object), never a
//! path/name or a selection. This cache does no I/O and grants no file authority.
use fm_contracts::FileId;
use fm_application::tag_workflow::RowProjection;
use std::collections::{HashMap, HashSet};
pub(super) const CACHE_LIMIT: usize = 1024;
/// Display-only lookup of the identity already observed in the current admitted
/// directory page. DirectorySnapshot IDs are native filesystem IDs, but are not
/// authority to operate on a current path. This does not promote verification,
/// capture a selection, observe a location, or permit a tag/file mutation.
pub(super) fn display_identity(entry: &fm_contracts::Entry, available: bool) -> Option<FileId> {
    if !available { return None; }
    match &entry.details.verification {
        fm_contracts::EntryVerification::HandleVerified
        | fm_contracts::EntryVerification::DirectorySnapshot => Some(entry.file.id),
        fm_contracts::EntryVerification::Failed(_) => None,
    }
}

#[derive(PartialEq, Eq)]
struct Label { text: String, color: Option<u32> }

#[derive(Default)]
pub(super) struct RowLabels {
    revision: Option<u64>,
    wanted: Vec<FileId>,
    wanted_ids: HashSet<FileId>,
    values: HashMap<FileId, Label>,
}
impl RowLabels {
    pub(super) fn reconcile(&mut self, revision: u64, identities: impl IntoIterator<Item=FileId>) {
        if self.revision != Some(revision) { self.values.clear(); }
        self.revision = Some(revision);
        let mut seen = HashSet::new();
        self.wanted = identities.into_iter().filter(|id| seen.insert(*id)).take(CACHE_LIMIT).collect();
        self.wanted_ids = self.wanted.iter().copied().collect();
        self.values.retain(|id, _| self.wanted_ids.contains(id));
    }
    pub(super) fn missing(&self) -> Vec<FileId> {
        self.wanted.iter().copied().filter(|id| !self.values.contains_key(id))
            .take(fm_application::tag_metadata::FILE_BATCH_LIMIT).collect()
    }
    pub(super) fn accept(&mut self, projection: &RowProjection) -> bool {
        if self.revision != Some(projection.revision) { return false; }
        let mut changed = false;
        for (id, tags) in &projection.items {
            if !self.wanted_ids.contains(id) { continue; }
            let text = if tags.is_empty() { "—".into() }
                else { tags.iter().map(|tag| tag.name.as_str()).collect::<Vec<_>>().join(" · ") };
            let label = Label { text, color: tags.first().map(|tag| tag.color) };
            if self.values.get(id) != Some(&label) { self.values.insert(*id, label); changed = true; }
        }
        changed
    }
    pub(super) fn text(&self, revision: u64, id: FileId) -> Option<&str> {
        self.label(revision,id).map(|label|label.text.as_str())
    }
    pub(super) fn color(&self, revision: u64, id: FileId) -> Option<u32> {
        self.label(revision,id).and_then(|label|label.color)
    }
    fn label(&self, revision: u64, id: FileId) -> Option<&Label> {
        (self.revision == Some(revision)).then(|| self.values.get(&id)).flatten()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::tag_metadata::Tag;
    fn id(object:u64)->FileId { FileId { volume:7, object } }
    fn projection(revision:u64, identity:FileId, name:&str)->RowProjection {
        RowProjection { revision, items:vec![(identity,vec![Tag{id:1,name:name.into(),color:0,position:0}])] }
    }
    #[test]
    fn row_labels_revision_identity_and_visible_window_are_exact() {
        let mut c=RowLabels::default(); c.reconcile(1,[id(10),id(20)]);
        assert!(c.accept(&projection(1,id(10),"Review")));
        assert_eq!(c.text(1,id(10)),Some("Review")); assert_eq!(c.text(1,id(20)),None);
        // A replacement at the same path has a different object and cannot inherit.
        c.reconcile(1,[id(20)]); assert_eq!(c.text(1,id(10)),None);
        assert!(!c.accept(&projection(1,id(10),"late")));
        assert!(!c.accept(&projection(2,id(20),"future")));
        c.reconcile(2,[id(20)]); assert!(!c.accept(&projection(1,id(20),"old")));
        assert!(c.accept(&projection(2,id(20),"Updated")));
        assert_eq!(c.text(1,id(20)),None); assert_eq!(c.text(2,id(20)),Some("Updated"));
    }
    #[test]
    fn row_labels_batches_are_bounded_and_confirmed_empty_is_not_loading() {
        let mut c=RowLabels::default(); c.reconcile(9,(0..5000).map(id));
        assert_eq!(c.wanted.len(),CACHE_LIMIT); assert_eq!(c.missing().len(),512);
        assert!(c.accept(&RowProjection{revision:9,items:vec![(id(0),vec![])]}));
        assert_eq!(c.text(9,id(0)),Some("—")); assert_eq!(c.text(9,id(1)),None);
        c.reconcile(10,[id(0)]); assert_eq!(c.text(10,id(0)),None);
    }
}

#[cfg(test)]
mod snapshot_display_tests {
    use super::*;
    use fm_contracts::{Entry, EntryDetails, EntryVerification, LocatedFile};
    use fm_application::tag_metadata::Tag;
    fn snapshot(volume: u64, object: u64) -> Entry {
        Entry { file: LocatedFile { id: FileId { volume, object }, path: "C:/owned/same.txt".into() },
            name: "same.txt".into(), is_dir: false, is_link: false, size: 1, modified_ms: 1,
            details: EntryDetails { verification: EntryVerification::DirectorySnapshot,
                attributes: Some(32), ..Default::default() } }
    }
    fn tagged(id: FileId) -> RowProjection {
        RowProjection { revision: 7, items: vec![(id, vec![Tag { id: 1, name: "Review".into(), color: 0, position: 0 }])] }
    }
    #[test]
    fn unselected_native_snapshot_rows_display_tagged_and_confirmed_empty_without_capture() {
        let alpha = snapshot(7, 10); let beta = snapshot(7, 20);
        let before = [alpha.clone(), beta.clone()];
        let mut labels = RowLabels::default();
        labels.reconcile(7, [&alpha, &beta].into_iter().filter_map(|e| display_identity(e, true)));
        assert_eq!(labels.missing(), vec![alpha.file.id, beta.file.id]);
        assert!(labels.accept(&tagged(alpha.file.id)));
        assert!(labels.accept(&RowProjection { revision: 7, items: vec![(beta.file.id, vec![])] }));
        assert_eq!(labels.text(7, alpha.file.id), Some("Review"));
        assert_eq!(labels.text(7, beta.file.id), Some("\u{2014}"));
        assert_eq!([alpha.clone(), beta.clone()], before);
        assert!(!alpha.details.verification.verified()); assert!(!beta.details.verification.verified());
    }
    #[test]
    fn failed_and_unavailable_rows_are_not_display_demands_or_operation_authority() {
        let mut entry = snapshot(7, 10);
        assert_eq!(display_identity(&entry, false), None);
        entry.details.verification = EntryVerification::Failed("access denied".into());
        assert_eq!(display_identity(&entry, true), None);
        assert!(!entry.details.verification.verified());
        entry.details.verification = EntryVerification::HandleVerified;
        assert_eq!(display_identity(&entry, true), Some(entry.file.id));
        assert_eq!(display_identity(&entry, false), None);
    }
    #[test]
    fn snapshot_display_keys_full_identity_and_rejects_late_old_path_identity() {
        let old = snapshot(7, 10); let other_volume = snapshot(8, 10); let replacement = snapshot(7, 11);
        assert_eq!(old.file.path, replacement.file.path);
        let mut labels = RowLabels::default();
        labels.reconcile(7, [&old, &other_volume].into_iter().filter_map(|e| display_identity(e, true)));
        assert!(labels.accept(&tagged(old.file.id)));
        assert_eq!(labels.text(7, other_volume.file.id), None);
        labels.reconcile(7, display_identity(&replacement, true));
        assert_eq!(labels.text(7, old.file.id), None);
        assert!(!labels.accept(&tagged(old.file.id)));
        assert_eq!(labels.text(7, replacement.file.id), None);
        assert!(labels.accept(&RowProjection { revision: 7, items: vec![(replacement.file.id, vec![])] }));
        assert_eq!(labels.text(7, replacement.file.id), Some("\u{2014}"));
        labels.reconcile(8, display_identity(&replacement, true));
        assert!(!labels.accept(&tagged(replacement.file.id)));
        assert_eq!(labels.text(8, replacement.file.id), None);
        assert!(!replacement.details.verification.verified());
    }
}
