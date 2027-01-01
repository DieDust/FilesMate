use super::{appearance::SettingsUi, components::SettingsPickerOption};
use crate::{Browser, external_tools as runner, input, semantic, ui_catalog::Glyph};
use fm_platform_windows::accessibility::Role;
use fm_settings::{
    external_tools::{self as model, Kind, Tool},
    localization::tr,
};
use gpui::{prelude::*, *};
use std::rc::Rc;

const BASE: u64 = 5_910_000;
type Page = Entity<SettingsUi>;
#[derive(Default)]
pub(super) struct State {
    suggestions: Option<Vec<Tool>>,
    scanning: bool,
    selected: usize,
    draft: Option<Draft>,
    busy: bool,
    notice: Option<(&'static str, bool)>,
    removing: Option<Tool>,
}
#[derive(Clone)]
struct Draft {
    original: Option<Tool>,
    kind: Kind,
    shortcut: u8,
    fields: [Entity<input::Input>; 4],
}

fn update(page: &Page, cx: &mut Context<Browser>, run: impl FnOnce(&mut State)) {
    page.update(cx, |ui, cx| {
        run(&mut ui.tools);
        cx.notify()
    });
    cx.notify()
}
fn reveal(page: &Page, control: Option<u64>, cx: &mut Context<Browser>) {
    let focus = cx.focus_handle().tab_stop(false);
    page.update(cx, |ui, cx| {
        ui.settings_search.reveal_card(
            super::category::Category::ViewPreview,
            "settings-external-tools",
            control,
            focus,
        );
        cx.notify();
    });
}

fn message(page: &Page, key: &'static str, error: bool, cx: &mut Context<Browser>) {
    update(page, cx, |s| {
        s.busy = false;
        s.notice = Some((key, error));
    })
}

fn infer(raw: &str) -> Tool {
    let text = raw.trim();
    if let Ok(template) = model::parse(text) {
        if let Some(p) = template.program {
            let presets = model::preset(&p.exe);
            if p.args.is_empty() && template.pipe.is_none() {
                return presets[0].clone();
            }
            for preset in presets {
                if model::parse(&preset.command)
                    .ok()
                    .and_then(|t| t.program)
                    .as_ref()
                    == Some(&p)
                    && template.pipe.is_none()
                {
                    return preset;
                }
            }
        }
        if template.pipe.is_some() {
            return Tool {
                command: text.into(),
                enabled: true,
                kind: Kind::Preview,
                ..Default::default()
            };
        }
    }
    Tool {
        command: text.into(),
        enabled: true,
        ..Default::default()
    }
}

fn scan(page: &Page, cx: &mut Context<Browser>) {
    if page.read(cx).tools.scanning {
        return;
    }
    page.update(cx, |ui, _| ui.tools.scanning = true);
    let weak = page.downgrade();
    let scan = cx.background_executor().spawn(async { runner::discover() });
    cx.spawn(async move |owner, cx| {
        let found = scan.await;
        let _ = owner.update(cx, |_, cx| {
            if let Some(page) = weak.upgrade() {
                update(&page, cx, |s| {
                    s.suggestions = Some(found);
                    s.scanning = false;
                    s.selected = 0;
                })
            }
        });
    })
    .detach();
}

impl Draft {
    fn snapshot(&self, cx: &App) -> Result<Tool, &'static str> {
        if self
            .fields
            .iter()
            .any(|f| f.read(cx).buffer.marked.is_some())
        {
            return Err("tool.finish");
        }
        let [name, command, ext, switch] = self
            .fields
            .each_ref()
            .map(|f| f.read(cx).buffer.text.trim().to_owned());
        let tool = Tool {
            name,
            command,
            extensions: model::extensions(&ext)?,
            kind: self.kind,
            enabled: true,
            switch: if self.kind == Kind::Preview {
                switch
            } else {
                String::new()
            },
            shortcut: self.shortcut,
        };
        tool.check()?;
        Ok(tool)
    }
}

impl Browser {
    fn edit_tool(&self, page: &Page, item: Tool, editing: bool, cx: &mut Context<Self>) {
        let fields = [
            item.name.clone(),
            item.command.clone(),
            item.extensions.clone(),
            item.switch.clone(),
        ]
        .map(|text| {
            let field = cx.new(|cx| {
                let mut field = input::Input::new("", self.theme.clone(), cx);
                field.role = input::InputRole::SettingsControl;
                field.buffer.text = text;
                let end = field.buffer.text.len();
                field.buffer.selection = end..end;
                field.buffer.anchor = end;
                field
            });
            page.update(cx, |_, cx| {
                cx.observe(&field, |ui, _, cx| {
                    if !ui.tools.busy {
                        ui.tools.notice = None;
                    }
                    cx.notify()
                })
                .detach()
            });
            field
        });
        update(page, cx, |s| {
            s.draft = Some(Draft {
                fields,
                kind: item.kind,
                shortcut: item.shortcut,
                original: editing.then_some(item),
            });
            s.notice = None;
            s.removing = None;
        });
        reveal(page, Some(BASE + 20), cx)
    }

    fn choose_tool(&mut self, page: Page, cx: &mut Context<Self>) {
        if page.read(cx).tools.busy {
            return;
        }
        let reply = crate::file_dialog::prompt_for_executable(cx);
        update(&page, cx, |s| {
            s.busy = true;
            s.notice = None
        });
        cx.spawn(async move |host, cx| {
            let answer = reply.await;
            let _ = host.update(cx, |s, cx| {
                update(&page, cx, |s| s.busy = false);
                if s.active_settings_presentation().as_ref() != Some(&page) {
                    return;
                }
                match answer {
                    Ok(Ok(Some(files))) if files.len() == 1 => {
                        let Some(path) = files[0].to_str().filter(|p| model::local_path(p)) else {
                            return message(&page, "tool.bad_command", true, cx);
                        };
                        let mut found = model::preset(path);
                        let first = found[0].clone();
                        update(&page, cx, |state| {
                            let suggestions = state.suggestions.get_or_insert_with(Vec::new);
                            suggestions.retain(|t| !found.contains(t));
                            found.append(suggestions);
                            *suggestions = found;
                            state.selected = 0;
                        });
                        s.edit_tool(&page, first, false, cx);
                    }
                    Ok(Ok(None)) => {}
                    _ => message(&page, "tool.bad_command", true, cx),
                }
            });
        })
        .detach()
    }

    fn apply_tool(
        &mut self,
        page: &Page,
        old: Option<Tool>,
        new: Option<Tool>,
        cx: &mut Context<Self>,
    ) {
        if !self.preferences.read(cx).sidebar_writable() {
            return message(page, "tool.readonly", true, cx);
        }
        let mut list = self.preferences.read(cx).prefs.external_tools.clone();
        if let Some(old) = old {
            let Some(i) = list.iter().position(|t| *t == old) else {
                return message(page, "tool.changed", true, cx);
            };
            list.remove(i);
            if let Some(t) = new {
                list.insert(i, t)
            }
        } else if let Some(t) = new {
            list.push(t)
        }
        self.commit_tool_list(page, list, cx);
    }

    fn commit_tool_list(&mut self, page: &Page, list: Vec<Tool>, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() {
            return message(page, "tool.readonly", true, cx);
        }
        if let Err(key) = model::validate(&list) {
            return message(page, key, true, cx);
        }
        let added = list.len() > self.preferences.read(cx).prefs.external_tools.len();
        self.preferences.update(cx, |state, cx| {
            state.change(|prefs| prefs.external_tools.clone_from(&list), cx)
        });
        if self.preferences.read(cx).prefs.external_tools != list {
            return message(page, "tool.readonly", true, cx);
        }
        update(page, cx, |s| {
            s.draft = None;
            s.notice = None;
            s.busy = false;
            s.removing = None;
            s.selected = 0;
        });
        if added {
            reveal(page, Some(BASE + 10), cx)
        }
    }

    fn submit_tool(&mut self, page: Page, test: bool, cx: &mut Context<Self>) {
        let Some(draft) = page.read(cx).tools.draft.clone() else {
            return;
        };
        if page.read(cx).tools.busy {
            return;
        }
        let tool = match draft.snapshot(cx) {
            Ok(t) => t,
            Err(key) => return message(&page, key, true, cx),
        };
        if tool.shortcut > 0
            && crate::shortcuts::Command::all().any(|c| {
                crate::shortcuts::Bindings::read(&self.preferences.read(cx).prefs)
                    .keys(c)
                    .any(|v| v == format!("ctrl-shift-{}", tool.shortcut))
            })
        {
            return message(&page, "tool.duplicate", true, cx);
        }
        let sample = test.then(|| {
            crate::file_dialog::prompt_for_paths(
                PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: tool.multiple(),
                    prompt: Some(tr("tool.test").into()),
                },
                cx,
            )
        });
        update(&page, cx, |s| {
            s.busy = true;
            s.notice = None
        });
        let candidate = tool.clone();
        cx.spawn(async move |host, cx| {
            let paths = if let Some(receiver) = sample {
                match receiver.await {
                    Ok(Ok(Some(paths))) => Some(paths),
                    other => {
                        let _ = host.update(cx, |_, cx| {
                            if matches!(other, Ok(Ok(None))) {
                                update(&page, cx, |s| s.busy = false)
                            } else {
                                message(&page, "tool.failed", true, cx)
                            }
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    runner::verify(&candidate)?;
                    if let Some(paths) = paths {
                        let files = paths
                            .iter()
                            .map(|p| fm_platform_windows::locate(p).map_err(|_| "tool.unavailable"))
                            .collect::<Result<Vec<_>, _>>()?;
                        if !runner::available(&candidate, &files) {
                            return Err("tool.wrong_type");
                        }
                        runner::launch(&candidate, &files, false)?;
                    }
                    Ok(())
                })
                .await;
            let _ = host.update(cx, |s, cx| {
                if s.active_settings_presentation().as_ref() != Some(&page)
                    || draft.snapshot(cx).as_ref() != Ok(&tool)
                {
                    return message(&page, "tool.changed", true, cx);
                }
                match result {
                    Err(key) => message(&page, key, true, cx),
                    Ok(()) if test => message(&page, "tool.sent", false, cx),
                    Ok(()) => s.apply_tool(&page, draft.original, Some(tool), cx),
                }
            });
        })
        .detach()
    }

    fn tool_field(
        &self,
        field: &Entity<input::Input>,
        index: usize,
        label: &'static str,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        field.update(cx, |f, _| f.set_placeholder(tr(hint)));
        let input = semantic::element(
            field.clone(),
            BASE + 20 + index as u64,
            1,
            Role::TextInput,
            tr(label),
            Some(semantic::Route::InputEntity(field.clone())),
            Some(field.read(cx).focus.clone()),
            self.accessibility_frame.as_ref().expect("settings frame"),
        )
        .value(field.read(cx).buffer.text.clone());
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(self.settings_subtitle(tr(label), cx))
            .child(input)
    }

    fn tool_form(
        &self,
        page: Page,
        draft: Draft,
        width: f32,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let d = self.settings_design(cx);
        let options = [Kind::Action, Kind::Editor, Kind::Preview]
            .into_iter()
            .enumerate()
            .map(|(i, kind)| {
                let p = page.clone();
                SettingsPickerOption {
                    id: BASE + 40 + i as u64,
                    title: kind.label().into(),
                    selected: kind == draft.kind,
                    enabled: ready,
                    run: Rc::new(move |_, cx| {
                        update(&p, cx, |s| {
                            if let Some(e) = &mut s.draft {
                                e.kind = kind
                            };
                            s.notice = None
                        })
                    }),
                }
            })
            .collect();
        let picker = self.settings_picker(
            BASE + 4,
            tr("tool.kind"),
            draft.kind.label(),
            options,
            page.clone(),
            cx,
        );
        let key = |v| {
            if v == 0 {
                tr("tool.none").to_owned()
            } else {
                format!("Ctrl+Shift+{v}")
            }
        };
        let keys = (0..=9)
            .map(|i| {
                let p = page.clone();
                SettingsPickerOption {
                    id: BASE + 50 + i,
                    title: key(i as u8),
                    selected: i == draft.shortcut as u64,
                    enabled: ready,
                    run: Rc::new(move |_, cx| {
                        update(&p, cx, |s| {
                            if let Some(e) = &mut s.draft {
                                e.shortcut = i as u8
                            };
                            s.notice = None
                        })
                    }),
                }
            })
            .collect();
        let hotkey = self.settings_picker(
            BASE + 5,
            tr("tool.key"),
            &key(draft.shortcut),
            keys,
            page.clone(),
            cx,
        );
        let [name, cmd, ext, switch] = &draft.fields;
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(px(d.card_gap * 0.65))
            .items_center();
        for (i, (label, val)) in [
            ("tool.all", ""),
            ("tool.images", model::IMAGES),
            ("tool.media", model::MEDIA),
            ("tool.text", model::TEXT),
            ("PDF", model::PDF),
            ("CAD", model::CAD),
        ]
        .into_iter()
        .enumerate()
        {
            let input = ext.clone();
            row = row.child(self.settings_button(
                BASE + 65 + i as u64,
                tr(label),
                ready,
                move |_, cx| {
                    input.update(cx, |f, cx| {
                        f.buffer = Default::default();
                        f.buffer.text = val.into();
                        f.select_all();
                        cx.notify()
                    });
                },
                cx,
            ))
        }
        let p = page.clone();
        let q = page.clone();
        let r = page.clone();
        let cancel = self.settings_button(
            BASE + 6,
            tr("取消"),
            !page.read(cx).tools.busy,
            move |_, cx| {
                update(&p, cx, |s| {
                    s.draft = None;
                    s.notice = None
                })
            },
            cx,
        );
        let test = self.settings_button(
            BASE + 7,
            tr("tool.test"),
            ready,
            move |s, cx| s.submit_tool(q.clone(), true, cx),
            cx,
        );
        let save = self.settings_primary_button(
            BASE + 8,
            tr("tool.save"),
            ready,
            move |s, cx| s.submit_tool(r.clone(), false, cx),
            cx,
        );
        let hint = match draft.kind {
            Kind::Preview => "tool.preview_hint",
            Kind::Action => "tool.action_hint",
            Kind::Editor => "tool.edit_hint",
        };
        let pipe = draft.kind == Kind::Preview
            && cmd.read(cx).buffer.text.trim_start().starts_with("pipe:");
        let mut form = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(d.card_gap))
            .min_w_0()
            .child(self.tool_field(name, 0, "tool.name", "tool.name_hint", cx))
            .child(self.tool_field(cmd, 1, "tool.command", "tool.cmd_hint", cx))
            .child(self.settings_note(tr("tool.tokens"), cx))
            .child(self.settings_content_row(
                tr("tool.kind"),
                tr(hint),
                width,
                224. * d.text_scale,
                picker,
                cx,
            ));
        if pipe {
            form = form.child(self.tool_field(switch, 3, "tool.switch", "tool.switch_hint", cx))
        }
        form = form
            .child(self.tool_field(ext, 2, "tool.types", "tool.type_hint", cx))
            .child(row)
            .child(self.settings_content_row(
                tr("tool.key"),
                tr("tool.key_hint"),
                width,
                224. * d.text_scale,
                hotkey,
                cx,
            ));
        if let Some(old) = &draft.original
            && !old.enabled
        {
            form = form.child(self.settings_note(tr("tool.approval"), cx))
        }
        let state = &page.read(cx).tools;
        let status = if state.busy {
            Some(self.settings_note(tr("tool.wait"), cx))
        } else {
            state.notice.map(|(key, error)| {
                let t = self.theme.read(cx);
                self.settings_note(tr(key), cx).text_color(rgb(if error {
                    t.danger
                } else {
                    t.accent
                }))
            })
        };
        form.child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(d.card_gap))
                .justify_end()
                .items_center()
                .children(
                    status.map(|note| note.flex_1().min_w(px((190. * d.text_scale).min(width)))),
                )
                .child(cancel)
                .child(test)
                .child(save),
        )
    }

    pub(super) fn external_tools_card(
        &self,
        width: f32,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let d = self.settings_design(cx);
        let inner = d.panel(width).content;
        if page.read(cx).tools.suggestions.is_none() {
            scan(&page, cx)
        }
        let state = &page.read(cx).tools;
        let scanning = state.scanning;
        let busy = state.busy;
        let notice = state.notice;
        let removing = state.removing.clone();
        let saved = self.preferences.read(cx).prefs.external_tools.clone();
        let ready = self.preferences.read(cx).sidebar_writable() && !busy;
        // Rows already include their own vertical padding. Avoid doubling the
        // spacing at each rule and pushing the last action below the fold.
        let gap = if !saved.is_empty() && state.draft.is_none() {
            (d.card_gap * 0.65).max(5.)
        } else {
            d.card_gap
        };
        let mut body = div().w_full().min_w_0().flex().flex_col().gap(px(gap));
        if let Some(draft) = state.draft.clone() {
            body = body.child(self.tool_form(page.clone(), draft, inner, ready, cx))
        } else {
            let mut suggestions = state.suggestions.clone().unwrap_or_default();
            suggestions.retain(|t| !saved.iter().any(|x| x.command == t.command));
            let selected = state.selected.min(suggestions.len().saturating_sub(1));
            body = body.child(self.settings_note(tr("tool.intro"), cx));
            if let Some(chosen) = suggestions.get(selected).cloned() {
                let options = suggestions
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        let p = page.clone();
                        SettingsPickerOption {
                            id: BASE + 2000 + i as u64,
                            title: item.label(),
                            selected: i == selected,
                            enabled: !busy,
                            run: Rc::new(move |_, cx| {
                                update(&p, cx, |s| {
                                    s.selected = i;
                                    s.notice = None;
                                })
                            }),
                        }
                    })
                    .collect();
                let picker = self.settings_picker(
                    BASE + 10,
                    tr("tool.detected"),
                    &chosen.label(),
                    options,
                    page.clone(),
                    cx,
                );
                let exe = |t: &Tool| {
                    model::parse(&t.command)
                        .ok()
                        .and_then(|t| t.program)
                        .map(|p| p.exe)
                };
                let path = exe(&chosen);
                let related = suggestions
                    .iter()
                    .filter(|t| path.is_some() && exe(t) == path)
                    .cloned()
                    .collect::<Vec<_>>();
                let bundle = (related.len() > 1).then(|| {
                    let p = page.clone();
                    self.settings_button(
                        BASE + 12,
                        tr("tool.bundle"),
                        ready && !scanning,
                        move |host, cx| {
                            let mut list = host.preferences.read(cx).prefs.external_tools.clone();
                            list.extend(
                                related
                                    .iter()
                                    .filter(|t| {
                                        !host
                                            .preferences
                                            .read(cx)
                                            .prefs
                                            .external_tools
                                            .iter()
                                            .any(|a| a.command == t.command)
                                    })
                                    .cloned(),
                            );
                            host.commit_tool_list(&p, list, cx);
                        },
                        cx,
                    )
                });
                let p = page.clone();
                let add = self.settings_primary_button(
                    BASE + 11,
                    tr("tool.add"),
                    ready && !scanning,
                    move |s, cx| s.apply_tool(&p, None, Some(chosen.clone()), cx),
                    cx,
                );
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(d.card_gap))
                        .child(self.settings_subtitle(tr("tool.detected"), cx))
                        .child(
                            div()
                                .w(px((286. * d.text_scale).min(inner)))
                                .min_w_0()
                                .child(picker),
                        )
                        .child(add)
                        .children(bundle),
                );
                let path = model::parse(&suggestions[selected].command)
                    .ok()
                    .and_then(|t| t.program)
                    .map(|p| p.exe)
                    .unwrap_or_default();
                let desc = format!("{}  ·  {}", suggestions[selected].kind.label(), path);
                body = body.child(self.settings_note(&desc, cx).w_full().whitespace_normal());
            } else if !scanning {
                body = body.child(self.settings_note(tr("tool.empty"), cx))
            }
            let p = page.clone();
            let q = page.clone();
            let r = page.clone();
            let u = page.clone();
            let pick = self.settings_button(
                BASE + 1,
                tr("tool.browse"),
                ready && !scanning,
                move |s, cx| s.choose_tool(p.clone(), cx),
                cx,
            );
            let paste = self.settings_button(
                BASE + 2,
                tr("tool.paste"),
                ready,
                move |s, cx| {
                    if let Some(text) = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .filter(|s| {
                            !s.trim().is_empty()
                                && s.len() <= 8192
                                && !s.trim().contains(['\n', '\r'])
                        })
                    {
                        s.edit_tool(&q, infer(&text), false, cx);
                    } else {
                        message(&q, "tool.bad_command", true, cx)
                    }
                },
                cx,
            );
            let custom = self.settings_button(
                BASE + 3,
                tr("tool.custom"),
                ready,
                move |s, cx| s.edit_tool(&r, Tool::default(), false, cx),
                cx,
            );
            let refresh = self.settings_button(
                BASE + 9,
                tr("tool.rescan"),
                !busy && !scanning,
                move |_, cx| {
                    scan(&u, cx);
                    cx.notify()
                },
                cx,
            );
            body = body.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(d.card_gap))
                    .child(pick)
                    .child(paste)
                    .child(custom)
                    .child(refresh),
            );
            if busy || scanning {
                body = body.child(
                    self.settings_note(tr(if busy { "tool.wait" } else { "tool.scanning" }), cx),
                )
            } else if let Some((key, error)) = notice {
                let t = self.theme.read(cx);
                body = body.child(self.settings_note(tr(key), cx).text_color(rgb(if error {
                    t.danger
                } else {
                    t.accent
                })))
            }
            if !saved.is_empty() {
                body = body.child(self.settings_subtitle(tr("tool.saved"), cx).pt(px(gap)))
            }
            for (i, item) in saved.iter().enumerate() {
                let id = BASE + 100 + i as u64 * 5;
                let p = page.clone();
                let q = page.clone();
                let r = page.clone();
                let edit = item.clone();
                let target = item.clone();
                let original = item.clone();
                let confirm = removing.as_ref() == Some(item);
                let toggle = self.settings_toggle_available(
                    id,
                    &item.label(),
                    item.enabled,
                    ready,
                    move |s, cx| {
                        if !original.enabled {
                            s.edit_tool(&p, original.clone(), true, cx);
                            return;
                        }
                        let mut off = original.clone();
                        off.enabled = false;
                        s.apply_tool(&p, Some(original.clone()), Some(off), cx);
                    },
                    cx,
                );
                let change = self.settings_button(
                    id + 1,
                    tr(if confirm { "取消" } else { "tool.change" }),
                    ready,
                    move |s, cx| {
                        if confirm {
                            update(&q, cx, |s| s.removing = None)
                        } else {
                            s.edit_tool(&q, edit.clone(), true, cx)
                        }
                    },
                    cx,
                );
                let remove = self.settings_button(
                    id + 2,
                    tr(if confirm {
                        "tool.confirm"
                    } else {
                        "tool.remove"
                    }),
                    ready,
                    move |s, cx| {
                        if confirm {
                            s.apply_tool(&r, Some(target.clone()), None, cx)
                        } else {
                            update(&r, cx, |s| s.removing = Some(target.clone()))
                        }
                    },
                    cx,
                );
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(d.card_gap))
                    .flex_wrap()
                    .child(change)
                    .child(remove)
                    .child(toggle);
                let target = if item.extensions.is_empty() {
                    tr("tool.all")
                } else if item.extensions == model::IMAGES {
                    tr("tool.images")
                } else if item.extensions == model::MEDIA {
                    tr("tool.media")
                } else if item.extensions == model::TEXT {
                    tr("tool.text")
                } else if item.extensions == model::CAD {
                    "CAD"
                } else {
                    &item.extensions
                };
                let mut summary = format!("{}  ·  {}", item.kind.label(), target);
                if let Some(k) = runner::shortcut(item) {
                    summary.push_str(&format!("  ·  {k}"))
                }
                if !item.enabled {
                    summary.push_str(&format!("  ·  {}", tr("tool.disabled")))
                }
                let icon = runner::glyph(item);
                let badge = div()
                    .size(px(30.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(rgb(self.theme.read(cx).selected))
                    .child(crate::ui_style::glyph(
                        icon,
                        16.,
                        self.theme.read(cx).accent,
                    ));
                let row = self.settings_content_row(
                    &item.label(),
                    &summary,
                    (inner - 42.).max(0.),
                    if confirm { 304. } else { 246. } * d.text_scale,
                    controls.into_any_element(),
                    cx,
                );
                body = body.child(
                    div()
                        .w_full()
                        .border_t_1()
                        .border_color(rgb(self.theme.read(cx).border))
                        .pt(px(gap))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(badge)
                        .child(row),
                );
            }
        }
        self.settings_card_with_icon(
            "settings-external-tools",
            tr("tool.title"),
            Some(Glyph::Extensions),
            width,
            body,
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[test]
    fn auto_recognizes_a_pasted_image_action_with_quoted_file() {
        let t = infer(r#""C:\Program Files\CitePix\CitePix.exe" --action ocr --file "{file}""#);
        assert_eq!(t.extensions, model::IMAGES);
        assert_eq!(t.kind, Kind::Action);
        assert!(t.command.ends_with("ocr --file {file}"));
    }
    #[test]
    fn portable_viewer_and_custom_command_are_distinct() {
        let player = infer(r"D:\Portable Apps\VLC.exe");
        assert_eq!(player.extensions, model::MEDIA);
        assert_eq!(player.kind, Kind::Preview);
        let command = r#""D:\Portable Apps\VLC.exe" --custom {file}"#;
        assert_eq!(infer(command).command, command);
        assert_eq!(infer(command).kind, Kind::Action)
    }
}
