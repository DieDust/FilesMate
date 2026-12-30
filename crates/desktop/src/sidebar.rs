//! One disclosure control for every main-window sidebar group.
use crate::*;
#[path="sidebar/presentation.rs"] pub(crate) mod presentation;
#[path="sidebar/motion.rs"] pub(crate) mod motion;
#[path="sidebar/feedback.rs"] pub(crate) mod feedback;
#[path="sidebar/splitter.rs"] pub(crate) mod splitter;
#[path="sidebar/drive_selection.rs"] pub(crate) mod drive_selection;
#[path="sidebar/capacity_text.rs"] pub(crate) mod capacity_text;
use crate::chrome_ui as chrome;
use fm_settings::sidebar::Group;
use std::{cell::RefCell,rc::Rc,collections::BTreeMap};

#[derive(Default)]
pub(crate) struct State {
    rendered_session: std::cell::Cell<Option<u64>>,
    bounds:Rc<RefCell<BTreeMap<Group,Bounds<Pixels>>>>,
    reorder:Option<Reorder>,
    feedback:RefCell<BTreeMap<u64,Rc<std::cell::Cell<feedback::Feedback>>>>,
}
struct Reorder {
    original:Vec<Group>, order:Vec<Group>, source:Group,
    bounds:BTreeMap<Group,Bounds<Pixels>>, offsets:BTreeMap<Group,f32>, generation:usize,
}
#[derive(Clone)]
pub(crate) struct GroupDrag {source:Group,owner:WeakEntity<Browser>,order:Vec<Group>,label:String,theme:Entity<ThemeSnapshot>}
impl Render for GroupDrag {
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement {
        let t=self.theme.read(cx);
        div().px_2().py_1().rounded(px(ui_style::CornerRadii::new(t).surface)).bg(ui_style::surface(t,t.raised))
            .text_color(rgb(t.text)).child(self.label.clone())
    }
}

impl Browser {
    pub(crate) fn main_sidebar_retracted(&self, cx: &App) -> bool {
        if let Some(open) = workspace_host::sidebar_motion(self).borrow().tool_open {
            return !open;
        }
        self.preferences.read(cx).prefs.sidebar.retracted
    }

    pub(crate) fn main_sidebar_expanded_width(&self,width:f32,density:chrome::Density,cx:&App)->f32 {
        // A saved (or in-progress) expanded width should not stretch the icon rail.
        if !density.sidebar_labels() { return chrome::sidebar_width(width, density); }
        let sidebar=&self.preferences.read(cx).prefs.sidebar;
        let normal=sidebar.width.map(f32::from).unwrap_or_else(|| {
            let base = if self.is_picker() {
                use fm_settings::localization::{Language, current};
                // Keep group labels clear of the disclosure and add buttons.
                let minimum = match current() {
                    Language::En => 218.,
                    Language::Ja => 236.,
                    Language::ZhCn | Language::ZhTw => 176.,
                };
                (width * 0.16).clamp(minimum, 236.)
            } else { chrome::sidebar_width(width, density) };
            // Only grow the automatic rail. A dragged width remains the user's choice.
            let extra = (self.theme.read(cx).details_font_size - 14.).max(0.) * 15.;
            base.max((f32::from(fm_settings::sidebar::MIN_WIDTH) + extra).min(260.))
        });
        workspace_host::sidebar_width(self,normal,width)
    }
    pub(crate) fn main_sidebar_width(&self,width:f32,density:chrome::Density,cx:&App)->f32 {
        let target=if self.main_sidebar_retracted(cx) {motion::COLLAPSED}
            else {self.main_sidebar_expanded_width(width,density,cx)};
        workspace_host::sidebar_motion(self).borrow().value(target)
    }
    pub(crate) fn tick_sidebar_motion(&self,w:&mut Window,cx:&mut Context<Self>) {
        let width=workspace_host::pane_chrome_width(self,w);
        let expanded=self.main_sidebar_expanded_width(width,chrome::Density::for_width(width),cx);
        // All visible panes use the outer tab's rail. Moving focus between
        // panes must not move the target of the second click or a drop.
        if self.workspace.as_ref().is_none_or(|w| w.embedded.is_none()) {
            let tab = &self.tabs[self.active];
            let model = &tab.panes.model;
            let tools = matches!(tab.kind, TabKind::Settings | TabKind::Space)
                || model.peers.iter().take(model.geometry.layout.count().saturating_sub(1)).any(|peer| {
                    let pane = peer.read(cx);
                    pane.tabs.get(pane.active).is_some_and(|t| t.kind == TabKind::Space)
                });
            tab.panes.sidebar_motion.borrow_mut().set_tool_page(tools);
        }
        let retracted = self.main_sidebar_retracted(cx);
        let theme = self.theme.read(cx);
        let session = Some(self.tabs[self.active].session.id);
        let changed_tab = self.sidebar_state.rendered_session.replace(session) != session;
        let immediate = changed_tab || theme.reduce_motion || theme.animation_ms == 0 || workspace_host::sidebar_resizing(self);
        let duration = if immediate { Duration::ZERO }
            else { Duration::from_millis((u64::from(theme.animation_ms) + 40).clamp(100, 240)) };
        let active=workspace_host::sidebar_motion(self).borrow_mut().advance(expanded,retracted,duration,Instant::now());
        if active { w.request_animation_frame(); }
    }
    pub(crate) fn sidebar_drag_cancel(&mut self,cx:&mut Context<Self>)->bool {
        let changed=self.sidebar_state.reorder.take().is_some();if changed{cx.notify();}changed
    }
    pub(crate) fn sidebar_drag_tick(&mut self,cx:&mut Context<Self>) {
        if !cx.has_active_drag(){self.sidebar_drag_cancel(cx);}
    }
    fn visible_sidebar_groups(&self, cx: &App) -> Vec<Group> {
        let prefs = &self.preferences.read(cx).prefs;
        prefs.sidebar.visible_order(prefs.transfer.enabled)
    }
    pub(crate) fn sidebar_group_order(&self,cx:&App)->Vec<Group> {
        let visible = self.visible_sidebar_groups(cx);
        self.sidebar_state.reorder.as_ref().filter(|r| r.original == visible)
            .map(|r| r.order.clone()).unwrap_or(visible)
    }
    pub(crate) fn set_sidebar_hidden(&mut self, group: Group, hidden: bool, cx: &mut Context<Self>) {
        if !self.is_primary { return; }
        let mut next = self.preferences.read(cx).prefs.sidebar.clone();
        let changed = if hidden { next.hidden.insert(group) } else { next.hidden.remove(&group) };
        if !changed { return; }
        match self.preferences.update(cx, |prefs, cx| prefs.replace_sidebar(next, cx)) {
            Ok(()) => {
                self.sidebar_state.reorder = None;
                self.sidebar_state.bounds.borrow_mut().remove(&group);
                self.accessibility_epoch += 1;
                record(serde_json::json!({"event":"sidebar_group_visibility","group":group,"hidden":hidden}));
                cx.notify();
            }
            Err(error) => self.operation_error(error, cx),
        }
    }
    pub(crate) fn preview_sidebar_group(&mut self,drag:&GroupDrag,y:f32,cx:&mut Context<Self>) {
        if drag.owner.entity_id()!=cx.entity_id(){return;}
        let Some(state)=self.sidebar_state.reorder.as_mut()else{return;};
        if state.source!=drag.source||state.original!=drag.order{return;}
        let others=state.original.iter().copied().filter(|g|*g!=drag.source).collect::<Vec<_>>();
        let slot=others.iter().position(|g|state.bounds.get(g).is_some_and(|b|y<f32::from(b.origin.y)+f32::from(b.size.height)*0.5)).unwrap_or(others.len());
        let Some(next)=crate::interaction_policy::insert(&state.original,drag.source,slot)else{return;};
        if next==state.order{return;}
        let positions=|order:&[Group]| {
            let mut top=0.;let mut positions=BTreeMap::new();
            for g in order {positions.insert(*g,top);top+=state.bounds.get(g).map_or(0.,|b|f32::from(b.size.height));}positions
        };
        let old=positions(&state.order);let new=positions(&next);
        state.offsets=next.iter().map(|g|(*g,old[g]-new[g])).collect();
        state.order=next;state.generation=state.generation.wrapping_add(1);cx.notify();
    }
    pub(crate) fn move_sidebar_group(&mut self,drag:&GroupDrag,cx:&mut Context<Self>) {
        if drag.owner.entity_id()!=cx.entity_id(){return;}
        let Some(state)=self.sidebar_state.reorder.take()else{return;};
        let mut next=self.preferences.read(cx).prefs.sidebar.clone();
        let transfer = self.preferences.read(cx).prefs.transfer.enabled;
        if state.original != next.visible_order(transfer) || state.source != drag.source
            || !next.reorder_visible(&state.order, transfer) {
            self.operation_error(fm_settings::localization::tr("侧栏顺序已改变，请重新拖动分组。").into(),cx);return;
        }
        if state.order==state.original{cx.notify();return;}
        let source=drag.source;
        match self.preferences.update(cx,|prefs,cx|prefs.replace_sidebar(next,cx)) {
            Ok(())=>{record(serde_json::json!({"event":"sidebar_group_moved","source":source,
                "order":self.preferences.read(cx).prefs.sidebar.order}));self.accessibility_epoch+=1;cx.notify();}
            Err(error)=>self.operation_error(error,cx),
        }
    }
    fn toggle_main_sidebar(&mut self, cx: &mut Context<Self>) {
        let motion = workspace_host::sidebar_motion(self);
        let retracted = !self.main_sidebar_retracted(cx);
        if motion.borrow().tool_open.is_some() {
            motion.borrow_mut().tool_open = Some(!retracted);
        } else {
            let mut next = self.preferences.read(cx).prefs.sidebar.clone();
            next.retracted = retracted;
            if let Err(error) = self.preferences.update(cx, |prefs, cx| prefs.replace_sidebar(next, cx)) {
                self.operation_error(error, cx);
                return;
            }
        }
        motion.borrow_mut().request_toggle();
        record(serde_json::json!({"event":"sidebar_retracted","value":retracted,"settings":self.tabs[self.active].kind == TabKind::Settings}));
        self.accessibility_epoch += 1;
        cx.notify();
    }
    pub(crate) fn sidebar_retract_button(&self, node: u64, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t=self.theme.read(cx).clone();let retracted=self.main_sidebar_retracted(cx);
        let focus = self.semantic_focus(node, cx); let key_focus = focus.clone();
        let label=if retracted {fm_settings::localization::tr("展开侧栏")} else {fm_settings::localization::tr("收起侧栏")};
        let hint_theme = t.clone();
        semantic::element(div().id(("sidebar-retract", node)).size(px(24.)).flex_none().flex().items_center().justify_center()
            .cursor_pointer().tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: label.into(), theme: hint_theme.clone() }).into())
            .rounded(px(ui_style::CornerRadii::new(&t).control)).hover(|d|d.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover))).track_focus(&focus).tab_stop(true)
            .child(ui_style::glyph(if retracted {ui_catalog::Glyph::ChevronRight}else{ui_catalog::Glyph::Back},12.,t.muted))
            .on_click(cx.listener(|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){s.toggle_main_sidebar(cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
                    if !e.is_held{s.toggle_main_sidebar(cx);}cx.stop_propagation();
                }
            })),node,1,fm_platform_windows::accessibility::Role::Button,label,
            Some(semantic::Route::Button{key:"sidebar-retract",run:Rc::new(|s,cx|s.toggle_main_sidebar(cx))}),Some(focus),frame).into_any_element()
    }
    pub(crate) fn sidebar_collapsed(&self, group: Group, cx: &App) -> bool {
        self.is_primary && self.preferences.read(cx).prefs.sidebar.collapsed.contains(&group)
    }
    fn set_sidebar_group(&mut self, group: Group, collapsed: bool, cx: &mut Context<Self>) {
        if !self.is_primary || self.sidebar_collapsed(group, cx) == collapsed { return; }
        let mut next = self.preferences.read(cx).prefs.sidebar.clone();
        if collapsed { next.collapsed.insert(group); } else { next.collapsed.remove(&group); }
        match self.preferences.update(cx, |prefs,cx|prefs.replace_sidebar(next,cx)) {
            Ok(()) => {
                record(serde_json::json!({"event":"sidebar_group_changed","group":group,"collapsed":collapsed,
                    "directory":self.tabs[self.active].session.directory,"session":self.tabs[self.active].session.id}));
                self.accessibility_epoch += 1; cx.notify();
            }
            Err(error) => self.operation_error(error,cx),
        }
    }
    pub(crate) fn sidebar_group_heading(&self, group: Group, label: &'static str,
        icon: chrome::Icon, trailing: Option<AnyElement>, density: chrome::Density,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme.read(cx).clone();
        if !self.is_primary { return chrome::group_heading(label,icon,trailing,density,&t).into_any_element(); }
        let collapsed = self.sidebar_collapsed(group,cx);
        let node = 62400 + group as u64;
        let focus = self.semantic_focus(node,cx);
        let key_focus = focus.clone();
        let pointer_focus = focus.clone();
        let row_height=presentation::metrics(&t).heading;
        let action_width=chrome::metrics(&t).control_height;
        // Paint save feedback in the pin slot. The label and the disclosure never
        // move when a write starts, fails or is acknowledged.
        let leading = t.explorer && density.sidebar_labels();
        let disclosure = || ui_style::glyph(
            if collapsed { ui_catalog::Glyph::ChevronRight } else { ui_catalog::Glyph::ChevronDown },
            chrome::ChromeRoles::CHEVRON, t.muted);
        let heading = if group == Group::Pins && density.sidebar_labels() {
            let idle = if leading { disclosure() } else { icon.render(&t, 16., t.muted) };
            let badge = self.reference_save_badge("pin-save-status", Some(idle), cx);
            presentation::heading_with_icon(label, badge, None, density, &t)
        } else if leading {
            presentation::heading_with_icon(label, disclosure().into_any_element(), None, density, &t)
        } else {
            chrome::group_heading(label, icon, None, density, &t)
        };
        let heading = heading.h(px(row_height)).line_height(px(row_height))
            .relative()
            .when(density.sidebar_labels() && !leading, |d| d.pr(px(action_width))
                .child(div().absolute().right_0().top_0()
                    .w(px(action_width)).h(px(row_height)).flex().items_center().justify_center()
                    .child(disclosure())));
        let drag=GroupDrag {source:group,owner:cx.weak_entity(),order:self.visible_sidebar_groups(cx),label:label.into(),theme:self.theme.clone()};
        let button = div().id(("sidebar-disclosure",node)).flex_1().min_w_0().h(px(row_height)).min_h(px(row_height)).rounded(px(ui_style::Metrics::new(&t).row_radius))
            .text_size(px(presentation::metrics(&t).secondary)).font_weight(FontWeight::MEDIUM).text_color(rgb(t.muted)).cursor_pointer()
            .hover(|d|d.bg(ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover)))
            .active(|d|d.bg(rgb(t.selected))).track_focus(&focus).tab_stop(true).child(heading)
            .on_drag(drag,|drag:&GroupDrag,_,_,cx| {
                let _=drag.owner.update(cx,|s,cx|{
                    s.sidebar_state.reorder=Some(Reorder {original:drag.order.clone(),order:drag.order.clone(),source:drag.source,
                        bounds:s.sidebar_state.bounds.borrow().clone(),offsets:BTreeMap::new(),generation:0});cx.notify();
                });
                cx.new(|_|drag.clone())
            })
            .on_click(cx.listener(move |s, event: &ClickEvent, window, cx| {
                if !event.is_keyboard() {
                    window.focus(&pointer_focus);
                    s.set_sidebar_group(group, !s.sidebar_collapsed(group, cx), cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx| {
                if key_focus.is_focused(w) && matches!(e.keystroke.key.as_str(),"enter"|"space"|"left"|"right") {
                    if !e.is_held {s.set_sidebar_group(group,match e.keystroke.key.as_str(){"left"=>true,"right"=>false,_=>!s.sidebar_collapsed(group,cx)},cx);}
                    cx.stop_propagation();
                }
            }));
        let button = semantic::element(button,node,1,fm_platform_windows::accessibility::Role::Button,
            label,
            Some(semantic::Route::Button{key:"sidebar-disclosure",run:Rc::new(move|s,cx|s.set_sidebar_group(group,!s.sidebar_collapsed(group,cx),cx))}),
            Some(focus),frame).expanded(!collapsed).sidebar_row_focus().into_any_element();
        // Reserve the same rightmost action slot in every expanded group.
        div().id(("sidebar-heading-full",node)).w_full().flex().items_center().flex_shrink_0().child(button)
            .when(density.sidebar_labels(), |d|d.child(
                div().flex_none().w(px(action_width)).h(px(row_height)).flex().items_center()
                    .children(trailing)))
            .into_any_element()
    }
}

impl Browser {
    pub(crate) fn sidebar_group_section(&self,group:Group,body:AnyElement,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let bounds=self.sidebar_state.bounds.clone();
        let state=self.sidebar_state.reorder.as_ref();
        let source=state.is_some_and(|r|r.source==group);
        let offset=state.and_then(|r|r.offsets.get(&group)).copied().unwrap_or(0.);
        let generation=state.map_or(0,|r|r.generation);
        let section=div().id(("sidebar-group-section",group as usize)).relative().flex_none().w_full()
            .opacity(if source{0.5}else{1.}).child(body)
            .on_mouse_down(MouseButton::Right, cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                s.sidebar_context(Some(group), e.position, w, cx);
                cx.stop_propagation();
            }))
            .child(canvas(move|b,_,_|{bounds.borrow_mut().insert(group,b);},|_,_,_,_|{}).absolute().top_0().left_0().size_full())
            .when(source,|d|d.child(div().absolute().top_0().left(px(6.)).right(px(6.)).h(px(1.)).rounded(px(1.)).bg(rgb(t.accent))))
            .on_drag_move(cx.listener(|s,e:&DragMoveEvent<GroupDrag>,_,cx| {
                let drag=e.drag(cx).clone();s.preview_sidebar_group(&drag,f32::from(e.event.position.y),cx);
            }))
            .on_drop(cx.listener(|s,drag:&GroupDrag,w,cx|{
                s.preview_sidebar_group(drag,f32::from(w.mouse_position().y),cx);
                s.move_sidebar_group(drag,cx);cx.stop_propagation();
            }));
        if offset.abs()>0.5&&!t.reduce_motion&&t.animation_ms>0 {
            section.with_animation(("sidebar-shift",generation*8+group as usize),Animation::new(Duration::from_millis(120)),
                move|d,p|d.top(px(offset*(1.-p)))).into_any_element()
        }else{section.into_any_element()}
    }
}
