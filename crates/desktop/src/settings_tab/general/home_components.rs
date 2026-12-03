//! Settings toggles for Home sections and pinned sidebar folders.
use super::SettingsUi;
use crate::{Browser, semantic};
use fm_settings::{DefaultPinnedFolder, Preferences, bookmarks, localization::tr, workspace_policy::home::Component};
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn prefetch_default_pin_locations(&mut self, cx: &mut Context<Self>) {
        let page = self.settings_presentation(cx);
        let state = page.read(cx);
        if state.default_pin_locations.is_some() || state.default_pin_lookup.is_some() { return; }
        let worker = cx.background_executor().spawn(async {
            DefaultPinnedFolder::ALL.map(crate::navigation::known_pin_location)
        });
        let weak = page.downgrade();
        let task = cx.spawn(async move |_, cx| {
            let locations = worker.await;
            let _ = cx.update(|cx| {
                if let Some(page) = weak.upgrade() {
                    page.update(cx, |state, cx| {
                        state.default_pin_locations = Some(locations);
                        state.default_pin_lookup = None;
                        cx.notify();
                    });
                }
            });
        });
        page.update(cx, |state, _| state.default_pin_lookup = Some(task));
    }

    pub(super) fn settings_home_switches(&self, prefs: &Preferences, cx: &mut Context<Self>) -> Div {
        let switches = Component::ALL.into_iter().enumerate().map(|(index, component)| {
            let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
                let visible = host.preferences.read(cx).prefs.workspace.home.visible(component);
                host.set_home_component(component, !visible, cx);
            });
            ((1u64 << 43) + 62700 + index as u64, tr(component.label()), prefs.workspace.home.visible(component), true, run)
        });
        self.settings_inline_switches(switches, cx)
    }

    pub(super) fn settings_default_pin_switches(&self, prefs: &Preferences,
        page: &Entity<SettingsUi>, cx: &mut Context<Self>) -> Div {
        let locations = page.read(cx).default_pin_locations.clone();
        let writable = self.preferences.read(cx).sidebar_writable();
        let switches = DefaultPinnedFolder::ALL.into_iter().enumerate().map(|(index, folder)| {
            let directory = locations.as_ref().and_then(|locations| locations[index].clone());
            let pinned = prefs.navigation.default_pin(folder, directory.as_ref()).is_some();
            let available = writable && (pinned || directory.is_some());
            let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
                let pinned = host.preferences.read(cx).prefs.navigation.default_pin(folder, directory.as_ref()).is_some();
                host.apply_bookmark(bookmarks::Command::SetDefaultPin { folder, directory: directory.clone(), pinned: !pinned }, cx);
            });
            ((1u64 << 43) + 62725 + index as u64, tr(folder.label()), pinned, available, run)
        });
        self.settings_inline_switches(switches, cx)
    }

    fn settings_inline_switches(&self,
        controls: impl IntoIterator<Item = (u64, &'static str, bool, bool, semantic::Command)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let design = self.settings_design(cx);
        div().w_full().min_w_0().flex().flex_wrap().items_center()
            .gap_x(px(design.column_gap / 2.)).gap_y(px(design.card_gap / 2.))
            .children(controls.into_iter().map(|(id, label, checked, enabled, run)| {
                div().max_w_full().min_w_0().flex_none().child(
                    self.settings_labeled_toggle(id, label, checked, enabled, move |host, cx| run(host, cx), cx),
                )
            }))
    }
}
