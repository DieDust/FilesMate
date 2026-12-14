//! Isolated new-file menu and settings section. Host wiring is supplied as a patch.
use crate::{Browser, TabKind, next};
use fm_application::Runtime;
use fm_contracts::{
    CommandOrigin, FileCommand, FileRequest, NewFileFormat, OPERATION_SCHEMA, OperationKind,
};
use gpui::{prelude::*, *};

pub(super) fn format_label(format: &NewFileFormat) -> String {
    match format {
        NewFileFormat::Custom(extension) => format!(".{}", extension.as_str()),
        _ => fm_settings::localization::tr(format.label()).into(),
    }
}

fn default_template_name(format: &NewFileFormat) -> String {
    use fm_settings::localization::{format as localize, tr};
    match format {
        NewFileFormat::Folder => tr("新建文件夹").into(),
        NewFileFormat::Custom(extension) => format!("{}.{}", tr("新建文件"), extension.as_str()),
        format => {
            let name = localize("新建{type}", &[("type", tr(format.label()).into())]);
            format!("{name}.{}", format.extension().unwrap())
        }
    }
}

impl Browser {
    pub(super) fn new_file_destination(&self) -> Option<&fm_contracts::LocatedFile> {
        let tab = &self.tabs[self.active];
        if tab.kind != TabKind::Directory || !tab.directory_projection_current() {
            return None;
        }
        let root = tab.view.as_ref()?.root_file.as_ref()?;
        (root.path == tab.session.directory && tab.root_file.as_ref().is_none_or(|bound| bound == root))
            .then_some(root)
    }

    pub(crate) fn new_file_format(&mut self, format: NewFileFormat, cx: &mut Context<Self>) {
        let state = self.chrome_action_state("toolbar-new-folder", cx);
        let Some(expected) = self.new_file_destination().cloned().filter(|_| state.enabled) else {
            let reason = state.disabled_reason.unwrap_or_else(|| fm_settings::localization::tr("目录尚未就绪").into());
            crate::record(serde_json::json!({
                "event": "new_item_admission_blocked",
                "session": self.tabs[self.active].session.id,
                "reason": reason,
            }));
            self.operation_error(reason, cx);
            return;
        };
        let directory = matches!(&format, NewFileFormat::Folder);
        let name = default_template_name(&format);
        let extension_len = format.extension().map_or(0, |extension| extension.len() + 1);
        let command = match self
            .preferences
            .read(cx)
            .prefs
            .new_file_types
            .command(format, name.clone())
        {
            Ok(command) => command,
            Err(e) => {
                self.operation_error(e, cx);
                return;
            }
        };
        let target = expected.path.clone();
        let origin = if self.accessibility_dispatch {
            CommandOrigin::Accessibility
        } else {
            CommandOrigin::Menu
        };
        match Runtime::capture(next(), origin, OperationKind::Copy, vec![], &target) {
            Ok(captured) if captured.target == expected => {
                self.menu = false;
                self.workspace_policy.cancel_rename();
                {
                    self.selection_intent_started();
                    self.workspace_policy.inline_create=Some((self.tabs[self.active].session.id,target.clone()));
                    let tab=&mut self.tabs[self.active];
                    let Some(view)=tab.view.as_ref() else {return;};
                    if let Err(error) = tab.send_directory_command(&self.directories.client,crate::DirectoryCommand::Select {
                        ticket:view.ticket,revision:view.revision,
                        selection:crate::SelectionCommand::Clear,primary:None,
                    },cx) {
                        self.workspace_policy.cancel_rename();
                        self.operation_error(error, cx);
                        return;
                    }
                    tab.note_memory_selection_queued();tab.selection_fresh.clear();
                }
                let operation = captured.id;
                let parent = target.clone();
                let suggested = name.clone();
                let cancel = self.tabs[self.active].source_intent.clone();
                let probe = cx.background_executor().spawn(async move {
                    fm_operations::coordinator::numbered_default_name(&parent, &suggested, directory, &cancel)
                });
                self.naming = Some(FileRequest {
                    schema: OPERATION_SCHEMA,
                    captured,
                    command,
                });
                self.name_input.update(cx, |input, cx| {
                    input.role = crate::input::InputRole::InlineName;
                    input.inline_name_size = Some(self.tabs[self.active].geometry.name_size);
                    input.buffer.text = name.clone();
                    let end = input.buffer.text.len() - extension_len;
                    input.buffer.selection = 0..end;
                    input.buffer.anchor = 0;
                    input.buffer.marked = None;
                    cx.notify();
                });
                // Never delay first paint or replace an edit, IME composition or newer draft.
                cx.spawn(async move |weak, cx| {
                    let Some(candidate) = probe.await else { return; };
                    let _ = weak.update(cx, |s, cx| {
                        if s.workspace_policy.inline_create.is_none()
                            || s.naming.as_ref().is_none_or(|req| req.captured.id != operation) { return; }
                        s.name_input.update(cx, |input, cx| {
                            let buffer = &mut input.buffer;
                            if buffer.marked.is_none() && buffer.text == name
                                && buffer.selection == (0..name.len() - extension_len) {
                                buffer.selection = 0..candidate.len() - extension_len;
                                buffer.text = candidate;
                                cx.notify();
                            }
                        });
                        cx.notify();
                    });
                }).detach();
                crate::record(serde_json::json!({"event":"inline_create_begin","session":self.tabs[self.active].session.id,"directory":target}));
                cx.notify();
            }
            Ok(_) => self.operation_error(fm_settings::localization::tr("目录身份已变化，请刷新后再新建").into(), cx),
            Err(e) => self.operation_error(e, cx),
        }
    }

    pub(crate) fn render_inline_name_editor(&self,parent:u64,frame:&crate::semantic::Frame,cx:&App)->AnyElement {
        let bounds=self.workspace_policy.inline_name_bounds.clone();
        let input=self.name_input.read(cx);
        let t=self.theme.read(cx);
        let height=if input.role==crate::input::InputRole::InlineName {
            (input.inline_name_size.unwrap_or(t.font_size)*1.5).ceil()+4.
        }else{crate::ui_style::Metrics::new(t).input_height};
        let compact_error=self.tabs[self.active].geometry.kind!=crate::views::LayoutKind::Icons
            && self.validate_new_file_submission(cx).is_err();
        let input=crate::semantic::element(self.name_input.clone(),7,parent,
            fm_platform_windows::accessibility::Role::TextInput,fm_settings::localization::tr("重命名"),
            Some(crate::semantic::Route::Input(crate::semantic::InputKind::Name)),Some(self.name_input.read(cx).focus.clone()),frame)
            .value(self.name_input.read(cx).buffer.text.clone());
        div().relative().w_full().min_w_0().h(px(height)).flex_none()
            .child(div().w_full().when(compact_error,|d|d.pr(px(92.))).child(input))
            .child(canvas(move|rect,_,_|{bounds.set(Some(rect));},|_,_,_,_|{})
                .absolute().top_0().left_0().size_full()).into_any_element()
    }

    pub(crate) fn render_inline_new_item(&self,frame:&crate::semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        use crate::views::LayoutKind;
        let t=self.theme.read(cx).clone();let g=self.tabs[self.active].geometry;
        let folder=self.naming.as_ref().is_some_and(|request|matches!(&request.command,
            FileCommand::Create{directory:true,..}|FileCommand::CreateFromTemplate{format:NewFileFormat::Folder,..}));
        let name=self.name_input.read(cx).buffer.text.clone();
        let input=self.render_inline_name_editor(91703,frame,cx);
        let icon=crate::ui_icons::file_icon(&name,folder,g.icon_size);
        let tile=if g.kind==LayoutKind::Icons {
            div().w(px(g.item_width)).h(px(g.highlight_height)).flex_none().flex().flex_col().items_center()
                .gap(px(4.)).px(px(4.)).py(px(2.)).child(icon)
                .child(div().w_full().h(px(g.name_height)).child(input))
        } else {
            div().w(px(if g.kind==LayoutKind::Details {g.viewport_width.min(480.)}else{g.item_width}))
                .max_w_full().h(px(g.band_height)).flex_none().flex().items_center().gap(px(t.gap))
                .px(px(t.gap*2.)).child(icon).child(div().flex_1().min_w_0().child(input))
        };
        let tile=crate::semantic::element(tile.id("inline-new-item-draft")
            .bg(crate::ui_style::surface(&t,t.selected)).rounded(px(crate::ui_style::Metrics::new(&t).row_radius))
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_click(cx.listener(|s,e:&ClickEvent,_,cx| {
                let in_editor=e.mouse_position().is_some_and(|point|s.workspace_policy.inline_name_bounds.get().is_some_and(|b|b.contains(&point)));
                if !in_editor {s.submit_name(cx);}cx.stop_propagation();
            })),91703,2,
            fm_platform_windows::accessibility::Role::ListItem,name,
            Some(crate::semantic::Route::InlineCreate{session:self.tabs[self.active].session.id}),None,frame)
            .selected(true).actions(&[fm_platform_windows::accessibility::Action::CustomAction]);
        tile.into_any_element()
    }

    pub(crate) fn render_name_validation_hint(&self,w:&Window,frame:&crate::semantic::Frame,cx:&App)->Option<AnyElement> {
        if self.naming.is_none() || self.name_input.read(cx).buffer.marked.is_some() {return None;}
        let message=self.validate_new_file_submission(cx).err()?;
        let bounds=self.workspace_policy.inline_name_bounds.get()?;
        let name=&self.name_input.read(cx).buffer.text;
        let reserved=fm_operations::coordinator::validate_name(name).err()
            .is_some_and(|e|e.to_string()=="reserved Windows device name");
        let label=fm_settings::localization::tr(if reserved {"Reserved name"}else{"Invalid name"});
        let t=self.theme.read(cx);
        let hint_theme=t.clone();
        // This overlay remains inside the draft's column, without changing the list band's height.
        let width=f32::from(bounds.size.width).min(200.);
        let height=(t.details_font_size*1.5).ceil()+4.;
        let icon_view=self.tabs[self.active].geometry.kind==crate::views::LayoutKind::Icons;
        let left=if icon_view {f32::from(bounds.left())}else{f32::from(bounds.right())-width.min(88.)};
        let width=if icon_view {width}else{width.min(88.)};
        let top=if icon_view {f32::from(bounds.bottom())+2.}else{f32::from(bounds.top())};
        let _=w;
        Some(crate::semantic::element(div().id("inline-name-validation-hint").absolute()
            .left(px(left)).top(px(top)).w(px(width)).h(px(height)).px(px(2.)).py(px(2.))
            .rounded(px(crate::ui_style::Metrics::new(t).card_radius)).bg(crate::ui_style::surface(t,t.raised))
            .text_color(rgb(t.danger)).text_size(px(t.details_font_size))
            .line_height(px((t.details_font_size*1.5).ceil()))
            .tooltip({let message=message.clone();move|_,cx|cx.new(|_|crate::ui_style::Hint{text:message.clone(),theme:hint_theme.clone()}).into()})
            .child(div().truncate().child(label)),91704,7,
            fm_platform_windows::accessibility::Role::Label,message,None,None,frame).into_any_element())
    }

    /// Recheck current settings at submission without losing the naming dialog.
    pub(crate) fn validate_new_file_submission(&self, cx: &App) -> Result<(), String> {
        if self.naming.as_ref().is_some_and(|request|matches!(&request.command,
            FileCommand::Rename{..}|FileCommand::Create{..}|FileCommand::CreateFromTemplate{..})) {
            let name=self.name_input.read(cx).buffer.text.clone();
            fm_operations::coordinator::validate_name(&name).map_err(|e| {
                let message=e.to_string();
                match (e.kind(),message.as_str()) {
                    (std::io::ErrorKind::Other,"invalid Windows file name")=>fm_settings::localization::tr("invalid Windows file name").to_owned(),
                    (std::io::ErrorKind::Other,"reserved Windows device name")=>fm_settings::localization::tr("reserved Windows device name").to_owned(),
                    _=>message,
                }
            })?;
        }
        if let Some(FileRequest {
            command: FileCommand::CreateFromTemplate { format, .. },
            ..
        }) = &self.naming
        {
            let name = self.name_input.read(cx).buffer.text.clone();
            self.preferences
                .read(cx)
                .prefs
                .new_file_types
                .command(format.clone(), name)?;
        }
        Ok(())
    }

    pub(crate) fn render_new_file_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .min_w_0()
            .flex()
            .flex_col()
            .children(self.new_file_menu_formats(cx).into_iter().map(|(id, format)| {
                self.view_control(
                    id,
                    &format_label(&format),
                    move |s, cx| s.new_file_format(format.clone(), cx),
                    cx,
                )
            }))
            .into_any_element()
    }

    pub(super) fn new_file_menu_formats(&self, cx: &App) -> Vec<(u64, NewFileFormat)> {
        self.preferences.read(cx).prefs.new_file_types.entries().iter().enumerate()
            .filter(|(_, entry)| entry.enabled)
            .map(|(index, entry)| {
                let id = NewFileFormat::ALL.iter().position(|format| format == &entry.format)
                    .map_or((1u64 << 44) + index as u64 + 52900, |builtin| builtin as u64 + 52900);
                (id, entry.format.clone())
            })
            .collect()
    }
}
