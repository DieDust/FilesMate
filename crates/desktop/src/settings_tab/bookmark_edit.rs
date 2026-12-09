use super::{Group, SettingsUi};
use crate::{Browser, input, operation_dialog as dialog, semantic, ui_catalog::Glyph};
use fm_platform_windows::accessibility::Role;
use fm_settings::{BookmarkTarget, Pin, bookmarks::{Command, Surface, valid_website}, localization::tr};
use gpui::{prelude::*, *};
use std::path::PathBuf;

const EDITOR: u64 = 74239;

#[derive(Clone)]
enum Mode {
    Edit(Pin),
    Add(Option<(Entity<SettingsUi>, Group)>),
}

pub(crate) struct Edit {
    mode: Mode,
    name: Entity<input::Input>,
    address: Entity<input::Input>,
    busy: bool,
    error: Option<String>,
}

impl Edit {
    pub(crate) fn fields(&self) -> [&Entity<input::Input>; 2] {
        [&self.name, &self.address]
    }

    pub(crate) fn can_submit(&self, host: &Browser, cx: &App) -> bool {
        !self.busy && host.preferences.read(cx).sidebar_writable()
    }

    fn values(&self, cx: &App) -> Option<(String, String)> {
        let [name, address] = self.fields().map(|field| &field.read(cx).buffer);
        (name.marked.is_none() && address.marked.is_none())
            .then(|| (name.text.trim().to_owned(), address.text.trim().to_owned()))
    }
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
        if crate::workspace_host::route_outer_page(self, cx, move |host, cx| {
            host.open_bookmark_editor(id, cx);
        }) {
            return;
        }
        let mode = match id {
            Some(id) => {
                let bar = self.preferences.read(cx).prefs.navigation.references(Surface::Bar);
                let Some(pin) = bar.iter().find(|pin| pin.id == id) else { return; };
                Mode::Edit(pin.clone())
            }
            None => Mode::Add(None),
        };
        self.begin_bookmark_edit(mode, cx);
    }

    pub(super) fn add_bookmark_in_group(&mut self, page: Entity<SettingsUi>, group: Group, cx: &mut Context<Self>) {
        self.begin_bookmark_edit(Mode::Add(Some((page, group))), cx);
    }

    fn begin_bookmark_edit(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.is_primary || self.is_picker() || self.operation_decision_open(cx)
            || !self.preferences.read(cx).sidebar_writable()
        {
            return;
        }

        let (name, address) = match &mode {
            Mode::Edit(pin) => (crate::known_folder_labels::pin_caption(pin).to_owned(), pin.address().into_owned()),
            Mode::Add(_) => (String::new(), String::new()),
        };
        let make_field = |placeholder, value, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = input::Input::new(placeholder, self.theme.clone(), cx);
                field.buffer.text = value;
                field.select_all();
                field
            })
        };
        let name = make_field(tr("书签名称"), name, cx);
        let address = make_field(tr("文件路径或网页地址"), address, cx);
        for field in [&name, &address] {
            cx.subscribe(field, |host, input, _: &input::Submitted, cx| {
                if host.bookmark_editor.as_ref().is_some_and(|edit| edit.fields().contains(&&input)) {
                    host.save_bookmark_editor(cx);
                }
            }).detach();
        }
        self.bookmark_editor = Some(Edit { mode, name, address, busy: false, error: None });
        self.accessibility_epoch += 1;
        cx.notify();
    }

    pub(crate) fn close_bookmark_editor(&mut self, cx: &mut Context<Self>) {
        if self.bookmark_editor.take().is_some() {
            self.accessibility_epoch += 1;
            cx.notify();
        }
    }

    fn choose_bookmark_target(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.bookmark_editor.as_mut().filter(|edit| !edit.busy) else { return; };
        edit.busy = true;
        let address = edit.address.clone();
        let prompt = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择书签目标").into()),
        }, cx);
        cx.spawn(async move |host, cx| {
            let selected = match prompt.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                _ => None,
            };
            let _ = host.update(cx, |host, cx| {
                let Some(edit) = host.bookmark_editor.as_mut().filter(|edit| edit.address == address) else { return; };
                edit.busy = false;
                if let Some(path) = selected {
                    address.update(cx, |field, cx| {
                        let path = path.to_string_lossy().into_owned();
                        let end = path.len();
                        field.buffer.selection = end..end;
                        field.buffer.anchor = end;
                        field.buffer.marked = None;
                        field.buffer.text = path;
                        cx.notify();
                    });
                    edit.error = None;
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn save_bookmark_editor(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.bookmark_editor.as_ref().filter(|edit| edit.can_submit(self, cx)) else { return; };
        let Some(values) = edit.values(cx) else { return; };
        let (label, address) = &values;
        let existing = match &edit.mode {
            Mode::Edit(pin) if pin.address() == address.as_str() => {
                if crate::known_folder_labels::pin_caption(pin) == label {
                    self.close_bookmark_editor(cx);
                    return;
                }
                Some((pin.target.clone(), pin.display_label().to_owned()))
            }
            _ => None,
        };
        let input = edit.name.clone();
        let address = address.clone();
        let editor = self.bookmark_editor.as_mut().unwrap();
        editor.busy = true;
        editor.error = None;
        cx.notify();

        let target = cx.background_executor().spawn(async move {
            existing.map_or_else(|| bookmark_target(&address), Ok)
        });
        cx.spawn(async move |host, cx| {
            let target = target.await;
            let _ = host.update(cx, |host, cx| {
                let Some(edit) = host.bookmark_editor.as_mut().filter(|edit| edit.name == input) else { return; };
                edit.busy = false;
                if edit.values(cx).as_ref() != Some(&values) {
                    cx.notify();
                    return;
                }
                let mode = edit.mode.clone();
                let result = target.and_then(|(target, default_label)| {
                    let label = if values.0.is_empty() { default_label } else { values.0 };
                    host.apply_bookmark_editor(mode, target, label, cx)
                });
                match result {
                    Ok(()) => host.close_bookmark_editor(cx),
                    Err(error) => {
                        if let Some(edit) = host.bookmark_editor.as_mut() {
                            edit.error = Some(error);
                        }
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    fn apply_bookmark_editor(&mut self, mode: Mode, target: BookmarkTarget, label: String,
        cx: &mut Context<Self>) -> Result<(), String> {
        let command = match mode {
            Mode::Edit(pin) => {
                let refs = self.preferences.read(cx).prefs.navigation.references(Surface::Bar);
                if !refs.contains(&pin) {
                    return Err(tr("书签已变化，请重新打开编辑").into());
                }
                Command::Edit { id: pin.id, target, label }
            }
            Mode::Add(destination) => {
                let command = match target {
                    BookmarkTarget::Local { directory } => Command::Add { directory, label },
                    BookmarkTarget::Website { url } => Command::AddWebsite { url, label },
                };
                if let Some((page, group)) = destination {
                    return self.add_managed_bookmark(&page, group, command, cx);
                }
                command
            }
        };
        self.try_apply_reference_commands([(Surface::Bar, command)], cx).map(|_| ())
    }

    pub(crate) fn render_bookmark_editor(&self, window: &Window, frame: &semantic::Frame,
        cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.bookmark_editor.as_ref()?;
        let theme = self.theme.read(cx).clone();
        let editable = edit.can_submit(self, cx);
        let title = tr(match edit.mode {
            Mode::Edit(_) => "编辑书签",
            Mode::Add(_) => "添加书签",
        });
        let field = |control: &Entity<input::Input>, id, label: &'static str, cx: &mut Context<Self>| {
            let input = control.read(cx);
            let element = semantic::element(control.clone(), id, EDITOR, Role::TextInput, label,
                Some(semantic::Route::InputEntity(control.clone())), Some(input.focus.clone()), frame)
                .value(input.buffer.text.clone());
            div().w_full().min_w_0().flex().flex_col().gap(px(5.))
                .child(div().text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(label))
                .child(element)
        };
        let header = dialog::heading(title, Glyph::Rename, &theme);
        let browse = dialog::button(self, dialog::BROWSE_BOOKMARK, tr("浏览…"), dialog::Tone::Neutral,
            editable, Self::choose_bookmark_target, frame, cx);
        let body = div().flex().flex_col().gap(px(13.))
            .child(field(&edit.name, 74240, tr("书签名称"), cx))
            .child(div().flex().items_end().gap(px(8.))
                .child(field(&edit.address, 74241, tr("文件路径或网页地址"), cx).flex_1())
                .child(browse))
            .children(edit.error.as_ref().map(|error| {
                div().whitespace_normal().text_color(rgb(theme.danger)).child(error.clone())
            }));
        let cancel = dialog::button(self, dialog::CANCEL_BOOKMARK, tr("取消"), dialog::Tone::Quiet,
            true, Self::close_bookmark_editor, frame, cx);
        let save = dialog::button(self, dialog::SAVE_BOOKMARK, tr("保存"), dialog::Tone::Primary,
            editable, Self::save_bookmark_editor, frame, cx);
        let panel = dialog::panel("bookmark-editor", window, dialog::width(window, 480.), &theme,
            header, body, dialog::actions().child(cancel).child(save));
        Some(semantic::element(panel, EDITOR, 1, Role::Dialog, title, None, None, frame).into_any_element())
    }
}
