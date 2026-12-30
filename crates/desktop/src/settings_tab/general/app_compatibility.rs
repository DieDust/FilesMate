//! File dialog exceptions and launcher shortcuts share one list of executable names.
use super::super::{category::Category, components::SettingsPickerOption};
use super::*;
use fm_contracts::app_compatibility::{DialogMode, Rule, SOLIDWORKS, executable_key};
use fm_settings::localization::tr;
use std::rc::Rc;

const ADD: u64 = 5_870_000;
const MODES: [(DialogMode, &str); 4] = [
    (DialogMode::Inherit, "compat.inherit"),
    (DialogMode::FilesMate, "compat.filesmate"),
    (DialogMode::Shortcuts, "compat.bar"),
    (DialogMode::System, "compat.system"),
];

fn title(name: &str) -> String {
    if name == SOLIDWORKS {
        format!("SOLIDWORKS ({name})")
    } else {
        name.into()
    }
}

fn select(
    page: &Entity<SettingsUi>,
    name: Option<String>,
    notice: Option<&'static str>,
    cx: &mut Context<Browser>,
) {
    page.update(cx, |ui, cx| {
        ui.compat_selected = name;
        ui.compat_notice = notice;
        cx.notify();
    });
    cx.notify();
}

impl Browser {
    fn add_compat_app(&mut self, page: Entity<SettingsUi>, cx: &mut Context<Self>) {
        if page.read(cx).compat_picker.is_some() || !self.preferences.read(cx).sidebar_writable() {
            return;
        }
        let session = self.tabs[self.active].session.id;
        let reply = crate::file_dialog::prompt_for_executable(cx);
        let weak = page.downgrade();
        let task = cx.spawn(async move |host, cx| {
            let response = reply.await;
            let _ =
                host.update(cx, |host, cx| {
                    let Some(page) = weak.upgrade() else { return };
                    page.update(cx, |ui, cx| {
                        ui.compat_picker = None;
                        cx.notify();
                    });
                    if host.tabs.get(host.active).is_none_or(|t| {
                        t.kind != crate::TabKind::Settings || t.session.id != session
                    }) || host.settings_category(cx) != Category::General.index()
                        || !host.preferences.read(cx).sidebar_writable()
                    {
                        return;
                    }
                    let before = page.read(cx).compat_selected.clone();
                    let paths = match response {
                        Ok(Ok(None)) => return,
                        Ok(Ok(Some(paths))) => paths,
                        _ => return select(&page, before, Some("compat.failed"), cx),
                    };
                    let [path] = paths.as_slice() else {
                        return select(&page, before, Some("compat.invalid"), cx);
                    };
                    let Some(key) = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .and_then(executable_key)
                    else {
                        return select(&page, before, Some("compat.invalid"), cx);
                    };
                    if host
                        .preferences
                        .read(cx)
                        .prefs
                        .app_compatibility
                        .get(&key)
                        .is_some()
                    {
                        return select(&page, Some(key), Some("compat.exists"), cx);
                    }
                    host.preferences.update(cx, |state, cx| {
                        state.change(
                            |p| {
                                p.app_compatibility.set(&key, Rule::default());
                            },
                            cx,
                        )
                    });
                    if host
                        .preferences
                        .read(cx)
                        .prefs
                        .app_compatibility
                        .get(&key)
                        .is_some()
                    {
                        select(&page, Some(key), None, cx);
                    } else {
                        select(&page, before, Some("compat.full"), cx);
                    }
                });
        });
        page.update(cx, |ui, cx| {
            ui.compat_picker = Some(task);
            ui.compat_notice = None;
            ui.dismiss_picker(false);
            cx.notify();
        });
    }

    // Re-read the rule so a stale menu cannot resurrect a deleted app or
    // undo an unrelated change made in another settings window.
    fn edit_compat_app(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut Rule),
        cx: &mut Context<Self>,
    ) {
        self.preferences.update(cx, |state, cx| {
            if !state.sidebar_writable() {
                return;
            }
            state.change(
                |p| {
                    if let Some(mut rule) = p.app_compatibility.get(name) {
                        change(&mut rule);
                        p.app_compatibility.set(name, rule);
                    }
                },
                cx,
            )
        });
    }

    pub(super) fn compatibility_card(
        &self,
        width: f32,
        inner: f32,
        page: Entity<SettingsUi>,
        companion: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let d = self.settings_design(cx);
        let ui = page.read(cx);
        let writable = self.preferences.read(cx).sidebar_writable();
        let rules = &self.preferences.read(cx).prefs.app_compatibility;
        let name = ui
            .compat_selected
            .as_deref()
            .filter(|s| rules.get(s).is_some())
            .unwrap_or(SOLIDWORKS)
            .to_owned();
        let rule = rules.get(&name).unwrap_or(Rule::default());
        let picking = ui.compat_picker.is_some();
        let notice = ui.compat_notice;
        let apps = rules
            .entries()
            .enumerate()
            .map(|(i, (key, _))| {
                let page = page.clone();
                let key = key.to_owned();
                SettingsPickerOption {
                    id: ADD + 100 + i as u64,
                    title: title(&key),
                    selected: key == name,
                    enabled: true,
                    run: Rc::new(move |_, cx| select(&page, Some(key.clone()), None, cx)),
                }
            })
            .collect();
        let picker = self.settings_picker(
            ADD + 1,
            tr("compat.app"),
            &title(&name),
            apps,
            page.clone(),
            cx,
        );
        let mut current = "";
        let options = MODES
            .into_iter()
            .enumerate()
            .map(|(i, (mode, key))| {
                let name = name.clone();
                let page = page.clone();
                let selected = mode == rule.dialogs;
                if selected {
                    current = tr(key);
                }
                SettingsPickerOption {
                    id: ADD + 10 + i as u64,
                    title: tr(key).into(),
                    selected,
                    enabled: writable,
                    run: Rc::new(move |host, cx| {
                        host.edit_compat_app(&name, |r| r.dialogs = mode, cx);
                        page.update(cx, |ui, _| ui.compat_notice = None);
                    }),
                }
            })
            .collect();
        let mode = self.settings_picker(
            ADD + 2,
            tr("compat.dialogs"),
            current,
            options,
            page.clone(),
            cx,
        );
        let key = name.clone();
        let owner = page.clone();
        let pause = self.settings_toggle_available(
            ADD + 3,
            tr("compat.pause"),
            rule.pause_launcher,
            writable,
            move |host, cx| {
                host.edit_compat_app(&key, |r| r.pause_launcher = !r.pause_launcher, cx);
                owner.update(cx, |ui, _| ui.compat_notice = None);
            },
            cx,
        );
        let owner = page.clone();
        let add = self.settings_primary_button(
            ADD,
            tr(if picking {
                "compat.waiting"
            } else {
                "compat.add"
            }),
            writable && !picking,
            move |host, cx| host.add_compat_app(owner.clone(), cx),
            cx,
        );
        let preset = name == SOLIDWORKS;
        let reset = self.settings_button(
            ADD + 4,
            tr(if preset {
                "compat.reset"
            } else {
                "compat.remove"
            }),
            writable && !picking && (!preset || rule != Rule::default()),
            move |host, cx| {
                host.preferences.update(cx, |state, cx| {
                    if state.sidebar_writable() {
                        state.change(|p| p.app_compatibility.reset(&name), cx);
                    }
                });
                select(&page, None, None, cx);
            },
            cx,
        );
        let detail = match (companion, rule.dialogs) {
            (_, DialogMode::System) => "compat.system_hint",
            (false, _) => "compat.off",
            (true, DialogMode::Shortcuts) => "compat.bar_hint",
            _ => "compat.next",
        };
        let column = 268. * d.text_scale;
        let body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.general_row(
                tr("compat.app"),
                tr("compat.match"),
                inner,
                column,
                picker,
                cx,
            ))
            .child(self.general_line(cx))
            .child(self.general_row(tr("compat.dialogs"), tr(detail), inner, column, mode, cx))
            .child(self.general_line(cx))
            .child(self.general_compact_hint(
                tr("compat.pause"),
                tr("compat.pause_hint"),
                inner,
                pause,
                cx,
            ))
            .child(self.general_line(cx))
            .when_some(notice, |b, key| {
                b.child(self.settings_note(tr(key), cx).pt(px(d.row_padding)))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(d.card_gap))
                    .pt(px(d.row_padding))
                    .child(add)
                    .child(reset),
            );
        self.general_card(
            "settings-app-compat",
            tr("compat.title"),
            Glyph::Tabs,
            width,
            body,
            cx,
        )
    }
}
