use crate::navigation_intent::NewTabDestination;
use crate::workspace_host::{self, FolderTabTarget};
use crate::{Browser, TabKind};
use fm_application::input_path::Target;
use fm_contracts::{LocatedFile, path_key};
use gpui::{App, Context};
use std::path::Path;

fn pinned_destination(
    current: &Path,
    requested: &Path,
    top_pinned: bool,
    pane: Option<(FolderTabTarget, bool)>,
) -> Option<NewTabDestination> {
    let destination = match pane {
        Some((target, true)) => NewTabDestination::Pane(target),
        Some((_, false)) => return None,
        None if top_pinned => NewTabDestination::TopLevel,
        None => return None,
    };
    (current != requested && path_key(current) != path_key(requested)).then_some(destination)
}

impl Browser {
    pub(crate) fn pinned_open_destination(
        &self,
        index: usize,
        path: &Path,
        cx: &App,
    ) -> Option<NewTabDestination> {
        let tab = self.tabs.get(index)?;
        if tab.kind != TabKind::Directory {
            return None;
        }
        pinned_destination(
            &tab.session.directory,
            path,
            self.top_tab_is_pinned(tab.session.id, cx),
            workspace_host::folder_tab_navigation_pin(self, index, cx),
        )
    }

    pub(crate) fn open_from_pinned_tab(
        &mut self,
        index: usize,
        destination: NewTabDestination,
        input: Target,
        cx: &mut Context<Self>,
    ) {
        // An asynchronous Open must still belong to the visible source and tab strip.
        if index != self.active
            || self.session_closing.is_some()
            || self.pinned_open_destination(index, &input.directory.path, cx) != Some(destination)
        {
            return;
        }
        match destination {
            NewTabDestination::TopLevel => {
                if self.tabs.len() >= fm_settings::TAB_LIMIT {
                    self.operation_error(fm_settings::localization::tr("标签已达上限，未替换当前页面。").into(), cx);
                    return;
                }
                self.begin_verified_new_tab(self.tabs[index].session.id, input, cx);
            }
            NewTabDestination::Pane(target) => workspace_host::open_verified_folder_tab(self, target, input, cx),
        }
    }

    pub(crate) fn open_pinned_path(
        &mut self,
        index: usize,
        path: &Path,
        selected: Option<LocatedFile>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(destination) = self.pinned_open_destination(index, path, cx) else {
            return false;
        };
        if index != self.active || self.session_closing.is_some() {
            return true;
        }
        let source = &self.tabs[index];
        let (session, ticket) = (source.session.id, source.directory_ticket);
        let task = source.task.clone();
        let request = crate::next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(session, request));
        let path = path.to_path_buf();
        let resolve = cx.background_executor().spawn(async move {
            fm_application::activation_directory(&path)
        });
        cx.spawn(async move |host, cx| {
            let result = resolve.await;
            let _ = host.update(cx, |browser, cx| {
                if !browser.operations.read(cx).navigation_intents.current(session, request) {
                    return;
                }
                browser.operations.update(cx, |hub, _| hub.navigation_intents.submitted(session, request));
                let active = browser.active;
                let source = &browser.tabs[active];
                if browser.session_closing.is_some() || task.is_cancelled()
                    || source.session.id != session || source.directory_ticket != ticket
                {
                    return;
                }
                match result {
                    Ok(directory) => browser.open_from_pinned_tab(active, destination, Target { directory, selected }, cx),
                    Err(error) => browser.operation_error(error, cx),
                }
            });
        }).detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_uses_only_its_active_folder_tab_pin() {
        let current = Path::new("C:/Project");
        let child = Path::new("C:/Project/Child");
        let pane = FolderTabTarget { session: 7, slot: 2 };
        assert_eq!(pinned_destination(current, child, true, None), Some(NewTabDestination::TopLevel));
        assert_eq!(pinned_destination(current, child, false, None), None);
        assert_eq!(pinned_destination(current, child, true, Some((pane, false))), None);
        assert_eq!(pinned_destination(current, child, false, Some((pane, true))), Some(NewTabDestination::Pane(pane)));
    }

    #[test]
    fn same_windows_location_keeps_the_existing_tab() {
        let current = Path::new("C:/Project");
        let pane = FolderTabTarget { session: 7, slot: 2 };
        for same in [current, Path::new("c:\\PROJECT\\"), Path::new("\\\\?\\C:\\Project")] {
            assert_eq!(pinned_destination(current, same, true, None), None);
            assert_eq!(pinned_destination(current, same, true, Some((pane, true))), None);
        }
    }
}
