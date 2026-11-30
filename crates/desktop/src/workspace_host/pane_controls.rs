//! Direct manipulation, using the existing shared preferences writer only on resize completion.
use crate::*;
use super::column_reorder_motion;
use fm_settings::Column;
/// Header content paint and the resize hit target share this exact boundary.
pub(crate) const COLUMN_RESIZE_HIT_WIDTH: f32 = 12.;
use std::{cell::Cell, rc::Rc};
#[path="sidebar_width_policy.rs"] mod sidebar_width_policy;
#[derive(Clone)]
struct WidthDrag {
    owner: WeakEntity<Browser>,
    session: u64,
    layout: super::pane_geometry::Layout,
    column: Option<Column>,
    origin: Rc<Cell<f32>>,
    width: f32,
    widths: Vec<(Column,f32)>,
    released: Rc<Cell<bool>>,
}
impl Render for WidthDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let released=self.released.clone();
        canvas(|_,_,_|{},move|_,_,w,_| {
            let released=released.clone();
            w.on_mouse_event(move|e:&MouseUpEvent,phase,_,_| {
                if phase==DispatchPhase::Capture&&e.button==MouseButton::Left{released.set(true);}
            });
        }).size(px(0.))
    }
}
#[derive(Clone)]
struct ColumnDrag {
    owner: WeakEntity<Browser>,
    session: u64,
    column: Column,
}
struct ColumnDragPreview {
    column: Column,
    theme: Entity<ThemeSnapshot>,
    offset: Point<Pixels>,
}
impl Render for ColumnDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.read(cx);
        let icon = crate::chrome_ui::Icon::Details.render(theme, 16., theme.muted).into_any_element();
        crate::navigation::reference_drag_chip_with_icon(
            fm_settings::localization::tr(self.column.label()), theme, icon, Some(self.offset),
        )
    }
}
#[derive(Default)]
pub(crate) struct State {
    pub preview: Option<Vec<(Column,f32)>>,
    grab: Rc<Cell<f32>>,
    transaction: Option<ResizeTransaction>,
    reorder: column_reorder_motion::Motion,
}
struct ResizeTransaction {
    scope: super::pane_state::ResizeScope,
    is_sidebar: bool,
    column: Option<Vec<(Column,f32)>>,
    sidebar: Rc<Cell<Option<f32>>>,
    sidebar_before: Option<f32>,
    released: Rc<Cell<bool>>,
}
pub(crate) fn cancel_resize(s:&mut Browser,cx:&mut Context<Browser>)->bool {
    let mut changed=false;
    for tab in &mut s.tabs {
        if let Some(tx)=tab.panes.columns.transaction.take() {
            tab.panes.columns.preview=tx.column;tx.sidebar.set(tx.sidebar_before);changed=true;
        }
    }
    if changed{cx.notify();}changed
}
pub(crate) fn view(
    s: &Browser,
    base: &fm_settings::view_preferences::ViewPreferences,
) -> fm_settings::view_preferences::ViewPreferences {
    let mut view = base.clone();
    if let Some(widths)=&s.tabs[s.active].panes.columns.preview {
        view.auto_name_width=false;
        for &(column,width) in widths {view.set_width(column,width);}
    }
    view
}
fn has_resize_header(s: &Browser) -> bool {
    s.tabs[s.active].geometry.kind == views::LayoutKind::Details
        || matches!(s.tags.mode, crate::host_tags::Mode::Results(_))
}
fn current_scope(s:&Browser,cx:&App)->Option<super::pane_state::ResizeScope> {
    super::tab_panes::interaction_active(s).then(||super::pane_state::ResizeScope {
        session:s.tabs[s.active].session.id,layout:super::tab_panes::layout(s,cx),
    })
}
pub(crate) fn tick(s: &mut Browser, cx: &mut Context<Browser>) {
    use super::pane_state::{resize_decision,ResizeDecision};
    let current=current_scope(s,cx);
    let header_visible = has_resize_header(s);
    let sidebar_visible=!s.preferences.read(cx).prefs.sidebar.retracted;
    let dragging=cx.has_active_drag();
    let mut finished = Vec::new();
    let mut sidebar = None;
    let mut canceled=false;
    for tab in &mut s.tabs {
        let Some(tx)=tab.panes.columns.transaction.take()else{continue;};
        let visible=if tx.is_sidebar {sidebar_visible}else{header_visible};
        match resize_decision(tx.scope,current.filter(|_|visible),dragging,tx.released.get()) {
            ResizeDecision::Keep=>{tab.panes.columns.transaction=Some(tx);continue;},
            ResizeDecision::Rollback=>{
                tab.panes.columns.preview=tx.column;tx.sidebar.set(tx.sidebar_before);canceled=true;continue;
            },
            ResizeDecision::Commit=>{}
        }
        if tx.is_sidebar {
            if let Some(width)=tx.sidebar.take(){sidebar=Some(sidebar_width_policy::preferred(width));}
        }else if let Some(edit)=tab.panes.columns.preview.take(){finished.push(edit);}
    }
    if finished.is_empty() && sidebar.is_none() {
        if canceled{cx.notify();}
        return;
    }
    if let Some(width) = sidebar {
        s.preferences.update(cx, |state, cx| {
            state.change(|prefs| prefs.sidebar.width = Some(width), cx);
        });
        record(serde_json::json!({"event":"sidebar_width_saved","width":width,"origin":"pointer"}));
    }
    if !finished.is_empty() {
        s.change_folder_view(|view| {
            view.auto_name_width = false;
            for (column, width) in finished.into_iter().flatten() {
                view.set_width(column, width);
            }
        }, cx);
    }
    cx.notify();
}
fn resize_move(s: &mut Browser, event: &DragMoveEvent<WidthDrag>, cx: &mut Context<Browser>) {
    let drag = event.drag(cx).clone();
    if drag.owner.entity_id() != cx.entity_id() {
        return;
    }
    resize_to(s,&drag,f32::from(event.event.position.x),cx);
    cx.stop_propagation();
}
fn resize_to(s:&mut Browser,drag:&WidthDrag,pointer:f32,cx:&mut Context<Browser>) {
    if drag.owner.entity_id()!=cx.entity_id(){return;}
    let captured=super::pane_state::ResizeScope {session:drag.session,layout:drag.layout};
    let visible=if drag.column.is_some() {has_resize_header(s)}
        else {!s.preferences.read(cx).prefs.sidebar.retracted};
    if current_scope(s,cx).filter(|_|visible)!=Some(captured) {
        cancel_resize(s,cx);return;
    }
    let sidebar=super::tab_panes::sidebar_cell(s);
    let Some(tab)=s.tabs.iter_mut().find(|tab|tab.session.id==drag.session)else{return;};
    if tab.panes.columns.transaction.is_none() {
        tab.panes.columns.transaction=Some(ResizeTransaction{scope:captured,is_sidebar:drag.column.is_none(),column:tab.panes.columns.preview.clone(),
            sidebar_before:sidebar.get(),sidebar:sidebar.clone(),released:drag.released.clone()});
    }
    if let Some(column) = drag.column {
        let width = super::column_layout::resized(
            drag.origin.get(),
            drag.width,
            pointer,
            fm_settings::view_preferences::minimum_width(column),
            1200.,
        );
        tab.panes.columns.preview = Some(super::column_layout::with_target_width(&drag.widths,column,width));
    } else {
        sidebar.set(Some(super::column_layout::resized(
            drag.origin.get(),drag.width,pointer,
            f32::from(fm_settings::sidebar::MIN_WIDTH),f32::from(fm_settings::sidebar::MAX_WIDTH),
        )));
    }
    cx.notify();
}
pub(crate) fn tick_column_reorder(s: &mut Browser, window: &mut Window, cx: &mut Context<Browser>) {
    let theme = s.theme.read(cx);
    let reduced = theme.reduce_motion || theme.animation_ms == 0;
    let dragging = cx.has_active_drag() && window.is_window_active() && has_resize_header(s);
    let now = Instant::now();
    for (index, tab) in s.tabs.iter_mut().enumerate() {
        let active = index == s.active;
        if tab.panes.columns.reorder.sample(active && dragging, reduced, now) && active {
            cx.notify();
            window.request_animation_frame();
        }
    }
}

pub(crate) fn column_pose(s: &Browser, column: Column, heading: bool) -> (f32, bool) {
    let frame = &s.tabs[s.active].panes.columns.reorder.frame;
    (frame.offset(column), frame.lifted == Some(column) && (heading || frame.animating))
}

pub(crate) fn reorder_header(
    s: &Browser, header: Div, layout: &crate::columns::Layout, cx: &mut Context<Browser>,
) -> AnyElement {
    let active = &s.tabs[s.active];
    let session = active.session.id;
    let cells: Rc<[(Column, f32)]> = Rc::from(layout.cells.clone());
    let drop_cells = cells.clone();
    let gap = layout.gap;
    let padding = layout.left;
    let theme = s.theme.read(cx);
    let accent = theme.accent;
    header.id("directory-column-reorder").relative()
        .on_drag_move(cx.listener(move |s, event: &DragMoveEvent<ColumnDrag>, _, cx| {
            let drag = event.drag(cx);
            if drag.owner.entity_id() != cx.entity_id()
                || drag.session != session || s.tabs[s.active].session.id != session
            {
                return;
            }
            let pointer = event.event.position;
            let plan = if event.bounds.contains(&pointer) {
                let x = f32::from(pointer.x - event.bounds.left()) - padding;
                column_reorder_motion::target(&cells, gap, drag.column, x)
                    .map(|destination| (drag.column, destination))
            } else {
                None
            };
            if s.tabs[s.active].panes.columns.reorder.preview(&cells, gap, plan, Instant::now()) {
                cx.notify();
            }
        }))
        .on_drop(cx.listener(move |s, drag: &ColumnDrag, _, cx| {
            if drag.owner.entity_id() != cx.entity_id()
                || drag.session != session || s.tabs[s.active].session.id != session
                || !s.preferences.read(cx).sidebar_writable()
            {
                return;
            }
            let motion = &mut s.tabs[s.active].panes.columns.reorder;
            let Some(target) = motion.destination(drag.column) else { return; };
            let shown: Vec<_> = drop_cells.iter().map(|(column, _)| *column).collect();
            if let Some(next) = super::column_layout::reordered(&shown, drag.column, target) {
                motion.finish(&drop_cells, gap, &next, Instant::now());
                s.edit_directory_columns(s.recursive_view(), |columns| {
                    let mut next = next.into_iter();
                    for column in columns.iter_mut().filter(|column| shown.contains(column)) {
                        *column = next.next().expect("displayed columns are unique");
                    }
                    columns.extend(next);
                }, cx);
            } else {
                motion.preview(&drop_cells, gap, None, Instant::now());
                cx.notify();
            }
            cx.stop_propagation();
        }))
        .when_some(active.panes.columns.reorder.frame.gap, |header, (left, width)| {
            header.child(div().absolute().left(px(padding + left + 2.)).top(px(2.)).bottom(px(2.))
                .w(px((width - 4.).max(0.))).rounded(px(5.)).border_1()
                .border_color(rgb(accent)).bg(rgba((accent << 8) | 0x12)))
        })
        .into_any_element()
}

pub(crate) fn column_header(
    s: &Browser,
    column: Column,
    width: f32,
    header: AnyElement,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    column_header_inner(s, column, width, header, frame, cx, true)
}
pub(crate) fn resizable_column_header(s: &Browser, column: Column, width: f32, header: AnyElement,
    frame: &semantic::Frame, cx: &mut Context<Browser>) -> AnyElement {
    column_header_inner(s, column, width, header, frame, cx, false)
}
fn column_header_inner(s: &Browser, column: Column, width: f32, header: AnyElement,
    frame: &semantic::Frame, cx: &mut Context<Browser>, reorder: bool) -> AnyElement {
    let session = s.tabs[s.active].session.id;
    let owner = cx.weak_entity();
    let widths = s.view_columns(cx).cells;
    let keyboard_widths=widths.clone();
    let focus = s.semantic_focus(7_100_100 + column as u64, cx);
    let key_focus = focus.clone();
    let t = s.theme.read(cx).clone();
    let origin=s.tabs[s.active].panes.columns.grab.clone();let grab=origin.clone();
    let resize = div()
        .id(("column-width", column as usize))
        .w(px(COLUMN_RESIZE_HIT_WIDTH))
        .h_full()
        .flex_shrink_0()
        .occlude()
        .cursor(CursorStyle::ResizeLeftRight)
        .track_focus(&focus)
        .group("resize-grip").flex().items_center().justify_center()
        .child(crate::drag_visuals::grip(&t,true,false))
        .on_mouse_down(MouseButton::Left,move|e,_,_|grab.set(f32::from(e.position.x)))
        .on_drag(
            WidthDrag {
                owner: owner.clone(),
                session,
                layout:super::tab_panes::layout(s,cx),
                column: Some(column),
                origin,
                width,
                widths,
                released:Default::default(),
            },
            move |drag, _, w, cx| {
                let pointer=f32::from(w.mouse_position().x);let _=drag.owner.update(cx,|s,cx|resize_to(s,drag,pointer,cx));
                cx.new(|_| drag.clone())
            },
        )
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
            if !key_focus.is_focused(w) {
                return;
            }
            let delta = match e.keystroke.key.as_str() {
                "left" => -16.,
                "right" => 16.,
                _ => return,
            };
            s.change_folder_view(|view| {
                view.auto_name_width = false;
                for (column, width) in super::column_layout::with_target_width(&keyboard_widths, column, width + delta) {
                    view.set_width(column, width);
                }
            }, cx);
            cx.notify();
            cx.stop_propagation();
        }));
    // The resize grip must not be a descendant of a reorder recognizer.
    // A normal-flow sibling aligns hit bounds with the painted divider, including under scroll.
    let theme = s.theme.clone();
    let label = div().id(("column-heading-reorder", column as usize))
        .w(px((width - COLUMN_RESIZE_HIT_WIDTH).max(1.)))
        .h_full().flex_shrink_0().min_w_0().overflow_hidden().child(header)
        .when(reorder, |d| d.on_drag(
            ColumnDrag {
                owner,
                session,
                column,
            },
            move |drag, offset, _, cx| cx.new(|_| ColumnDragPreview {
                column: drag.column, theme: theme.clone(), offset,
            }),
        ));
    let (offset, lifted) = if reorder { column_pose(s, column, true) } else { (0., false) };
    let face = div().relative().w_full().h_full().flex().overflow_hidden()
        .when(offset != 0., |cell| cell.left(px(offset)))
        .when(lifted, |cell| cell.opacity(0.))
        .child(label)
        .child(semantic::element(
            resize,
            7_100_100 + column as u64,
            1,
            fm_platform_windows::accessibility::Role::Splitter,
            fm_settings::localization::format(
                "调整{}列宽",
                &[(
                    "0",
                    fm_settings::localization::tr(column.label()).to_owned(),
                )],
            ),
            None,
            Some(focus),
            frame,
        ));
    div()
        .id(("column-header-drag", column as usize))
        .relative()
        .w(px(width)).max_w(px(width)).min_w_0()
        .h_full()
        .flex().flex_shrink_0()
        // Header, leading inset and resize grip never become directory blank space.
        .on_mouse_down(MouseButton::Right, cx.listener(|s, event: &MouseDownEvent, _, cx| {
            s.approved_chrome.anchors.insert("column-sort-settings", event.position);
            s.refresh_main_menu("column-sort-settings", cx);
            cx.stop_propagation();
        }))
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_drag_move(
            cx.listener(|s, event: &DragMoveEvent<WidthDrag>, _, cx| resize_move(s, event, cx)),
        )
        .child(face)
        .into_any_element()
}

pub(crate) fn sidebar_resizing(s:&Browser)->bool {
    super::tab_panes::sidebar_cell(s).get().is_some()
}
pub(crate) fn sidebar_width(s: &Browser, default: f32, viewport: f32) -> f32 {
    sidebar_width_policy::displayed(super::tab_panes::sidebar_cell(s).get().unwrap_or(default),viewport)
}
pub(crate) fn sidebar(
    s: &Browser,
    sidebar: AnyElement,
    width: f32,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> AnyElement {
    if s.preferences.read(cx).prefs.sidebar.retracted {
        return sidebar;
    }
    let session = s.tabs[s.active].session.id;
    let focus = s.semantic_focus(7_100_200, cx);
    let key_focus = focus.clone();
    let t = s.theme.read(cx).clone();
    let origin=s.tabs[s.active].panes.columns.grab.clone();let grab=origin.clone();
    div()
        .id("resizable-main-sidebar")
        .relative()
        .w(px(width))
        .h_full()
        .min_h_0()
        .flex_shrink_0()
        .on_drag_move(
            cx.listener(|s, event: &DragMoveEvent<WidthDrag>, _, cx| resize_move(s, event, cx)),
        )
        .child(sidebar)
        .child(deferred(div().absolute().right(px(-crate::sidebar::splitter::geometry::HIT_WIDTH / 2.))
            .top_0().w(px(crate::sidebar::splitter::geometry::HIT_WIDTH)).h_full()
            .child(crate::sidebar::splitter::aligned_sidebar(semantic::element(
            crate::sidebar::splitter::sidebar_hit(s,7_100_200,sidebar_resizing(s),false,&t,cx)
                // The deferred wrapper aligns this same input/semantic element
                // to the measured file grid, below toolbar/bookmarks/collection.
                .id("main-sidebar-divider").size_full()
                .occlude().cursor(CursorStyle::ResizeLeftRight).track_focus(&focus)
                .on_mouse_down(MouseButton::Left,move|e,_,_|grab.set(f32::from(e.position.x)))
                .on_drag(
                    WidthDrag {
                        owner: cx.weak_entity(),
                        session,
                        layout:super::tab_panes::layout(s,cx),
                        column: None,
                        origin,
                        width,
                        widths:Vec::new(),
                        released:Default::default(),
                    },
                    |drag, _, w, cx| {
                        let pointer=f32::from(w.mouse_position().x);let _=drag.owner.update(cx,|s,cx|resize_to(s,drag,pointer,cx));
                        cx.new(|_| drag.clone())
                    },
                )
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                    if !key_focus.is_focused(w) {
                        return;
                    }
                    let delta = match e.keystroke.key.as_str() {
                        "left" => -16.,
                        "right" => 16.,
                        _ => return,
                    };
                    let normal=s.preferences.read(cx).prefs.sidebar.width.map(f32::from).unwrap_or(width);
                    let chosen=sidebar_width_policy::preferred(normal+delta);
                    s.preferences.update(cx,|state,cx|state.change(|p|p.sidebar.width=Some(chosen),cx));
                    record(serde_json::json!({"event":"sidebar_width_saved","width":chosen,"origin":"keyboard"}));
                    cx.notify();
                    cx.stop_propagation();
                })),
            7_100_200,
            1,
            fm_platform_windows::accessibility::Role::Splitter,
            fm_settings::localization::tr("调整侧栏宽度"),
            None,
            Some(focus),
            frame,
        ).into_any_element(), super::tab_panes::content_bounds(s)))).with_priority(5))
        .into_any_element()
}
