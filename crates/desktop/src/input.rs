use fm_contracts::{TextBuffer, ThemeSnapshot};
use gpui::{prelude::*, *};
use std::ops::Range;
#[path = "pdf_input_geometry.rs"]
mod pdf_input_geometry;
#[path = "input_edit.rs"]
mod input_edit;
#[path = "input_ime.rs"]
mod input_ime;
#[path = "caret_blink.rs"] mod caret_blink;
#[path = "input_context_menu.rs"] mod context_menu;
#[link(name="user32")]
unsafe extern "system" { fn GetCaretBlinkTime() -> u32; fn GetCapture() -> isize; }

pub struct Submitted;
pub struct Cancelled;
pub struct Blurred;
pub(crate) struct EditMenuChanged(pub bool);
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum InputRole { #[default] Standard, LocalQuery, QuickQuery, ChromeField, InlineName, SettingsControl, SettingsOverviewControl, SettingsQuery, MenuFilter, PdfControl, PreviewFind }

pub(crate) const PREVIEW_FIND_HEIGHT: f32 = 28.;
// Text, caret, selection, hit testing and IME use the same padded child bounds.
const INLINE_NAME_INSET:f32=6.;
pub struct Input {
    pub buffer: TextBuffer,
    pub focus: FocusHandle,
    pub theme: Entity<ThemeSnapshot>,
    pub chrome: bool,
    pub role: InputRole,
    pub(crate) compact_chrome: bool,
    pdf_page_alignment: bool,
    pdf_zoom_edit: bool,
    pub(crate) inline_name_size: Option<f32>,
    pub(crate) settings_overview_metrics: Option<(f32, f32)>,
    placeholder: SharedString,
    query_target: Option<Range<usize>>,
    line: Option<ShapedLine>,
    bounds: Option<Bounds<Pixels>>,
    scroll: Pixels,
    blur: Option<Subscription>,
    focus_change: Option<Subscription>,
    caret_activation: Option<Subscription>,
    caret: caret_blink::Blink,
    caret_task: Option<Task<()>>,
    caret_period: Option<std::time::Duration>,
    caret_focused: bool,
    pointer_anchor: Option<usize>,
    pointer_x: Option<Pixels>,
    pointer_capture: isize,
    pointer_task: Option<Task<()>>,
    pub(crate) validation_error: Option<(String, fm_contracts::UiText)>,
    native_composition: Option<input_ime::Lease>,
    pub(crate) search_context_menu: bool,
    edit_menu: Option<context_menu::Menu>,
    retired: bool,
}
impl EventEmitter<Submitted> for Input {}
impl EventEmitter<Cancelled> for Input {}
impl EventEmitter<Blurred> for Input {}
impl EventEmitter<EditMenuChanged> for Input {}
impl Input {
    pub fn pdf(placeholder: &str, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(placeholder, theme, cx);
        input.role = InputRole::PdfControl;
        input
    }
    pub(crate) fn preview_find(placeholder: &str, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(placeholder, theme, cx);
        input.role = InputRole::PreviewFind;
        input
    }
    pub fn pdf_zoom(theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        let mut input = Self::pdf("%", theme, cx);
        input.set_pdf_page_alignment();
        input.pdf_zoom_edit = true;
        input
    }

    pub fn set_placeholder(&mut self, placeholder: &str) {
        self.placeholder = placeholder.to_owned().into();
        self.query_target = None;
    }
    pub(crate) fn select_all(&mut self) {
        self.buffer.selection = input_edit::select_all(&self.buffer.text);
        self.buffer.anchor = 0;
    }
    pub(crate) fn set_query_placeholder(&mut self, placeholder: &str, target: Range<usize>) {
        self.set_placeholder(placeholder);
        self.query_target = Some(target);
    }
    /// Opt in only page-number fields. PDF search uses the same role and stays left aligned.
    pub fn set_pdf_page_alignment(&mut self) {
        self.pdf_page_alignment = true;
    }

    pub fn new(placeholder: &str, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|s, cx| s.cancel_native_composition(cx)).detach();
        Self {
            buffer: TextBuffer::default(),
            focus: cx.focus_handle(),
            theme,
            chrome: true,
            role: InputRole::Standard,
            compact_chrome: false,
            pdf_page_alignment: false,
            pdf_zoom_edit: false,
            inline_name_size: None,
            settings_overview_metrics: None,
            placeholder: placeholder.to_owned().into(),
            query_target: None,
            line: None,
            bounds: None,
            scroll: px(0.),
            blur: None,
            focus_change: None,
            caret_activation: None,
            caret: Default::default(), caret_task: None, caret_focused: false,
            pointer_anchor: None, pointer_x: None, pointer_capture: 0, pointer_task: None, validation_error: None,
            native_composition: None,
            search_context_menu: false,
            edit_menu: None,
            retired: false,
            caret_period: match unsafe { GetCaretBlinkTime() } {
                u32::MAX => None,
                0 => Some(std::time::Duration::from_millis(500)),
                ms => Some(std::time::Duration::from_millis(ms as u64)),
            },
        }
    }
    fn stop_pointer(&mut self) {
        if self.pointer_anchor.is_some() {crate::record(serde_json::json!({"event":"input_drag_stop","selection":[self.buffer.selection.start,self.buffer.selection.end],"scroll":f32::from(self.scroll)}));}
        self.pointer_anchor = None;
        self.pointer_x = None;
        self.pointer_task = None;
    }
    fn update_pointer_selection(&mut self, x: Pixels, advance: bool, cx: &mut Context<Self>) -> bool {
        let Some(anchor) = self.pointer_anchor else { return false; };
        let (Some(bounds), Some(line)) = (self.bounds, self.line.as_ref()) else { return false; };
        let previous_scroll = self.scroll;
        if advance {
            self.scroll = px(input_edit::drag_scroll(f32::from(self.scroll), f32::from(x-bounds.left()),
                f32::from(bounds.size.width), f32::from(line.width)));
        }
        let caret = self.buffer.clamp(line.closest_index_for_x(x-bounds.left()+self.scroll));
        let (selection, anchor) = input_edit::selection_from_anchor(&self.buffer.text,anchor,caret);
        let changed = self.buffer.selection != selection;
        self.buffer.selection = selection; self.buffer.anchor = anchor;
        if changed || self.scroll != previous_scroll {
            crate::record(serde_json::json!({"event":"input_drag_update","timer":advance,"x":f32::from(x),"bounds":[f32::from(bounds.left()),f32::from(bounds.size.width)],"selection":[self.buffer.selection.start,self.buffer.selection.end],"length":self.buffer.text.len(),"scroll":f32::from(self.scroll)}));
            cx.notify();
        }
        true
    }
    fn start_pointer_timer(&mut self, cx: &mut Context<Self>) {
        // GPUI captures the mouse on button-down. Use its ordered move/up events,
        // blur and window deactivation; OS polling can overtake queued input.
        self.pointer_task = Some(cx.spawn(async move |owner,cx| loop {
            Timer::after(std::time::Duration::from_millis(16)).await;
            let keep = owner.update(cx,|s,cx| {
                if s.retired {
                    s.pointer_anchor=None; s.pointer_x=None; return false;
                }
                // Losing capture stops timed scrolling, but preserves the anchor until
                // queued move/up events finish. Never let an OS observation erase them.
                if s.pointer_capture == 0 || unsafe { GetCapture() } != s.pointer_capture {
                    crate::record(serde_json::json!({"event":"input_drag_capture_lost"}));
                    return false;
                }
                let Some(x)=s.pointer_x else {return false;};
                s.update_pointer_selection(x,true,cx)
            }).unwrap_or(false);
            if !keep {break;}
        }));
    }
    fn cancel_native_composition(&mut self, cx: &App) {
        if let Some(lease) = self.native_composition.take() {
            let cancelled = lease.cancel(cx);
            crate::record(serde_json::json!({"event":"ime_lifetime_cancel","native_cancelled":cancelled}));
        }
    }
    /// Call before removing an input that the previous frame can still retain.
    pub(crate) fn retire(&mut self, cx: &App) {
        self.retired = true;
        self.edit_menu = None;
        self.stop_pointer();
        self.cancel_native_composition(cx);
        self.buffer.cancel_composition();
    }
    fn sync_caret(&mut self, w: &Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(w) && w.is_window_active();
        if focused == self.caret_focused { return; }
        self.caret_focused = focused;
        self.caret_task = None;
        if focused {
            let generation = self.caret.start(std::time::Instant::now(),self.caret_period.unwrap_or(std::time::Duration::from_millis(500)));
            if self.caret_period.is_some() {
                self.caret_task = Some(cx.spawn(async move |owner, cx| loop {
                    let delay = owner.update(cx, |s,_| s.caret.delay(generation,std::time::Instant::now())).ok().flatten();
                    let Some(delay) = delay else { break; };
                    Timer::after(delay).await;
                    let keep = owner.update(cx, |s, cx| {
                        match s.caret.tick(generation,std::time::Instant::now()) {
                            None => false,
                            Some(changed) => { if changed { cx.notify(); } true }
                        }
                    }).unwrap_or(false);
                    if !keep { break; }
                }));
            }
        } else { self.caret.stop(); self.stop_pointer(); }
        crate::record(serde_json::json!({"event":"input_caret_lifetime","focused":focused,
            "window_active":w.is_window_active(),"blink_ms":self.caret_period.map(|p|p.as_millis() as u64)}));
        cx.notify();
    }
    fn font_size(&self, cx: &App) -> f32 {
        let t = self.theme.read(cx);
        match self.role {
            InputRole::InlineName => self.inline_name_size.unwrap_or(t.font_size),
            InputRole::ChromeField => if self.compact_chrome {
                t.font_size
            } else {
                crate::chrome_ui::ChromeRoles::NAVIGATION
            },
            InputRole::Standard | InputRole::LocalQuery => t.font_size,
            InputRole::PdfControl => if self.chrome { (t.details_font_size - 0.5).clamp(11.5, 13.) } else { 11. },
            InputRole::PreviewFind => t.details_font_size,
            InputRole::SettingsQuery => crate::ui_style::Typography::BODY,
            InputRole::SettingsControl => crate::ui_style::Typography::BODY,
            InputRole::MenuFilter => crate::chrome_ui::MenuRoles::LABEL,
            InputRole::SettingsOverviewControl => self.settings_overview_metrics.map_or(crate::ui_style::Typography::BODY, |m| m.0),
            InputRole::QuickQuery => crate::ui_style::Metrics::new(t).quick_query_size,
        }
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let command = k.modifiers.control || k.modifiers.platform;
        if self.has_edit_menu() && !e.is_held && (k.key == "menu" || k.key == "f10" && k.modifiers.shift) {
            if let Some(bounds) = self.bounds { self.open_edit_menu(bounds.bottom_left(), w, cx); }
            cx.stop_propagation();
            return;
        }
        match k.key.as_str() {
            "escape" if self.role == InputRole::InlineName || self.pdf_zoom_edit => {
                self.cancel_native_composition(cx);
                self.buffer.cancel_composition();
                cx.emit(Cancelled);
                cx.stop_propagation();
                return;
            }
            "enter" => {
                crate::record(
                    serde_json::json!({"event":"input_enter","marked":self.buffer.marked.is_some()}),
                );
                if self.buffer.marked.is_none() {
                    cx.emit(Submitted);
                }
                cx.stop_propagation();
                return;
            }
            "insert" if k.modifiers.control && !k.modifiers.shift && !k.modifiers.alt =>
                self.edit(context_menu::Edit::Copy, cx),
            "insert" if k.modifiers.shift && !command && !k.modifiers.alt =>
                self.edit(context_menu::Edit::Paste, cx),
            "a" if command => self.edit(context_menu::Edit::SelectAll, cx),
            "v" if command => self.edit(context_menu::Edit::Paste, cx),
            "c" if command => self.edit(context_menu::Edit::Copy, cx),
            "x" if command => self.edit(context_menu::Edit::Cut, cx),
            "backspace" | "delete" => {
                if self.buffer.selection.is_empty() {
                    let at = self.buffer.selection.end;
                    let next = if k.key == "backspace" {
                        self.buffer.text[..at]
                            .char_indices()
                            .next_back()
                            .map(|(i, _)| i)
                            .unwrap_or(0)
                    } else {
                        self.buffer.text[at..]
                            .chars()
                            .next()
                            .map(|c| at + c.len_utf8())
                            .unwrap_or(at)
                    };
                    self.buffer.selection = at.min(next)..at.max(next);
                }
                self.buffer.replace(None, "", false, None);
            }
            "left" | "right" | "home" | "end" => {
                if let Some((selection, anchor)) = input_edit::move_cursor(
                    &self.buffer.text,
                    &self.buffer.selection,
                    self.buffer.anchor,
                    k.key.as_str(),
                    k.modifiers.shift,
                ) {
                    self.buffer.selection = selection;
                    self.buffer.anchor = anchor;
                }
            }
            _ => return,
        }
        self.stop_pointer();
        self.validation_error = None;
        self.caret.reset(std::time::Instant::now());
        let _ = w;
        cx.stop_propagation();
        cx.notify();
    }
}
impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.buffer.range_from_utf16(r);
        *actual = Some(self.buffer.to_utf16(r.start)..self.buffer.to_utf16(r.end));
        Some(self.buffer.text[r].into())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.to_utf16(self.buffer.selection.start)
                ..self.buffer.to_utf16(self.buffer.selection.end),
            reversed: self.buffer.anchor == self.buffer.selection.end,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer
            .marked
            .clone()
            .map(|r| self.buffer.to_utf16(r.start)..self.buffer.to_utf16(r.end))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(lease) = self.native_composition.take() { lease.finish(); }
        self.caret.reset(std::time::Instant::now());
        self.buffer.marked = None;
        self.buffer.composition_original = None;
        crate::record(serde_json::json!({"event":"ime_unmark"}));
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.retired || !self.focus.is_focused(w) { return; }
        if let Some(lease) = self.native_composition.take() { lease.finish(); }
        if s.is_empty() && r.is_none() {
            self.buffer.cancel_composition();
            cx.notify();
            return;
        }
        self.caret.reset(std::time::Instant::now());
        self.validation_error = None;
        self.buffer.replace(r, s, false, None);
        crate::record(
            serde_json::json!({"event":"text_commit","utf16_units":s.encode_utf16().count()}),
        );
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        selected: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.retired || !self.focus.is_focused(w) { return; }
        if let Some(lease) = self.native_composition.take() { lease.finish(); }
        if !s.is_empty() { self.native_composition = input_ime::Lease::capture(w); }
        self.caret.reset(std::time::Instant::now());
        self.validation_error = None;
        self.buffer.replace(r, s, true, selected);
        crate::record(
            serde_json::json!({"event":"ime_mark","utf16_units":s.encode_utf16().count()}),
        );
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        r: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let requested = r.clone();
        let r = self.buffer.range_from_utf16(r);
        let line = self.line.as_ref()?;
        let result = Bounds::from_corners(
            point(
                bounds.left() + line.x_for_index(r.start) - self.scroll,
                bounds.top(),
            ),
            point(
                bounds.left() + line.x_for_index(r.end) - self.scroll,
                bounds.bottom(),
            ),
        );
        if crate::TRACE.get().is_some() {
            crate::record(serde_json::json!({"event":"ime_bounds_chain","timestamp_micros":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros() as u64,"requested_utf16":[requested.start,requested.end],"byte_range":[r.start,r.end],"element_dip":[f32::from(bounds.left()),f32::from(bounds.top()),f32::from(bounds.size.width),f32::from(bounds.size.height)],"returned_dip":[f32::from(result.left()),f32::from(result.top()),f32::from(result.size.width),f32::from(result.size.height)],"scroll_dip":f32::from(self.scroll)}));
        }
        Some(result)
    }
    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let b = self.bounds?;
        let i = self
            .line
            .as_ref()?
            .closest_index_for_x(p.x - b.left() + self.scroll);
        Some(self.buffer.to_utf16(i))
    }
}
impl Render for Input {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_change.is_none() {
            self.focus_change = Some(cx.on_focus(&self.focus, w, |s, w, cx| {
                s.sync_caret(w,cx);
                if s.role == InputRole::ChromeField { cx.notify(); }
            }));
        }
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&self.focus, w, |s, w, cx| {
                s.sync_caret(w,cx);
                s.pointer_anchor = None;
                s.cancel_native_composition(cx);
                if s.buffer.cancel_composition() {
                    crate::record(serde_json::json!({"event":"ime_blur_cancel"}));
                    cx.notify();
                    // Focus listeners run after this frame captured semantic values.
                    let entity = cx.entity();
                    w.defer(cx, move |_, cx| entity.update(cx, |_, cx| cx.notify()));
                }
                if s.role == InputRole::ChromeField { cx.notify(); }
                if s.role == InputRole::InlineName || s.pdf_zoom_edit { cx.emit(Blurred); }
            }));
        }
        if self.caret_activation.is_none() {
            self.caret_activation = Some(cx.observe_window_activation(w, |s,w,cx| {
                if !w.is_window_active() { s.close_edit_menu(cx); }
                s.sync_caret(w,cx);
            }));
        }
        self.sync_caret(w,cx);
        let t = self.theme.read(cx).clone();
        div()
            .id("input")
            .track_focus(&self.focus)
            .key_context("TextInput")
            .w_full()
            .h(px(if self.role == InputRole::PreviewFind { PREVIEW_FIND_HEIGHT
            } else if self.role == InputRole::PdfControl { if self.chrome { 26. } else { 17. }
            } else if self.role == InputRole::QuickQuery {
                crate::ui_style::Metrics::new(&t).quick_query_height
            } else if self.role == InputRole::ChromeField {
                if self.compact_chrome {
                    (crate::ui_style::Metrics::new(&t).control_height - 2.).max(22.)
                } else {
                    crate::chrome_ui::metrics(&t).input_height - 2.
                }
            } else if self.role == InputRole::InlineName {
                (self.font_size(cx) * 1.5).ceil() + 4.
            } else if self.role == InputRole::SettingsQuery { crate::ui_style::Typography::CONTROL_HEIGHT
            } else if self.role == InputRole::SettingsOverviewControl {
                self.settings_overview_metrics.map_or(crate::ui_style::Typography::CONTROL_HEIGHT, |m| m.1)
            } else if self.role == InputRole::MenuFilter {
                crate::chrome_ui::metrics(&t).input_height
            } else if self.role == InputRole::SettingsControl {
                crate::ui_style::Typography::CONTROL_HEIGHT
            } else { crate::ui_style::Metrics::new(&t).input_height }))
            .px(px(if self.role == InputRole::PdfControl { if self.chrome { 4. } else { 1. } } else if self.role == InputRole::QuickQuery { 0. } else if self.role == InputRole::InlineName { INLINE_NAME_INSET } else if self.role == InputRole::SettingsQuery { 2. } else if self.role == InputRole::ChromeField && self.compact_chrome { 4. } else { 8. }))
            .font(crate::ui_style::font(&t))
            .text_size(px(self.font_size(cx)))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(if self.role == InputRole::PreviewFind { crate::ui_style::CornerRadii::new(&t).control
            } else if self.role == InputRole::PdfControl { 13.
            } else if self.chrome && self.role != InputRole::ChromeField {
                crate::ui_style::Metrics::new(&t).address_radius
            } else {
                0.
            }))
            .when(!matches!(self.role, InputRole::QuickQuery | InputRole::ChromeField | InputRole::SettingsQuery)
                && (!matches!(self.role, InputRole::PreviewFind | InputRole::PdfControl) || self.chrome), |d| d.bg(crate::ui_style::surface(&t, t.panel)))
            .when(self.chrome && self.role != InputRole::ChromeField, |d| d.border_1()
                .border_color(if matches!(self.role, InputRole::PreviewFind | InputRole::PdfControl) && self.focus.is_focused(w) {
                    rgb(t.accent).into()
                } else if self.role == InputRole::PdfControl {
                    rgba((t.border << 8) | 0xa8)
                } else {
                    rgb(t.border).into()
                }))
            .text_color(rgb(t.text))
            .cursor_text()
            .when(self.edit_menu.is_some(), |body| body
                .capture_action(cx.listener(|input, _: &crate::CancelTask, window, cx| {
                    if input.edit_menu.is_some() {
                        input.close_edit_menu(cx);
                        window.focus(&input.focus);
                        cx.stop_propagation();
                    }
                }))
                .capture_key_down(cx.listener(|input, event: &KeyDownEvent, window, cx| {
                    if input.edit_menu.is_some() && event.keystroke.key == "escape" {
                        input.close_edit_menu(cx);
                        window.focus(&input.focus);
                        cx.stop_propagation();
                    }
                })))
            .on_key_down(cx.listener(Self::key))
            .when(self.has_edit_menu(), |body| body.on_mouse_down(MouseButton::Right,
                cx.listener(|input, event: &MouseDownEvent, window, cx| {
                    input.open_edit_menu(event.position, window, cx);
                    cx.stop_propagation();
                })))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| {
                    w.focus(&s.focus);
                    s.caret.reset(std::time::Instant::now());
                    if let (Some(b), Some(l)) = (s.bounds, s.line.as_ref()) {
                        let caret = s.buffer.clamp(l.closest_index_for_x(e.position.x - b.left() + s.scroll));
                        let anchor = if e.modifiers.shift { s.buffer.anchor } else { caret };
                        let (selection, anchor) = input_edit::selection_from_anchor(
                            &s.buffer.text, anchor, caret,
                        );
                        s.buffer.selection = selection;
                        s.buffer.anchor = anchor;
                        s.pointer_anchor = Some(anchor);
                    }
                    crate::record(serde_json::json!({"event":"input_drag_start","x":f32::from(e.position.x),"anchor":s.pointer_anchor,"focused":s.caret_focused}));
                    s.pointer_capture=unsafe { GetCapture() };
                    s.pointer_x=Some(e.position.x);
                    s.start_pointer_timer(cx);
                    if s.role == InputRole::InlineName { cx.stop_propagation(); }
                    cx.notify();
                }),
            )
            .when(self.role == InputRole::InlineName, |d| d.on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.stop_propagation())))
            .when(self.role == InputRole::LocalQuery, |d| d.child(
                crate::ui_style::glyph(crate::ui_catalog::Glyph::Search, 16., t.muted)
                    .mr(px(t.gap * 0.75))
            ))
            .child(InputElement(cx.entity()))
            .children(self.edit_menu_overlay(w))
    }
}
pub struct InputElement(Entity<Input>);
pub struct PaintState {
    line: ShapedLine,
    scroll: Pixels,
    text_y_offset: Pixels,
    selection: Option<PaintQuad>,
    cursor: PaintQuad,
}
impl IntoElement for InputElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for InputElement {
    type RequestLayoutState = ();
    type PrepaintState = PaintState;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let input = self.0.read(cx);
        style.min_size.width = px(0.).into();
        style.size.height = px((input.font_size(cx) * 1.5).ceil()).into();
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> PaintState {
        let i = self.0.read(cx);
        let t = i.theme.read(cx);
        let content: SharedString = if i.buffer.text.is_empty() {
            if i.query_target.is_some() { i.placeholder.clone() }
            else { fm_settings::localization::placeholder(i.placeholder.as_ref()).into() }
        } else {
            i.buffer.text.clone().into()
        };
        let style = w.text_style();
        let base = TextRun {
            len: content.len(),
            font: style.font(),
            color: rgb(if i.buffer.text.is_empty() {
                t.muted
            } else {
                t.text
            })
            .into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = if let Some(r) = &i.buffer.marked {
            vec![
                TextRun {
                    len: r.start,
                    ..base.clone()
                },
                TextRun {
                    len: r.end - r.start,
                    underline: Some(UnderlineStyle {
                        color: Some(base.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..base.clone()
                },
                TextRun {
                    len: content.len() - r.end,
                    ..base
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else {
            vec![base]
        };
        let hint_only = i.query_target.is_some() && i.role == InputRole::ChromeField && i.buffer.text.is_empty();
        let display_size = i.font_size(cx) - if hint_only {1.} else {0.};
        let mut line = w
            .text_system()
            .shape_line(content, px(display_size), &runs, None);
        // Placeholder text is presentation only. Keep the real buffer, caret,
        // IME and horizontal scrolling untouched while ending a narrow hint
        // on a complete character followed by a visible ellipsis.
        if let Some(target) = i.query_target.as_ref().filter(|_| hint_only && line.width > bounds.size.width) {
            let full = line.text.as_ref();
            let fit = |value: &str| {
                let run = TextRun { len: value.len(), ..runs[0].clone() };
                w.text_system().shape_line(value.to_owned().into(), px(display_size), &[run], None)
            };
            let prefix = &full[..target.start];
            let suffix = &full[target.end..];
            let name = &full[target.clone()];
            // Each candidate ends on a UTF-8 boundary and keeps both fixed words.
            let ends: Vec<usize> = name.char_indices().map(|(end, _)| end).collect();
            let candidate = |end| format!("{prefix}{}…{suffix}", &name[..end]);
            let fitting = ends.partition_point(|&end| fit(&candidate(end)).width <= bounds.size.width);
            let shown = match ends.get(..fitting).and_then(|ends| ends.last()) {
                Some(&end) => candidate(end),
                None => format!("{prefix}{suffix}"),
            };
            line = fit(&shown);
        } else if i.buffer.text.is_empty() && i.role == InputRole::ChromeField
            && line.width > bounds.size.width {
            let suffix: SharedString = "…".into();
            let suffix_run = TextRun {len:suffix.len(),..runs[0].clone()};
            let suffix_line = w.text_system().shape_line(suffix,px(display_size),&[suffix_run],None);
            let shown = if suffix_line.width > bounds.size.width {
                String::new()
            } else {
                let available = bounds.size.width - suffix_line.width;
                let mut end = line.closest_index_for_x(available).min(line.text.len());
                while end > 0 && (!line.text.is_char_boundary(end) || line.x_for_index(end) > available) {
                    end -= 1;
                }
                format!("{}…",&line.text[..end])
            };
            let run = TextRun {len:shown.len(),..runs[0].clone()};
            line = w.text_system().shape_line(shown.into(),px(display_size),&[run],None);
        }
        let at = if i.buffer.anchor == i.buffer.selection.end {
            i.buffer.selection.start
        } else {
            i.buffer.selection.end
        };
        let x = line.x_for_index(at);
        // This signed translation is shared by text, selection, caret, mouse
        // hit testing and IME ranges. A fitting page number uses negative scroll
        // to center its advance box; long edits retain normal caret scrolling.
        let scroll = if i.pdf_page_alignment {
            px(pdf_input_geometry::page_text_scroll(
                f32::from(bounds.size.width), f32::from(line.width), f32::from(x),
            ))
        } else {
            px(input_edit::caret_scroll(f32::from(i.scroll), f32::from(x),
                f32::from(bounds.size.width), f32::from(line.width)))
        };
        let quick = i.role == InputRole::QuickQuery;
        let compact_chrome = i.role == InputRole::ChromeField && i.compact_chrome;
        let sel_inset = if quick { px(2.) } else if compact_chrome { px(1.) } else { px(0.) };
        let s = &i.buffer.selection;
        let selection = (!s.is_empty()).then(|| {
            let mut q = fill(
                Bounds::from_corners(
                    point(
                        bounds.left() + line.x_for_index(s.start) - scroll,
                        bounds.top() + sel_inset,
                    ),
                    point(
                        bounds.left() + line.x_for_index(s.end) - scroll,
                        bounds.bottom() - sel_inset,
                    ),
                ),
                rgb(t.selected),
            );
            if quick || compact_chrome {
                q.corner_radii = Corners::all(px(if quick { 4. } else { 3. }));
            }
            q
        });
        let caret_inset = if quick { px(3.) } else { px(0.) };
        let mut cursor = fill(
            Bounds::new(
                point(bounds.left() + x - scroll, bounds.top() + caret_inset),
                size(px(if quick { 1.5 } else { 1. }), (bounds.size.height - caret_inset * 2.).max(px(1.))),
            ),
            rgb(t.accent),
        );
        if quick {
            cursor.corner_radii = Corners::all(px(0.75));
        }
        PaintState {
            line,
            scroll,
            text_y_offset: if quick { px(1.) } else { px(0.) },
            selection,
            cursor,
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        state: &mut PaintState,
        w: &mut Window,
        cx: &mut App,
    ) {
        let pointer = self.0.downgrade();
        w.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture { return; }
            let _ = pointer.update(cx,|s,cx| {
                if s.pointer_anchor.is_none() {return;}
                if event.pressed_button != Some(MouseButton::Left) {s.stop_pointer();return;}
                s.pointer_x=Some(event.position.x);
                s.update_pointer_selection(event.position.x,false,cx);
            });
        });
        let pointer = self.0.downgrade();
        w.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                let _=pointer.update(cx,|s,_| s.stop_pointer());
            }
        });
        let pointer = self.0.downgrade();
        w.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                let _=pointer.update(cx,|s,cx| {if s.pointer_anchor.is_some(){
                    if event.button == MouseButton::Left {s.update_pointer_selection(event.position.x,false,cx);}
                    crate::record(serde_json::json!({"event":"input_drag_mouseup","x":f32::from(event.position.x),"selection":[s.buffer.selection.start,s.buffer.selection.end]}));
                    s.stop_pointer();cx.notify();
                }});
            }
        });
        let focus = self.0.read(cx).focus.clone();
        w.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        if crate::TRACE.get().is_some() && focus.is_focused(w) && self.0.read(cx).buffer.marked.is_some() {
            let caret=state.cursor.bounds;
            crate::record(serde_json::json!({"event":"ime_painted_caret_chain","timestamp_micros":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros() as u64,"scale":w.scale_factor(),"element_dip":[f32::from(bounds.left()),f32::from(bounds.top()),f32::from(bounds.size.width),f32::from(bounds.size.height)],"caret_dip":[f32::from(caret.left()),f32::from(caret.top()),f32::from(caret.size.width),f32::from(caret.size.height)],"scroll_dip":f32::from(state.scroll)}));
        }
        // Horizontal text scrolling must clip to the text area, including its
        // padding, rather than painting into adjacent search controls.
        w.with_content_mask(Some(ContentMask { bounds }), |w| {
            if let Some(s) = state.selection.take() {
                w.paint_quad(s);
            }
            state.line.paint(
                point(bounds.left() - state.scroll, bounds.top() + state.text_y_offset),
                bounds.size.height, w, cx,
            ).ok();
            if w.is_window_active() && focus.is_focused(w) && self.0.read(cx).caret.visible && self.0.read(cx).buffer.selection.is_empty() {
                w.paint_quad(state.cursor.clone());
            }
        });
        self.0.update(cx, |i, _| {
            i.bounds = Some(bounds);
            i.line = Some(state.line.clone());
            i.scroll = state.scroll;
        });
    }
}

#[cfg(test)]mod inline_name_inset_tests{#[test]fn inset_clears_focus_border_and_leading_glyph(){assert!(super::INLINE_NAME_INSET>=6.);}}
