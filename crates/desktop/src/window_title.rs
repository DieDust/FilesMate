//! Native titles belong to the OS-window owner, never to an embedded Browser.
//! Reuse existing render notifications; unchanged titles do not call the platform.
use crate::{Browser, Tab, TabKind};
use gpui::{App, Window};
use std::path::Path;

#[derive(Default)]
pub(crate) struct State {
    current: Option<String>,
}
impl State {
    fn changed(&mut self, title: String) -> Option<&str> {
        if self.current.as_ref() == Some(&title) { return None; }
        self.current = Some(title);
        self.current.as_deref()
    }
    pub(crate) fn sync(&mut self, title: String, window: &mut Window) {
        if let Some(title) = self.changed(title) {
            window.set_window_title(title);
        }
    }
}

fn format_title(page: &str) -> String {
    if page.is_empty() { "FilesMate".into() } else { format!("{page} — FilesMate") }
}
fn page_label(kind: TabKind, directory: &Path, search: Option<&str>) -> String {
    use fm_settings::localization::tr;
    match kind {
        TabKind::Home => tr("主页").into(),
        TabKind::Settings => tr("设置").into(),
        TabKind::Recycle => tr("回收站").into(),
        TabKind::Space => crate::space_map::title(directory),
        TabKind::Search => search.unwrap_or_else(|| tr("搜索")).into(),
        TabKind::Directory => crate::known_folder_labels::caption(directory),
    }
}
// Match the existing full-page dispatch order; selection cards keep their origin page.
fn visible_page_label(compat_open: bool, tag_page: Option<&str>, tab_page: &str) -> String {
    if compat_open { return fm_settings::localization::tr("书签与标签迁移管理").into(); }
    tag_page.unwrap_or(tab_page).into()
}
impl Tab {
    pub(crate) fn default_page_label(&self, cx: &App) -> String {
        let search = self.search_page.as_ref().map(|binding| binding.editor.read(cx).title(cx));
        page_label(self.kind, &self.session.directory, search.as_deref())
    }
    pub(crate) fn page_label(&self, cx: &App) -> String {
        self.custom_title
            .clone()
            .unwrap_or_else(|| self.default_page_label(cx))
    }
}
impl Browser {
    pub(crate) fn page_window_title(&self, cx: &App) -> String {
        if let Some(picker) = &self.picker_session {
            return format!("FilesMate · {}", picker.title);
        }
        // Keep the stable catalog key; its display values no longer contain Rust.
        if !self.is_primary { return fm_settings::localization::tr("FilesMate Rust · 搜索").into(); }
        let page = self.tabs.get(self.active).map(|tab| tab.page_label(cx)).unwrap_or_default();
        let tag_page = matches!(self.tags.mode, crate::host_tags::Mode::Results(_))
            .then(|| self.tag_page_title());
        let title = format_title(&visible_page_label(self.profile_compat.open, tag_page.as_deref(), &page));
        #[cfg(windows)]
        if fm_platform_windows::elevation::is_elevated() {
            return fm_settings::localization::format("{title} [管理员]", &[("title", title.to_string())]);
        }
        title
    }
}

#[cfg(test)]
#[path = "window_title_tests.rs"]
mod tests;
