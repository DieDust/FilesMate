//! A directory drag belongs to a live owner, not one incremental row revision.
use crate::scrollbar::Geometry;
use fm_contracts::{FileId, RowId, Ticket, ViewSummary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DirectoryOwner {
    session: u64,
    pub ticket: Ticket,
    query_generation: u64,
    cache_epoch: u64,
    root: RowId,
    identity: Option<FileId>,
}
impl DirectoryOwner {
    pub fn capture(session: u64, view: &ViewSummary) -> Self {
        Self {
            session,
            ticket: view.ticket,
            query_generation: view.query_generation,
            cache_epoch: view.cache_epoch,
            root: view.root,
            identity: view.root_file.as_ref().map(|root| root.id),
        }
    }
    pub fn accepts(self, session: u64, view: &ViewSummary, projection_current: bool) -> bool {
        projection_current && self == Self::capture(session, view)
    }
}

pub(crate) fn grab_fraction(geometry: Geometry, scroll: f32, pointer: f32) -> f32 {
    let top = geometry.thumb_top(scroll);
    if geometry.thumb > 0. && pointer >= top && pointer <= top + geometry.thumb {
        ((pointer - top) / geometry.thumb).clamp(0., 1.)
    } else {
        0.5
    }
}

/// Recompute the thumb and its grab point from the latest row count/viewport.
pub(crate) fn offset(view: f32, content: f32, pointer: f32, grab_fraction: f32) -> f32 {
    let geometry = Geometry::new(view, content);
    geometry.scroll_at(pointer - geometry.thumb * grab_fraction.clamp(0., 1.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{Lane, LoadState, LocatedFile};

    fn view() -> ViewSummary {
        ViewSummary {
            cache_epoch: 9, selection_revision: 0, memory_revision: 0,
            cached_rows: vec![], metadata: Default::default(), selection_size: Default::default(),
            ticket: Ticket { session: 7, lane: Lane::Directory, generation: 2 },
            revision: 4, query_generation: 3, root: RowId(11),
            root_file: Some(LocatedFile { path: "C:/owned-recursive".into(), id: FileId { volume: 1, object: 12 } }),
            rows: 80, total: 80, selected: 0, state: LoadState::Loading,
            issues: 0, unknown: 0, anchor_index: 0, preview_changed: false,
            primary: None, primary_index: None,
        }
    }

    #[test]
    fn incremental_expansion_and_metadata_publications_keep_the_live_drag() {
        let mut current = view();
        let owner = DirectoryOwner::capture(7, &current);
        for (revision, rows, state) in [(5, 120, LoadState::Loading), (18, 6000, LoadState::Loading), (19, 6000, LoadState::Complete)] {
            current.revision = revision;
            current.rows = rows;
            current.total = rows;
            current.state = state;
            current.selection_revision += 1;
            assert!(owner.accepts(7, &current, true));
        }
    }

    #[test]
    fn navigation_query_root_and_panel_replacement_revoke_drag_ownership() {
        let current = view();
        let owner = DirectoryOwner::capture(7, &current);
        let mut navigation = current.clone(); navigation.ticket.generation += 1;
        let mut query = current.clone(); query.query_generation += 1;
        let mut root = current.clone(); root.root = RowId(99);
        let mut identity = current.clone(); identity.root_file.as_mut().unwrap().id.object += 1;
        let mut panel = current.clone(); panel.cache_epoch += 1;
        for changed in [navigation, query, root, identity, panel] {
            assert!(!owner.accepts(7, &changed, true));
        }
        assert!(!owner.accepts(8, &current, true));
        assert!(!owner.accepts(7, &current, false));
    }

    #[test]
    fn synthetic_search_roots_keep_the_same_owner_rules() {
        let mut current = view(); current.root_file = None;
        let owner = DirectoryOwner::capture(7, &current);
        current.revision += 1;
        assert!(owner.accepts(7, &current, true));
        current.query_generation += 1;
        assert!(!owner.accepts(7, &current, true));
    }

    #[test]
    fn increasing_content_mid_drag_still_reaches_the_top_and_latest_bottom() {
        let initial = Geometry::new(480., 80. * 28.);
        let fraction = grab_fraction(initial, 0., initial.thumb * 0.8);
        assert!((fraction - 0.8).abs() < 0.0001);
        for (height, content) in [(480., 120. * 28.), (480., 6000. * 28.), (720., 6000. * 28.)] {
            let current = Geometry::new(height, content);
            assert_eq!(offset(height, content, -100., fraction), 0.);
            assert_eq!(offset(height, content, height + 100., fraction), current.max_scroll);
            let pointer = current.travel * 0.4 + current.thumb * fraction;
            assert!((offset(height, content, pointer, fraction) - current.max_scroll * 0.4).abs() < 0.1);
        }
    }

    #[test]
    fn shrinking_to_a_short_or_empty_projection_clamps_without_losing_owner() {
        for content in [0., 200., 480.] {
            assert_eq!(offset(480., content, 460., 0.8), 0.);
        }
        assert_eq!(offset(0., 200., 460., 0.8), 0.);
    }
}
