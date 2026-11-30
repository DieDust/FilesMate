//! Installed font families and validated typography sizes use the existing preference store.
use crate::{Browser, record, semantic, ui_catalog::Glyph, ui_style};
use gpui::{prelude::*, *};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontField { Family, NameSize, DetailsSize }
impl FontField {
    pub(crate) fn id(self) -> u64 { match self { Self::Family=>530, Self::NameSize=>531, Self::DetailsSize=>532 } }
    fn label(self) -> &'static str { match self { Self::Family=>fm_settings::localization::tr("字体"), Self::NameSize=>fm_settings::localization::tr("文件/文件夹名称字号"), Self::DetailsSize=>fm_settings::localization::tr("次要信息字号") } }
}
pub struct FontPickerState {
    pub open: Option<FontField>,
    // Opening owns the entry animation; unrelated accessibility/directory
    // publications must not restart a popup that is already visible.
    animation: ui_style::PopupAnimation,
    families: Vec<String>,
    anchor: Option<fm_platform_windows::accessibility::Rect>,
    active: usize,
    just_opened: bool,
    scroll: UniformListScrollHandle,
    prefix: String,
    typed_at: Instant,
}
impl Default for FontPickerState {
    fn default() -> Self { Self { open:None, animation:ui_style::PopupAnimation::default(), families:Vec::new(), anchor:None, active:0, just_opened:false,
        scroll:UniformListScrollHandle::new(), prefix:String::new(), typed_at:Instant::now() } }
}
impl Browser {
    fn font_values(&self, kind: FontField) -> Vec<String> {
        match kind {
            FontField::Family=>self.font_picker.families.clone(),
            FontField::NameSize=>(10..=24).map(|n|n.to_string()).collect(),
            FontField::DetailsSize=>(10..=20).map(|n|n.to_string()).collect(),
        }
    }
    fn font_value(&self, kind: FontField, cx: &App) -> String {
        let p=&self.preferences.read(cx).prefs;
        match kind { FontField::Family=>p.font.clone(), FontField::NameSize=>p.name_size.to_string(), FontField::DetailsSize=>p.details_size.to_string() }
    }
    pub(crate) fn close_font_picker(&mut self, cx: &mut Context<Self>) {
        if self.font_picker.open.take().is_some() { self.accessibility_epoch+=1; cx.notify(); }
    }
    fn open_font_picker(&mut self, kind: FontField, cx: &mut Context<Self>) {
        if let Some(page) = self.active_settings_presentation() { page.update(cx, |ui, _| ui.dismiss_picker(false)); }

        if self.font_picker.families.is_empty() {
            self.font_picker.families=cx.text_system().all_font_names().into_iter()
                .filter(|s|!s.starts_with('.')&&!s.starts_with('@')).collect();
            self.font_picker.families.sort_by_key(|s|s.to_lowercase());
            self.font_picker.families.dedup();
        }
        // Capture the painted selector before Browser replaces its semantic frame for layout.
        self.font_picker.anchor=self.accessibility_frame.as_ref().and_then(|f|f.borrow().nodes.get(&fm_platform_windows::accessibility::NodeId(kind.id())).and_then(|(n,_)|n.bounds()));
        let current=self.font_value(kind,cx);let values=self.font_values(kind);
        self.font_picker.active=values.iter().position(|s|s.eq_ignore_ascii_case(&current)).unwrap_or(0);
        self.font_picker.animation.begin();
        self.font_picker.open=Some(kind);self.font_picker.just_opened=true;self.font_picker.prefix.clear();
        self.font_picker.scroll.scroll_to_item(self.font_picker.active,ScrollStrategy::Top);
        self.accessibility_epoch+=1;
        record(serde_json::json!({"event":"font_picker_open","kind":format!("{kind:?}"),"count":values.len(),"current":current}));
        cx.notify();
    }
    fn choose_font_value(&mut self, kind: FontField, value: String, cx: &mut Context<Self>) {
        if self.font_picker.open!=Some(kind)||!self.font_values(kind).contains(&value) { return; }
        let input=match kind { FontField::Family=>self.pref_font.clone(),FontField::NameSize=>self.pref_name_size.clone(),FontField::DetailsSize=>self.pref_details_size.clone() };
        input.update(cx,|i,cx|{i.buffer.text=value.clone();i.buffer.marked=None;i.buffer.selection=i.buffer.text.len()..i.buffer.text.len();i.buffer.anchor=i.buffer.text.len();cx.notify();});
        self.close_font_picker(cx);self.apply_font_settings(cx);
        record(serde_json::json!({"event":"font_picker_selected","kind":format!("{kind:?}"),"value":value}));
    }
    pub(crate) fn font_picker_key(&mut self, key: &str, held: bool, cx: &mut Context<Self>) -> bool {
        let Some(kind)=self.font_picker.open else {return false;};
        if held && matches!(key,"enter"|"space") { return true; }
        let values=self.font_values(kind);
        if values.is_empty(){return false;}
        match key {
            "escape"=>{self.close_font_picker(cx);return true;},
            "tab"=>{self.close_font_picker(cx);return false;},
            "enter"|"space"=>{self.choose_font_value(kind,values[self.font_picker.active].clone(),cx);return true;},
            "up"=>self.font_picker.active=self.font_picker.active.saturating_sub(1),
            "down"=>self.font_picker.active=(self.font_picker.active+1).min(values.len()-1),
            "home"=>self.font_picker.active=0,
            "end"=>self.font_picker.active=values.len()-1,
            "pageup"=>self.font_picker.active=self.font_picker.active.saturating_sub(8),
            "pagedown"=>self.font_picker.active=(self.font_picker.active+8).min(values.len()-1),
            _ if key.chars().count()==1=>{
                if self.font_picker.typed_at.elapsed()>Duration::from_secs(1) {self.font_picker.prefix.clear();}
                self.font_picker.typed_at=Instant::now();self.font_picker.prefix.push_str(&key.to_lowercase());
                let prefix=self.font_picker.prefix.clone();
                if let Some(index)=values.iter().position(|s|s.to_lowercase().starts_with(&prefix)){self.font_picker.active=index;}
                else {self.font_picker.prefix=key.to_lowercase();if let Some(index)=values.iter().position(|s|s.to_lowercase().starts_with(&self.font_picker.prefix)){self.font_picker.active=index;}}
            },
            _=>return false,
        }
        self.font_picker.scroll.scroll_to_item(self.font_picker.active,ScrollStrategy::Top);cx.notify();true
    }
    pub(crate) fn font_selector_control(&self, kind: FontField, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t=self.theme.read(cx).clone();let m=ui_style::Metrics::new(&t);let value=self.font_value(kind,cx);let design=self.settings_design(cx);
        let focus=self.semantic_focus(kind.id(),cx);let expanded=self.font_picker.open==Some(kind);let hover_fill=ui_style::role_surface(&t,ui_style::SurfaceRole::ControlHover);
        let control=semantic::element(div().id(("font-picker",kind.id())).w_full().min_w_0().h(px(design.control_height))
            .px(px(design.card_gap)).flex().items_center().gap(px(design.card_gap / 2.)).border_1().border_color(rgb(ui_style::ink(&t,ui_style::SurfaceRole::SettingsControlBorder)))
            .rounded(px(m.address_radius)).bg(ui_style::role_surface(&t,ui_style::SurfaceRole::SettingsControl)).cursor_pointer().track_focus(&focus).tab_stop(true)
            .hover(move|d|d.bg(hover_fill))
            .child(self.settings_picker_value(value.clone(),crate::ui_elided_label::Elide::Middle,cx))
            .child(self.settings_picker_indicator(cx))
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if e.is_keyboard(){cx.stop_propagation();return;}if s.font_picker.open==Some(kind){s.close_font_picker(cx);}else{s.open_font_picker(kind,cx);}}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{if s.font_picker.open.is_none()&&!e.is_held&&matches!(e.keystroke.key.as_str(),"enter"|"space"|"down"){s.open_font_picker(kind,cx);cx.stop_propagation();}})),
            kind.id(),1,fm_platform_windows::accessibility::Role::ComboBox,kind.label(),Some(semantic::Route::Button{key:"settings-font-picker",run:std::rc::Rc::new(move|s,cx|{if s.font_picker.open==Some(kind){s.close_font_picker(cx);}else{s.open_font_picker(kind,cx);}})}),Some(focus),frame)
            .value(value).expanded(expanded);
        control.into_any_element()
    }
    pub(crate) fn font_selector(&self, kind: FontField, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let control=self.font_selector_control(kind,frame,cx);
        div().w_full().min_w_0().flex().flex_col().gap(px(8.)).child(kind.label()).child(control).into_any_element()
    }
    pub(crate) fn render_font_picker(&mut self, w: &mut Window, frame:&semantic::Frame, cx:&mut Context<Self>)->Option<AnyElement>{
        let kind=self.font_picker.open?;
        if self.settings_category(cx)!=0 {self.font_picker.open=None;return None;}
        let focus=self.semantic_focus(kind.id(),cx);
        if self.font_picker.just_opened { self.font_picker.just_opened=false; w.focus(&focus); }
        else if !focus.is_focused(w) { self.close_font_picker(cx); return None; }
        let bounds=self.font_picker.anchor?;
        let scale=w.scale_factor() as f64;let anchor=point(px((bounds.x0/scale) as f32),px((bounds.y1/scale) as f32));
        let width=((bounds.x1-bounds.x0)/scale) as f32;
        let t=self.theme.read(cx).clone();let m=ui_style::Metrics::new(&t);let values=self.font_values(kind);
        let current=self.font_value(kind,cx);let active=self.font_picker.active;let entity=cx.entity().downgrade();let ui=self.settings_design(cx);let row_height=ui.control_height;
        let h=(values.len() as f32*row_height).min(320.).min((f32::from(w.viewport_size().height)-m.gap*4.).max(row_height));
        let row_frame=frame.clone();let row_theme=t.clone();
        let padding = 4.;
        let option_radius = ui_style::inset_radius(m.card_radius, padding + 1.);
        let list=uniform_list("font-picker-options",values.len(),move|range,_,cx|{
            let Some(host)=entity.upgrade() else {return Vec::new();};
            host.update(cx,|_s,cx|range.map(|i|{
                let t=&row_theme;let frame=&row_frame;
                let value=values[i].clone();let chosen=value==current;let pick=value.clone();let native_pick=value.clone();
                semantic::element(ui_style::choice_card(t, ui_style::ChoiceCardState { selected:chosen, enabled:true })
                    .id(("font-choice",i)).rounded(px(option_radius)).h(px(row_height)).w_full().min_w_0().px(px(m.gap)).flex().items_center()
                    // The keyboard target has a border; checked remains the committed value.
                    .when(i==active && !chosen,|d|d.border_color(rgb(t.accent)))
                    .child(_s.settings_picker_value(value.clone(),crate::ui_elided_label::Elide::Tail,cx))
                    .on_click(cx.listener(move|s,_,_,cx|{s.choose_font_value(kind,pick.clone(),cx);cx.stop_propagation();})),
                    56001+i as u64,56000,fm_platform_windows::accessibility::Role::RadioButton,value,
                    Some(semantic::Route::Button{key:"settings-font-choice",run:std::rc::Rc::new(move|s,cx|s.choose_font_value(kind,native_pick.clone(),cx))}),None,frame).checked(chosen).into_any_element()
            }).collect::<Vec<_>>())
        }).h(px(h)).w_full().track_scroll(self.font_picker.scroll.clone());
        let surface=div().id("font-picker-surface").w(px(width.max(if kind==FontField::Family {120.} else {76.}).min(f32::from(w.viewport_size().width)-m.gap*2.)))
            .p(px(padding)).rounded(px(m.card_radius)).border_1().border_color(rgb(t.border)).bg(ui_style::surface(&t,t.panel))
            .text_color(rgb(t.text)).font(ui_style::font(&t)).occlude().child(list)
            .on_mouse_down_out(cx.listener(move|s,e:&MouseDownEvent,_,cx|{
                let header=Bounds::new(point(px((bounds.x0/scale) as f32),px((bounds.y0/scale) as f32)),size(px(width),px(((bounds.y1-bounds.y0)/scale) as f32)));
                if !header.contains(&e.position) { s.close_font_picker(cx); }
            }));
        Some(anchored().anchor(Corner::TopLeft).position(anchor).snap_to_window_with_margin(px(m.gap))
            .child(semantic::element(ui_style::appear(self.font_picker.animation.id("font-picker-appear"),surface,&t),56000,1,fm_platform_windows::accessibility::Role::ListBox,fm_settings::localization::tr("字体与字号选项"),None,None,frame)).into_any_element())
    }
}
