//! Shared semantic wrapper around the elements that actually participate in layout/paint.
use fm_platform_windows::accessibility::Action;
use fm_platform_windows::accessibility::*;
use gpui::*;
use std::{cell::{Cell, RefCell}, collections::BTreeMap, rc::Rc};

#[derive(Clone, Default)]
pub struct FocusVisibility {
    pub keyboard: Rc<Cell<bool>>,
    observed: Rc<Cell<Option<(u64, bool)>>>,
}
/// Static controls remain below this range; file rows cannot shadow menus/pins.
pub const ROW_NODE_BASE: u64 = 1 << 48;
pub(crate) const FILE_MENU_NODE_BASE: u64 = 1 << 61;
pub type NativeBridge = Rc<RefCell<Bridge>>;
pub type Frame = Rc<RefCell<FrameData>>;
pub type Command = Rc<dyn Fn(&mut crate::Browser, &mut Context<crate::Browser>)>;
#[derive(Clone, Copy)]
pub enum InputKind {
    Batch(u8),
    Path,
    Query,
    Filter,
    Depth,
    Name,
    PrefFont,
    PrefNameSize,
    PrefDetailsSize,
    PrefDepth,
    PinName,
    SettingsQuery,
}
#[derive(Clone)]
pub enum Route {
    Media(u8),
    WindowControl(WindowControlArea),
    MediaSeek,
    MediaVolume,
    Markdown { session:u64, file:fm_contracts::LocatedFile, kind:crate::preview_window::markdown_view::outline_a11y::Kind, run:crate::preview_window::markdown_view::outline_a11y::Run },
    DiagnosticScroll{request:u64,owner:WeakEntity<crate::Browser>},
    HistoryScroll{generation:u64,panel:WeakEntity<crate::operation_history::HistoryPanel>},
    InspectorWidth{session:u64},
    FolderSizeControl{session:u64,id:u64,restart:bool},
    Scroll { session: u64, handle: ScrollHandle },
    TextReader {session:u64,file:fm_contracts::LocatedFile,generation:Option<u64>,state:crate::preview_window::text_reader::Shared,kind:crate::preview_window::text_reader::find_ui::Kind},
    TextScroll { session:u64, file:fm_contracts::LocatedFile, generation:u64, state:crate::preview_window::text_reader::Shared },
    Button {
        key: &'static str,
        run: Command,
    },
    FileContextCommand { generation: u64, command: u64 },
    Input(InputKind),
    InlineCreate { session: u64 },
    PickerConfirm,
    PickerCancel,
    PickerUseWindows,
    InputEntity(Entity<crate::input::Input>),
    CollectionList {epoch:u64,revision:u64},
    CollectionScroll {epoch:u64,revision:u64},
    CollectionRow {epoch:u64,revision:u64,id:u64},
    RecycleList { session:u64 },
    RecycleRow { session:u64, ticket:fm_recycle_bin::RecycleTicket, identity:fm_recycle_bin::RecycleIdentity, revision:u64, presentation:u64 },
    Row {
        session: u64,
        file: fm_contracts::RowId,
    },
    Tab(usize),
    Pinned(u64),
    List,
    Preview,
}
pub struct FrameData {
    pub nodes: BTreeMap<NodeId, (Node, NodeId)>,
    pub routes: BTreeMap<NodeId, Route>,
    pub focus_handles: BTreeMap<NodeId, FocusHandle>,
    pub focus: NodeId,
    pub epoch: u64,
    pub theme: fm_contracts::ThemeSnapshot,
    pub focus_visibility: Option<FocusVisibility>,
}
// A search refresh may unmount a group for a frame while its visible
// descendants still have bounds. Resolve links after *all* prepaint calls,
// not while visiting children. Only the current frame contributes routes.
fn link_visible_nodes(nodes: &mut BTreeMap<NodeId, (Node, NodeId)>) {
    let root = NodeId(1);
    // File IDs survive sorting and filtering. Expose the current logical order to
    // assistive clients without moving focus or reassigning a command target.
    // Only mounted items are visited, even for a list with millions of entries.
    let mut children = Vec::with_capacity(nodes.len());
    let mut items = Vec::new();
    for (&id, (node, parent)) in nodes.iter() {
        if id == root { continue; }
        if let Some(index) = node.position_in_set() {
            items.push((index, id, *parent));
        } else {
            children.push((id, *parent));
        }
    }
    items.sort_unstable();
    children.extend(items.into_iter().map(|(_, id, parent)| (id, parent)));
    for (id, parent) in children {
        if let Some((node, _)) = nodes.get_mut(&parent) {
            append_semantic_child_once(node, id);
        } else if let Some((window, _)) = nodes.get_mut(&root) {
            append_semantic_child_once(window, id);
            if let Some((_, owner)) = nodes.get_mut(&id) { *owner = root; }
            if crate::record_enabled() {
                crate::record(serde_json::json!({"event":"semantic_parent_clipped","node":id.0,"parent":parent.0}));
            }
        }
    }
}

#[cfg(test)]
mod visible_node_tests {
    use super::{BTreeMap, Node, NodeId, Role, link_visible_nodes};

    #[test]
    fn virtual_lists_keep_identity_but_follow_the_current_row_order() {
        let item = |index| {
            let mut node = Node::new(Role::ListBoxOption);
            node.set_position_in_set(index);
            node
        };
        let mut nodes = BTreeMap::from([
            (NodeId(1), (Node::new(Role::Window), NodeId(1))),
            (NodeId(2), (Node::new(Role::ListBox), NodeId(1))),
            (NodeId(6), (Node::new(Role::ListBox), NodeId(1))),
            (NodeId(8), (item(10_002), NodeId(2))),
            (NodeId(12), (item(10_000), NodeId(2))),
            (NodeId(9), (item(10_001), NodeId(2))),
            (NodeId(11), (item(1), NodeId(6))),
            (NodeId(16), (item(0), NodeId(6))),
        ]);
        link_visible_nodes(&mut nodes);
        assert_eq!(nodes[&NodeId(1)].0.children(), &[NodeId(2), NodeId(6)]);
        assert_eq!(nodes[&NodeId(2)].0.children(), &[NodeId(12), NodeId(9), NodeId(8)]);
        assert_eq!(nodes[&NodeId(6)].0.children(), &[NodeId(16), NodeId(11)]);
        assert_eq!(nodes[&NodeId(12)].0.position_in_set(), Some(10_000));
    }

    #[test]
    fn search_refresh_keeps_visible_children_when_group_is_absent() {
        let mut nodes = BTreeMap::from([
            (NodeId(1), (Node::new(Role::Window), NodeId(1))),
            (NodeId(9), (Node::new(Role::Group), NodeId(7))),
            (NodeId(5), (Node::new(Role::Button), NodeId(9))),
        ]);
        link_visible_nodes(&mut nodes);
        assert_eq!(nodes[&NodeId(1)].0.children(), &[NodeId(9)]);
        assert_eq!(nodes[&NodeId(9)].0.children(), &[NodeId(5)]);
        assert_eq!(nodes[&NodeId(9)].1, NodeId(1));
    }
}

pub fn frame(epoch: u64, theme: fm_contracts::ThemeSnapshot) -> Frame {
    Rc::new(RefCell::new(FrameData {
        nodes: BTreeMap::new(),
        routes: BTreeMap::new(),
        focus_handles: BTreeMap::new(),
        focus: NodeId(1),
        epoch,
        theme,
        focus_visibility: None,
    }))
}

pub(crate) fn menu_anchor(frame: &Frame, id: u64, window: &Window) -> Option<Point<Pixels>> {
    let frame = frame.borrow();
    let (node, _) = frame.nodes.get(&NodeId(id))?;
    let bounds = node.bounds()?;
    let scale = f64::from(window.scale_factor());
    let left = (bounds.x0 / scale) as f32;
    let right = (bounds.x1 / scale) as f32;
    Some(point(px((left + 12.).min(right)), px((bounds.y1 / scale) as f32)))
}
pub struct Semantic {
    inner: AnyElement,
    id: NodeId,
    parent: NodeId,
    fallback_parent: Option<NodeId>,
    node: Node,
    route: Option<Route>,
    focus: Option<FocusHandle>,
    frame: Frame,
    bridge: Option<NativeBridge>,
    focus_on_accent: bool,
    focus_outline: bool,
    sidebar_row_focus: bool,
    choice_focus: bool,
    segment_focus: bool,
}
pub fn element(
    inner: impl IntoElement,
    id: u64,
    parent: u64,
    role: Role,
    label: impl Into<String>,
    route: Option<Route>,
    focus: Option<FocusHandle>,
    frame: &Frame,
) -> Semantic {
    let mut node = Node::new(role);
    let label = label.into();
    if role == Role::Label {
        node.set_value(label.clone());
    }
    node.set_label(label);
    node.set_class_name("FilesMateSemantic");
    node.set_author_id(format!("fm-{id}"));
    if matches!(&route, Some(Route::Row { .. } | Route::RecycleRow { .. } | Route::CollectionRow { .. })) {
        node.add_action(Action::CustomAction);
    }
    if matches!(&route, Some(Route::List | Route::RecycleList { .. } | Route::CollectionList { .. })) {
        node.set_multiselectable();
    }
    if let Some(route) = &route {
        node.add_action(Action::Focus);
        match route {
            Route::Input(_) | Route::InputEntity(_) | Route::MediaSeek | Route::MediaVolume | Route::InspectorWidth { .. } | Route::Scroll { .. } | Route::TextScroll { .. } | Route::HistoryScroll { .. } | Route::DiagnosticScroll { .. } | Route::CollectionScroll { .. } => {
                node.add_action(Action::SetValue)
            }
            Route::TextReader{kind:crate::preview_window::text_reader::find_ui::Kind::Query|crate::preview_window::text_reader::find_ui::Kind::Vertical,..} => node.add_action(Action::SetValue),
            Route::Markdown { kind:crate::preview_window::markdown_view::outline_a11y::Kind::Scrollbar, .. } => node.add_action(Action::SetValue),
            Route::List | Route::RecycleList { .. } | Route::CollectionList { .. } => {}
            _ => node.add_action(Action::Click),
        }
    }
    Semantic {
        inner: inner.into_any_element(),
        id: NodeId(id),
        parent: NodeId(parent),
        fallback_parent: None,
        node,
        route,
        focus,
        frame: frame.clone(),
        bridge: None,
        focus_on_accent: false,
        focus_outline: true,
        sidebar_row_focus: false,
        choice_focus: false,
        segment_focus: false,
    }
}
impl Semantic {
    pub(crate) fn fallback_parent(mut self, parent: Option<u64>) -> Self { self.fallback_parent=parent.map(NodeId); self }
    pub(crate) fn with_node(mut self, configure: impl FnOnce(&mut Node)) -> Self { configure(&mut self.node); self }
    /// Stable public AutomationId independent from a lifetime-bound runtime node.
    pub fn author_id(mut self,value:String)->Self {self.node.set_author_id(value);self}

    pub fn read_only(mut self) -> Self { self.node.set_read_only(); self }
    /// Composite inputs may paint one outline around the whole control while retaining UIA focus.
    pub fn focus_outline(mut self, visible: bool) -> Self { self.focus_outline = visible; self }
    pub fn actions(mut self, actions: &[Action]) -> Self { for action in actions {self.node.add_action(*action);} self }
    pub fn sidebar_row_focus(mut self) -> Self {self.sidebar_row_focus=true;self}
    pub fn choice_focus(mut self, enabled: bool) -> Self { self.choice_focus=enabled; self }
    /// Keyboard focus is a short marker, distinct from the moving selected capsule.
    pub fn segment_focus(mut self, enabled: bool) -> Self { self.segment_focus=enabled; self }
    pub fn focus_on_accent(mut self, value: bool) -> Self {
        self.focus_on_accent = value;
        self
    }
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.node.set_expanded(expanded);
        self.node.add_action(Action::Expand);
        self.node.add_action(Action::Collapse);
        self
    }
    pub fn description(mut self, value: Option<String>) -> Self { if let Some(value)=value {self.node.set_description(value);} self }
    pub fn value(mut self, value: String) -> Self {
        self.node.set_value(value);
        self
    }
    pub fn numeric(mut self, value: f64, min: f64, max: f64) -> Self {
        self.node.set_numeric_value(value);
        self.node.set_min_numeric_value(min);
        self.node.set_max_numeric_value(max);
        self.node.set_numeric_value_step(1.0);
        self.node.set_numeric_value_jump(5.0);
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.node.set_selected(selected);
        self
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.node.set_toggled(checked.into());
        self
    }
    pub(crate) fn list_item(mut self, index: usize) -> Self {
        self.node.set_position_in_set(index);
        self
    }
    pub(crate) fn list_size(mut self, count: usize) -> Self {
        self.node.set_size_of_set(count);
        self
    }
    pub fn list(mut self) -> Self {
        self.node.set_multiselectable();
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        if disabled {
            self.node.set_disabled();
            self.node.clear_actions();
            self.route = None;
            self.focus = None;
        }
        self
    }
    pub fn root(mut self, bridge: Option<NativeBridge>) -> Self {
        self.bridge = bridge;
        self
    }
}
impl IntoElement for Semantic {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Semantic {
    type RequestLayoutState = ();
    type PrepaintState = ();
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
        (self.inner.request_layout(w, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        self.inner.prepaint(w, cx);
        let clip = w.content_mask().bounds;
        let left = bounds.left().max(clip.left());
        let top = bounds.top().max(clip.top());
        let right = bounds.right().min(clip.right());
        let bottom = bounds.bottom().min(clip.bottom());
        if right <= left || bottom <= top {
            return;
        }
        let scale = w.scale_factor() as f64;
        self.node.set_bounds(Rect {
            x0: f32::from(left) as f64 * scale,
            y0: f32::from(top) as f64 * scale,
            x1: f32::from(right) as f64 * scale,
            y1: f32::from(bottom) as f64 * scale,
        });
        let mut frame = self.frame.borrow_mut();
        if let Some(focus) = &self.focus { frame.focus_handles.insert(self.id, focus.clone()); }
        if self.focus.as_ref().is_some_and(|h| h.is_focused(w)) {
            frame.focus = self.id;
        }
        let parent=crate::preview_window::markdown_view::outline_a11y::visible_parent(self.parent.0,self.fallback_parent.map(|id|id.0),frame.nodes.contains_key(&self.parent));
        frame.nodes.insert(self.id,(self.node.clone(),NodeId(parent)));
        if let Some(route) = &self.route {
            frame.routes.insert(self.id, route.clone());
        }
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) {
        let visibility = self.frame.borrow().focus_visibility.clone();
        if self.id == NodeId(1) {
            if let Some(state) = &visibility {
                let pointer = state.keyboard.clone();
                w.on_mouse_event(move |_: &MouseDownEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture && pointer.replace(false) {
                        crate::record(serde_json::json!({"event":"focus_modality","keyboard":false}));
                        w.refresh();
                    }
                });
                let keyboard = state.keyboard.clone();
                w.on_key_event(move |_: &KeyDownEvent, phase, w, _| {
                    if phase == DispatchPhase::Capture && !keyboard.replace(true) {
                        crate::record(serde_json::json!({"event":"focus_modality","keyboard":true}));
                        w.refresh();
                    }
                });
            }
        }
        self.inner.paint(w, cx);
        let focused_control = matches!(self.node.role(), Role::Button | Role::RadioButton | Role::CheckBox
            | Role::Tab | Role::ComboBox | Role::TextInput | Role::Slider | Role::TreeItem | Role::ScrollBar)
            && (self.route.is_some() || self.node.supports_action(Action::Click))
            && self.focus.as_ref().is_some_and(|focus| focus.is_focused(w));
        let show_outline = self.focus_outline && visibility.as_ref().is_none_or(|state| state.keyboard.get());
        if focused_control {
            if let Some(state) = &visibility {
                let observed = (self.id.0, show_outline);
                if state.observed.replace(Some(observed)) != Some(observed) {
                    crate::record(serde_json::json!({"event":"semantic_focus_outline","node":self.id.0,"painted":show_outline,"keyboard":state.keyboard.get(),"style":if self.segment_focus {"segment-underline"} else {"outline"}}));
                }
            }
        }
        if focused_control && show_outline {
            if self.segment_focus {
                crate::ui_style::paint_segment_focus(bounds, &self.frame.borrow().theme, w);
            } else if self.choice_focus {
                crate::ui_style::paint_choice_focus(bounds, &self.frame.borrow().theme, w);
            } else if self.sidebar_row_focus {
                crate::ui_style::paint_sidebar_row_focus(bounds,&self.frame.borrow().theme,w);
            } else {
                crate::ui_style::paint_control_focus(bounds, &self.frame.borrow().theme,
                    self.node.role() == Role::TextInput, self.focus_on_accent, w);
            }
        }
        if self.id != NodeId(1) {
            return;
        }
        let mut f = self.frame.borrow_mut();
        link_visible_nodes(&mut f.nodes);
        if !f.nodes.contains_key(&f.focus) {
            f.focus = NodeId(1);
        }
        // Embedded panes publish through the host's combined tree. Their
        // local nodes and routes are still needed, but no second snapshot is.
        let Some(bridge) = self.bridge.clone() else { return; };
        let update = TreeUpdate {
            nodes: f
                .nodes
                .iter()
                .map(|(id, (n, _))| (*id, n.clone()))
                .collect(),
            tree: Some(TreeInfo {
                root: NodeId(1),
                toolkit_name: Some("GPUI / FilesMate semantic components".into()),
                toolkit_version: Some("0.2.2 / bridge-1".into()),
            }),
            tree_id: TreeId::ROOT,
            focus: f.focus,
        };
        let epoch = f.epoch;
        drop(f);
        {
            // Updating/raising UIA can re-enter WM_GETOBJECT. Defer past rendering.
            w.defer(cx, move |_, _| {
                let events = { bridge.borrow_mut().publish(epoch, update) };
                match events {
                    Ok(Some(events)) => events.raise(),
                    Ok(None) => {}
                    Err(e) => {
                        crate::record(serde_json::json!({"event":"accessibility_error","error":e}))
                    }
                }
            });
        }
    }
}
