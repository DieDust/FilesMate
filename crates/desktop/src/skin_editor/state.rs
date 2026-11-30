//! Host API: only this adapter updates the existing shared ThemeSnapshot entity.
use super::super::State;
use fm_contracts::{Skin, ThemeSnapshot};
use fm_settings::skin::{SkinDocument, SkinDraft};
use gpui::{AppContext, Context, Entity};

pub(crate) struct PreviewSession {
    pub id: u64,
    pub draft: SkinDraft,
    pub theme: Entity<ThemeSnapshot>,
}

impl State {
    pub(crate) fn select_saved_skin(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let document = self.prefs.skin_library.find(id)?.clone();
        self.commit_skin(Some(document), cx)
    }
    /// Entry for the ordinary accent control; uses the same full document and linkage rules.
    pub(crate) fn change_skin_accent(
        &mut self,
        mode: Skin,
        color: fm_contracts::skin::Color,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut document = self.prefs.export_skin();
        document.set_accent(mode, color);
        self.commit_skin(Some(document), cx)
    }
    pub(crate) fn skin_theme(&self) -> Entity<ThemeSnapshot> {
        self.theme.clone()
    }
    pub(crate) fn skin_preview_theme(&self, id: u64) -> Result<Entity<ThemeSnapshot>, String> {
        self.skin_preview
            .as_ref()
            .filter(|p| p.id == id)
            .map(|p| p.theme.clone())
            .ok_or_else(|| "Skin preview has expired".into())
    }
    pub(crate) fn begin_skin_preview(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        if self.skin_preview.is_some() {
            return Err("A skin editor is already previewing; close it first".into());
        }
        self.skin_preview_id = self
            .skin_preview_id
            .checked_add(1)
            .ok_or("Preview identity exhausted")?;
        self.skin_preview = Some(PreviewSession {
            id: self.skin_preview_id,
            draft: SkinDraft::new(&self.prefs),
            theme: cx.new(|_| self.prefs.theme(self.revision)),
        });
        self.refresh_skin_preview(cx);
        Ok(self.skin_preview_id)
    }
    pub(crate) fn preview_skin(
        &mut self,
        id: u64,
        document: SkinDocument,
        mode: Skin,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        document.validate()?;
        let preview = self
            .skin_preview
            .as_mut()
            .filter(|p| p.id == id)
            .ok_or("Skin preview has expired")?;
        preview.draft.document = document;
        preview.draft.mode = mode;
        self.refresh_skin_preview(cx);
        Ok(())
    }
    pub(crate) fn cancel_skin_preview(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.skin_preview.as_ref().is_some_and(|p| p.id == id) {
            self.skin_preview = None;
            cx.notify();
        }
    }
    pub(crate) fn save_skin_preview(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.collection_writable {
            return Err("This settings profile is read-only".into());
        }
        let preview = self
            .skin_preview
            .as_mut()
            .filter(|p| p.id == id)
            .ok_or("Skin preview has expired")?;
        let (snapshot, _) = preview
            .draft
            .save_as_new(&self.prefs, self.revision, &self.tx)?;
        if snapshot.revision == self.revision {
            if self.saved < self.revision {
                self.tx
                    .try_send(snapshot)
                    .map_err(|e| format!("Skin save retry was not admitted: {e}"))?;
            }
            cx.notify();
            return Ok(());
        }
        self.prefs = snapshot.preferences;
        self.revision = snapshot.revision;
        self.publish_theme(cx);
        cx.notify();
        Ok(())
    }
    pub(crate) fn import_skin_json(
        &mut self,
        bytes: &[u8],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.commit_skin(Some(SkinDocument::from_json(bytes)?), cx)
    }
    pub(crate) fn reset_skin_defaults(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        self.commit_skin(None, cx)
    }
    pub(crate) fn commit_skin(
        &mut self,
        document: Option<SkinDocument>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.collection_writable {
            return Err("This settings profile is read-only".into());
        }
        if self.skin_preview.is_some() {
            return Err("Finish the skin preview before replacing the saved skin".into());
        }
        let snapshot =
            fm_settings::skin::queue_skin(&self.prefs, self.revision, document, &self.tx)?;
        self.prefs = snapshot.preferences;
        self.revision = snapshot.revision;
        self.notice = "Skin is saving".into();
        self.publish_theme(cx);
        cx.notify();
        Ok(())
    }
    pub(crate) fn publish_theme(&self, cx: &mut Context<Self>) {
        // Preset identity is resolved on preference publication, outside list rendering.
        self.explorer_list.set(super::super::explorer_document(&self.prefs));
        let mut snapshot =
            self.prefs.theme_policy()
                .theme(&self.prefs, self.system_appearance, self.revision);
        if super::super::policy::same_theme(self.theme.read(cx),&snapshot) {
            self.refresh_skin_preview(cx);
            return;
        }
        self.theme.update(cx, |t, cx| {
            snapshot.revision = t.revision.max(self.revision).saturating_add(1);
            *t = snapshot;
            cx.notify();
        });
        self.refresh_skin_preview(cx);
    }
    fn refresh_skin_preview(&self, cx: &mut Context<Self>) {
        if let Some(preview) = &self.skin_preview {
            let mut snapshot = preview.draft.theme(&self.prefs, self.revision);
            if super::super::policy::same_theme(preview.theme.read(cx),&snapshot) { return; }
            preview.theme.update(cx, |t, cx| {
                snapshot.revision = t.revision.max(self.revision).saturating_add(1);
                *t = snapshot;
                cx.notify();
            });
        }
    }
}
