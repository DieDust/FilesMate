//! Keep the draft local during IME composition. Only one host change is in
//! flight. Its acknowledgement must never replace more recent keystrokes.
use super::*;

pub(super) struct Editor {
    input: Entity<input::Input>,
    _observe: Subscription,
}

pub(super) enum Change {
    Click(Choice),
    Text(native::TextField, String),
}

impl Change {
    pub(super) fn perform(self, raw: isize, pid: u32) -> Option<Options> {
        match self {
            Self::Click(c) => native::activate(raw, pid, &c),
            Self::Text(field, value) => native::set_text(raw, pid, &field, &value),
        }
    }
}

fn draft(value: &str) -> fm_contracts::TextBuffer {
    let end = value.len();
    fm_contracts::TextBuffer {
        text: value.into(),
        selection: end..end,
        anchor: end,
        ..Default::default()
    }
}

impl Panel {
    pub(super) fn apply(
        &mut self,
        data: Options,
        save_input: &Entity<input::Input>,
        writing: bool,
        cx: &mut Context<Browser>,
    ) {
        let old = self.data.field.as_ref();
        if let Some(field) = data.field.as_ref() {
            if !old.is_some_and(|before| before.same_control(field)) {
                let theme = save_input.read(cx).theme.clone();
                let input = cx.new(|cx| {
                    let mut v = input::Input::new(tr("picker.enter_text"), theme, cx);
                    v.chrome = false;
                    v.role = input::InputRole::ChromeField;
                    v.buffer = draft(&field.value);
                    v
                });
                let observe = cx.observe(&input, |host, _, cx| {
                    host.flush_option_changes(cx);
                    cx.notify();
                });
                self.editor = Some(Editor {
                    input,
                    _observe: observe,
                });
            } else if !writing
                && old.is_some_and(|before| before.value != field.value)
                && let Some(editor) = &self.editor
            {
                // A deliberate host change (such as loading a preset).
                editor.input.update(cx, |v, cx| {
                    v.buffer = draft(&field.value);
                    cx.notify();
                });
            }
        } else {
            self.editor = None;
        }
        self.data = data;
    }

    pub(super) fn exceeded_limit(&self, cx: &App) -> Option<usize> {
        let limit = self.data.field.as_ref()?.limit;
        let text = &self.editor.as_ref()?.input.read(cx).buffer.text;
        (text.encode_utf16().count() > limit).then_some(limit)
    }

    fn next_change(&mut self, cx: &App) -> Option<Change> {
        if self.uncertain || self.pending.is_some() {
            return None;
        }
        self.draft_incomplete = false;
        if let (Some(field), Some(editor)) = (&self.data.field, &self.editor) {
            let buffer = &editor.input.read(cx).buffer;
            if buffer.marked.is_some() || self.exceeded_limit(cx).is_some() {
                self.draft_incomplete = true;
                return None;
            }
            if field.value != buffer.text {
                if !field.enabled {
                    self.uncertain = true;
                    return None;
                }
                return Some(Change::Text(field.clone(), buffer.text.clone()));
            }
        }
        let choice = self.queued_choice.take()?;
        if !self.data.choices.contains(&choice) {
            self.uncertain = true;
            return None;
        }
        Some(Change::Click(choice))
    }

    pub(super) fn render_editor(
        &self,
        t: &ThemeSnapshot,
        frame: &semantic::Frame,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let field = self.data.field.as_ref()?;
        let input = &self.editor.as_ref()?.input;
        let value = input.read(cx);
        let enabled = field.enabled && !self.uncertain;
        let focused = enabled && value.focus.is_focused(window);
        let label = field
            .after_choice
            .and_then(|end| {
                let choices = &self.data.choices;
                Some(format!(
                    "{} / {}",
                    choices.get(end.checked_sub(1)?)?.label,
                    choices.get(end)?.label
                ))
            })
            .unwrap_or_else(|| tr("picker.extra_text").into());
        let content = if enabled {
            semantic::element(
                input.clone(),
                9_413_002,
                1,
                Role::TextInput,
                label,
                Some(semantic::Route::InputEntity(input.clone())),
                Some(value.focus.clone()),
                frame,
            )
            .value(value.buffer.text.clone())
            .into_any_element()
        } else {
            semantic::element(
                div()
                    .pl(px(8.))
                    .min_w_0()
                    .truncate()
                    .child(value.buffer.text.clone()),
                9_413_002,
                1,
                Role::TextInput,
                label,
                None,
                None,
                frame,
            )
            .disabled(true)
            .value(value.buffer.text.clone())
            .into_any_element()
        };
        let border = if self.exceeded_limit(cx).is_some() {
            t.danger
        } else if focused {
            t.accent
        } else {
            footer::field_border(t)
        };
        Some(
            div()
                .flex_1()
                .min_w(px(116.))
                .h(px(32.))
                .flex()
                .items_center()
                .pr(px(8.))
                .rounded(px(5.))
                .bg(rgb(ui_style::blend(t.panel, t.raised, 0.20)))
                .when(focused, |d| d.border_2())
                .when(!focused, |d| d.border_1().pl(px(1.)))
                .when(!enabled, |d| d.opacity(0.55))
                .border_color(rgb(border))
                .child(content)
                .into_any_element(),
        )
    }
}

impl Browser {
    pub(in crate::file_dialog) fn picker_wait_for_options(&mut self) -> bool {
        let Some(session) = self.picker_session.as_mut() else {
            return false;
        };
        let panel = &mut session.options;
        if panel.pending.is_some() {
            panel.return_requested = true;
            return true;
        }
        false
    }

    pub(super) fn flush_option_changes(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.picker_session.as_mut() else {
            return;
        };
        let panel = &mut session.options;
        if let Some(next) = panel.next_change(cx) {
            self.start_option_change(next, cx);
        } else if panel.pending.is_none() && std::mem::take(&mut panel.return_requested) {
            self.picker_return_to_system(None, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn additional_text_keeps_unicode_spaces_and_selection_separate_from_the_filename() {
        let mut v = super::draft(" 部品_");
        v.replace(None, "甲", true, None);
        assert!(v.marked.is_some());
        assert!(v.cancel_composition());
        assert_eq!(v.text, " 部品_");
        assert_eq!(v.selection, v.text.len()..v.text.len());
    }
}
