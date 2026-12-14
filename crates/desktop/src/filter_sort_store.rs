//! Shared-preferences adapter for the future dedicated settings page.
use super::*;
use crate::settings_tab::filter_sort_binding::{Commit, Session};
#[path = "filter_sort_persistence.rs"]
mod persistence;
pub(crate) use persistence::{Receipt, receipt};

impl State {
    pub(crate) fn save_filter_sort_session(
        &mut self,
        session: &mut Session,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut queued = None;
        let result = session.save_with(|draft| {
            queued = persistence::queue(
                &self.prefs,
                self.revision,
                self.saved,
                self.collection_writable,
                self.compatibility_pending.is_some(),
                draft,
                &self.tx,
            )?;
            Ok(match &queued {
                Some(value) => Commit::Queued {
                    revision: value.snapshot.revision,
                    accepted: value.draft.clone(),
                },
                None => Commit::Unchanged,
            })
        });
        if let Err(error) = result {
            self.notice = error.clone();
            cx.notify();
            return Err(error);
        }
        if let Some(value) = queued {
            self.prefs = value.snapshot.preferences;
            self.revision = value.snapshot.revision;
            self.notice = fm_settings::localization::tr("筛选与排序设置正在保存").into();
        }
        cx.notify();
        Ok(())
    }
    pub(crate) fn refresh_filter_sort_session(&self, session: &mut Session) -> Result<(), String> {
        session.refresh(&self.prefs, self.saved, self.last_save_failure.as_ref())
    }
}
