use super::*;
use crate::host_tags::TagDrag;
use crate::navigation::{PinDrag, TabDrag};
use super::super::pane_geometry::Rect;

#[derive(Clone)]
pub(crate) enum SidebarDestination {
    Cloud { revision: u64, directory: LocatedFile },
    RecycleBin,
    GlobalSearch,
}

#[derive(Clone)]
pub(crate) struct SidebarDrag {
    source: EntityId,
    session: u64,
    destination: SidebarDestination,
    label: String,
    icon: chrome_ui::Icon,
    theme: Entity<ThemeSnapshot>,
    offset: Point<Pixels>,
}

impl SidebarDrag {
    pub(crate) fn new(s: &Browser, destination: SidebarDestination, label: &str, icon: chrome_ui::Icon,
        cx: &Context<Browser>) -> Self {
        Self {
            source: cx.entity_id(), session: s.tabs[s.active].session.id, destination,
            label: label.to_owned(), icon, theme: s.theme.clone(), offset: Point::default(),
        }
    }

    pub(crate) fn preview(drag: &Self, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|_| Self { offset, ..drag.clone() })
    }
}

impl Render for SidebarDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.read(cx);
        let icon = self.icon.render(theme, 16., theme.accent).into_any_element();
        crate::navigation::reference_drag_chip_with_icon(&self.label, theme, icon, Some(self.offset))
    }
}

fn sidebar_source<'a>(s: &'a Browser, source: u64, owner: EntityId, cx: &'a App) -> Option<&'a Browser> {
    if source == owner.as_u64() { return Some(s); }
    s.tabs[s.active].panes.model.visible()
        .find(|peer| peer.entity_id().as_u64() == source)
        .map(|peer| peer.read(cx))
}

fn sidebar_content(s: &Browser, drag: &SidebarDrag, owner: EntityId, cx: &App) -> Option<PaneContent> {
    let source = sidebar_source(s, drag.source.as_u64(), owner, cx)?;
    let tab = &source.tabs[source.active];
    if tab.session.id != drag.session { return None; }
    match &drag.destination {
        SidebarDestination::RecycleBin => Some(PaneContent::RecycleBin),
        SidebarDestination::GlobalSearch => Some(PaneContent::GlobalSearch(tab.session.directory.clone())),
        SidebarDestination::Cloud { revision, directory } => {
            let catalog = source.cloud_locations_snapshot();
            let present = catalog.roots.iter().any(|root| root.directory == *directory)
                || catalog.custom.iter().any(|item| item.unavailable.is_none() && item.folder.directory == *directory);
            (source.operations.read(cx).user_operations && *revision == catalog.revision && present)
                .then(|| PaneContent::Folder(directory.clone()))
        }
    }
}

fn tag_content(s: &Browser, drag: &TagDrag, owner: EntityId, cx: &App) -> Option<PaneContent> {
    let source = sidebar_source(s, drag.owner, owner, cx)?;
    drag.scope_for(source).map(PaneContent::Tag)
}

fn captured_index(s: &Browser, drag: &TabDrag) -> Option<usize> {
    if s.session_closing.is_some() { return None; }
    s.tabs.iter().position(|tab| {
        tab.session.id == drag.session && tab.pending_tab_admission.is_none() && match tab.kind {
            TabKind::Directory => drag.bound.is_some() && tab.root_file == drag.bound && !tab.unavailable,
            TabKind::Home | TabKind::Recycle | TabKind::Search => true,
            _ => false,
        }
    })
}

fn tab_index(s: &Browser, drag: &TabDrag, owner: EntityId) -> Option<usize> {
    if drag.handled.get() || drag.source.entity_id() != owner { return None; }
    captured_index(s, drag)
}

fn captured_content(s: &Browser, drag: &TabDrag, index: usize) -> Option<PaneContent> {
    match s.tabs[index].kind {
        TabKind::Directory => drag.bound.clone().map(PaneContent::Folder),
        TabKind::Home => Some(PaneContent::Home),
        TabKind::Recycle => Some(PaneContent::RecycleBin),
        TabKind::Search => s.saved_tab(index).map(|tab| PaneContent::Search(Box::new(tab))),
        TabKind::Settings => None,
    }
}

fn pin_directory(s: &Browser, drag: &PinDrag, cx: &App) -> Option<LocatedFile> {
    if drag.directory == Some(false) { return None; }
    let captured = drag.original.iter().find(|pin| pin.id == drag.id && pin.unavailable.is_none())?;
    s.reference_drop_directory(drag.surface, drag.id, cx).filter(|file| *file == captured.directory)
}

fn current_plan(s: &Browser, session: u64, bounds: Bounds<Pixels>, point: Point<Pixels>) -> Option<DropPlan> {
    let tab = &s.tabs[s.active];
    if tab.session.id != session || s.session_closing.is_some() || tab.kind == TabKind::Settings
        || s.profile_compat.open || !bounds.contains(&point) { return None; }
    let local = point - bounds.origin;
    let plan = if tab.kind == TabKind::Home && tab.panes.model.geometry.layout == Layout::Single {
        pane_drop_geometry::plan_on_home
    } else {
        pane_drop_geometry::plan
    };
    plan(&tab.panes.model.geometry,
        f32::from(bounds.size.width), f32::from(bounds.size.height), f32::from(local.x), f32::from(local.y))
}

pub(super) struct Preview {
    plan: DropPlan,
    from: Rect,
    started: Instant,
    external: bool,
}

impl Preview {
    fn progress(&self, reduce_motion: bool) -> f32 {
        if reduce_motion { 1. } else { (self.started.elapsed().as_secs_f32() / 0.12).min(1.) }
    }

    fn rect(&self, emphasis: f32) -> Rect {
        let to = self.plan.preview;
        let between = |a: f32, b: f32| a + (b - a) * emphasis;
        Rect { x: between(self.from.x, to.x), y: between(self.from.y, to.y),
            width: between(self.from.width, to.width), height: between(self.from.height, to.height) }
    }
}

fn update_preview(s: &Browser, session: u64, plan: Option<DropPlan>, external: bool, cx: &mut Context<Browser>) {
    let Some(tab) = s.tabs.iter().find(|tab| tab.session.id == session) else { return };
    let mut preview = tab.panes.drop_preview.borrow_mut();
    if plan.is_none() && preview.as_ref().is_some_and(|old| old.external != external) { return; }
    if preview.as_ref().map(|old| (old.plan.target, old.plan.edge, old.plan.preview, old.external))
        == plan.as_ref().map(|plan| (plan.target, plan.edge, plan.preview, external)) { return; }
    let reduce_motion = s.theme.read(cx).reduce_motion;
    *preview = plan.map(|plan| {
        let from = preview.as_ref().map_or(plan.preview, |old| old.rect(1. - (1. - old.progress(reduce_motion)).powi(3)));
        Preview { plan, from, started: Instant::now(), external }
    });
    cx.notify();
}

#[derive(Clone)]
pub(crate) struct NativeSplit {
    pub(crate) session: u64,
    point: Point<Pixels>,
    plan: DropPlan,
}

impl NativeSplit {
    pub(super) fn validate(&self, s: &Browser) -> Option<DropPlan> {
        if !s.is_primary || !s.workspace_split_enabled() || embedded(s).is_some() { return None; }
        let tab = s.tabs.get(s.active)?;
        current_plan(s, self.session, tab.panes.bounds.get(), self.point)
            .filter(|plan| plan.target == self.plan.target && plan.edge == self.plan.edge
                && plan.geometry.layout == self.plan.geometry.layout)
    }
}

#[cfg(windows)]
pub(crate) fn native_split(s: &Browser, point: Point<Pixels>) -> Option<NativeSplit> {
    if !s.is_primary || !s.workspace_split_enabled() || embedded(s).is_some() { return None; }
    let tab = &s.tabs[s.active];
    let session = tab.session.id;
    let plan = current_plan(s, session, tab.panes.bounds.get(), point)?;
    Some(NativeSplit { session, point, plan })
}

#[cfg(windows)]
pub(crate) fn native_preview(s: &Browser, session: u64, target: Option<&NativeSplit>, cx: &mut Context<Browser>) {
    update_preview(s, session, target.map(|target| target.plan.clone()), true, cx);
}

#[cfg(windows)]
pub(crate) fn can_split_drag(drag: &TabDrag, cx: &App) -> bool {
    drag.source.upgrade().is_some_and(|source| super::super::transfer::can_move_to_split(source.read(cx), drag))
}

#[cfg(windows)]
pub(crate) fn drop_native_tab(drag: &TabDrag, owner: &WeakEntity<Browser>, target: NativeSplit, cx: &mut App) {
    let _ = drag.source.update(cx, |source, cx| {
        super::super::transfer::move_to_split(source, drag.clone(), owner.clone(), target, cx);
    });
}

fn submit(s: &mut Browser, session: u64, plan: DropPlan, content: PaneContent, cx: &mut Context<Browser>) {
    let request = next();
    let tab = &mut s.tabs[s.active];
    let current_layout = tab.panes.model.geometry.layout;
    let current_ticket = tab.directory_ticket;
    tab.panes.drop_request = request;
    tab.panes.drop_preview.borrow_mut().take();
    cx.notify();

    let success = match &content {
        PaneContent::Folder(file) => {
            let expected = file.clone();
            Some(cx.background_executor().spawn(async move {
                fm_application::input_path::resolve_normalized(&expected.path).ok()
                    .is_some_and(|target| target.directory.id == expected.id && target.selected.is_none())
            }))
        }
        _ => None,
    };
    cx.spawn(async move |owner, cx| {
        let valid = match success { Some(probe) => probe.await, None => true };
        let _ = owner.update(cx, |s, cx| {
            let tab = &s.tabs[s.active];
            if tab.session.id != session || tab.directory_ticket != current_ticket
                || tab.panes.model.geometry.layout != current_layout || tab.panes.drop_request != request { return; }
            if !valid {
                s.operation_error(fm_settings::localization::tr("无法打开此分栏位置").into(), cx);
                return;
            }
            apply_layout(s, s.active, plan.geometry.layout, Some((plan, content)), cx);
        });
    }).detach();
}

pub(super) fn zone(s: &Browser, cx: &Context<Browser>) -> Option<AnyElement> {
    if embedded(s).is_some() || !s.workspace_split_enabled() { return None; }
    let tab = &s.tabs[s.active];
    let preview = tab.panes.drop_preview.clone();
    if tab.panes.model.geometry.layout == Layout::FourGrid {
        preview.borrow_mut().take();
        return None;
    }
    if !cx.has_active_drag() { preview.borrow_mut().take(); }
    let session = tab.session.id;
    let owner = cx.weak_entity();
    let area = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let measure = area.clone();
    let allow = area.clone();
    let tab_area = area.clone();
    let sidebar_area = area.clone();
    let tag_area = area.clone();
    let theme = s.theme.read(cx).clone();
    let target_badge = preview.borrow().as_ref().map(|preview| {
        let rect = preview.plan.preview;
        let label = fm_settings::localization::tr(if preview.external { "drag.split.move" } else { "drag.split.open" });
        div().absolute().left(px(rect.x)).top(px(rect.y + (rect.height - 28.).max(0.) / 2.))
            .w(px(rect.width)).h(px(28.)).flex().justify_center().items_center()
            .child(div().max_w(px((rect.width - 16.).max(0.))).truncate().whitespace_nowrap()
                .px(px(9.)).py(px(3.)).rounded(px(6.)).bg(rgb(theme.panel)).border_1()
                .border_color(rgb(theme.accent)).text_color(rgb(theme.text)).text_size(px(theme.font_size)).child(label))
    });
    let drop_zone = div().id(("pane-drop-zone", session)).absolute().inset_0().size_full()
        .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<TabDrag>, _, cx| {
            let plan = tab_index(s, e.drag(cx), cx.entity_id()).and_then(|_| current_plan(s, session, e.bounds, e.event.position));
            update_preview(s, session, plan, false, cx);
        }))
        .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<PinDrag>, _, cx| {
            let position = e.event.position;
            let plan = if folder_tabs::at_position(s, position, cx).is_some() {
                None
            } else {
                pin_directory(s, e.drag(cx), cx).and_then(|_| current_plan(s, session, e.bounds, position))
            };
            update_preview(s, session, plan, false, cx);
        }))
        .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<SidebarDrag>, _, cx| {
            let plan = sidebar_content(s, e.drag(cx), cx.entity_id(), cx)
                .and_then(|_| current_plan(s, session, e.bounds, e.event.position));
            update_preview(s, session, plan, false, cx);
        }))
        .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<TagDrag>, _, cx| {
            let plan = tag_content(s, e.drag(cx), cx.entity_id(), cx)
                .and_then(|_| current_plan(s, session, e.bounds, e.event.position));
            update_preview(s, session, plan, false, cx);
        }))
        .can_drop(move |drag, w, cx| {
            let Some(host) = owner.upgrade() else { return false; };
            let s = host.read(cx);
            if let Some(pin) = drag.downcast_ref::<PinDrag>()
                && folder_tabs::at_position(s, w.mouse_position(), cx).is_some()
            {
                return pin_directory(s, pin, cx).is_some();
            }
            current_plan(s, session, allow.get(), w.mouse_position()).is_some() && (
                drag.downcast_ref::<TabDrag>().is_some_and(|drag| tab_index(s, drag, owner.entity_id()).is_some())
                    || drag.downcast_ref::<PinDrag>().is_some_and(|drag| pin_directory(s, drag, cx).is_some())
                    || drag.downcast_ref::<SidebarDrag>().is_some_and(|drag| sidebar_content(s, drag, owner.entity_id(), cx).is_some())
                    || drag.downcast_ref::<TagDrag>().is_some_and(|drag| tag_content(s, drag, owner.entity_id(), cx).is_some()))
        })
        .on_drop(cx.listener(move |s, drag: &TabDrag, w, cx| {
            let Some(plan) = current_plan(s, session, tab_area.get(), w.mouse_position()) else { return; };
            let Some(index) = tab_index(s, drag, cx.entity_id()) else { return; };
            let content = captured_content(s, drag, index);
            if let Some(content) = content {
                // Native tab detachment polls this same flag after the mouse release.
                drag.handled.set(true);
                submit(s, session, plan, content, cx);
            }
        }))
        .on_drop(cx.listener(move |s, drag: &PinDrag, w, cx| {
            let position = w.mouse_position();
            if let Some(target) = folder_tabs::at_position(s, position, cx) {
                folder_tabs::accept_reference(s, target, drag, cx);
                return;
            }
            let Some(plan) = current_plan(s, session, area.get(), position) else { return; };
            if let Some(file) = pin_directory(s, drag, cx) { submit(s, session, plan, PaneContent::Folder(file), cx); }
        }))
        .on_drop(cx.listener(move |s, drag: &SidebarDrag, w, cx| {
            let Some(plan) = current_plan(s, session, sidebar_area.get(), w.mouse_position()) else { return; };
            if let Some(content) = sidebar_content(s, drag, cx.entity_id(), cx) { submit(s, session, plan, content, cx); }
        }))
        .on_drop(cx.listener(move |s, drag: &TagDrag, w, cx| {
            let Some(plan) = current_plan(s, session, tag_area.get(), w.mouse_position()) else { return; };
            if let Some(content) = tag_content(s, drag, cx.entity_id(), cx) { submit(s, session, plan, content, cx); }
        }))
        .child(canvas(move |bounds, _, _| measure.set(bounds), move |bounds, _, w, cx| {
            if !cx.has_active_drag() { return; }
            let preview = preview.borrow();
            let Some(preview) = preview.as_ref() else { return; };
            if !preview.external && !bounds.contains(&w.mouse_position()) { return; }
            let fraction = preview.progress(theme.reduce_motion);
            if fraction < 1. { w.request_animation_frame(); }
            let emphasis = 1. - (1. - fraction).powi(3);
            let rect = preview.rect(emphasis);
            let inset = 4_f32.min(rect.width / 4.).min(rect.height / 4.);
            let frame = Bounds::new(bounds.origin + point(px(rect.x + inset), px(rect.y + inset)),
                size(px(rect.width - inset * 2.), px(rect.height - inset * 2.)));
            w.paint_quad(quad(frame, px(ui_style::Metrics::new(&theme).control_radius),
                rgba((theme.accent << 8) | (16. + emphasis * 26.) as u32), px(1.),
                rgba((theme.accent << 8) | (100. + emphasis * 90.) as u32), BorderStyle::Solid));
        }).absolute().inset_0().size_full())
        .children(target_badge);
    Some(drop_zone.into_any_element())
}
