use super::{Action, Folders, Group, SettingsUi};
use crate::{Browser, TabKind, input, semantic};
use fm_platform_windows::accessibility::Role;
use fm_settings::{BookmarkTarget, Pin, bookmarks::{Command, Surface, valid_website}, localization::tr};
use gpui::{prelude::*, *};
use std::path::PathBuf;

#[derive(Clone)]
pub(crate) struct Edit {
    initial: Option<Pin>,
    group: Group,
    return_to: Option<u64>,
    pub(super) input: Entity<input::Input>,
    address: Entity<input::Input>,
    pub(super) focus_once: bool,
    busy: bool,
    error: Option<String>,
}

fn bookmark_target(value: &str) -> Result<(BookmarkTarget, String), String> {
    if value.contains("://") {
        if !valid_website(value) {
            return Err(tr("请输入有效的 HTTP 或 HTTPS 网页地址").into());
        }
        let host = value.split_once("://").and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .unwrap_or(value);
        return Ok((BookmarkTarget::Website { url: value.into() }, host.chars().take(64).collect()));
    }
    let path = PathBuf::from(value.trim_matches('"'));
    if !path.is_absolute() {
        return Err(tr("请输入完整的文件路径或网页地址").into());
    }
    let file = fm_platform_windows::locate(&path)
        .map_err(|_| tr("无法访问书签目标").to_owned())?;
    let label = crate::known_folder_labels::caption(&path).chars().take(64).collect();
    Ok((BookmarkTarget::Local { directory: file }, label))
}

impl Browser {
    pub(crate) fn open_bookmark_editor(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        if crate::workspace_host::route_outer_page(self, cx, move |owner, cx| {
            owner.open_bookmark_editor(id, cx);
        }) { return; }
        if !self.is_primary {
            if let Some(window) = crate::app_lifecycle::primary_window(cx) {
                let _ = window.update(cx, |host, window, cx| {
                    host.open_bookmark_editor(id, cx);
                    window.activate_window();
                });
            }
            return;
        }
        let return_to = self.tabs.get(self.active).filter(|tab| tab.kind != TabKind::Settings)
            .map(|tab| tab.session.id);
        self.open_bookmark_management(cx);
        if self.tabs[self.active].kind != TabKind::Settings { return; }
        let page = self.settings_presentation(cx);
        let group = id.and_then(|id| Folders::read(&self.preferences.read(cx).prefs).location(id))
            .map_or(Group::Bar, Group::Folder);
        self.select_bookmark_group(&page, group, cx);
        self.begin_bookmark_edit(&page, group, id, cx);
        page.update(cx, |ui, _| {
            if let Some(edit) = ui.bookmark_edit.as_mut() { edit.return_to = return_to; }
        });
    }

    pub(super) fn begin_bookmark_edit(&mut self, page: &Entity<SettingsUi>, group: Group,
        id: Option<u64>, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() { return; }
        let initial = id.and_then(|id| self.preferences.read(cx).prefs.navigation.references(Surface::Bar)
            .iter().find(|pin| pin.id == id).cloned());
        if id.is_some() && initial.is_none() { return; }
        let label = initial.as_ref().map_or_else(String::new,
            |pin| crate::known_folder_labels::pin_caption(pin).to_owned());
        let address = initial.as_ref().map_or_else(String::new, |pin| pin.address().into_owned());
        let build_field = |placeholder: &str, text: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = input::Input::new(placeholder, self.theme.clone(), cx);
                field.role = input::InputRole::SettingsControl;
                field.buffer.selection = 0..text.len();
                field.buffer.text = text;
                field
            })
        };
        let input = build_field("书签名称", label, cx);
        let address = build_field("文件路径或网页地址", address, cx);
        page.update(cx, |ui, cx| {
            ui.bookmark_folder_edit = None;
            ui.bookmark_edit = Some(Edit { initial, group, return_to: None, input, address, focus_once: true, busy: false, error: None });
            cx.notify();
        });
        cx.notify();
    }

    fn choose_bookmark_target(&mut self, page: &Entity<SettingsUi>, cx: &mut Context<Self>) {
        let Some(edit) = page.read(cx).bookmark_edit.clone() else { return; };
        if edit.busy { return; }
        page.update(cx, |ui, cx| {
            if let Some(edit) = ui.bookmark_edit.as_mut() { edit.busy = true; }
            cx.notify();
        });
        let prompt = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: true, directories: true, multiple: false, prompt: Some(tr("选择书签目标").into()),
        }, cx);
        let page = page.clone();
        cx.spawn(async move |host, cx| {
            let selected = match prompt.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                _ => None,
            };
            let _ = host.update(cx, |_, cx| {
                page.update(cx, |ui, cx| {
                    let Some(current) = ui.bookmark_edit.as_mut().filter(|current| current.input == edit.input) else { return; };
                    current.busy = false;
                    if let Some(path) = selected {
                        current.address.update(cx, |field, cx| {
                            let path = path.to_string_lossy().into_owned();
                            field.buffer.selection = path.len()..path.len();
                            field.buffer.anchor = path.len();
                            field.buffer.marked = None;
                            field.buffer.text = path;
                            cx.notify();
                        });
                        current.error = None;
                    }
                    cx.notify();
                });
                cx.notify();
            });
        }).detach();
    }

    fn finish_bookmark_edit(&mut self, page: &Entity<SettingsUi>, save: bool, cx: &mut Context<Self>) {
        if !save {
            let return_to = page.update(cx, |ui, cx| {
                let return_to = ui.bookmark_edit.take().and_then(|edit| edit.return_to);
                cx.notify();
                return_to
            });
            if let Some(session) = return_to { self.activate_page_host(session, cx); }
            cx.notify();
            return;
        }
        let Some(edit) = page.read(cx).bookmark_edit.clone() else { return; };
        if edit.busy || !self.preferences.read(cx).sidebar_writable() { return; }
        let title = edit.input.read(cx);
        let address = edit.address.read(cx);
        if title.buffer.marked.is_some() || address.buffer.marked.is_some() { return; }
        let label = title.buffer.text.trim().to_owned();
        let address = address.buffer.text.trim().to_owned();
        let owner = self.tabs[self.active].session.id;
        page.update(cx, |ui, cx| {
            if let Some(edit) = ui.bookmark_edit.as_mut() {
                edit.busy = true;
                edit.error = None;
            }
            cx.notify();
        });
        let unchanged = edit.initial.as_ref().filter(|pin| pin.address() == address)
            .map(|pin| (pin.target.clone(), pin.display_label().to_owned()));
        let result = cx.background_executor().spawn(async move {
            unchanged.map(Ok).unwrap_or_else(|| bookmark_target(&address))
        });
        let page = page.clone();
        cx.spawn(async move |host, cx| {
            let result = result.await;
            let _ = host.update(cx, |host, cx| {
                let is_current = page.read(cx).bookmark_edit.as_ref().is_some_and(|e| e.input == edit.input);
                if !is_current { return; }
                page.update(cx, |ui, cx| {
                    if let Some(edit) = ui.bookmark_edit.as_mut() { edit.busy = false; }
                    cx.notify();
                });
                let same_page = host.tabs[host.active].session.id == owner && host.tabs[host.active].kind == TabKind::Settings
                    && host.settings_category(cx) == super::Category::Bookmarks.index();
                if !same_page { return; }
                let (target, default_label) = match result {
                    Ok(value) => value,
                    Err(error) => {
                        page.update(cx, |ui, cx| {
                            if let Some(edit) = ui.bookmark_edit.as_mut() { edit.error = Some(error); }
                            cx.notify();
                        });
                        cx.notify();
                        return;
                    }
                };
                // Do not overwrite a newer edit from a different window.
                let refs = host.preferences.read(cx).prefs.navigation.references(Surface::Bar);
                if edit.initial.as_ref().is_some_and(|initial| !refs.contains(initial)) {
                    host.operation_error(tr("书签已变化，请重新打开编辑").into(), cx);
                    return;
                }
                let label = if label.is_empty() { default_label } else { label };
                if let Some(initial) = edit.initial {
                    if host.apply_reference(Surface::Bar, Command::Edit { id: initial.id, target, label }, cx) {
                        host.finish_bookmark_edit(&page, false, cx);
                    }
                } else {
                    let command = match target {
                        BookmarkTarget::Local { directory } => Command::Add { directory, label },
                        BookmarkTarget::Website { url } => Command::AddWebsite { url, label },
                    };
                    host.add_managed_bookmark(&page, edit.group, command, cx);
                    if page.read(cx).bookmark_edit.is_none() && let Some(session) = edit.return_to {
                        host.activate_page_host(session, cx);
                    }
                }
            });
        }).detach();
    }

    pub(super) fn render_bookmark_edit(&self, page: &Entity<SettingsUi>, width: f32,
        frame: &semantic::Frame, w: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = page.read(cx).bookmark_edit.clone()?;
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let writable = self.preferences.read(cx).sidebar_writable();
        let field = |input: &Entity<input::Input>, id, label: &'static str, cx: &mut Context<Self>| {
            let field = semantic::element(input.clone(), id, 1, Role::TextInput, tr(label),
                Some(semantic::Route::InputEntity(input.clone())), Some(input.read(cx).focus.clone()), frame)
                .value(input.read(cx).buffer.text.clone());
            div().w_full().min_w_0().flex().flex_col().gap(px(4.))
                .child(div().text_size(px(design.description)).text_color(rgb(theme.muted)).child(tr(label)))
                .child(field)
        };
        let browse = page.clone();
        let save = page.clone();
        let cancel = page.clone();
        let keyboard = page.clone();
        let control_width = (width - design.card_padding * 2.).max(1.);
        let actions = self.settings_management_flow(control_width, [
            (self.settings_management_button_width(tr("浏览…"), Action::Secondary, w, cx),
                self.settings_management_button(74242, tr("浏览…"), Action::Secondary, writable && !edit.busy,
                    move |host, cx| host.choose_bookmark_target(&browse, cx), cx)),
            (self.settings_management_button_width(tr("保存"), Action::Primary, w, cx),
                self.settings_management_button(74243, tr("保存"), Action::Primary, writable && !edit.busy,
                    move |host, cx| host.finish_bookmark_edit(&save, true, cx), cx)),
            (self.settings_management_button_width(tr("取消"), Action::Secondary, w, cx),
                self.settings_management_button(74244, tr("取消"), Action::Secondary, true,
                    move |host, cx| host.finish_bookmark_edit(&cancel, false, cx), cx)),
        ], cx);
        Some(self.settings_management_card(cx).id("bookmark-edit")
            .child(self.settings_management_title(tr(if edit.initial.is_some() { "编辑书签" } else { "添加书签" }), cx))
            .child(field(&edit.input, 74240, "书签名称", cx))
            .child(field(&edit.address, 74241, "文件路径或网页地址", cx))
            .children(edit.error.map(|error| div().text_color(rgb(theme.danger)).child(error)))
            .child(actions)
            .capture_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                let Some(edit) = keyboard.read(cx).bookmark_edit.as_ref() else { return; };
                if event.is_held || event.keystroke.modifiers.modified()
                    || ![&edit.input, &edit.address].into_iter().any(|field| {
                        let field = field.read(cx);
                        field.focus.is_focused(window) && field.buffer.marked.is_none()
                    })
                { return; }
                match event.keystroke.key.as_str() {
                    "enter" => host.finish_bookmark_edit(&keyboard, true, cx),
                    "escape" => host.finish_bookmark_edit(&keyboard, false, cx),
                    _ => return,
                }
                cx.stop_propagation();
            })).into_any_element())
    }
}
