//! Workbook footer. A sheet's workbook identity, never its label, selects content.
use super::*;
use fm_application::preview_model::markdown::Document;
use std::{collections::BTreeMap, sync::{Arc, Weak}};

pub(super) const BASE:u64=1<<38;
pub(super) const PREVIOUS:u64=BASE-2;
pub(super) const NEXT:u64=BASE-1;
pub(super) const LAST:u64=BASE+u32::MAX as u64;
#[derive(Default)]
pub(super) struct Bar {
    doc:Weak<Document>,
    pub(super) focus:BTreeMap<u32,FocusHandle>,
    scroll:ScrollHandle,
    selected:Option<u32>,
    pub(super) arrows:BTreeMap<u64,FocusHandle>,
    press:std::rc::Rc<std::cell::Cell<Option<TabPress>>>,
    metrics:std::rc::Rc<std::cell::Cell<Option<(Pixels,Pixels)>>>,
}
#[derive(Clone, Copy)]
struct TabPress {
    id: u32,
    origin: Point<Pixels>,
    offset: Pixels,
    panning: bool,
}

impl Bar {
    fn same_document(&self, document: Option<&Arc<Document>>) -> bool {
        self.doc.upgrade().zip(document).is_some_and(|(old, now)| Arc::ptr_eq(&old, now))
    }

    fn begin(&self, id: u32, at: Point<Pixels>) {
        self.press.set(Some(TabPress {id, origin: at, offset: self.scroll.offset().x, panning: false}));
    }

    fn motion(&self, at: Point<Pixels>, left_down: bool) -> bool {
        let Some(mut press) = self.press.get() else { return false };
        if !left_down { self.press.set(None); return false }
        let dx = f32::from(at.x - press.origin.x);
        let dy = f32::from(at.y - press.origin.y);
        if !press.panning && dx.abs().max(dy.abs()) < 4. { return false }
        press.panning = true;
        self.press.set(Some(press));
        let max = f32::from(self.scroll.max_offset().width);
        let x = (f32::from(press.offset) + dx).clamp(-max, 0.);
        self.scroll.set_offset(point(px(x), self.scroll.offset().y));
        true
    }

    fn finish(&self, at: Point<Pixels>, sheets: &[(u32, String, bool)]) -> Option<u32> {
        let press = self.press.take()?;
        // Up can arrive at a distant position even if Windows coalesced the move.
        let distance=f32::from(at.x-press.origin.x).abs().max(f32::from(at.y-press.origin.y).abs());
        if press.panning || distance>=4. || !self.scroll.bounds().contains(&at) {return None}
        let index=sheets.iter().position(|s|s.0==press.id)?;
        let mut bound=self.scroll.bounds_for_item(index)?;
        bound.origin.x+=self.scroll.offset().x;
        bound.contains(&at).then_some(press.id)
    }

    fn pan_page(&self, forward: bool) -> bool {
        let viewport=f32::from(self.scroll.bounds().size.width);
        let x=f32::from(self.scroll.offset().x);
        let maximum=f32::from(self.scroll.max_offset().width);
        let next=(x+if forward {-viewport*0.75} else {viewport*0.75}).clamp(-maximum,0.);
        if (next-x).abs()<0.25 {return false}
        self.press.set(None);
        self.scroll.set_offset(point(px(next),self.scroll.offset().y));
        true
    }
}

impl PreviewWindow {
    pub(super) fn sheet_pan(&mut self,forward:bool,cx:&mut Context<Self>)->bool {
        if !self.workbook_ready() || !self.workbook_tabs.same_document(self.document.as_ref()){return false}
        if self.workbook_tabs.pan_page(forward){cx.notify();true}else{false}
    }

    fn sheet_finish(&mut self,at:Point<Pixels>,w:&mut Window,cx:&mut Context<Self>){
        if !self.workbook_tabs.same_document(self.document.as_ref()){self.workbook_tabs.press.set(None);return}
        if let Some(id)=self.workbook_tabs.finish(at,&self.office_pages.sheets()){
            if self.switch_sheet(id,cx) && let Some(focus)=self.workbook_tabs.focus.get(&id){w.focus(focus);}
        }
    }

    fn pan_arrow(&mut self,forward:bool,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->semantic::Semantic {
        let node=if forward {NEXT}else{PREVIOUS};
        let label=if forward {fm_settings::localization::tr("向后滚动工作表标签")}else{fm_settings::localization::tr("向前滚动工作表标签")};
        let focus=self.workbook_tabs.arrows.entry(node).or_insert_with(||cx.focus_handle()).clone();
        let offset=-f32::from(self.workbook_tabs.scroll.offset().x);
        let maximum=f32::from(self.workbook_tabs.scroll.max_offset().width);
        let enabled=if forward {offset < maximum-0.25}else{offset > 0.25};
        let hover=t.clone();let hint=t.clone();
        let button=div().id(("sheet-tabs-pan",forward as usize)).size(px(32.)).flex_none().flex().items_center().justify_center()
            .track_focus(&focus).tab_stop(enabled).rounded(px(crate::ui_style::CornerRadii::new(t).control)).text_color(rgb(if enabled{t.text}else{t.muted}))
            .child(crate::ui_style::glyph_inherited(if forward { crate::ui_catalog::Glyph::NextFile } else { crate::ui_catalog::Glyph::PreviousFile }, 16.)).tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:label.to_owned(),theme:hint.clone()}).into())
            .when(enabled,|v|v.cursor_pointer().hover(move|v|v.bg(crate::ui_style::command_hover_surface(&hover,false)))
                .on_click(cx.listener(move|s,_:&ClickEvent,_,cx|{s.sheet_pan(forward,cx);cx.stop_propagation();})));
        semantic::element(button,node,BASE,fm_platform_windows::accessibility::Role::Button,label.to_owned(),Some(semantic::Route::Preview),Some(focus),frame).disabled(!enabled)
    }
    pub(super) fn workbook_ready(&self)->bool {
        self.mode==PaneMode::Preview && !self.loading && self.available && self.file.path.extension()
            .is_some_and(|v|v.eq_ignore_ascii_case("xlsx")) && self.office_pages.worksheet().is_some()
    }
    pub(super) fn switch_sheet(&mut self,id:u32,cx:&mut Context<Self>)->bool {
        if !self.workbook_ready() || !self.workbook_tabs.doc.upgrade().zip(self.document.as_ref()).is_some_and(|(previous,current)|Arc::ptr_eq(&previous,current)) {return false}
        if self.office_pages.select_sheet(id){cx.notify();true}else{false}
    }
    pub(super) fn sheet_key(&mut self,k:&Keystroke,w:&mut Window,cx:&mut Context<Self>)->bool {
        if !self.workbook_ready() || self.office_find || self.office.as_ref().is_some_and(|view|
            crate::office_native::NativeOffice::showing(view, cx)) {
            return false;
        }
        let tabs=self.office_pages.sheets();
        let Some(index)=tabs.iter().position(|(_,_,active)|*active) else{return false};
        if !k.modifiers.modified() && matches!(k.key.as_str(), "enter" | "space") {
            if let Some((&node,_))=self.workbook_tabs.arrows.iter().find(|(_,focus)|focus.is_focused(w)) {
                self.sheet_pan(node==NEXT,cx);
                return true
            }
        }
        let in_bar=self.workbook_tabs.focus.values().any(|f|f.is_focused(w));
        let ctrl=k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift && !k.modifiers.platform && !k.modifiers.function;
        let i=match (k.key.as_str(),ctrl,in_bar && !k.modifiers.modified()) {
            ("pageup",true,_)|("left",false,true)=>index.saturating_sub(1),
            ("pagedown",true,_)|("right",false,true)=>(index+1).min(tabs.len()-1),
            ("home",false,true)=>0, ("end",false,true)=>tabs.len()-1,
            _=>return false,
        };
        let id=tabs[i].0;
        self.switch_sheet(id,cx);
        if in_bar && let Some(f)=self.workbook_tabs.focus.get(&id){w.focus(f);}
        true
    }
    pub(super) fn workbook_footer(&mut self,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<semantic::Semantic>{
        if !self.workbook_ready(){self.workbook_tabs=Bar::default();return None}
        let doc=self.document.as_ref()?;
        if !self.workbook_tabs.doc.upgrade().is_some_and(|prior|Arc::ptr_eq(&prior,doc)){
            self.workbook_tabs=Bar{doc:Arc::downgrade(doc),..Default::default()};
        }
        let tabs=self.office_pages.sheets();
        let active=tabs.iter().position(|(_,_,selected)|*selected)?;
        let id=tabs[active].0;
        if self.workbook_tabs.selected!=Some(id){
            self.workbook_tabs.scroll.scroll_to_item(active);
            self.workbook_tabs.selected=Some(id);
        }
        let surface = common_header::tool_group_color(t);
        let colors = markdown_view::colors::surface(t, surface);
        let active_ink = markdown_view::colors::readable(t.accent, t.selected, 4.5);
        let mut strip=div().id("office-sheet-strip").flex_1().min_w_0()
            .h(px(common_header::metrics(t).toolbar_height.max(32.))).flex().items_center().gap(px(4.)).p(px(1.))
            .overflow_x_scroll().track_scroll(&self.workbook_tabs.scroll);
        for (id,label,selected) in tabs {
            let focus=self.workbook_tabs.focus.entry(id).or_insert_with(||cx.focus_handle()).clone();
            let hover=t.clone();let tip=t.clone();let caption=label.clone();
            let bound=self.workbook_tabs.doc.clone();
            let row=div().id(("office-sheet-tab",id as usize)).track_focus(&focus).tab_stop(selected)
                .cursor_pointer().flex_shrink_0().h_full().flex().items_center()
                .min_w(px(56.)).max_w(px(196.)).px(px(t.gap)).rounded(px(crate::ui_style::CornerRadii::new(t).control)).border_1()
                .border_color(if selected { rgb(t.accent) } else { rgba(0) })
                .when(selected, |d| d.bg(rgb(t.selected)))
                .text_color(rgb(if selected { active_ink } else { colors.text }))
                .when(selected,|v|v.font_weight(FontWeight::SEMIBOLD))
                .hover(move|v|v.bg(crate::ui_style::command_hover_surface(&hover,selected)))
                .child(div().min_w_0().truncate().child(label.clone()))
                .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:caption.clone(),theme:tip.clone()}).into())
                .on_mouse_down(MouseButton::Left,cx.listener(move |s,e:&MouseDownEvent,_,cx|{
                    if bound.upgrade().zip(s.document.as_ref()).is_some_and(|(old,now)| Arc::ptr_eq(&old,now)){
                        s.workbook_tabs.begin(id,e.position);
                        cx.stop_propagation();
                    }
                }));
            let element=semantic::element(row,BASE+u64::from(id),BASE,
                fm_platform_windows::accessibility::Role::Tab,label,Some(semantic::Route::Preview),Some(focus),frame).selected(selected);
            strip=strip.child(element);
        }
        let left=self.pan_arrow(false,t,frame,cx);
        let right=self.pan_arrow(true,t,frame,cx);
        let press=self.workbook_tabs.press.clone();
        let observed=self.workbook_tabs.metrics.clone();
        let scroll=self.workbook_tabs.scroll.clone();
        let owner=cx.weak_entity();
        let capture=canvas(|_,_,_|(),move|_,_,window,cx|{
            // Measure after layout, including the first frame and subsequent resizes.
            let current=(scroll.max_offset().width, scroll.offset().x);
            if observed.replace(Some(current)) != Some(current) {
                let _=owner.update(cx,|_,cx|cx.notify());
            }
            let motion=owner.clone();let down=press.clone();
            window.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{
                if phase!=DispatchPhase::Capture || down.get().is_none(){return}
                let _=motion.update(cx,|s,cx|{
                    if s.workbook_tabs.motion(e.position,e.pressed_button==Some(MouseButton::Left)){cx.notify();cx.stop_propagation();}
                });
            });
            let up=owner.clone();let down=press.clone();
            window.on_mouse_event(move|e:&MouseUpEvent,phase,w,cx|{
                if phase!=DispatchPhase::Capture || down.get().is_none() || e.button!=MouseButton::Left{return}
                let _=up.update(cx,|s,cx|{s.sheet_finish(e.position,w,cx);cx.stop_propagation();});
            });
        }).absolute().size_full();
        let bar=common_header::tool_strip(t).relative().border_t_1()
            .child(common_header::tool_row(t)
                .child(left)
                .child(common_header::tool_group(t).flex_1().min_w_0().child(strip))
                .child(right))
            .child(capture);
        Some(semantic::element(bar,BASE,1,fm_platform_windows::accessibility::Role::TabList,
            fm_settings::localization::tr("工作表").to_owned(),None,None,frame))
    }
}
