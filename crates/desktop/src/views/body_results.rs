//! Body hits use the file view's columns, icons and item geometry. The scoped
//! worker owns their identities and snippets; a filename actor cannot authorize them.
use super::*;
use crate::{body_content::Hit, directory_marquee::input::Rect, item_interaction::NameHit, search_ui::body_ui::ContentView, ListScrollSource};

use crate::search_ui::body_ui::body_scroll::BodyScroll;
use super::body_selection::{Projection, Viewport, can_start};
use std::rc::Rc;

#[derive(Clone)]
pub(crate) enum ResultScrollHandle { Directory(ScrollHandle), Body(BodyScroll) }
impl ResultScrollHandle {
    pub(crate) fn bounds(&self)->Bounds<Pixels>{match self {Self::Directory(s)=>s.bounds(),Self::Body(s)=>s.bounds()}}
    pub(crate) fn offset(&self)->Point<Pixels>{match self {Self::Directory(s)=>s.offset(),Self::Body(s)=>s.offset()}}
    pub(crate) fn set_offset(&self,p:Point<Pixels>){match self {Self::Directory(s)=>s.set_offset(p),Self::Body(s)=>s.set_offset(p)}}
    pub(crate) fn content_height(&self,directory_height:f32)->f32 {
        match self {Self::Directory(_)=>directory_height,Self::Body(s)=>s.total()}
    }
}
fn snippet_height(lines:usize,remaining:usize,compact:bool,line_height:f32)->f32 {
    if lines==0 {return 0.;}
    let footer=usize::from(compact && remaining>0);
    (lines+footer) as f32*line_height + 6.
}

fn projection(state: &ContentView) -> Option<Projection> {
    Some(Projection { ticket: state.ticket(), mode: state.mode(), epoch: state.hits().first()?.epoch })
}

fn tile_width(g: Geometry, layout: &columns::Layout) -> f32 {
    if g.kind == LayoutKind::Details { layout.content_width.max(g.item_width) } else { g.item_width }
}

fn tile_bounds(g: Geometry, index: usize, top: f32, width: f32, height: f32) -> Bounds<Pixels> {
    let column = if g.kind == LayoutKind::List { index / g.list_rows } else { index % g.columns };
    Bounds::new(point(px(column as f32 * (g.item_width + g.gap)), px(top)), size(px(width), px(height)))
}

fn with_excerpt(mut g: Geometry, extra: f32) -> Geometry {
    g.band_height += extra;
    g.highlight_height += extra;
    g
}

fn as_rect(bounds: Bounds<Pixels>) -> Rect {
    Rect { x: f32::from(bounds.origin.x), y: f32::from(bounds.origin.y),
        w: f32::from(bounds.size.width), h: f32::from(bounds.size.height) }
}

impl Browser {
    pub(crate) fn body_results(&self, cx: &App) -> Option<Entity<ContentView>> {
        let tab = self.tabs.get(self.active)?;
        tab.search_page.as_ref()?.editor.read(cx).body_view()
    }

    pub(crate) fn body_geometry(&self, state: &ContentView, cx: &App) -> Geometry {
        let mut g = self.tabs[self.active].geometry;
        let viewport = state.scroll.bounds().size.height;
        if viewport > px(0.) { g = g.with_list_height(f32::from(viewport)); }
        g
    }

    pub(crate) fn scroll_source_handle(&self, source: Option<ListScrollSource>, cx: &App) -> ResultScrollHandle {
        if matches!(source, Some(ListScrollSource::Body { .. })) {
            if let Some(body) = self.body_results(cx) {
                return ResultScrollHandle::Body(body.read(cx).scroll.clone());
            }
        }
        ResultScrollHandle::Directory(self.tabs[self.active].scroll.0.borrow().base_handle.clone())
    }

    pub(crate) fn body_result_key(&mut self, key: &str, ctrl: bool, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(body) = self.body_results(cx) else {return false};
        let state = body.read(cx);
        let selected = state.selected_index();
        if key == "enter" {
            let Some(hit) = selected.and_then(|i|state.hits().get(i)) else {return false};
            let cmd = if ctrl {SystemCommand::Reveal} else {SystemCommand::Open};
            let run = ContentView::row_action(&body, hit, cmd, cx);
            run(self, cx);
            return true;
        }
        if ctrl {return false;}
        let g = self.body_geometry(state, cx);
        let count = state.hits().len();
        let height=f32::from(state.scroll.bounds().size.height);
        let selected_band=g.band(selected.unwrap_or(0));
        let y=state.scroll.top(selected_band);
        let page_bands=if key=="pageup"{selected_band.saturating_sub(state.scroll.band_at((y-height).max(0.)))}
            else{state.scroll.band_at(y+height).saturating_sub(selected_band)};
        let Some(i)=navigation::in_geometry(key,selected,count,g,page_bands.max(1)) else{return false};
        let hit = state.hits()[i].clone();
        let ticket = state.ticket();
        let focus = state.results_focus.clone();
        let scroll = state.scroll.clone();
        if !body.update(cx, |s,cx|s.choose_row(ticket,&hit,Modifiers::default(),cx)) {return false;}
        scroll.reveal(g.band(i));
        if g.kind == LayoutKind::List {
            let h = &self.tabs[self.active].horizontal;
            let x = g.reveal_horizontal(-f32::from(h.offset().x),i,count);
            h.set_offset(point(px(-x),h.offset().y));
        }
        w.focus(&focus);
        true
    }

    pub(super) fn render_body_projection(&mut self, body: Entity<ContentView>, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let rendered = projection(body.read(cx));
        if body.read(cx).selection.stale(rendered) {
            body.update(cx, |state, cx| {
                state.selection.cancel();
                cx.notify();
            });
        }
        let state = body.read(cx);
        let g = self.body_geometry(state,cx);
        let n = state.hits().len();
        let scroll = state.scroll.clone();
        let focus = state.results_focus.clone();
        let frame = frame.clone();
        let handle = body.downgrade();
        let t=self.view_presentation_theme(cx);
        let line_height=(t.details_font_size*1.5).ceil();
        let compact=g.kind!=LayoutKind::Details && g.item_width<238.;
        let limit=self.preferences.read(cx).prefs.search.body_line_limit();
        let layout = self.view_columns(cx);
        let width = tile_width(g, &layout);
        let details = self.view_details_metrics(&t, cx);
        let regions = presentation::item_regions(g, &layout, &t, &details, 0);
        let inset = t.gap * 0.75;
        let scale = self.last_scale.unwrap_or(1.);
        let mut heights=vec![g.band_height;g.bands(n)];
        let items: Vec<_> = state.hits().iter().enumerate().map(|(i, hit)| {
            let shown=hit.visible_line_count(limit);
            let extra=geometry::physical_row_height(snippet_height(shown,hit.remaining_lines(shown),compact,line_height),scale);
            let b=g.band(i);heights[b]=heights[b].max(g.band_height+extra);
            (hit.file.id, extra)
        }).collect();
        scroll.sync(&heights);
        // The virtual list can discard the first rows while the mouse button is down.
        // Use its same band heights and tile positions for all result identities.
        let mut rows = Vec::with_capacity(n);
        for (i, &(id, extra)) in items.iter().enumerate() {
            let tile = with_excerpt(g, extra);
            let rect = as_rect(tile_bounds(g, i, scroll.top(g.band(i)), width, tile.band_height));
            // Keep the full content geometry for drags that scroll off their origin.
            rows.extend(item_region::regions(tile, rect, rect, regions, layout.right, inset).iter()
                .map(|r| (id, Bounds::new(point(px(r.x), px(r.y)), size(px(r.w), px(r.h))))));
        }
        let controls = NameHit::default();
        let row_controls = controls.clone();
        let list=list(scroll.list.clone(),cx.processor(move |host,band:usize,_,cx|{
            let Some(body)=handle.upgrade() else{return div().into_any_element()};
            if host.body_results(cx).as_ref()!=Some(&body) || projection(body.read(cx))!=rendered {return div().into_any_element();}
            let Some(&height)=heights.get(band) else{return div().into_any_element()};
            let layout=host.view_columns(cx);
            let row_geometry=host.tabs[host.active].geometry;
            let columns=g.visible_columns(-f32::from(host.tabs[host.active].horizontal.offset().x),g.viewport_width,n,n.max(1));
            let mut line=div().w_full().h(px(height)).flex_none().flex().items_start().gap(px(g.gap));
            if g.kind==LayoutKind::List && columns.start>0 {
                line=line.child(div().w(px(columns.start as f32*(g.item_width+g.gap)-g.gap)).flex_none());
            }
            for i in g.sources_in_band(band,n,columns) {
                let Some(hit)=body.read(cx).hits().get(i).cloned() else{continue};
                line=line.child(host.body_file_tile(&body,hit,i,row_geometry,g,limit,items[i].1,&layout,&frame,&row_controls,cx));
            }
            line.into_any_element()
        })).flex_1().min_h_0().w_full();
        let previous_controls = controls.clone();
        let reset_geometry = canvas(move |_, _, _| previous_controls.borrow_mut().clear(),
            |_, _, _, _| {}).absolute().inset_0().size_full();
        let horizontal = self.tabs[self.active].horizontal.clone();
        let overlay = rendered.map(|key| BodyMarquee {
            view: body.downgrade(), owner: cx.weak_entity(), rows: Rc::from(rows), controls,
            key, scroll, horizontal, details_inset: if g.kind == LayoutKind::Details { px(inset) } else { px(0.) },
            focus: focus.clone(),
        }.overlay(t.accent));
        div().id("body-viewport").relative().track_focus(&focus).tab_stop(true)
          .flex().flex_col().child(reset_geometry).child(list).children(overlay)
          .on_key_down(cx.listener(|host,e:&KeyDownEvent,w,cx|{
              let modifiers = e.keystroke.modifiers;
              if e.keystroke.key=="escape" && !e.is_held && !modifiers.modified() {
                  if let Some(view)=host.body_results(cx){
                      if !view.update(cx, |view, cx| {
                          let cancelled = view.selection.cancel();
                          if cancelled { cx.notify(); }
                          cancelled
                      }) {
                          ContentView::leave(&view,cx);
                      }
                      cx.stop_propagation();
                      return;
                  }
              }
              if e.keystroke.key == "a" && modifiers.control && !modifiers.alt
                  && !modifiers.shift && !modifiers.platform
              {
                  if !e.is_held && let Some(view) = host.body_results(cx) {
                      view.update(cx, |view, cx| {
                          let ids: Vec<_> = view.hits().iter().map(|hit| hit.file.id).collect();
                          view.selection.all(&ids);
                          cx.notify();
                      });
                  }
                  cx.stop_propagation();
                  return;
              }
              if host.body_result_key(&e.keystroke.key,modifiers.control,w,cx){cx.stop_propagation();}
          })).flex_1().min_h_0().w_full().into_any_element()
    }

    fn body_file_tile(&mut self, body:&Entity<ContentView>,hit:Hit,i:usize,base:Geometry,g:Geometry,limit:usize,extra:f32,layout:&columns::Layout,
        frame:&semantic::Frame, controls: &NameHit, cx:&mut Context<Self>) -> AnyElement {
        let mut t=self.view_presentation_theme(cx);
        let state=body.read(cx);
        let ticket=state.ticket();
        let mode=state.mode();
        let selected=state.selection.contains(&hit.file.id);
        let focus=state.results_focus.clone();
        let term=state.term().to_owned();
        // Presentation IDs are not an actor ticket or authority to mutate a file.
        let row=DirectoryRow{tree_lines: None,id:RowId(-1-i as i64),entry:hit.entry.clone(),depth:0,expanded:false,selected,available:true,state:LoadState::Complete};
        let node=self.semantic_row_id(self.tabs[self.active].session.id,row.id);
        let details=self.view_details_metrics(&t,cx);
        let regions=presentation::item_regions(base,layout,&t,&details,0);
        let leading=presentation::item_leading(base,layout,&t,&details,0);
        let leading=if base.kind==LayoutKind::Icons{t.gap}else if leading.is_finite(){leading+base.icon_size+details.name_gap}else{t.gap};
        let width=tile_width(g, layout);
        let compact=g.kind!=LayoutKind::Details && g.item_width<238.;
        let regular=self.view_row_content(i,&row,base,layout,frame,node,Default::default(),Default::default(),Default::default(),true,None,Some(&term),false,cx);
        let open=ContentView::row_action(body,&hit,SystemCommand::Open,cx);
        let mut actions=div().flex().items_center().flex_none().gap(px(2.));
        for (id,cmd,icon,label) in [(1u64,SystemCommand::Reveal,Glyph::Folder,"定位"),(2,SystemCommand::CopyPath,Glyph::Copy,"复制路径")] {
            let run=ContentView::row_action(body,&hit,cmd,cx);
            let action=run.clone();
            let keyboard=run.clone();
            let aid=(1u64<<59) | ((node-semantic::ROW_NODE_BASE)<<2) |id;
            let control=self.semantic_focus(aid,cx);
            let el=div().id(("body-row-action",aid)).relative().track_focus(&control).tab_stop(true)
                .w(px(25.)).h(px(24.)).flex().items_center().justify_center().rounded(px(crate::ui_style::CornerRadii::new(&t).control)).cursor_pointer()
                .hover(|s|s.bg(rgb(t.hover))).focus(|s|s.border_1().border_color(rgb(t.accent)))
                .child(ui_style::glyph(icon,15.,t.muted))
                .child(crate::drag_visuals::record_hit(controls.clone()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{if matches!(e.keystroke.key.as_str(),"enter"|"space"){keyboard(s,cx);cx.stop_propagation();}}))
                .on_click(cx.listener(move|s,_,_,cx|{action(s,cx);cx.stop_propagation();}));
            actions=actions.child(semantic::element(el,aid,node,fm_platform_windows::accessibility::Role::Button,label,
                Some(semantic::Route::Button{key:"body-result-action",run}),Some(control),frame));
        }
        let regular=presentation::row_frame(base,layout).w_full().child(regular);
        let lines=hit.visible_line_count(limit);
        let remaining=hit.remaining_lines(lines);
        let line_height=(t.details_font_size*1.5).ceil();
        let tile=with_excerpt(base,extra);
        // Keep the action pair in the file header even when the body card has several lines.
        let mut file_row=div().w_full().min_w_0().h(px(base.band_height)).flex_none().flex().items_center()
            .child(div().min_w_0().flex_1().overflow_hidden().child(regular));
        if !compact || selected {
            if base.kind==LayoutKind::Icons {
                let y=(base.icon_size+6.+(base.name_height-24.)/2.).clamp(0.,(base.band_height-24.).max(0.));
                file_row=file_row.child(div().h_full().pt(px(y)).child(actions));
            } else {
                file_row=file_row.child(actions);
            }
        }
        let excerpt=if lines>0 {
            let mut text=div().flex_1().min_w_0().flex().flex_col();
            for (value,ranges) in hit.display_lines(limit) {
                let label=crate::ui_elided_label::label(value.to_owned(),t.details_font_size,crate::ui_elided_label::Elide::Tail)
                    .with_search_matches(ranges.to_vec(),rgb(t.accent).into()).with_inherited_line_height();
                text=text.child(div().w_full().min_w_0().flex_none().h(px(line_height)).overflow_hidden().whitespace_nowrap()
                    .child(label));
            }
            let more=||div().flex_none().h(px(line_height)).child(fm_settings::localization::format(
                "另有 {n} 行命中",&[("n",remaining.to_string())]));
            if compact && remaining>0 {text=text.child(more());}
            let snippet=crate::ui_elided_label::excerpt_card(&t).flex_1().flex().items_end().gap(px(t.gap*0.6))
                .text_color(rgb(t.muted)).text_size(px(t.details_font_size)).line_height(px(line_height)).child(text)
                .when(!compact && remaining>0,|d|d.child(more()));
            let excerpt_width = if g.kind == LayoutKind::Details {
                (g.viewport_width - layout.right).clamp(0., width)
            } else {
                width
            };
            Some(div().w(px(excerpt_width)).h(px(extra)).flex_none().pt(px(2.)).pb(px(2.))
                .pl(px(if compact {2.} else {leading.min((width-135.).max(0.))})).pr(px(4.))
                .flex().items_start().child(snippet))
        } else {None};
        let v=body.downgrade();
        let label=hit.entry.name.clone();
        let prefs = self.preferences.read(cx);
        if selected && prefs.uses_explorer_dark_colors(&t) { t.selected = 0x505050; }
        let item = NameHit::default();
        let middle_region = item.clone();
        let folder_tab = ContentView::folder_tab_action(body, &hit, cx);
        let e=div().id(("body-file",node)).relative().w(px(width)).h(px(tile.band_height)).min_w_0().flex_none().overflow_hidden().flex().flex_col()
            .child(presentation::row_highlight_with_region(i,selected,prefs.prefs.view.alternating_rows,tile,layout,&t,regions))
            .child(crate::drag_visuals::record_directory_item_hit(item.clone(),tile,layout,&t,regions))
            .child(file_row).children(excerpt)
            .when_some(folder_tab, |row, open_tab| row.on_mouse_down(MouseButton::Middle,
                cx.listener(move |host, event: &MouseDownEvent, _, cx| {
                    if !event.modifiers.modified() && !cx.has_active_drag()
                        && !host.operation_decision_open(cx) && !host.approved_chrome.has_popup()
                        && crate::item_interaction::name_contains(&middle_region, Some(event.position))
                    {
                        open_tab(host, cx);
                        cx.stop_propagation();
                    }
                })))
            .on_click(cx.listener(move|host,e:&ClickEvent,w,cx|{
                if let ClickEvent::Mouse(mouse) = e
                    && (!crate::item_interaction::name_contains(&item, Some(mouse.down.position))
                        || !crate::item_interaction::name_contains(&item, Some(mouse.up.position)))
                {
                    return;
                }
                if let Some(view)=v.upgrade(){
                    let modifiers = e.modifiers();
                    if host.body_results(cx).as_ref()==Some(&view)
                        && view.update(cx,|s,cx|s.mode() == mode && s.choose_row(ticket,&hit,modifiers,cx))
                    {
                        w.focus(&focus);
                        if e.click_count()>=2 && !modifiers.modified() {open(host,cx);}
                    }
                }
                cx.stop_propagation();
            }));
        semantic::element(e,node,55000,fm_platform_windows::accessibility::Role::ListBoxOption,label,None,None,frame)
            .selected(selected).into_any_element()
    }
}

#[derive(Clone)]
struct BodyMarquee {
    view: WeakEntity<ContentView>,
    owner: WeakEntity<Browser>,
    rows: Rc<[(FileId, Bounds<Pixels>)]>,
    controls: NameHit,
    key: Projection,
    scroll: BodyScroll,
    horizontal: ScrollHandle,
    details_inset: Pixels,
    focus: FocusHandle,
}

#[derive(Clone)]
struct MarqueeSurface {
    hitbox: Hitbox,
    origin: Point<Pixels>,
    horizontal: Pixels,
}

impl MarqueeSurface {
    fn viewport(&self, body: &BodyMarquee) -> Viewport {
        let offset = point(body.horizontal.offset().x - self.horizontal, body.scroll.offset().y);
        Viewport { bounds: self.hitbox.bounds, content_origin: self.origin + offset }
    }
}

impl BodyMarquee {
    fn current(&self, cx: &App) -> Option<Entity<ContentView>> {
        let view = self.view.upgrade()?;
        let owner = self.owner.upgrade()?;
        (owner.read(cx).body_results(cx).as_ref() == Some(&view)
            && projection(view.read(cx)) == Some(self.key)).then_some(view)
    }

    fn dragging(&self, cx: &App) -> Option<Entity<ContentView>> {
        self.current(cx).filter(|view| view.read(cx).selection.active(self.key))
    }

    fn drag(&self, surface: &MarqueeSurface, position: Point<Pixels>, window: &mut Window, cx: &mut App) -> bool {
        let Some(view) = self.dragging(cx) else { return false; };
        let viewport = surface.viewport(self);
        let moved = view.update(cx, |state, cx| {
            let moved = state.selection.update(self.key, position, viewport, &self.rows);
            if moved { cx.notify(); }
            moved
        });
        if moved { window.focus(&self.focus); }
        moved
    }

    fn overlay(self, accent: u32) -> AnyElement {
        let measure = self.clone();
        canvas(move |bounds, window, _| {
            let list = measure.scroll.bounds();
            let bounds = list.intersect(&bounds).intersect(&window.content_mask().bounds);
            let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
            MarqueeSurface { hitbox, origin: list.origin, horizontal: measure.horizontal.offset().x }
        }, move |_, surface, window, cx| {
            if let Some(view) = self.dragging(cx) {
                if let Some(rectangle) = view.read(cx).selection.rectangle(self.key, surface.viewport(&self)) {
                    window.paint_quad(quad(rectangle, px(2.), rgba((accent << 8) | 0x20),
                        px(1.), rgb(accent), BorderStyle::Solid));
                }
            }

            let body = self.clone();
            let start_surface = surface.clone();
            // Own the gesture before child rows handle presses. The transparent
            // hitbox respects menus and overlays, and the real button bounds
            // keep Reveal and Copy path in their existing click routes.
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left { return; }
                let viewport = start_surface.viewport(&body);
                let start = start_surface.hitbox.is_hovered(window) && !cx.has_active_drag()
                    && can_start(viewport, event.position, body.details_inset, &body.rows, &body.controls.borrow());
                let Some(view) = (if start { body.current(cx) } else { body.dragging(cx) }) else { return; };
                view.update(cx, |state, cx| {
                    if state.selection.cancel() { cx.notify(); }
                    if start {
                        state.selection.begin(body.key, event.position, viewport, event.modifiers);
                    }
                });
            });

            let body = self.clone();
            let move_surface = surface.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture { return; }
                if event.pressed_button != Some(MouseButton::Left) || !window.is_window_active() || cx.has_active_drag() {
                    if let Some(view) = body.dragging(cx) {
                        view.update(cx, |state, cx| { if state.selection.cancel() { cx.notify(); } });
                    }
                    return;
                }
                if body.drag(&move_surface, event.position, window, cx) { cx.stop_propagation(); }
            });

            let body = self.clone();
            let wheel_surface = surface.clone();
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !wheel_surface.hitbox.is_hovered(window)
                    || body.dragging(cx).is_none() { return; }
                let (body, surface, position) = (body.clone(), wheel_surface.clone(), event.position);
                // Recompute after the list/column container has applied the offset.
                window.defer(cx, move |window, cx| { body.drag(&surface, position, window, cx); });
            });

            // GPUI clears the normal row press in Capture. After a real drag,
            // consume release here before its Bubble can activate any row.
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left { return; }
                let Some(view) = self.dragging(cx) else { return; };
                let viewport = surface.viewport(&self);
                if view.update(cx, |state, cx| {
                    state.selection.update(self.key, event.position, viewport, &self.rows);
                    if !state.selection.finish(self.key) { return false; }
                    crate::record(serde_json::json!({
                        "event":"body_results_marquee_commit", "mode":self.key.mode,
                        "selected":state.result_counts().1, "ticket":self.key.ticket
                    }));
                    cx.notify();
                    true
                }) {
                    window.focus(&self.focus);
                    cx.stop_propagation();
                }
            });
        }).absolute().inset_0().size_full().into_any_element()
    }
}
