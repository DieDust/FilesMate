//! Recovery belongs to the result that supplied the empty state. A retained
//! result must never cause a new keyword, tab or uncommitted draft to be submitted.
use super::{ResultIdentity, quick_filters};
use crate::{Browser, TabKind, host_search_page};
use fm_query::suggestions::SavedSearch;
use fm_settings::localization::tr;
use gpui::{AnyElement, App, Context};

fn filter_summary(labels: impl IntoIterator<Item = String>) -> String {
    // Keep a long path or a custom suffix list from pushing the action off screen.
    // The editor retains the complete, unmodified values.
    let label = labels.into_iter().collect::<Vec<_>>().join(" · ");
    let mut chars = label.chars();
    let mut short: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

impl Browser {
    fn empty_filter_source(&self, cx: &App) -> Option<(ResultIdentity, SavedSearch)> {
        let tab = self.tabs.get(self.active)?;
        if !self.is_primary || self.session_closing.is_some() || tab.sleeping || tab.unavailable
            || !matches!(tab.kind, TabKind::Directory | TabKind::Search)
        {
            return None;
        }
        let status = host_search_page::status(tab);
        if !status.no_matches(status.session) {
            return None;
        }
        let view = status.bound_view(status.session)?;
        let entity = self.active_search_panel(cx);
        let panel = entity.read(cx);
        if !tab.session.accepts(view.ticket) || panel.composing(cx) || !panel.notice.is_empty() {
            return None;
        }
        let saved = panel.committed.as_ref()?;
        if quick_filters::count(saved) == 0 || panel.snapshot(cx) != *saved {
            return None;
        }
        if tab.kind == TabKind::Directory
            && (std::path::Path::new(&saved.directory) != tab.session.directory
                || !matches!(saved.scope_id.as_str(), "directory" | "subtree"))
        {
            return None;
        }
        Some((ResultIdentity::from_view(view), saved.clone()))
    }

    pub(crate) fn empty_filter_recovery(&self, cx: &mut Context<Self>) -> Option<(String, AnyElement)> {
        let source = self.empty_filter_source(cx)?;
        let panel = self.active_search_panel(cx);
        let parts = panel.read(cx).active_filter_parts(&source.1);
        let caption = filter_summary(parts.into_iter().map(|(_, label, _)| label));
        let action = self.settings_button_default(69616, tr("清除筛选"), move |browser, cx| {
            if browser.empty_filter_source(cx).as_ref() != Some(&source)
                || browser.active_search_panel(cx) != panel
            {
                return;
            }
            let local = browser.tabs[browser.active].kind == TabKind::Directory;
            let owner = cx.weak_entity();
            panel.update(cx, |editor, cx| {
                if local {
                    editor.configure_folder_filter(owner, source.0.ticket.session, false, cx);
                }
                editor.reset_filters(cx);
            });
        }, cx);
        Some((caption, action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_summary_keeps_short_labels_and_bounds_long_unicode_paths() {
        assert_eq!(filter_summary(["PNG".to_owned(), "PDF".to_owned()]), "PNG · PDF");
        let path = "資料".repeat(32);
        assert_eq!(filter_summary([path.clone()]), path);
        assert_eq!(filter_summary([format!("{path}長")]), format!("{path}…"));
    }
}
