//! Per-page settings presentation; committed values still use shared_preferences.
use crate::*;
use crate::settings_tab::category::Category;
pub(crate) struct SettingsState {
    pub category: usize,
    pub scroll: [ScrollHandle; Category::COUNT],
    pub presentation: Entity<crate::settings_tab::appearance::SettingsUi>,
}
impl Browser {
    pub(crate) fn ensure_workspace_settings(&mut self, cx: &mut Context<Self>) {
        if self.workspace.is_none() || self.tabs[self.active].workspace_settings.is_some() {
            return;
        }
        let presentation = cx.new(|cx| {
            crate::settings_tab::appearance::SettingsUi::new(
                self.preferences.clone(),
                self.theme.clone(),
                cx,
            )
        });
        cx.observe(&presentation, |_, _, cx| cx.notify()).detach();
        self.tabs[self.active].workspace_settings = Some(SettingsState {
            category: 0,
            scroll: std::array::from_fn(|_| ScrollHandle::new()),
            presentation,
        });
    }
    pub(crate) fn settings_category(&self, cx: &App) -> usize {
        let category = self.tabs[self.active].workspace_settings.as_ref()
            .map(|page| page.category).unwrap_or_else(|| self.preferences.read(cx).category);
        Category::from_index(category).destination().index()
    }
    pub(crate) fn settings_scroll(&self, category: usize, cx: &App) -> ScrollHandle {
        let category = Category::from_index(category).destination().index();
        if let Some(page) = &self.tabs[self.active].workspace_settings {
            page.scroll[category].clone()
        } else {
            self.preferences.read(cx).scroll[category].clone()
        }
    }
    pub(crate) fn set_settings_category(&mut self, category: usize, cx: &mut Context<Self>) {
        let category = Category::from_index(category).destination().index();
        if category != Category::Tags.index() && self.tag_settings_active() {
            self.close_tag_page(cx);
        }
        if category!=self.settings_category(cx) {self.index_management.cancel_cold_reconciliation();
            #[cfg(all(windows,feature="lertaro-runtime"))] crate::lertaro_retired_preview::close();
        }
        if matches!(Category::from_index(category), Category::General | Category::Diagnostics) {
            self.refresh_system_toggles(cx);
        }
        if category == Category::General.index() {
            self.prefetch_default_pin_locations(cx);
        }
        if let Some(page) = &mut self.tabs[self.active].workspace_settings {
            page.category = category;
            cx.notify();
        } else {
            self.preferences.update(cx, |state, cx| {
                state.category = category;
                cx.notify();
            });
        }
    }
    pub(crate) fn settings_category_scroll(&self, cx: &App) -> (usize, ScrollHandle) {
        let category = self.settings_category(cx);
        (category, self.settings_scroll(category, cx))
    }
}
