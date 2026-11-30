//! Settings page controller only. It does not open a popup or change menu/query state.
use crate::shared_preferences::filter_sort_store::{Receipt, receipt};
use fm_settings::{
    Preferences,
    filter_sort_settings::{Draft, Edit},
};

pub(crate) const ROUTE: &str = "settings/filter-sort";
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Section {
    Categories,
    Extensions,
    SortItems,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SaveState {
    Clean,
    Editing,
    Saving(u64),
    Saved,
    Failed(String),
    ChangedElsewhere,
}
pub(crate) enum Commit {
    Unchanged,
    Queued { revision: u64, accepted: Draft },
}
/// One per settings tab, never a process-global management popup.
pub(crate) struct Session {
    draft: Draft,
    pub section: Section,
    pub selected_category: Option<String>,
    pub state: SaveState,
    pending: Option<u64>,
}
impl Session {
    pub(crate) fn open(preferences: &Preferences, section: Section) -> Result<Self, String> {
        let draft = Draft::open(preferences)?;
        let state = if draft.is_dirty()? {
            SaveState::Editing
        } else {
            SaveState::Clean
        };
        Ok(Self {
            draft,
            section,
            selected_category: None,
            state,
            pending: None,
        })
    }
    pub(crate) fn draft(&self) -> &Draft {
        &self.draft
    }
    pub(crate) fn edit(&mut self, edit: Edit) -> Result<(), String> {
        if matches!(
            self.state,
            SaveState::Saving(_) | SaveState::ChangedElsewhere
        ) {
            return Err("Wait for the save receipt or reload changed settings".into());
        }
        self.draft.edit(edit)?;
        self.pending = None;
        self.state = if self.draft.is_dirty()? {
            SaveState::Editing
        } else {
            SaveState::Clean
        };
        Ok(())
    }
    pub(crate) fn save_with(
        &mut self,
        queue: impl FnOnce(&Draft) -> Result<Commit, String>,
    ) -> Result<(), String> {
        if matches!(
            self.state,
            SaveState::Saving(_) | SaveState::ChangedElsewhere
        ) {
            return Err("Wait for the save receipt or reload changed settings".into());
        }
        match queue(&self.draft) {
            Ok(Commit::Unchanged) => {
                self.state = SaveState::Clean;
                self.pending = None;
            }
            Ok(Commit::Queued { revision, accepted }) => {
                self.draft = accepted;
                self.pending = Some(revision);
                self.state = SaveState::Saving(revision);
            }
            Err(error) => {
                self.state = SaveState::Failed(error.clone());
                return Err(error);
            }
        }
        Ok(())
    }
    pub(crate) fn refresh(
        &mut self,
        current: &Preferences,
        saved: u64,
        failure: Option<&(u64, String)>,
    ) -> Result<(), String> {
        if !self.draft.baseline().matches(current)? {
            self.state = SaveState::ChangedElsewhere;
            return Ok(());
        }
        if let Some(revision) = self.pending {
            self.state = match receipt(revision, saved, failure) {
                Receipt::Saving => SaveState::Saving(revision),
                Receipt::Saved => {
                    self.pending = None;
                    SaveState::Saved
                }
                Receipt::Failed(error) => SaveState::Failed(error),
            };
        }
        Ok(())
    }
    /// Cancel only unsaved edits; a queued write cannot be cancelled by closing the page.
    pub(crate) fn reload(&mut self, current: &Preferences) -> Result<(), String> {
        if matches!(self.state, SaveState::Saving(_)) {
            return Err("The queued save is still pending".into());
        }
        self.draft = Draft::open(current)?;
        self.pending = None;
        self.state = if self.draft.is_dirty()? {
            SaveState::Editing
        } else {
            SaveState::Clean
        };
        if self
            .selected_category
            .as_ref()
            .is_some_and(|id| !self.draft.categories().iter().any(|c| &c.id == id))
        {
            self.selected_category = None;
        }
        Ok(())
    }
}
