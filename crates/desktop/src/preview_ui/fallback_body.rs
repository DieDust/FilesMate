//! Explicit recovery actions for unsupported/read-failed content. Previewing a
//! file never invokes its association; only the user's Open button does that.
use super::{PreviewWindow,PaneMode,catalog_body};
use crate::semantic;
use fm_contracts::*;
use gpui::{prelude::*,*};
use super::binary_model as model;
impl PreviewWindow {
    pub(super) fn failed_preview(&self)->bool {
        fn is_error(text:&UiText)->bool {match text {
            UiText::Message{key,..}=>*key=="\u{9884}\u{89c8}\u{4e0d}\u{53ef}\u{7528}\u{ff1a}{e}",
            UiText::Sequence(values)=>values.iter().any(is_error),_=>false,
        }}
        !self.available||is_error(&self.text)
    }
    pub(super) fn unsupported_document(&self)->bool {
        model::is_binary(self.document.as_deref(),&self.text)
    }
    pub(super) fn fallback_hex(&self)->Option<&str> {
        if !self.available || !model::is_binary(self.document.as_deref(),&self.text) {return None;}
        model::hex_text(self.document.as_deref())
    }
    pub(super) fn shows_default_open(&self) -> bool {
        !self.aggregate
            && self.information.as_ref().filter(|info| info.file == self.file).is_none_or(|info| !info.is_dir)
            && self.catalog.as_ref().is_none_or(|catalog| catalog.archive)
    }
    pub(super) fn fallback_action(&mut self, action: u8, cx: &mut Context<Self>) {
        if action == 1 && self.mode == PaneMode::Preview {
            cx.write_to_clipboard(ClipboardItem::new_string(self.file.path.display().to_string()));
        } else if action == 0 && self.available && self.shows_default_open() {
            let request = SystemRequest {
                schema: SYSTEM_COMMAND_SCHEMA, id: crate::next(), origin: CommandOrigin::Menu,
                session: self.session.id, command: SystemCommand::Open, files: vec![self.file.clone()],
            };
            let root = self.file.path.parent().unwrap_or(&self.file.path).to_path_buf();
            self.default_open_error = self.runtime.system(request, vec![root], self.hwnd, Cancel::default()).err();
        }
        cx.notify();
    }
    fn file_action_button(&self, action: usize, label: &'static str, visual: Stateful<Div>,
        enabled: bool, frame: &semantic::Frame, cx: &Context<Self>) -> AnyElement {
        let focus = self.fallback_focus[action].clone();
        let pointer = focus.clone();
        let keyboard = focus.clone();
        let owner = cx.weak_entity();
        let file = self.file.clone();
        let generation = self.load_generation;
        let run = std::rc::Rc::new(move |cx: &mut App| {
            let _ = owner.update(cx, |host, cx| {
                if host.file == file && host.load_generation == generation {
                    host.fallback_action(action as u8, cx);
                }
            });
        });
        let click = run.clone();
        let visual = visual.track_focus(&focus).tab_stop(enabled).when(enabled, |d| {
            d.cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, w, _| w.focus(&pointer))
                .on_click(move |event, _, cx| {
                    if !event.is_keyboard() { click(cx); }
                    cx.stop_propagation();
                })
                .on_key_down(move |event: &KeyDownEvent, w, cx| {
                    if keyboard.is_focused(w) && !event.is_held && !event.keystroke.modifiers.modified()
                        && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        run(cx);
                        cx.stop_propagation();
                    }
                })
        });
        semantic::element(visual, 128 + action as u64, 1, fm_platform_windows::accessibility::Role::Button,
            label, enabled.then_some(semantic::Route::Preview), Some(focus), frame).disabled(!enabled).into_any_element()
    }
    pub(super) fn default_open_button(&self, theme: &ThemeSnapshot, label: &'static str, show_label: bool,
        frame: &semantic::Frame, cx: &Context<Self>) -> AnyElement {
        let metrics = super::common_header::metrics(theme);
        let enabled = self.available;
        let hover = crate::ui_style::command_hover_surface(theme, false);
        let hint_theme = theme.clone();
        let visual = div().id("preview-open-default").h(px(metrics.action_edge))
            .min_w(px(metrics.action_edge)).flex_none().flex().items_center().justify_center()
            .rounded(px(crate::ui_style::CornerRadii::new(theme).control))
            .font(crate::ui_style::font(theme)).text_size(px(metrics.mode_font))
            .text_color(rgb(if enabled { theme.text } else { theme.muted }))
            .child(crate::ui_style::glyph(crate::ui_catalog::Glyph::Open, metrics.title_icon,
                if enabled { theme.accent } else { theme.muted }))
            .when(show_label, |d| d.px(px(theme.gap * 0.75)).gap(px(theme.gap * 0.5))
                .border_1().border_color(super::common_header::divider_color(theme))
                .bg(crate::ui_style::surface(theme, theme.panel))
                .child(div().whitespace_nowrap().child(label)))
            .when(enabled, |d| d.hover(move |d| d.bg(hover)))
            .tooltip(move |_, cx| cx.new(|_| crate::ui_style::Hint {
                text: label.to_owned(), theme: hint_theme.clone(),
            }).into());
        self.file_action_button(0, label, visual, enabled, frame, cx)
    }
    pub(super) fn fallback_body(&self,detail:&str,theme:&ThemeSnapshot,frame:&semantic::Frame,w:&mut Window,cx:&mut Context<Self>)->Div {
        let tr = fm_settings::localization::tr;
        let metrics = super::common_header::metrics(theme);
        let label = tr("preview.unavailable.copy_path");
        let hover = crate::ui_style::role_surface(theme, crate::ui_style::SurfaceRole::ControlHover);
        let visual = div().id("preview-copy-path").h(px(metrics.recovery_height))
            .min_w(px(metrics.secondary_width)).px(px(theme.gap * 1.5)).flex().items_center().justify_center()
            .font(crate::ui_style::font(theme)).rounded(px(metrics.code_radius))
            .border_1().border_color(rgb(theme.border)).text_size(px(theme.details_font_size))
            .text_color(rgb(theme.text)).bg(crate::ui_style::surface(theme, theme.panel))
            .hover(move |d| d.bg(hover)).child(label);
        let actions = vec![self.file_action_button(1, label, visual, true, frame, cx)];
        let office=crate::office_native::eligible(&self.file.path);
        let office_detail=office.then(||{
            let ext=self.file.path.extension().and_then(|v|v.to_str()).unwrap_or("").to_ascii_uppercase();
            let size=self.information.as_ref().and_then(|i|i.size).map_or(String::new(),|n|format!(" · {n} 字节"));
            format!("{ext}{size} · {}\n{}",self.file.path.file_name().unwrap_or_default().to_string_lossy(),
                detail.chars().take(300).collect::<String>())
        });
        let body=catalog_body::unavailable_body(tr(if crate::directory_read_status::read_failure_text(&self.text){"无法访问"}else if self.unsupported_document(){"preview.unavailable.unsupported"}else{"preview.unavailable.title"}),
            office_detail.as_deref().or_else(||if self.failed_preview(){None}else{Some(detail)}),actions,theme);
        let Some(hex) = self.fallback_hex() else { return body; };
        let status = fm_settings::localization::render(&model::sample_status(&self.text));
        let code = super::text_reader::render(model::display_hex(hex), &[], theme, self.code_wrap,
            &self.markdown_navigation.reader, w, cx, super::text_reader::Binding {
                session: self.session.id, file: self.file.clone(), frame: frame.clone(), parent: 73,
            });
        // Limit the reader to the remaining viewport so its inner scroll range is real.
        div().size_full().min_h_0().min_w_0().flex().flex_col()
            .child(body.flex_none())
            .child(semantic::element(div().w_full().min_w_0().flex_none().px(px(theme.gap))
                .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted)).child(status.clone()),
                135, 73, fm_platform_windows::accessibility::Role::Label, status, None, None, frame))
            .child(semantic::element(code, 134, 73, fm_platform_windows::accessibility::Role::Label,
                hex.to_owned(), None, None, frame))
    }
}
