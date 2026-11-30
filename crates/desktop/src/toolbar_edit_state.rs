//! Toolbar changes use the shared preference owner and its undo history.
use crate::*;
use fm_settings::Toolbar;

impl Browser {
    pub(crate) fn preview_toolbar(&self, cx: &App) -> Toolbar {
        self.preferences.read(cx).prefs.toolbar.clone()
    }

    pub(crate) fn preview_bookmark_bar(&self, cx: &App) -> bool {
        self.preferences.read(cx).prefs.bookmark_bar_visible
    }

    pub(crate) fn edit_toolbar_config(&mut self, edit: impl FnOnce(&mut Toolbar), cx: &mut Context<Self>) {
        let mut edited = self.preview_toolbar(cx);
        edit(&mut edited);
        if let Err(error) = edited.validate() {
            self.operation_error(error, cx);
            return;
        }
        self.preferences.update(cx, |state, cx| state.change(|prefs| prefs.toolbar = edited, cx));
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn begin_toolbar_edit(&mut self, cx: &mut Context<Self>) {
        self.sync_navigation_popups(cx);
        self.close_chrome_menu();
        self.close_file_context(cx);
        self.functionality.toolbar_inline_edit = true;
        self.functionality.toolbar_focus_editor = true;
        self.restore_list_focus = false;
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn close_toolbar_editor(&mut self, cx: &mut Context<Self>) {
        self.functionality.label_edit = None;
        self.functionality.toolbar_inline_edit = false;
        self.functionality.toolbar_selected = None;
        self.functionality.toolbar_options_anchor = None;
        self.functionality.toolbar_drag = None;
        self.functionality.toolbar_focus_editor = false;
        self.restore_list_focus = true;
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn preview_toolbar_label(&mut self,key:&'static str,input:&Entity<input::Input>,cx:&mut Context<Self>) {
        if !self.functionality.label_edit.as_ref().is_some_and(|(current,value)|current==key&&value.entity_id()==input.entity_id()){return;}
        let label=input.read(cx).buffer.text.trim().to_owned();
        let mut item=self.effective_toolbar_item(key,cx);item.rename(&label);
        if item.validate().is_err(){return;}
        if self.preview_toolbar(cx).item(key)==item{return;}
        self.change_toolbar_item(key,|item|item.rename(&label),cx);
    }
    pub(crate) fn sync_navigation_popups(&mut self,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        let context=(tab.session.id,tab.session.directory.clone(),tab.kind);
        let changed=crate::chrome_host::popup_policy::context_changed(&mut self.functionality.popup_context,context);
        if !changed{return;}
        self.close_chrome_menu();self.close_file_context(cx);self.close_view_menu(cx);
        self.discard_main_filter_draft();
        self.functionality.bookmark_folder_editor = None;
        self.menu=false;self.tree_tools=false;self.close_operation_details(None,cx);self.advanced_search=false;
        self.lock_owners=None;
        self.close_toolbar_editor(cx);
        self.search_panel.update(cx,|panel,cx|panel.dismiss_transient(cx));
        for tab in &self.tabs {
            if let Some(binding)=&tab.search_page {
                binding.editor.update(cx,|page,cx|{
                    page.set_active(false,cx);page.panel().update(cx,|panel,cx|panel.dismiss_transient(cx));
                });
            }
        }
    }
}
