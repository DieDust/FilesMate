use super::*;
use crate::chrome_ui::{self, menu::{MenuEvent, MenuView}, model::{Item, Model}};
use crate::ui_catalog::Glyph;

#[derive(Clone, Copy)]
pub(super) enum Edit { Cut = 1, Copy, Paste, SelectAll }

pub(super) struct Menu {
    view: Entity<MenuView>,
    _events: Subscription,
}

impl Input {
    pub(super) fn has_edit_menu(&self) -> bool {
        self.search_context_menu || matches!(self.role, InputRole::QuickQuery | InputRole::LocalQuery | InputRole::SettingsQuery)
    }

    pub(crate) fn edit_menu_height(&self, cx: &App) -> f32 {
        self.edit_menu.as_ref().map_or(0., |_| {
            let theme = self.theme.read(cx);
            4. * chrome_ui::metrics(theme).menu_height + 2. * chrome_ui::popup_padding(theme) + 12.
        })
    }

    pub(crate) fn close_edit_menu(&mut self, cx: &mut Context<Self>) {
        if self.edit_menu.take().is_some() {
            cx.emit(EditMenuChanged(false));
            cx.notify();
        }
    }

    pub(super) fn edit(&mut self, action: Edit, cx: &mut Context<Self>) {
        match action {
            Edit::SelectAll => self.select_all(),
            Edit::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.buffer.replace(None, &input_edit::paste_text(&text), false, None);
                    if self.role == InputRole::InlineName {
                        crate::record(serde_json::json!({"event":"inline_rename_text_paste","characters":text.chars().count()}));
                    }
                }
            }
            Edit::Cut | Edit::Copy => {
                if let Some(text) = input_edit::selected_text(&self.buffer.text, &self.buffer.selection) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if matches!(action, Edit::Cut) { self.buffer.replace(None, "", false, None); }
                }
            }
        }
    }

    pub(super) fn open_edit_menu(&mut self, origin: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use fm_settings::localization::tr;
        if self.retired { return; }
        self.stop_pointer();
        self.cancel_native_composition(cx);
        self.buffer.cancel_composition();
        let selection = !self.buffer.selection.is_empty();
        let can_paste = cx.read_from_clipboard().and_then(|item| item.text()).is_some();
        let actions = [
            (Edit::Cut, tr("剪切"), Glyph::Cut, selection),
            (Edit::Copy, tr("复制"), Glyph::Copy, selection),
            (Edit::Paste, tr("粘贴"), Glyph::Paste, can_paste),
            (Edit::SelectAll, tr("全选"), Glyph::Check, !self.buffer.text.is_empty()),
        ];
        let theme = self.theme.read(cx).clone();
        let view = cx.new(|cx| {
            let model = Model::plain(actions.iter().map(|(edit, title, _, enabled)| {
                Item::command(*edit as u64, *title).enabled(*enabled)
            }).collect());
            let mut menu = MenuView::new(theme, model, origin, cx);
            menu.animate_entry = false;
            menu.icons = actions.iter().map(|(edit, _, icon, _)| (*edit as u64, (*icon).into())).collect();
            menu
        });
        let events = cx.subscribe_in(&view, window, |input, view, event: &MenuEvent, window, cx| {
            if input.edit_menu.as_ref().is_none_or(|menu| menu.view != *view) { return; }
            let restore_focus = !matches!(event, MenuEvent::Dismissed) || view.read(cx).owns_focus(window, cx);
            if let MenuEvent::Invoke(id) = event {
                let action = match id {
                    1 => Edit::Cut,
                    2 => Edit::Copy,
                    3 => Edit::Paste,
                    4 => Edit::SelectAll,
                    _ => return,
                };
                input.edit(action, cx);
                input.validation_error = None;
                input.caret.reset(std::time::Instant::now());
            }
            input.close_edit_menu(cx);
            if restore_focus && window.is_window_active() { window.focus(&input.focus); }
        });
        window.focus(&view.focus_handle(cx));
        self.edit_menu = Some(Menu { view, _events: events });
        cx.emit(EditMenuChanged(true));
        cx.notify();
    }

    pub(super) fn edit_menu_overlay(&self, window: &Window) -> Option<AnyElement> {
        let view = self.edit_menu.as_ref()?.view.clone();
        let viewport = window.viewport_size();
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.), px(0.)))
            .child(div().relative().w(viewport.width).h(viewport.height).child(view)))
            .with_priority(340).into_any_element())
    }
}
