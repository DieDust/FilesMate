use crate::*;
use fm_query::suggestions::SavedSearch;

impl Browser {
    pub(crate) fn toggle_instant_folder_filter(&mut self,saved:SavedSearch,recycle:bool,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if tab.sleeping || tab.unavailable || self.session_closing.is_some(){return;}
        let session=tab.session.id;let owner=cx.entity().downgrade();let return_focus=self.semantic_focus(68714,cx);
        self.close_chrome_menu();self.advanced_search=false;self.tree_tools=false;
        self.search_panel.update(cx,|panel,cx| {
            panel.bind_host_popup_focus(search_ui::Flyout::Matching, return_focus);
            if !panel.preserves_folder_editor(session,std::path::Path::new(&saved.directory)) {
                panel.restore(saved.clone(),cx);
            }
            panel.configure_folder_filter(owner,session,recycle,cx);
            panel.toggle_folder_filter(saved,cx);
        });
        cx.notify();
    }
    pub(crate) fn listing_filter_active(&self, cx: &App) -> bool {
        let tab = &self.tabs[self.active];
        matches!(tab.kind, TabKind::Directory | TabKind::Recycle)
            && self.search_panel.read(cx).owns_folder_filter(tab.session.id)
    }
    pub(crate) fn render_listing_filter(&self, frame: &semantic::Frame, cx: &mut App) -> Option<AnyElement> {
        self.listing_filter_active(cx).then(|| search_ui::SearchPanel::mount_folder_filter(
            &self.search_panel, frame, self.approved_chrome.trigger_bounds.get("filter-menu").copied(), cx))
    }
}
