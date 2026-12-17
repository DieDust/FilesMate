//! A newly read directory may already be at the saved default position.
//! Never authorize a selection or rebuild a viewport from the visible page.
use super::Tab;
use fm_contracts::{LoadState, LocatedFile, ViewMemory};

fn default_position(memory: &ViewMemory, first: Option<&LocatedFile>) -> bool {
    memory.query_scope.is_none()
        && memory.options.query.is_none()
        && !memory.options.query_subtree
        && memory.options.search.is_none()
        && memory.options.filter.is_empty()
        && memory.options.allowed_file_patterns.is_empty()
        && memory.options.index_directory.is_none()
        && memory.selected.is_empty()
        && memory.primary.is_none()
        && memory.expanded.as_slice() == std::slice::from_ref(&memory.root)
        && memory.parents.as_slice() == std::slice::from_ref(&memory.root)
        && memory.anchor_index == 0
        && memory.fractional_ratio == 0.
        && memory.anchor.as_ref() == first
        && matches!(
            (&memory.state, first),
            (LoadState::Empty, None) | (LoadState::Complete | LoadState::Loading, Some(_))
        )
}

impl Tab {
    pub(super) fn at_saved_default(&self, memory: &ViewMemory) -> bool {
        if !self.directory_projection_current()
            || self.kind != crate::TabKind::Directory
            || self.root_file.as_ref() != Some(&memory.root)
            || self.options != memory.options
            || self.recursive == Some(true)
            || self.memory_selection_queued.is_some()
            || self.cancelled_filter_restoring
            || self.cancelled_filter_live
            || self.sibling_restore.is_some()
            || self
                .view_reference
                .as_ref()
                .is_none_or(|r| r.key.is_none() || r.notice.is_some())
            || self.viewport_control.is_some()
            // flush_live_anchor deliberately queues the first row until
            // memory_loaded is set. Keep this ticket's retry pending so the
            // normal FIFO sends it after the no-op. A different owner or
            // nonzero scroll position cannot take this path.
            || self.anchor_retry.is_some_and(|owner| Some(owner) != self.directory_ticket)
            || self.scroll_restore.is_some()
            || self.restored_viewport_pending()
            || self.top != 0
            || self.fractional_offset != 0.
            || self
                .live_anchor()
                .is_some_and(|a| a.top != 0 || a.fractional_offset != 0.)
        {
            return false;
        }
        let Some(view) = &self.view else {
            return false;
        };
        // The initial options command (e.g. hide hidden files) changes
        // the actor's default options exactly once. Any later memory
        // change must still pass through the full restore path.
        if view.memory_revision != u64::from(self.options != fm_contracts::ViewOptions::default())
            || view.selection_revision != 0
            || view.root_file != self.root_file
            || view.selected != 0
            || view.primary.is_some()
            || view.anchor_index != 0
            || view.issues != 0
            || view.unknown != 0
            // An auto-save can capture a provisional first page. It cannot
            // prove anything about the current directory. Require a completed
            // live scan plus exact identity equality below, even in that case.
            || !matches!((&view.state, view.rows), (LoadState::Empty, 0) | (LoadState::Complete, 1..))
        {
            return false;
        }
        if view.rows == 0 {
            return self.top_row.is_none() && default_position(memory, None);
        }
        self.cache.get(&0).is_some_and(|row| {
            row.available
                && !row.expanded
                && !row.selected
                && self.top_row.is_none_or(|id| id == row.id)
                && default_position(memory, Some(&row.entry.file))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{FileId, VIEW_MEMORY_SCHEMA, ViewOptions};
    #[test]
    fn only_a_clean_matching_root_and_first_row_need_no_restore() {
        let root = LocatedFile {
            path: r"C:\owned".into(),
            id: FileId {
                volume: 9,
                object: 1,
            },
        };
        let first = LocatedFile {
            path: root.path.join("第一项.txt"),
            id: FileId {
                volume: 9,
                object: 2,
            },
        };
        let mem = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            root: root.clone(),
            options: ViewOptions::default(),
            query_scope: None,
            selected: Vec::new(),
            primary: None,
            expanded: vec![root.clone()],
            parents: vec![root.clone()],
            anchor: Some(first.clone()),
            anchor_index: 0,
            fractional_ratio: 0.,
            state: LoadState::Complete,
        };
        assert!(default_position(&mem, Some(&first)));
        let replacement = LocatedFile {
            id: root.id,
            ..first.clone()
        };
        assert!(!default_position(&mem, Some(&replacement)));
        assert!(!default_position(&mem, None));
        let provisional = ViewMemory {
            state: LoadState::Loading,
            ..mem.clone()
        };
        assert!(default_position(&provisional, Some(&first)));
        assert!(!default_position(&provisional, Some(&replacement)));
        for alter in [
            ViewMemory {
                state: LoadState::Unknown,
                ..mem.clone()
            },
            ViewMemory {
                selected: vec![first.clone()],
                ..mem.clone()
            },
            ViewMemory {
                primary: Some(first.clone()),
                ..mem.clone()
            },
            ViewMemory {
                expanded: vec![root.clone(), first.clone()],
                ..mem.clone()
            },
            ViewMemory {
                parents: vec![root, first.clone()],
                ..mem.clone()
            },
            ViewMemory {
                fractional_ratio: 0.5,
                ..mem.clone()
            },
            ViewMemory {
                anchor_index: 2,
                ..mem.clone()
            },
            ViewMemory {
                query_scope: Some(1),
                ..mem.clone()
            },
            ViewMemory {
                options: ViewOptions {
                    filter: "pdf".into(),
                    ..Default::default()
                },
                ..mem.clone()
            },
        ] {
            assert!(!default_position(&alter, Some(&first)));
        }
        let empty = ViewMemory {
            state: LoadState::Empty,
            anchor: None,
            ..mem
        };
        assert!(default_position(&empty, None));
        assert!(!default_position(&empty, Some(&first)));
    }
}
