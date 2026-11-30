use super::*;
impl Browser {
    /// Menu gear entry. Reuses the main application's existing Settings TAB.
    pub(crate) fn open_filter_sort_settings(
        &mut self,
        section: Section,
        create_category: bool,
        cx: &mut Context<Self>,
    ) {
        if crate::workspace_host::route_outer_page(self,cx,move |owner,cx| {
            owner.open_filter_sort_settings(section,create_category,cx);
        }) { return; }
        if !self.is_primary {
            if crate::app_lifecycle::primary_window(cx).is_none_or(|handle| {
                handle.update(cx, move |host, window, cx| {
                    host.open_filter_sort_settings(section, create_category, cx);
                    window.activate_window();
                }).is_err()
            }) {
                self.operation_error(tr("主窗口已关闭，无法定位设置标签").into(), cx);
            }
            return;
        }
        self.open_settings(cx);
        if self.tabs[self.active].kind != crate::TabKind::Settings {
            return;
        }
        self.settings_jump(super::super::category::Category::FilterSort.index(), cx);
        let page = self.settings_presentation(cx);
        self.ensure_filter_sort_state(&page, cx);
        if page
            .read(cx)
            .filter_sort
            .as_ref()
            .is_none_or(|state| state.session.is_none())
        {
            return;
        }
        self.filter_sort_section(&page, section, cx);
        if create_category {
            self.filter_sort_new(&page, cx);
        }
        cx.notify();
    }
}
