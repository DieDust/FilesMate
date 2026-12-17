//! A rejected oversized view can still persist its position. This is used only
//! by the workspace autosaver, never for a selection command or filter handoff.
use super::{Stage, Stamp, Tab};
use fm_contracts::{LoadState, LocatedFile, Ticket, VIEW_MEMORY_SCHEMA, ViewMemory};

pub(super) const LIMIT_NOTICE: &str = "重新打开时不恢复本次选择和展开状态";

impl Stamp {
    fn position_only(&self, root: LocatedFile, anchor: Option<LocatedFile>,
                     fraction: f32, state: LoadState) -> Option<ViewMemory> {
        let query_scope = self.options.query.as_ref().map(|_| match self.scope {
            fm_application::SearchScope::Directory => 0,
            fm_application::SearchScope::Subtree => 1,
            fm_application::SearchScope::Global => 2,
        });
        let memory = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            expanded: if query_scope.is_none() { vec![root.clone()] } else { Vec::new() },
            root,
            options: self.options.clone(),
            query_scope,
            selected: Vec::new(),
            parents: Vec::new(),
            primary: None,
            anchor,
            anchor_index: self.top,
            fractional_ratio: fraction,
            state,
        };
        memory.validate().ok()?;
        Some(memory)
    }
}

impl Tab {
    pub(super) fn position_after_limit(&self, ticket: Ticket, revision: u64) -> Option<ViewMemory> {
        let pending = self.memory_pending.as_ref()?;
        let stamp = pending.stamp.as_ref()?;
        let view = self.view.as_ref()?;
        let root = self.root_file.as_ref()?;
        if pending.stage != Stage::Capture || pending.ticket != ticket || view.ticket != ticket
            || view.revision != revision || view.query_generation != pending.query_generation
            || view.root_file.as_ref() != Some(root) || !self.memory_reply_current(pending)
        {
            return None;
        }
        let anchor = stamp.top_row.and_then(|id| {
            self.cache.values().find(|row| row.id == id && row.available)
                .map(|row| row.entry.file.clone())
        });
        let fraction = (f32::from_bits(stamp.fraction) / self.geometry.band_height).clamp(0., 0.999999);
        stamp.position_only(root.clone(), anchor, fraction, view.state.clone())
    }

    pub(crate) fn session_limit_notice(&self) -> Option<&'static str> {
        let notice = self.view_reference.as_ref()?.notice.as_deref()?;
        let stamp = self.memory_seen.as_ref()?;
        let view = self.view.as_ref()?;
        (self.directory_ticket == Some(stamp.ticket) && view.ticket == stamp.ticket
            && stamp.memory_revision == view.memory_revision
            && fm_settings::localization::is_text(LIMIT_NOTICE, notice))
            .then(|| fm_settings::localization::tr(LIMIT_NOTICE))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use fm_contracts::{FileId, Lane, ViewOptions};
    #[test]
    fn position_never_serializes_a_partial_selection_or_primary() {
        let root = LocatedFile { path: r"C:\owned".into(), id: FileId { volume: 9, object: 1 } };
        let anchor = LocatedFile { path: root.path.join("第十项.txt"), id: FileId { volume: 9, object: 2 } };
        let mut stamp = Stamp {
            ticket: Ticket { session: 1, lane: Lane::Directory, generation: 2 },
            revision: Some(7), memory_revision: 4, top: 9, top_row: None,
            fraction: 0, options: ViewOptions::default(), scope: fm_application::SearchScope::Directory,
        };
        let saved = stamp.position_only(root.clone(), Some(anchor.clone()), 0.5, LoadState::Complete).unwrap();
        assert_eq!(saved.expanded, [root.clone()]);
        assert_eq!((saved.anchor, saved.anchor_index, saved.fractional_ratio), (Some(anchor), 9, 0.5));
        assert!(saved.selected.is_empty() && saved.parents.is_empty() && saved.primary.is_none());
        stamp.options.query = Some("测试".into());
        stamp.scope = fm_application::SearchScope::Subtree;
        let saved = stamp.position_only(root.clone(), None, 0., LoadState::Complete).unwrap();
        assert_eq!(saved.query_scope, Some(1));
        assert_eq!(saved.options, stamp.options);
        assert!(saved.expanded.is_empty() && saved.selected.is_empty());
        assert!(stamp.position_only(root, None, f32::NAN, LoadState::Complete).is_none());
    }
}
