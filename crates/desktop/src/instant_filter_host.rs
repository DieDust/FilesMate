use crate::*;
use fm_query::suggestions::SavedSearch;

impl Browser {
    pub(crate) fn toggle_instant_folder_filter(&mut self,saved:SavedSearch,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable || self.session_closing.is_some(){return;}
        let session=tab.session.id;let owner=cx.entity().downgrade();let return_focus=self.semantic_focus(68714,cx);
        self.close_chrome_menu();self.advanced_search=false;self.tree_tools=false;
        self.search_panel.update(cx,|panel,cx| {
            panel.bind_filter_return_focus(return_focus);
            if !panel.preserves_folder_editor(session,std::path::Path::new(&saved.directory)) {
                panel.restore(saved.clone(),cx);
            }
            panel.configure_folder_filter(owner,session,cx);
            panel.toggle_folder_filter(saved,cx);
        });
        cx.notify();
    }
}
