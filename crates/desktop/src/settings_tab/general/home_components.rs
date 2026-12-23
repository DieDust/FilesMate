//! Settings toggles for Home sections and pinned sidebar folders.
use super::{Role, SettingsActionState, SettingsUi};
use crate::{Browser, semantic, ui_style};
use fm_settings::{DefaultPinnedFolder, bookmarks, localization::tr};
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

    /// The two groups share columns. Measure actual localized labels, then
    /// wrap both groups to the same number of rows as the window narrows.
    pub(super) fn settings_home_item_width(&self, width: f32, window: &Window, cx: &App) -> f32 {
        let design = self.settings_design(cx);
        let labels = crate::workspace_policy::home::home_components().map(|(_, component)| component.label())
            .chain(DefaultPinnedFolder::ALL.map(|folder| folder.label()));
        let longest = labels.map(|key| self.settings_text_width(tr(key), design.field, FontWeight::NORMAL, window, cx))
            .fold(0., f32::max);
        let gap = design.column_gap / 2.;
        let minimum = longest + 16. + 8. + 12.;
        let columns = [6, 3, 2, 1].into_iter()
            .find(|&n| (minimum + gap) * n as f32 <= width + gap).unwrap_or(1);
        ((width + gap) / columns as f32 - gap).floor().max(0.)
    }

    pub(super) fn settings_home_switches(&self, item_width: f32, cx: &mut Context<Self>) -> Div {
        let prefs = &self.preferences.read(cx).prefs;
        let switches = crate::workspace_policy::home::home_components().map(|(index, component)| {
            let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
                let visible = host.preferences.read(cx).prefs.workspace.home.visible(component);
                host.set_home_component(component, !visible, cx);
            });
            ((1u64 << 43) + 62700 + index as u64, tr(component.label()), prefs.workspace.home.visible(component), true, run)
        }).collect::<Vec<_>>();
        self.settings_inline_switches(item_width, switches, cx)
    }

    pub(super) fn settings_default_pin_switches(&self, item_width: f32,
        page: &Entity<SettingsUi>, cx: &mut Context<Self>) -> Div {
        let locations = &page.read(cx).default_pin_locations;
        let prefs = &self.preferences.read(cx).prefs;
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
        }).collect::<Vec<_>>();
        self.settings_inline_switches(item_width, switches, cx)
    }

    fn settings_inline_switches(&self, item_width: f32,
        controls: impl IntoIterator<Item = (u64, &'static str, bool, bool, semantic::Command)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let design = self.settings_design(cx);
        div().w_full().min_w_0().flex().flex_wrap().items_center()
            .gap_x(px(design.column_gap / 2.)).gap_y(px(design.card_gap / 2.))
            .children(controls.into_iter().map(|(id, label, checked, enabled, run)| {
                let theme = self.theme.read(cx);
                let body = div().w(px(item_width)).max_w_full().min_w_0().min_h(px(design.control_height))
                    .flex_none().flex().items_center().gap(px(8.)).px(px(6.)).py(px(4.))
                    .rounded(px(ui_style::CornerRadii::new(theme).row))
                    .when(enabled, |d| d.hover(|style| style.bg(ui_style::surface(theme, theme.hover))))
                    .child(ui_style::checkbox(checked, theme).when(!enabled, |check| check.opacity(0.46)))
                    .child(div().min_w_0().text_size(px(design.field))
                        .text_color(rgb(if enabled { theme.text } else { theme.disabled })).child(label));
                self.settings_visual_action(id, label, Role::CheckBox, SettingsActionState::Checked(checked),
                    enabled, body, move |host, cx| run(host, cx), cx)
            }))
    }
}
