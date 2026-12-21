//! Recovery belongs to the result that supplied the empty state. A retained
//! result must never cause a new keyword, tab or uncommitted draft to be submitted.
use super::{ResultIdentity, quick_filters};
use crate::{Browser, TabKind, host_search_page};
use fm_query::suggestions::SavedSearch;
use fm_settings::localization::tr;
use gpui::{prelude::*, AnyElement, App, Context, div, px};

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

/// Widen only the scope. Keep the exact query, inclusion rules and sort.
fn wider_search(saved: &SavedSearch, global: bool) -> Option<SavedSearch> {
    if !super::entry_policy::folder_preview(&saved.scope_id) || saved.query.text.trim().is_empty() {
        return None;
    }
    let directory = std::path::Path::new(&saved.directory);
    if global {
        Some(super::entry_policy::with_scope(saved, "global", directory))
    } else {
        let parent = directory.parent().filter(|path| !path.as_os_str().is_empty())?;
        Some(super::entry_policy::with_scope(saved, &saved.scope_id, parent))
    }
}

impl Browser {
    fn empty_search_source(&self, cx: &App) -> Option<(ResultIdentity, SavedSearch)> {
        let tab = self.tabs.get(self.active)?;
        if !self.is_primary || self.session_closing.is_some() || tab.sleeping || tab.unavailable
            || !matches!(tab.kind, TabKind::Directory | TabKind::Search)
        {
            return None;
        }
        let status = host_search_page::status(tab);
        let local_partial = tab.kind == TabKind::Directory && status.partial_empty(status.session);
        if !status.no_matches(status.session) && !local_partial {
            return None;
        }
        let view = status.bound_view(status.session)?;
        let entity = self.active_search_panel(cx);
        let panel = entity.read(cx);
        if !tab.session.accepts(view.ticket) || panel.composing(cx) || !panel.notice.is_empty() {
            return None;
        }
        let saved = panel.committed.as_ref().or_else(|| {
            // Returning to a restored folder can recreate the editor.
            let draft = tab.search_draft.as_ref()?;
            (tab.kind == TabKind::Directory && tab.options.query.as_ref() == Some(&draft.query.text)).then_some(draft)
        })?;
        if panel.snapshot(cx) != *saved {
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
        let source = self.empty_search_source(cx)?;
        let local = self.tabs[self.active].kind == TabKind::Directory;
        let filters = quick_filters::count(&source.1) > 0;
        let mut buttons = div().max_w_full().flex().flex_wrap().justify_center().gap(px(8.));
        if local && !source.1.query.text.trim().is_empty() {
            for (id, label, global) in [
                (69617, tr("search.empty.parent"), false),
                (69618, tr("search.empty.global"), true),
            ] {
                let Some(next) = wider_search(&source.1, global) else { continue };
                let expected = source.clone();
                let owner = self.active_search_panel(cx);
                buttons = buttons.child(self.settings_button_default(id, label, move |browser, cx| {
                    if browser.active_search_panel(cx) != owner
                        || browser.empty_search_source(cx).as_ref() != Some(&expected) {
                        return;
                    }
                    browser.submit_structured_search(next.clone(), cx);
                }, cx));
            }
        } else if !filters {
            return None;
        }
        if !filters {
            return Some((String::new(), buttons.into_any_element()));
        }
        let panel = self.active_search_panel(cx);
        let parts = panel.read(cx).active_filter_parts(&source.1);
        let caption = filter_summary(parts.into_iter().map(|(_, label, _)| label));
        let action = self.settings_button_default(69616, tr("清除筛选"), move |browser, cx| {
            if browser.empty_search_source(cx).as_ref() != Some(&source)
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
        Some((caption, buttons.child(action).into_any_element()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widening_keeps_terms_and_filters_and_stops_at_a_root() {
        let mut saved = SavedSearch::default();
        saved.directory = std::path::Path::new("parent").join("child").to_string_lossy().into_owned();
        saved.scope_id = "subtree".into();
        saved.query.text = "报告 2026".into();
        saved.query.flags.match_case = true;
        saved.query.conditions.extensions = "pdf;md".into();
        saved.sort.descending = true;
        let parent = wider_search(&saved, false).unwrap();
        assert_eq!(parent.directory, "parent");
        assert_eq!(parent.scope_id, saved.scope_id);
        assert_eq!(parent.query, saved.query);
        assert_eq!(parent.sort, saved.sort);
        assert!(wider_search(&parent, false).is_none());
        let global = wider_search(&parent, true).unwrap();
        assert_eq!(global.scope_id, "global");
        assert_eq!(global.query, saved.query);
        assert!(wider_search(&global, true).is_none());
        #[cfg(windows)]
        {
            saved.directory = r"C:\".into();
            assert!(wider_search(&saved, false).is_none());
            assert!(wider_search(&saved, true).is_some());
        }
        saved.query.text = " ".into();
        assert!(wider_search(&saved, true).is_none());
    }

    #[test]
    fn compact_summary_keeps_short_labels_and_bounds_long_unicode_paths() {
        assert_eq!(filter_summary(["PNG".to_owned(), "PDF".to_owned()]), "PNG · PDF");
        let path = "資料".repeat(32);
        assert_eq!(filter_summary([path.clone()]), path);
        assert_eq!(filter_summary([format!("{path}長")]), format!("{path}…"));
    }
}
