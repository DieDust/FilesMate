use super::*;
use fm_settings::search_preferences::GlobalSearchMode as Mode;
use crate::body_content::Hit;
use std::{cell::Cell,path::PathBuf};
use crate::ui_catalog::Glyph;

const SEARCH_MODES: [(&str, Mode); 3] = [
    ("mode-file", Mode::Files),
    ("mode-content", Mode::Text),
    ("mode-both", Mode::Both),
];

fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Files => fm_settings::localization::tr("文件"),
        Mode::Text => fm_settings::localization::tr("正文"),
        Mode::Both => fm_settings::localization::tr("文件和正文"),
    }
}

#[derive(Clone, Copy)]
enum ModeIcon {
    Content(Mode),
    Action(Glyph),
}

impl ModeIcon {
    fn render(self, theme: &ThemeSnapshot, selected: bool) -> AnyElement {
        let icon = match self {
            Self::Content(mode) => crate::chrome_ui::Icon::SearchContent(mode),
            Self::Action(glyph) => crate::chrome_ui::Icon::Shared(glyph),
        };
        let ink = if selected { theme.accent } else { theme.text };
        icon.render(theme, ui_style::Typography::ICON, ink).into_any_element()
    }
}

pub(crate) struct Extra {
    pub hit:Hit,
    pub open:crate::semantic::Command,
    pub reveal:crate::semantic::Command,
    pub copy:crate::semantic::Command,
    pub open_with:crate::semantic::Command,
    pub properties:crate::semantic::Command,
    pub narrow:Option<QuickFolder>,
}
#[derive(Default)]
pub(crate) struct Projection {
    pub mode:Mode,
    pub root:Option<PathBuf>,
    pub notice:String,
    pub completed:bool,
    pub additional:Vec<Extra>,
    pub body_matches:usize,
    pub line_limit:usize,
}
#[derive(Default)]
pub(crate) struct Menu {
    pub open:bool,
    pub bounds:Rc<Cell<Option<Bounds<Pixels>>>>,
    entry:ui_style::PopupAnimation,
}
pub(super) fn result_columns(
    style: compact::Style,
    icon: Option<AnyElement>,
    name: Div,
    location: AnyElement,
    excerpt: Option<AnyElement>,
    actions: Div,
) -> Div {
    let header = px((style.row - 2.).max(style.glyph_slot));
    let icon_well = div().w(px(style.glyph_slot)).h(header).flex_none().flex().items_center()
        .justify_center().children(icon);
    div().w_full().h_full().min_w_0().flex().items_center().gap(px(style.gap))
        .child(icon_well)
        .child(div().flex_1().min_w_0().flex().flex_col()
            .child(div().h(header).min_w_0().flex_none().flex().flex_col().justify_center()
                .gap(px((style.gap / 4.).min(2.))).child(name).child(location))
            .children(excerpt))
        .child(actions)
}
pub(super) fn excerpt_height(t:&ThemeSnapshot,n:usize)->f32 {
    if n==0 {return 0.;}
    let size=ui_style::Metrics::new(t).quick_details_size;
    4. + (size * 1.35).ceil() * n as f32
}
pub(super) fn excerpt(hit:&Hit,t:&ThemeSnapshot,limit:usize)->Option<(AnyElement,usize)> {
    let n=hit.visible_line_count(limit);
    if n==0{return None;}
    let rest=hit.remaining_lines(n);
    let font_size=ui_style::Metrics::new(t).quick_details_size;
    let line_height=(font_size*1.35).ceil();
    let card=crate::ui_elided_label::excerpt_card(t).w_full().mt(px(2.)).flex().flex_col()
        .text_size(px(font_size)).line_height(px(line_height)).text_color(rgb(t.muted))
        .children(hit.display_lines(limit).enumerate().map(|(i,(text,ranges))|{
            let label=crate::ui_elided_label::label(text.to_owned(),font_size,crate::ui_elided_label::Elide::Tail)
                .with_search_matches(ranges.to_vec(),rgb(t.accent).into()).with_inherited_line_height();
            let text_cell=div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap()
                .child(label);
            div().w_full().h(px(line_height)).min_w_0().flex().items_center().gap(px(t.gap))
                .child(text_cell).when(i+1==n && rest>0,|d|d.child(div().flex_none().child(fm_settings::localization::format("另有 {rest} 行命中", &[("rest", rest.to_string())]))))
        }));
    Some((card.into_any_element(),n))
}
impl SearchPanel {
    fn focusable_mode_button(&mut self,id:&'static str,text:Option<&'static str>,icons:Option<(ModeIcon, bool)>,check:bool,run:Rc<dyn Fn(&mut Self,&mut Context<Self>)>,
        w:&mut Window,cx:&mut Context<Self>)->Stateful<Div>{
        let focus=self.focus_handle(id,false,w,cx);let kf=focus.clone();let click=run.clone();
        let t=self.theme.read(cx).clone();
        let selected_option = check && matches!(icons, Some((ModeIcon::Content(_), false)));
        let semantic_focus = self.frame.is_some() && matches!(icons, Some((ModeIcon::Content(_), _)));
        div().id(id).min_w_0().flex().items_center().gap(px(7.)).px(px(8.)).py(px(3.))
            .rounded(px(crate::ui_style::CornerRadii::new(&t).row)).cursor_pointer().track_focus(&focus).tab_stop(true)
            .when(check,|d|d.bg(ui_style::surface(&t,t.selected))).hover(|s|s.bg(rgb(quick_hover_ink(&t))))
            .active(|s|s.bg(rgb(quick_pressed_ink(&t))))
            .border_1().border_color(transparent_black())
            .when(!semantic_focus, |d| d.focus(|s|s.border_color(rgb(t.accent))))
            .when_some(icons,|d,(icon,_)| d.child(icon.render(&t, check)))
            .children(text.map(|label| div().min_w_0().truncate().child(fm_settings::localization::tr(label))))
            .when(icons.is_some_and(|(_,down)|down), |d| d.child(ui_style::glyph(Glyph::ChevronDown,10.,t.muted)))
            .when(selected_option, |d| d.child(div().flex_1().min_w_0())
                .child(ui_style::glyph(Glyph::Check,13.,t.accent).flex_none()))
            .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{if !e.is_keyboard(){w.focus(&focus);click(s,cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if kf.is_focused(w)&& !e.keystroke.modifiers.modified()&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
                    if !e.is_held{run(s,cx);}cx.stop_propagation();
                }
            }))
    }
    pub(crate) fn toggle_content_menu(&mut self,cx:&mut Context<Self>){
        self.cancel_quick_path();
        self.close_popup(false,cx);
        self.content_menu.open=!self.content_menu.open;
        if self.content_menu.open {
            self.content_menu.entry.begin();
            self.pending_focus = SEARCH_MODES.iter()
                .find(|(_, mode)| *mode == self.content_projection.mode)
                .map(|(id, _)| (*id).into());
        }
        cx.notify();
    }
    pub(crate) fn choose_content_mode(&mut self,mode:Mode,cx:&mut Context<Self>){
        if !self.content_menu.open{return;}
        self.content_menu.open=false;
        let host=self.host.clone();
        cx.defer(move|cx|{if let Some(host)=host{let _=host.update(cx,|h,cx|h.set_quick_content_mode(mode,cx));}});
        cx.notify();
    }
    pub(crate) fn move_mode_focus(&self,key:&str,w:&mut Window)->bool {
        if !self.content_menu.open{return false;}
        let mut keys: Vec<_> = SEARCH_MODES.iter().map(|(id, _)| *id).collect();
        if self.content_projection.mode!=Mode::Files {
            keys.push("mode-pick-folder");if self.content_projection.root.is_some(){keys.push("mode-revoke");}
        }
        let Some(current)=keys.iter().position(|key|self.controls.get(*key).is_some_and(|focus|focus.is_focused(w)))else{return false};
        let next=match key{"down"=>(current+1)%keys.len(),"up"=>(current+keys.len()-1)%keys.len(),
            "home"=>0,"end"=>keys.len()-1,_=>return false};
        if let Some(focus)=self.controls.get(keys[next]){w.focus(focus);true}else{false}
    }
    pub(super) fn mode_trigger(&mut self,w:&mut Window,cx:&mut Context<Self>)->AnyElement{
        let t=self.theme.read(cx).clone();
        let mode=self.content_projection.mode;
        let bounds=self.content_menu.bounds.clone();
        let open=self.content_menu.open;
        let caption = (f32::from(w.viewport_size().width) >= 560.
            && ui_style::Metrics::new(&t).quick_details_size <= 18.
            && self.quick_folder_chip.is_none()).then(|| mode_label(mode));
        let trigger=self.focusable_mode_button("quick-content-mode",caption,Some((ModeIcon::Content(mode),true)),open,
            Rc::new(|s,cx|s.toggle_content_menu(cx)),w,cx)
            .relative().flex_none().rounded(px(crate::ui_style::CornerRadii::new(&t).control))
            .child(canvas(move|b,_,_|bounds.set(Some(b)),|_,_,_,_|{}).absolute().size_full());
        if let Some(frame)=&self.frame {
            let weak=cx.weak_entity();
            return crate::semantic::element(trigger,54149,54100,
                fm_platform_windows::accessibility::Role::Button,
                fm_settings::localization::tr(mode.label()),
                Some(crate::semantic::Route::Button { key:"quick-content-mode", run:Rc::new(move|_,cx| {
                    let _=weak.update(cx,|s,cx|s.toggle_content_menu(cx));
                })}),
                self.controls.get("quick-content-mode").cloned(),frame).into_any_element();
        }
        trigger.into_any_element()
    }
    pub(super) fn quick_mode_menu_height(&self,t:&ThemeSnapshot)->f32 {
        if !self.content_menu.open {return 0.;}
        let extra=if self.content_projection.mode==Mode::Files{0}
            else{1+usize::from(self.content_projection.root.is_some())};
        let rows = (SEARCH_MODES.len() + extra) as f32;
        rows * mode_row_height(t) + 10. + (rows - 1.) * 2.
    }
    pub(super) fn mode_popup(&mut self,w:&mut Window,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let current=self.content_projection.mode;
        let mut labels: Vec<_> = SEARCH_MODES.iter().map(|(_, mode)| mode_label(*mode)).collect();
        if current!=Mode::Files {labels.push(fm_settings::localization::tr("仅搜索指定目录…"));if self.content_projection.root.is_some(){labels.push(fm_settings::localization::tr("恢复全局范围"));}}
        let width=labels.into_iter().map(|label|{
            let text:SharedString=fm_settings::localization::tr(label).into();
            let run=TextRun{len:text.len(),font:ui_style::font(&t),color:rgb(t.text).into(),background_color:None,underline:None,strikethrough:None};
            f32::from(w.text_system().shape_line(text,px(t.details_font_size),&[run],None).width)
        }).fold(0_f32,f32::max).ceil()+72.;
        let width=width.max(144.).min((f32::from(w.viewport_size().width)-14.).max(1.));
        let mut card=div().id("quick-content-mode-card").w(px(width)).p(px(4.)).flex().flex_col().gap(px(2.))
            .font(ui_style::font(&t)).text_size(px(t.details_font_size))
            .rounded(px(crate::ui_style::CornerRadii::new(&t).surface)).border_1().border_color(quick_hairline(&t))
            .bg(ui_style::floating_material(&t))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Popover)).occlude();
        let row_height=mode_row_height(&t);
        for (index, (id,mode)) in SEARCH_MODES.into_iter().enumerate(){
            let button=self.focusable_mode_button(id,Some(mode_label(mode)),Some((ModeIcon::Content(mode),false)),mode==current,
                Rc::new(move|s,cx|s.choose_content_mode(mode,cx)),w,cx).h(px(row_height)).flex_none();
            let button = if let Some(frame) = &self.frame {
                let weak = cx.weak_entity();
                crate::semantic::element(button, 54810 + index as u64, 54100,
                    fm_platform_windows::accessibility::Role::RadioButton,
                    fm_settings::localization::tr(mode_label(mode)),
                    Some(crate::semantic::Route::Button { key: id, run: Rc::new(move |_, cx| {
                        let _ = weak.update(cx, |panel, cx| panel.choose_content_mode(mode, cx));
                    }) }), self.controls.get(id).cloned(), frame).checked(mode == current).into_any_element()
            } else { button.into_any_element() };
            card=card.child(button);
        }
        if current!=Mode::Files {
            card=card.child(self.focusable_mode_button("mode-pick-folder",Some(fm_settings::localization::tr("仅搜索指定目录…")),Some((ModeIcon::Action(Glyph::Folder),false)),false,Rc::new(|s,cx|{
                s.content_menu.open=false;let host=s.host.clone();
                cx.defer(move|cx|{if let Some(host)=host{let _=host.update(cx,|h,cx|h.pick_quick_content_root(cx));}});cx.notify();
            }),w,cx).h(px(row_height)).flex_none());
            if self.content_projection.root.is_some() {
                card=card.child(self.focusable_mode_button("mode-revoke",Some(fm_settings::localization::tr("恢复全局范围")),Some((ModeIcon::Action(Glyph::Globe),false)),false,Rc::new(|s,cx|{
                    s.content_menu.open=false;let host=s.host.clone();
                    cx.defer(move|cx|{if let Some(host)=host{let _=host.update(cx,|h,cx|h.clear_quick_content_root(cx));}});cx.notify();
                }),w,cx).h(px(row_height)).flex_none());
            }
        }
        let bounds=self.content_menu.bounds.clone();
        let origin=bounds.get().map(|b| point(b.right()-px(width),b.bottom()+px(4.)))
            .unwrap_or(point(px(8.),px(40.)));
        let room=(f32::from(w.viewport_size().height-origin.y)-6.).max(row_height+12.);
        let card=card.max_h(px(room)).overflow_y_scroll().on_mouse_down_out(cx.listener(move|s,e:&MouseDownEvent,_,cx|{
            if bounds.get().is_some_and(|b|b.contains(&e.position)){return;}s.content_menu.open=false;cx.notify();
        })).on_key_down(cx.listener(|s,e:&KeyDownEvent,w,cx|{
            if e.keystroke.modifiers.modified(){return;}
            if s.move_mode_focus(&e.keystroke.key,w){cx.stop_propagation();return;}
            if e.keystroke.key=="escape"{s.content_menu.open=false;s.pending_focus=Some("quick-content-mode".into());cx.stop_propagation();cx.notify();}
        }));
        deferred(anchored().position_mode(AnchoredPositionMode::Window).position(origin)
            .snap_to_window_with_margin(px(5.)).child(ui_style::appear_menu(
                self.content_menu.entry.id("quick-mode-menu"), card, &t, false)))
            .with_priority(102).into_any_element()
    }
    pub(super) fn body_rows(&mut self, start_slot: usize, list_width: f32, m:Metrics,w:&mut Window,cx:&mut Context<Self>)->Vec<AnyElement>{
        let t=self.theme.read(cx).clone();let mut ui=vec![];
        let style=result_style(&t,m.viewport_width).0;
        let roles=ui_style::Metrics::new(&t);
        for i in 0..self.content_projection.additional.len(){
            let row=&self.content_projection.additional[i];
            let hit=row.hit.clone();let open=row.open.clone();let reveal=row.reveal.clone();let copy=row.copy.clone();
            let open_with = row.open_with.clone();
            let properties = row.properties.clone();
            let narrow = row.narrow.clone();
            let focus=self.focus_handle(&format!("quick-body-{i}"),false,w,cx);let kf=focus.clone();
            let kb=open.clone();let mouse_focus=focus.clone();
            let key=format!("body:{}-{}",hit.file.id.volume,hit.file.id.object);
            let context_key = key.clone();
            let clicked_key = key.clone();
            let hint = self.register_quick_result(quick_interaction::ResultRow {
                focus: format!("quick-body-{i}"), key: key.clone(), item: quick_interaction::Item::File(hit.entry.clone()), slot: start_slot + i,
                open: Some(open.clone()), reveal: Some(reveal.clone()), copy: Some(copy.clone()),
                open_with: Some(open_with), properties: Some(properties), narrow,
                select: None, context: None, excerpt: Some(hit.display_lines(8).map(|(text, _)| text)
                    .collect::<Vec<_>>().join("\n")),
            });
            let active = self.quick_visual_selected(&key);
            let filename=hit.entry.name.clone();
            let kind = crate::columns::type_badge(&hit.entry);
            let (actions, _) = self.quick_row_trailing(&key, &format!("quick-body-{i}"), &format!("body-{i}"),
                (&filename, hit.entry.is_dir, &kind), hint, active, (Some(reveal), Some(copy)), list_width, m, w, cx);
            let icon=crate::ui_icons::file_icon(&filename,hit.entry.is_dir,roles.quick_icon_size).into_any_element();
            let parent=hit.file.path.parent().map(|p|p.display().to_string()).unwrap_or_default();
            let rendered=excerpt(&hit,&t,self.content_projection.line_limit);
            let lines=rendered.as_ref().map_or(0,|(_,n)|*n);
            let name=div().min_w_0().overflow_hidden().whitespace_nowrap()
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .text_size(px(roles.quick_name_size)).line_height(px((roles.quick_name_size*1.25).ceil()))
                .child(crate::ui_elided_label::label(filename.clone(),roles.quick_name_size,crate::ui_elided_label::Elide::Middle)
                    .with_inherited_line_height());
            let row_height=style.row+excerpt_height(&t,lines);
            let location_cell=self.result_location(&format!("quick-body-path-{i}"),parent,active,m,cx);
            let columns=result_columns(style,Some(icon),name,location_cell,rendered.map(|(card,_)|card),actions);
            let hovered=self.hovered_result.as_deref()==Some(&key);
            let row=div().id(("quick-body-row",i)).min_w_0().h(px(row_height)).relative()
                .flex_none().flex().flex_col().px(px(style.row_padding()))
                .rounded(px(roles.row_radius))
                .border_1().border_color(transparent_black())
                .when(hovered && !active, |d| d.bg(rgb(quick_hover_ink(&t))))
                .when(active, |d| d.bg(rgb(quick_selected_ink(&t))))
                .track_focus(&focus).tab_stop(true).focus(|s|s.border_color(rgb(t.accent))).child(columns)
                .when(active, |d| d.child(quick_selection_mark(&t, row_height)))
                .child(self.focus_measure(&format!("quick-body-{i}"),&self.quick_scroll,cx));
            ui.push(self.track_result_hover(row,key,cx)
                .on_mouse_down(MouseButton::Right, cx.listener(move |s, _: &MouseDownEvent, w, cx| {
                    s.quick_side_for(&context_key, quick_interaction::SideMode::Actions, w, cx);
                    cx.stop_propagation();
                }))
                .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{if !e.is_keyboard(){w.focus(&mouse_focus);
                    if e.click_count()>=2{s.dispatch(Action::Host(Some(open.clone())),cx);}
                    else {s.quick_follow_clicked(&clicked_key, w, cx);}}}))
                .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                    if !kf.is_focused(w)||e.keystroke.modifiers.modified(){return;}
                    let key=e.keystroke.key.as_str();
                    if key=="enter" {if !e.is_held{s.dispatch(Action::Host(Some(kb.clone())),cx);}cx.stop_propagation();}
                    // The parent resolves Up/Down in the displayed mixed order.
                })).into_any_element());
        }
        ui
    }
}

fn mode_row_height(t:&ThemeSnapshot)->f32 { (t.details_font_size*1.3+10.).ceil().max(30.) }
