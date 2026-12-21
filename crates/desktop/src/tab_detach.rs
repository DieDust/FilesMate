//! Native capture keeps tab drags on their source window until release.
use crate::*;
use std::{cell::Cell,rc::Rc,collections::HashMap};

struct Armed {drag:navigation::TabDrag,strip:Bounds<Pixels>,native:isize,canceled:Rc<Cell<bool>>,
    #[cfg(windows)] native_input: bool,
}
struct Strip {
    owner: WeakEntity<Browser>,
    window: WindowId,
    bounds: Bounds<Pixels>,
    native: isize,
    scale: f32,
    accent: u32,
}
#[derive(Clone)]
struct Join {
    owner: WeakEntity<Browser>,
    before: Option<u64>,
    x: Pixels,
    cursor_x: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct ScreenPoint { pub x: i32, pub y: i32 }

enum DropTarget {
    Local,
    Join(Join),
    #[cfg(windows)]
    FolderStrip(WeakEntity<Browser>, workspace_host::FolderTabTarget),
    #[cfg(windows)]
    Split(WeakEntity<Browser>, workspace_host::NativeSplit),
    Outside(Option<ScreenPoint>),
    Unavailable,
}
#[cfg(windows)]
struct ArmedPane {
    drag: workspace_host::PaneTitleDrag,
    native: isize,
    native_input: bool,
    preview: navigation::TabDragPreview,
    overlay: std::rc::Weak<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>,
}
#[cfg(windows)]
struct ArmedFolderTab {
    drag: workspace_host::FolderTabDrag,
    native: isize,
    native_input: bool,
    preview: navigation::TabDragPreview,
    overlay: std::rc::Weak<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>,
}
// Weak only: the exact on_drag view is owned by GPUI's current AnyDrag, not this registry.
struct PreviewBinding {view:WeakEntity<navigation::TabDragPreview>,handled:Rc<Cell<bool>>}
#[derive(Default)]
struct Registry {
    strips: HashMap<EntityId, Strip>,
    armed: Option<Armed>,
    keys: Option<Subscription>,
    preview: Option<PreviewBinding>,
    #[cfg(windows)]
    pane: Option<ArmedPane>,
    #[cfg(windows)]
    folder_tab: Option<ArmedFolderTab>,
    #[cfg(windows)]
    split_preview: Option<(WeakEntity<Browser>, u64)>,
    #[cfg(windows)]
    folder_hover: Option<WeakEntity<Browser>>,
}
impl Global for Registry {}

// Process-local identity of the existing handled Rc, valid only for this live
// gesture. No counter, retained Browser lease or extra preview ownership.
type ProbeGesture=(EntityId,u64,usize);
fn gesture_token(handled:&Rc<Cell<bool>>)->usize {Rc::as_ptr(handled) as usize}
fn probe_gesture(drag:&navigation::TabDrag)->ProbeGesture {
    (drag.source.entity_id(),drag.session,gesture_token(&drag.handled))
}
pub(crate) fn observe_lifecycle(reason:&'static str,sample:&'static str,owner:EntityId,
    gesture:Option<ProbeGesture>,w:&Window,cx:&App) {
    if crate::TRACE.get().is_none(){return;}
    let registry=cx.try_global::<Registry>();
    let armed=registry.and_then(|r|r.armed.as_ref());
    let preview=registry.and_then(|r|r.preview.as_ref());
    let gesture=gesture.or_else(||armed.map(|a|probe_gesture(&a.drag)));
    if gesture.is_none()&&!cx.has_active_drag()&&reason=="inactive_render"{return;}
    record(serde_json::json!({"event":"tab_drag_lifecycle","reason":reason,"sample":sample,
        "owner":format!("{owner:?}"),"window":format!("{:?}",w.window_handle().window_id()),
        "window_active":w.is_window_active(),"active":cx.has_active_drag(),
        "source":gesture.map(|g|format!("{:?}",g.0)),"session":gesture.map(|g|g.1),"gesture":gesture.map(|g|g.2),
        "armed":armed.is_some(),"armed_source":armed.map(|a|format!("{:?}",a.drag.source.entity_id())),
        "armed_session":armed.map(|a|a.drag.session),"armed_gesture":armed.map(|a|gesture_token(&a.drag.handled)),
        "armed_handled":armed.map(|a|a.drag.handled.get()),"armed_canceled":armed.map(|a|a.canceled.get()),
        "preview_alive":preview.is_some_and(|p|p.view.upgrade().is_some()),
        "preview_gesture":preview.map(|p|gesture_token(&p.handled)),
        "preview_matches":gesture.is_some_and(|g|preview.is_some_and(|p|g.2==gesture_token(&p.handled)))}));
}

#[cfg(test)]
mod diagnostic_identity_tests {
    use super::gesture_token;
    use std::{cell::Cell,rc::Rc};
    #[test]
    fn cloned_live_gesture_keeps_identity_without_retaining_it() {
        let handled=Rc::new(Cell::new(false));let same=handled.clone();
        let before=Rc::strong_count(&handled);
        assert_eq!(gesture_token(&handled),gesture_token(&same));
        assert_eq!(Rc::strong_count(&handled),before);
    }
    #[test]
    fn equal_unhandled_values_in_live_gestures_are_distinct() {
        let first=Rc::new(Cell::new(false));let second=Rc::new(Cell::new(false));
        assert_ne!(gesture_token(&first),gesture_token(&second));
        assert!(!first.get()&&!second.get());
    }
    #[test]
    fn handled_and_cancel_observations_do_not_change_gesture_identity() {
        let handled=Rc::new(Cell::new(false));let before=gesture_token(&handled);
        handled.set(true);
        assert_eq!(gesture_token(&handled),before);assert!(handled.get());
    }
}

// Opt-in app-owned observations only. GPUI's private pending_mouse_down is not
// exposed here: an input receipt or an in-bounds point is not a pending/drag ACK.
fn probe(phase:&'static str,sample:&'static str,owner:EntityId,position:Point<Pixels>,cx:&App) {
    if crate::TRACE.get().is_none(){return;}
    let registry=cx.try_global::<Registry>();
    record(serde_json::json!({"event":"tab_drag_probe","phase":phase,"sample":sample,
        "owner":format!("{owner:?}"),"position":[f32::from(position.x),f32::from(position.y)],
        "active":cx.has_active_drag(),
        "armed_session":registry.and_then(|r|r.armed.as_ref()).map(|a|a.drag.session),
        "armed_owner_matches":registry.and_then(|r|r.armed.as_ref()).is_some_and(|a|a.drag.source.entity_id()==owner),
        "preview_alive":registry.and_then(|r|r.preview.as_ref()).is_some_and(|p|p.view.upgrade().is_some()),
        "gpui_pending":"unavailable_private_field"}));
}
fn observe_input(phase:&'static str,owner:EntityId,position:Point<Pixels>,w:&mut Window,cx:&mut App) {
    if crate::TRACE.get().is_none(){return;}
    probe(phase,"capture",owner,position,cx);
    w.defer(cx,move|_,cx|probe(phase,"post_dispatch",owner,position,cx));
}
pub(crate) fn observe_tab_down(session:u64,e:&MouseDownEvent,_:&mut Window,cx:&mut App) {
    if crate::TRACE.get().is_some(){
        record(serde_json::json!({"event":"tab_drag_probe_hit","session":session,
            "position":[f32::from(e.position.x),f32::from(e.position.y)],
            "active":cx.has_active_drag(),"gpui_pending":"unavailable_private_field"}));
    }
}

fn ensure_registry(cx:&mut App) {
    if cx.try_global::<Registry>().is_some(){return;}
    cx.set_global(Registry::default());
    // The strip is a sibling of the focused content. Its dispatch-tree key listener
    // cannot see Escape from every page; intercept only live gestures in this window.
    let keys=cx.intercept_keystrokes(|e,w,cx| {
        if e.keystroke.key!="escape"{return;}
        let window=w.window_handle().window_id();
        let owners=cx.global::<Registry>().strips.values().filter(|s|s.window==window)
            .map(|s|s.owner.clone()).collect::<Vec<_>>();
        let mut changed=false;
        for owner in owners {changed|=owner.update(cx,|s,cx|s.cancel_pointer_gestures("escape_intercept",w,cx)).unwrap_or(false);}
        if changed{cx.stop_propagation();}
    });
    cx.global_mut::<Registry>().keys=Some(keys);
}

pub(crate) fn arm(drag:&navigation::TabDrag,w:&Window,cx:&mut App) {
    observe_lifecycle("on_drag","arm_entry",drag.source.entity_id(),Some(probe_gesture(drag)),w,cx);
    if crate::TRACE.get().is_some(){record(serde_json::json!({"event":"tab_drag_probe_arm","phase":"entry","session":drag.session,"active":cx.has_active_drag()}));}
    ensure_registry(cx);
    #[cfg(windows)]
    {
        let registry = cx.global_mut::<Registry>();
        registry.pane = None;
        registry.folder_tab = None;
        update_split_preview(None, cx);
        update_folder_hover(None, cx);
    }
    let strip=cx.global::<Registry>().strips.get(&drag.source.entity_id()).map(|s|(s.bounds,s.native));
    if let Some((strip,native))=strip {
        let registry=cx.global_mut::<Registry>();
        if let Some(old)=registry.armed.take(){old.canceled.set(true);}
        registry.armed=Some(Armed{drag:drag.clone(),strip,native,canceled:Rc::new(Cell::new(false)),
            #[cfg(windows)] native_input: native_mouse_down(),
        });
    }
    if crate::TRACE.get().is_some(){record(serde_json::json!({"event":"tab_drag_probe_arm","phase":"return","session":drag.session,"armed":cx.global::<Registry>().armed.is_some()}));}
    observe_lifecycle("on_drag","arm_return",drag.source.entity_id(),Some(probe_gesture(drag)),w,cx);
}
/// Bind only the newly constructed GPUI preview. No strong view handle escapes
/// the on_drag return; non-left release, stop and replacement drop that handle.
pub(crate) fn bind_preview(drag:&navigation::TabDrag,view:&Entity<navigation::TabDragPreview>,w:&Window,cx:&mut App) {
    cx.global_mut::<Registry>().preview=Some(PreviewBinding{view:view.downgrade(),handled:drag.handled.clone()});
    #[cfg(windows)]
    if let Some(overlay) = view.read(cx).overlay.clone() {
        if native_mouse_down() && let Some(cursor) = cursor_position() {
            let native = host_search::native_window_handle(w);
            let scale = screen_scale(w);
            let preview = view.read(cx);
            let left = f32::from(w.mouse_position().x) - preview.pick_x;
            let top = f32::from(w.mouse_position().y) - preview.pick_y;
            let capture = (left >= 0. && top >= 0.
                && left + preview.face_width() <= f32::from(w.viewport_size().width))
                .then_some(ScreenPoint { x: (left * scale).round() as i32, y: (top * scale).round() as i32 });
            overlay.borrow_mut().show_tab(native, cursor, scale, preview, capture, cx);
        }
        follow_native_cursor(drag.source.entity_id(), Rc::downgrade(&overlay), w, cx);
    }
    if crate::TRACE.get().is_some(){record(serde_json::json!({"event":"tab_drag_probe_bind","session":drag.session,"active":cx.has_active_drag()}));}
    observe_lifecycle("on_drag","preview_bound",drag.source.entity_id(),Some(probe_gesture(drag)),w,cx);
}
pub(crate) fn preview_width(drag:&navigation::TabDrag,cx:&App)->Option<f32>{
    let binding=cx.try_global::<Registry>()?.preview.as_ref()?;
    if !Rc::ptr_eq(&binding.handled,&drag.handled){return None;}Some(binding.view.upgrade()?.read(cx).width)
}
pub(crate) fn preview_pick_x(drag:&navigation::TabDrag,cx:&App)->Option<f32>{
    let binding=cx.try_global::<Registry>()?.preview.as_ref()?;
    if !Rc::ptr_eq(&binding.handled,&drag.handled){return None;}Some(binding.view.upgrade()?.read(cx).pick_x)
}
fn same_live_preview<T>(view:Option<T>,armed:&Rc<Cell<bool>>,bound:&Rc<Cell<bool>>)->bool {
    view.is_some() && Rc::ptr_eq(armed, bound)
}
/// Read-only paint query. No tab is removed or recreated while dragging.
pub(crate) fn source_placeholder(owner:EntityId,session:u64,cx:&App)->bool {
    cx.try_global::<Registry>().is_some_and(|r|r.armed.as_ref().is_some_and(|a|
        r.preview.as_ref().is_some_and(|p|
            same_live_preview(p.view.upgrade(), &a.drag.handled, &p.handled))
        && placeholder_visible(cx.has_active_drag(), a.drag.source.entity_id()==owner,
            a.drag.session==session, a.drag.handled.get(), a.canceled.get())))
}
fn placeholder_visible(drag_active:bool, same_source:bool, same_session:bool,
    handled:bool, canceled:bool)->bool {
    drag_active && same_source && same_session && !handled && !canceled
}

#[cfg(test)]
mod placeholder_tests {
    use super::placeholder_visible;
    #[test]
    fn only_the_live_unconsumed_exact_source_slot_becomes_a_placeholder() {
        for bits in 0..32 {
            let active = bits & 1 != 0;
            let source = bits & 2 != 0;
            let session = bits & 4 != 0;
            let handled = bits & 8 != 0;
            let canceled = bits & 16 != 0;
            assert_eq!(placeholder_visible(active, source, session, handled, canceled), bits == 7);
        }
    }
}

#[cfg(test)]
mod preview_lifetime_tests {
    use super::{same_live_preview, placeholder_visible};
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn ended_preview_cannot_be_revived_by_file_or_pin_drag() {
        // Rc weak lifetime is an inert handle seam; real GPUI release remains an integration test.
        for _termination in ["non_left_mouse_up", "stop_active_drag", "replacement"] {
            for _unrelated in ["FileDrag", "PinDrag"] {
                let view = Rc::new(());
                let weak = Rc::downgrade(&view);
                let handled = Rc::new(Cell::new(false));
                assert!(same_live_preview(weak.upgrade(), &handled, &handled));
                drop(view);
                let _other_view = Rc::new(());
                assert!(!same_live_preview(weak.upgrade(), &handled, &handled));
            }
        }
    }

    #[test]
    fn distinct_gestures_with_identical_unhandled_values_do_not_match() {
        let armed = Rc::new(Cell::new(false));
        let another = Rc::new(Cell::new(false));
        assert!(!same_live_preview(Some(()), &armed, &another));
        assert!(!same_live_preview::<()>(None, &armed, &armed));
    }

    #[test]
    fn a_successor_tab_preview_is_live_without_reviving_its_predecessor() {
        let old = Rc::new(());
        let old_weak = Rc::downgrade(&old);
        let old_handled = Rc::new(Cell::new(false));
        drop(old);
        let next = Rc::new(());
        let next_weak = Rc::downgrade(&next);
        let next_handled = Rc::new(Cell::new(false));
        assert!(!same_live_preview(old_weak.upgrade(), &old_handled, &old_handled));
        assert!(!same_live_preview(next_weak.upgrade(), &old_handled, &next_handled));
        assert!(same_live_preview(next_weak.upgrade(), &next_handled, &next_handled));
    }

    #[test]
    fn live_preview_still_requires_active_owner_session_and_unconsumed_arm() {
        let handled = Rc::new(Cell::new(false));
        assert!(same_live_preview(Some(()), &handled, &handled));
        for bits in 0..32 {
            let row = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0, bits & 16 != 0);
            let visible = same_live_preview(Some(()), &handled, &handled)
                && placeholder_visible(row.0, row.1, row.2, row.3, row.4);
            assert_eq!(visible, bits == 7);
        }
    }
}

pub(crate) fn cancel(owner:EntityId,cx:&mut App)->bool {
    let Some(registry)=cx.try_global::<Registry>()else{return false;};
    #[cfg(windows)]
    if registry.pane.as_ref().is_some_and(|pane| pane.drag.owner().entity_id() == owner
        && pane.overlay.strong_count() != 0)
    {
        cx.global_mut::<Registry>().pane = None;
        update_split_preview(None, cx);
        update_folder_hover(None, cx);
        return true;
    }
    #[cfg(windows)]
    if registry.folder_tab.as_ref().is_some_and(|ft| ft.drag.owner().entity_id() == owner
        && ft.overlay.strong_count() != 0)
    {
        cx.global_mut::<Registry>().folder_tab = None;
        update_split_preview(None, cx);
        update_folder_hover(None, cx);
        return true;
    }
    if !registry.armed.as_ref().is_some_and(|a|a.drag.source.entity_id()==owner){return false;}
    if let Some(armed)=cx.global_mut::<Registry>().armed.take(){armed.canceled.set(true);}
    #[cfg(windows)]
    {
        update_split_preview(None, cx);
        update_folder_hover(None, cx);
    }
    true
}

#[cfg(windows)]
pub(crate) fn arm_pane(drag: workspace_host::PaneTitleDrag, label: String, kind: TabKind,
    theme: ThemeSnapshot, pick: Point<Pixels>, overlay: &Rc<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>,
    w: &Window, cx: &mut App)
{
    ensure_registry(cx);
    let owner = drag.owner().entity_id();
    let show_icon = drag.owner().upgrade().is_some_and(|owner|
        owner.read(cx).preferences.read(cx).prefs.workspace.show_tab_icons);
    let weak_overlay = Rc::downgrade(overlay);
    let registry = cx.global_mut::<Registry>();
    registry.armed = None;
    registry.folder_tab = None;
    let native_input = native_mouse_down();
    let native = host_search::native_window_handle(w);
    let preview = navigation::TabDragPreview {
        show_icon,
        label, kind, drive_letter: None, active: true, width: 192., show_separator: false, theme,
        pick_x: f32::from(pick.x).clamp(12., 124.), pick_y: f32::from(pick.y), overlay: None,
    };
    registry.pane = Some(ArmedPane { drag, native, native_input, preview, overlay: weak_overlay.clone() });
    follow_native_cursor(owner, weak_overlay, w, cx);
}

#[cfg(windows)]
pub(crate) fn arm_folder_tab(
    drag: workspace_host::FolderTabDrag,
    label: String,
    theme: ThemeSnapshot,
    pick: Point<Pixels>,
    overlay: &Rc<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>,
    w: &Window,
    cx: &mut App,
) {
    ensure_registry(cx);
    let owner = drag.owner().entity_id();
    let show_icon = drag.owner().upgrade().is_some_and(|owner|
        owner.read(cx).preferences.read(cx).prefs.workspace.show_tab_icons);
    let weak_overlay = Rc::downgrade(overlay);
    {
        let registry = cx.global_mut::<Registry>();
        registry.armed = None;
        registry.pane = None;
    }
    update_split_preview(None, cx);
    update_folder_hover(None, cx);
    let native_input = native_mouse_down();
    let native = host_search::native_window_handle(w);
    let preview = navigation::TabDragPreview {
        show_icon,
        label,
        kind: TabKind::Directory,
        drive_letter: None,
        active: true,
        width: 192.,
        show_separator: false,
        theme,
        pick_x: f32::from(pick.x).clamp(12., 124.),
        pick_y: f32::from(pick.y),
        overlay: None,
    };
    cx.global_mut::<Registry>().folder_tab = Some(ArmedFolderTab {
        drag,
        native,
        native_input,
        preview,
        overlay: weak_overlay.clone(),
    });
    follow_native_cursor(owner, weak_overlay, w, cx);
}

#[cfg(windows)]
fn follow_native_cursor(owner: EntityId,
    overlay: std::rc::Weak<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>, w: &Window, cx: &mut App)
{
    if !native_mouse_down() { return; }
    let window = w.window_handle();
    let native = host_search::native_window_handle(w);
    // Windows can cease sending move events to the capture owner over another
    // GPUI window. While the button is held, the screen cursor is authoritative.
    cx.spawn(async move |cx| {
        let mut previous = None;
        loop {
            Timer::after(Duration::from_millis(16)).await;
            if overlay.strong_count() == 0 { break; }
            let down = native_mouse_down();
            let mut screen = ScreenPoint::default();
            if unsafe { GetCursorPos(&mut screen) } == 0 { break; }
            if down && previous == Some(screen) { continue; }
            previous = Some(screen);
            let mut point = screen;
            if unsafe { ScreenToClient(native, &mut point) } == 0 { break; }
            if !window.update(cx, |_, w, cx| {
                if !w.is_window_active() || !cx.has_active_drag() { return false; }
                let scale = screen_scale(w);
                if scale <= 0. { return false; }
                let position = gpui::point(px(point.x as f32 / scale), px(point.y as f32 / scale));
                if !down {
                    // Native mouse-up normally wins. Capture can also end
                    // without a move or up event reaching the origin.
                    let target = pointer_target(native, screen, cx);
                    if matches!(
                        target,
                        DropTarget::Join(_)
                            | DropTarget::FolderStrip(..)
                            | DropTarget::Split(..)
                            | DropTarget::Outside(_)
                    ) && (finish_folder_tab(owner, position, w, cx)
                        || finish_pane(owner, position, w, cx)
                        || finish_tab(owner, position, w, cx))
                    {
                        cx.stop_active_drag(w);
                    }
                    update_split_preview(None, cx);
                    update_folder_hover(None, cx);
                    return false;
                }
                track_pointer(owner, position, w, cx);
                true
            }).unwrap_or(false) { break; }
        }
    }).detach();
}

#[cfg(windows)]
fn track_pointer(owner: EntityId, position: Point<Pixels>, w: &Window, cx: &mut App) {
    let Some(registry) = cx.try_global::<Registry>() else { return; };
    if !cx.has_active_drag() { return; }
    let scale = screen_scale(w);
    let Some(strip) = registry.strips.get(&owner).filter(|strip| strip.window == w.window_handle().window_id()) else { return; };
    if let Some(pane) = registry.pane.as_ref().filter(|pane| pane.drag.owner().entity_id() == owner)
        && let Some(overlay) = pane.overlay.upgrade()
        && let Some(cursor) = screen_position(pane.native, position, scale)
    {
        let mut overlay = overlay.borrow_mut();
        let target = pointer_target(pane.native, cursor, cx);
        let show_content = matches!(target, DropTarget::Local) && pane.drag.over_grid(position, cx);
        if show_content {
            overlay.hide_tab();
        } else {
            overlay.show_tab(pane.native, cursor, scale, &pane.preview, None, cx);
        }
        let target = match target {
            DropTarget::Join(join) => Some(join),
            DropTarget::Local if strip.bounds.contains(&position) => join_at(strip, position, cx),
            _ => None,
        };
        mark_target(&mut overlay, target, registry);
        return;
    }
    if let Some(ft) = registry.folder_tab.as_ref().filter(|ft| ft.drag.owner().entity_id() == owner && !ft.drag.handled.get())
        && let Some(overlay) = ft.overlay.upgrade()
        && let Some(cursor) = screen_position(ft.native, position, scale)
    {
        let target = pointer_target(ft.native, cursor, cx);
        let split = match &target {
            DropTarget::Split(dest, split) => Some((dest.clone(), split.clone())),
            _ => None,
        };
        let folder_hover = match &target {
            DropTarget::FolderStrip(dest, folder_target) => Some((dest.clone(), *folder_target)),
            _ => None,
        };
        {
            let mut overlay = overlay.borrow_mut();
            if matches!(target, DropTarget::Local) {
                overlay.hide_tab();
            } else {
                overlay.show_tab(ft.native, cursor, scale, &ft.preview, None, cx);
            }
            let join_target = match target {
                DropTarget::Join(join) => Some(join),
                DropTarget::Local if strip.bounds.contains(&position) => join_at(strip, position, cx),
                _ => None,
            };
            mark_target(&mut overlay, join_target, registry);
        }
        update_split_preview(split, cx);
        update_folder_hover(folder_hover, cx);
        return;
    }
    let Some(armed) = registry.armed.as_ref().filter(|armed| armed.drag.source.entity_id() == owner
        && !armed.drag.handled.get() && !armed.canceled.get()) else { return; };
    let Some(preview) = registry.preview.as_ref().filter(|preview| Rc::ptr_eq(&preview.handled, &armed.drag.handled))
        .and_then(|preview| preview.view.upgrade()) else { return; };
    let preview = preview.read(cx);
    let Some(overlay) = &preview.overlay else { return; };
    let Some(cursor) = screen_position(armed.native, position, scale) else { return; };
    let target = pointer_target(armed.native, cursor, cx);
    let can_move_single = workspace_host::can_split_drag(&armed.drag, cx);
    let split = match &target {
        DropTarget::Split(owner, split) if can_move_single =>
            Some((owner.clone(), split.clone())),
        _ => None,
    };
    let folder_hover = match &target {
        DropTarget::FolderStrip(dest, folder_target) if can_move_single =>
            Some((dest.clone(), *folder_target)),
        _ => None,
    };
    {
        let mut overlay = overlay.borrow_mut();
        overlay.show_tab(armed.native, cursor, scale, preview, None, cx);
        mark_target(&mut overlay, if let DropTarget::Join(join) = target { Some(join) } else { None }, registry);
    }
    update_split_preview(split, cx);
    update_folder_hover(folder_hover, cx);
}

#[cfg(windows)]
fn update_folder_hover(
    target: Option<(WeakEntity<Browser>, workspace_host::FolderTabTarget)>,
    cx: &mut App,
) {
    let next = target.as_ref().map(|(owner, _)| owner.clone());
    let old = std::mem::replace(&mut cx.global_mut::<Registry>().folder_hover, next);
    if let Some(old_owner) = old
        && !target.as_ref().is_some_and(|(next, _)| next.entity_id() == old_owner.entity_id())
    {
        let _ = old_owner.update(cx, |s, cx| workspace_host::native_folder_hover(s, None, cx));
    }
    if let Some((owner, folder_target)) = target {
        let _ = owner.update(cx, |s, cx| workspace_host::native_folder_hover(s, Some(folder_target), cx));
    }
}

#[cfg(windows)]
fn update_split_preview(target: Option<(WeakEntity<Browser>, workspace_host::NativeSplit)>, cx: &mut App) {
    let next = target.as_ref().map(|(owner, split)| (owner.clone(), split.session));
    let old = std::mem::replace(&mut cx.global_mut::<Registry>().split_preview, next);
    if let Some((owner, session)) = old
        && !target.as_ref().is_some_and(|(next, split)| next.entity_id() == owner.entity_id() && session == split.session)
    {
        let _ = owner.update(cx, |s, cx| workspace_host::native_preview(s, session, None, cx));
    }
    if let Some((owner, split)) = target {
        let _ = owner.update(cx, |s, cx| workspace_host::native_preview(s, split.session, Some(&split), cx));
    }
}

#[cfg(windows)]
fn mark_target(overlay: &mut crate::tab_drag_overlay::Overlay, target: Option<Join>, registry: &Registry) {
    if let Some(target) = target
        && let Some(strip) = registry.strips.get(&target.owner.entity_id())
        && let Some(top) = screen_position(strip.native, gpui::point(target.x, strip.bounds.top() + px(5.)), strip.scale)
    {
        let height = (f32::from(strip.bounds.size.height - px(10.)) * strip.scale).round() as i32;
        overlay.mark(strip.native, top, height, strip.scale, strip.accent);
    } else {
        overlay.clear_mark();
    }
}

pub(crate) fn surface(owner:WeakEntity<Browser>, accent: u32)->AnyElement {
    let measure=owner.clone();
    canvas(move|bounds,w,cx| {
        ensure_registry(cx);
        let registry=cx.global_mut::<Registry>();
        registry.strips.retain(|_,s|s.owner.upgrade().is_some());
        registry.strips.insert(measure.entity_id(), Strip {
            owner: measure.clone(), window: w.window_handle().window_id(), bounds,
            native: host_search::native_window_handle(w), scale: screen_scale(w), accent,
        });
    },move|bounds,_,w,_| {
        let observed_owner=owner.entity_id();
        w.on_mouse_event(move|e:&MouseDownEvent,phase,w,cx| {
            if phase==DispatchPhase::Capture&&e.button==MouseButton::Left&&bounds.contains(&e.position){
                observe_input("strip_left_down",observed_owner,e.position,w,cx);
            }
        });
        w.on_mouse_event(move|e:&MouseMoveEvent,phase,w,cx| {
            if phase==DispatchPhase::Capture&&e.pressed_button==Some(MouseButton::Left){
                if bounds.contains(&e.position) { observe_input("strip_left_move",observed_owner,e.position,w,cx); }
                #[cfg(windows)]
                track_pointer(observed_owner, e.position, w, cx);
            }
        });
        w.on_mouse_event(move|e:&MouseUpEvent,phase,w,cx| {
            if phase==DispatchPhase::Capture&&e.button==MouseButton::Left&&bounds.contains(&e.position){
                observe_input("strip_left_up",observed_owner,e.position,w,cx);
            }
        });
        let owner=owner.clone();
        w.on_mouse_event(move|e:&MouseUpEvent,phase,w,cx| {
            if phase!=DispatchPhase::Capture||e.button!=MouseButton::Left{return;}
            #[cfg(windows)]
            if finish_folder_tab(owner.entity_id(), e.position, w, cx) { return; }
            #[cfg(windows)]
            if finish_pane(owner.entity_id(), e.position, w, cx) { return; }
            finish_tab(owner.entity_id(), e.position, w, cx);
        });
    }).absolute().size_full().into_any_element()
}

fn finish_tab(owner: EntityId, position: Point<Pixels>, w: &mut Window, cx: &mut App) -> bool {
    observe_lifecycle("left_release", "release_capture", owner, None, w, cx);
    let Some(registry) = cx.try_global::<Registry>() else { return false; };
    let Some(armed) = registry.armed.as_ref() else { return false; };
    if !cx.has_active_drag() || armed.drag.handled.get() || armed.canceled.get() { return false; }
    let same_owner = armed.drag.source.entity_id() == owner;
    let mut target = DropTarget::Unavailable;
    if same_owner && w.is_window_active() {
        target = drop_target(armed.native, position, screen_scale(w), cx);
        #[cfg(windows)]
        if armed.native_input && let Some(screen) = cursor_position() {
            target = pointer_target(armed.native, screen, cx);
        }
    } else if !same_owner {
        #[cfg(windows)]
        if let Some(strip) = registry.strips.get(&owner).filter(|strip| strip.window == w.window_handle().window_id()) {
            target = receiver_target(strip, position, cx);
        }
    }
    let pick_x = preview_pick_x(&armed.drag, cx).unwrap_or(0.);
    let source_scale = registry.strips.get(&armed.drag.source.entity_id()).map_or(1., |strip| strip.scale);
    let arrival = match &target {
        DropTarget::Join(join) => registry.strips.get(&join.owner.entity_id())
            .map(|strip| join.cursor_x - pick_x * source_scale / strip.scale),
        _ => None,
    };
    let dx = f32::from((armed.strip.left() - position.x).max(px(0.)).max(position.x - armed.strip.right()));
    let dy = f32::from((armed.strip.top() - position.y).max(px(0.)).max(position.y - armed.strip.bottom()));
    #[cfg(windows)]
    let split = matches!(target, DropTarget::Split(..) | DropTarget::FolderStrip(..))
        && workspace_host::can_split_drag(&armed.drag, cx);
    #[cfg(not(windows))]
    let split = false;
    let accepted = split || matches!(target, DropTarget::Join(_)) || matches!(target, DropTarget::Outside(_))
        && crate::interaction_policy::detach_release(false, false, dx.hypot(dy), false);
    #[cfg(windows)]
    {
        update_split_preview(None, cx);
        update_folder_hover(None, cx);
    }
    if !accepted { return false; }
    let armed = cx.global_mut::<Registry>().armed.take().unwrap();
    armed.drag.handled.set(true);
    cx.stop_propagation();
    w.defer(cx, move |w, cx| {
        observe_lifecycle("left_release", "release_defer", armed.drag.source.entity_id(), Some(probe_gesture(&armed.drag)), w, cx);
        #[cfg(windows)]
        if let DropTarget::FolderStrip(dest, folder_target) = target {
            workspace_host::native_drop_top_tab(&armed.drag, &dest, folder_target, cx);
            return;
        }
        #[cfg(windows)]
        if let DropTarget::Split(owner, split) = target {
            workspace_host::drop_native_tab(&armed.drag, &owner, split, cx);
            return;
        }
        let _ = armed.drag.source.update(cx, |s, cx| match target {
            DropTarget::Join(join) => {
                record(serde_json::json!({"event":"tab_cross_window_release", "session":armed.drag.session,"before":join.before}));
                workspace_host::join_dragged_tab(s, armed.drag.clone(), join.owner, join.before, arrival, cx);
            }
            DropTarget::Outside(point) => {
                record(serde_json::json!({"event":"tab_tear_off_release", "session":armed.drag.session,
                    "cursor":point.map(|point| [point.x, point.y])}));
                workspace_host::tear_off_dragged_tab(s, armed.drag.clone(), point, cx);
            }
            _ => {}
        });
    });
    true
}

#[cfg(windows)]
fn finish_pane(owner: EntityId, position: Point<Pixels>, w: &Window, cx: &mut App) -> bool {
    let Some(registry) = cx.try_global::<Registry>() else { return false; };
    let Some(pane) = registry.pane.as_ref() else { return false; };
    if !cx.has_active_drag() { return false; }
    let same_owner = pane.drag.owner().entity_id() == owner;
    let target = if same_owner && w.is_window_active() {
        if pane.native_input && let Some(screen) = cursor_position() {
            pointer_target(pane.native, screen, cx)
        } else {
            drop_target(pane.native, position, screen_scale(w), cx)
        }
    } else if same_owner {
        DropTarget::Unavailable
    } else {
        // Windows may release capture over the receiving window. Its strip can
        // finish the same gesture when it receives the mouse-up first.
        let Some(join) = registry.strips.get(&owner)
            .filter(|strip| strip.window == w.window_handle().window_id() && strip.native != pane.native)
            .and_then(|strip| join_at(strip, position, cx)) else { return false; };
        DropTarget::Join(join)
    };
    let pane = cx.global_mut::<Registry>().pane.take().unwrap();
    let Some(overlay) = pane.overlay.upgrade() else { return false; };
    overlay.borrow_mut().hide_tab();
    overlay.borrow_mut().clear_mark();
    use workspace_host::PaneDrop;
    let destination = match target {
        DropTarget::Join(join) => Some(PaneDrop::OtherWindow(join.owner, join.before, Some(f32::from(join.x)))),
        DropTarget::Outside(point) => Some(PaneDrop::Desktop(point)),
        DropTarget::Local => cx.global::<Registry>().strips.get(&owner)
            .filter(|strip| strip.bounds.contains(&position))
            .and_then(|strip| join_at(strip, position, cx)).map(|join| PaneDrop::Local(join.before)),
        DropTarget::FolderStrip(..) | DropTarget::Split(..) | DropTarget::Unavailable => None,
    };
    let Some(destination) = destination else { return false; };
    cx.stop_propagation();
    cx.defer(move |cx| workspace_host::drop_in_native_target(&pane.drag, destination, cx));
    true
}

#[cfg(windows)]
fn finish_folder_tab(owner: EntityId, position: Point<Pixels>, w: &Window, cx: &mut App) -> bool {
    let Some(registry) = cx.try_global::<Registry>() else { return false; };
    let Some(ft) = registry.folder_tab.as_ref() else { return false; };
    if !cx.has_active_drag() || ft.drag.handled.get() {
        return false;
    }
    let same_owner = ft.drag.owner().entity_id() == owner;
    let target = if same_owner && w.is_window_active() {
        if ft.native_input && let Some(screen) = cursor_position() {
            pointer_target(ft.native, screen, cx)
        } else {
            drop_target(ft.native, position, screen_scale(w), cx)
        }
    } else if same_owner {
        DropTarget::Unavailable
    } else {
        let Some(strip) = registry.strips.get(&owner)
            .filter(|strip| strip.window == w.window_handle().window_id() && strip.native != ft.native)
        else { return false; };
        receiver_target(strip, position, cx)
    };
    let ft = cx.global_mut::<Registry>().folder_tab.take().unwrap();
    if let Some(overlay) = ft.overlay.upgrade() {
        let mut overlay = overlay.borrow_mut();
        overlay.hide_tab();
        overlay.clear_mark();
    }
    update_split_preview(None, cx);
    update_folder_hover(None, cx);
    use workspace_host::PaneDrop;
    match target {
        DropTarget::Join(join) => {
            ft.drag.handled.set(true);
            cx.stop_propagation();
            let dest = PaneDrop::OtherWindow(join.owner, join.before, Some(f32::from(join.x)));
            cx.defer(move |cx| workspace_host::drop_folder_tab_in_native_target(&ft.drag, dest, cx));
            true
        }
        DropTarget::FolderStrip(dest, folder_target) => {
            ft.drag.handled.set(true);
            cx.stop_propagation();
            cx.defer(move |cx| {
                workspace_host::drop_folder_tab_to_native_folder_strip(&ft.drag, &dest, folder_target, cx);
            });
            true
        }
        DropTarget::Split(dest, split) => {
            ft.drag.handled.set(true);
            cx.stop_propagation();
            cx.defer(move |cx| {
                workspace_host::drop_folder_tab_to_native_split(&ft.drag, &dest, split, cx);
            });
            true
        }
        DropTarget::Outside(point) => {
            ft.drag.handled.set(true);
            cx.stop_propagation();
            cx.defer(move |cx| {
                workspace_host::drop_folder_tab_in_native_target(&ft.drag, PaneDrop::Desktop(point), cx);
            });
            true
        }
        DropTarget::Local => {
            let local_join = cx.global::<Registry>().strips.get(&owner)
                .filter(|strip| strip.bounds.contains(&position))
                .and_then(|strip| join_at(strip, position, cx));
            if let Some(join) = local_join {
                ft.drag.handled.set(true);
                cx.stop_propagation();
                cx.defer(move |cx| {
                    workspace_host::drop_folder_tab_in_native_target(&ft.drag, PaneDrop::Local(join.before), cx);
                });
                true
            } else {
                // Let GPUI dispatch the local drop to folder-tab strips or split drop zones!
                false
            }
        }
        DropTarget::Unavailable => false,
    }
}

#[cfg(target_os="windows")]
fn join_at(strip: &Strip, position: Point<Pixels>, cx: &App) -> Option<Join> {
    if !strip.bounds.contains(&position) { return None; }
    let owner = strip.owner.upgrade()?;
    let target = owner.read(cx);
    if !target.is_primary || target.session_closing.is_some()
        || target.approved_chrome.batch_closing_tabs || target.tabs.len() >= fm_settings::TAB_LIMIT
        || target.workspace.as_ref().is_some_and(|b| b.embedded.is_some() || !b.ordinary_chrome)
    {
        return None;
    }
    let motion = target.functionality.insertion.borrow();
    let append = motion.tab_bounds(0).map_or(f32::from(strip.bounds.right()) - 48., |(left, _)| left);
    let mut join = Join { owner: strip.owner.clone(), before: None, x: px(append), cursor_x: f32::from(position.x) };
    if strip.bounds.contains(&position) {
        let x = f32::from(position.x);
        if let Some((index, left, width)) = target.tabs.iter().enumerate().find_map(|(index, tab)| {
            let (left, width) = motion.tab_bounds(tab.session.id)?;
            (x >= left && x < left + width).then_some((index, left, width))
        }) {
            let after = x >= left + width / 2.;
            join.x = px(if after { left + width } else { left });
            join.before = target.tabs.get(index + usize::from(after)).map(|tab| tab.session.id);
        }
    }
    join.x = join.x.max(strip.bounds.left() + px(2.)).min(strip.bounds.right() - px(2.));
    Some(join)
}

#[cfg(target_os="windows")]
fn drop_target(native: isize, position: Point<Pixels>, scale: f32, cx: &App) -> DropTarget {
    screen_position(native, position, scale).map_or(DropTarget::Unavailable, |point| pointer_target(native, point, cx))
}

fn screen_scale(window: &Window) -> f32 {
    // The vendored GPUI Window's scale factor already includes content zoom.
    window.scale_factor()
}

#[cfg(windows)]
#[link(name="user32")]
unsafe extern "system" {
    fn GetCursorPos(point: *mut ScreenPoint) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn ClientToScreen(hwnd:isize,point:*mut ScreenPoint)->i32;
    fn ScreenToClient(hwnd:isize,point:*mut ScreenPoint)->i32;
    fn WindowFromPoint(point:ScreenPoint)->isize;
    fn GetAncestor(hwnd:isize,flags:u32)->isize;
    fn GetWindowThreadProcessId(hwnd:isize,pid:*mut u32)->u32;
}

#[cfg(windows)]
fn cursor_position() -> Option<ScreenPoint> {
    let mut point = ScreenPoint::default();
    (unsafe { GetCursorPos(&mut point) } != 0).then_some(point)
}

#[cfg(windows)]
pub(crate) fn native_mouse_down() -> bool { (unsafe { GetAsyncKeyState(1) }) < 0 }

#[cfg(windows)]
fn screen_position(native: isize, position: Point<Pixels>, scale: f32) -> Option<ScreenPoint> {
    let x=f32::from(position.x)*scale;let y=f32::from(position.y)*scale;
    if !x.is_finite() || !y.is_finite() || native == 0 { return None; }
    let mut point=ScreenPoint{x:x.round()as i32,y:y.round()as i32};
    (unsafe { ClientToScreen(native, &mut point) } != 0).then_some(point)
}

#[cfg(windows)]
fn pointer_target(native: isize, mut point: ScreenPoint, cx: &App) -> DropTarget {
    let mut pid=0;
    unsafe {
        let root=GetAncestor(WindowFromPoint(point),2);
        if root==0{return DropTarget::Outside(Some(point));}
        if root==native{return DropTarget::Local;}
        GetWindowThreadProcessId(root,&mut pid);
        if pid!=std::process::id(){return DropTarget::Outside(Some(point));}
        let Some(strip)=cx.global::<Registry>().strips.values().find(|strip|strip.native==root)
            else {return DropTarget::Unavailable;};
        if ScreenToClient(root,&mut point)==0 || strip.scale<=0. {return DropTarget::Unavailable;}
        let logical=gpui::point(px(point.x as f32/strip.scale),px(point.y as f32/strip.scale));
        receiver_target(strip, logical, cx)
    }
}

#[cfg(windows)]
fn receiver_target(strip: &Strip, point: Point<Pixels>, cx: &App) -> DropTarget {
    if let Some(join) = join_at(strip, point, cx) { return DropTarget::Join(join); }
    let Some(owner) = strip.owner.upgrade() else { return DropTarget::Unavailable };
    if let Some(target) = workspace_host::native_folder_strip(owner.read(cx), point, cx) {
        return DropTarget::FolderStrip(strip.owner.clone(), target);
    }
    workspace_host::native_split(owner.read(cx), point)
        .map_or(DropTarget::Unavailable, |target| DropTarget::Split(strip.owner.clone(), target))
}
#[cfg(not(target_os="windows"))]
fn drop_target(_: isize, _: Point<Pixels>, _: f32, _: &App) -> DropTarget {
    DropTarget::Outside(None)
}

impl Browser {
    pub(crate) fn cancel_pointer_gestures(&mut self,reason:&'static str,w:&mut Window,cx:&mut Context<Self>)->bool {
        let gesture=if crate::TRACE.get().is_some(){cx.try_global::<Registry>().and_then(|r|r.armed.as_ref()).map(|a|probe_gesture(&a.drag))}else{None};
        observe_lifecycle(reason,"cancel_entry",cx.entity_id(),gesture,w,cx);
        let mut changed=cancel(cx.entity_id(),cx);
        changed|=self.sidebar_drag_cancel(cx);
        // Repainting an unfocused target window can follow a valid drop.
        // Its accepted work is already bound to the destination and source.
        if reason != "inactive_render" {
            changed |= self.cancel_collection_drop(cx);
        }
        changed|=self.directory_marquee_cancel(cx);
        changed|=workspace_host::cancel_width_resize(self,cx);
        changed|=workspace_host::cancel_pane_resize(self,cx);
        changed|=workspace_host::cancel_inspector_resize(self,cx);
        // Inactive peer windows may repaint while the source is dragging.
        // Only the active window, or a window with an owned gesture, cancels it.
        if w.is_window_active()||changed {
            if cx.stop_active_drag(w) {
                changed=true;self.navigation_drop_notice("拖放已取消".into(),cx);
            }
        }
        if changed{cx.notify();}
        observe_lifecycle(reason,"cancel_return",cx.entity_id(),gesture,w,cx);
        changed
    }
}

#[cfg(test)]
pub(crate) fn fixture_live_drag(cx:&App)->Option<navigation::TabDrag>{
    cx.try_global::<Registry>()?.armed.as_ref().map(|a|a.drag.clone())
}
