mod category {
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(crate) enum Category {
    Appearance = 0,
    Files = 1,
    SearchIndex = 2,
    General = 3,
    Toolbar = 4,
    ViewPreview = 5,
    Skins = 6,
    FilterSort = 7,
}

impl Category {
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Unknown routes go to General, never alias the last valid scroll slot.
    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Appearance,
            1 => Self::Files,
            2 => Self::SearchIndex,
            3 => Self::General,
            4 => Self::Toolbar,
            5 => Self::ViewPreview,
            6 => Self::Skins,
            7 => Self::FilterSort,
            _ => Self::General,
        }
    }

    /// Legacy route 6 keeps its storage slot while sharing Appearance presentation.
    pub const fn destination(self) -> Self {
        match self { Self::Skins => Self::Appearance, other => other }
    }

}
}
impl Browser {
    pub(crate) fn settings_category(&self, cx: &App) -> usize {
        let category = self.tabs[self.active].workspace_settings.as_ref()
            .map(|page| page.category).unwrap_or_else(|| self.preferences.read(cx).category);
        Category::from_index(category).destination().index()
    }
    pub(crate) fn set_settings_category(&mut self, category: usize, cx: &mut Context<Self>) {
        let category = Category::from_index(category).destination().index();
        if category!=self.settings_category(cx) {self.index_management.cancel_cold_reconciliation();}
        if category==Category::General.index(){self.functionality.system_toggles.advanced=false;self.refresh_system_toggles(cx);}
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
    pub(super) fn before_page_activation(&mut self, cx: &mut Context<Self>) {
        self.index_management.cancel_cold_reconciliation();
        self.flush_memory_anchors();
        self.close_tag_page(cx);
        self.suspend_operation_details(cx);
        self.close_chrome_menu();
        self.close_file_context(cx);
        self.close_settings_skin_editors(cx);
        self.suspend_view_thumbnails(cx);
        if let Some(binding) = self.tabs[self.active].search_page.as_ref() {
            binding
                .editor
                .update(cx, |page, cx| page.set_active(false, cx));
        }
    }
}
