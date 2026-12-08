//! Public native control identities and the same actions used by pointer/keyboard.
use super::outline_state::State;
use fm_platform_windows::accessibility::{Action, ActionData, Node, Role};
use gpui::{AnyElement, App, FocusHandle, Window};
use std::{rc::Rc, sync::atomic::{AtomicU64, Ordering}};

const STRIDE: u64 = 4 + fm_application::preview_model::markdown::MAX_BLOCKS as u64 * 2;
const BASE: u64 = 1 << 40;
const ROW_BASE: u64 = 1 << 48;
static NEXT: AtomicU64 = AtomicU64::new(BASE);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind { Directory, Tree, Heading(usize), Fold(usize), Scrollbar }

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ids { base: u64 }
impl Default for Ids { fn default() -> Self { Self::fresh() } }
impl Ids {
    pub(crate) fn fresh() -> Self {
        let base = NEXT.fetch_add(STRIDE, Ordering::Relaxed);
        assert!(base < ROW_BASE - STRIDE, "Markdown semantic ID reserve exhausted");
        Self { base }
    }
    pub(crate) fn node(self, kind: Kind) -> Option<u64> {
        let slot = match kind {
            Kind::Directory => 0, Kind::Tree => 1, Kind::Scrollbar => 2,
            Kind::Heading(block) if block < fm_application::preview_model::markdown::MAX_BLOCKS => 4 + block as u64 * 2,
            Kind::Fold(block) if block < fm_application::preview_model::markdown::MAX_BLOCKS => 5 + block as u64 * 2,
            _ => return None,
        };
        Some(self.base + slot)
    }
}
pub(crate) fn author(kind: Kind) -> String {
    match kind {
        Kind::Directory => "fm-markdown-outline-toggle".into(),
        Kind::Tree => "fm-markdown-outline-tree".into(),
        Kind::Heading(block) => format!("fm-markdown-outline-heading-{block}"),
        Kind::Fold(block) => format!("fm-markdown-outline-fold-{block}"),
        Kind::Scrollbar => "fm-markdown-body-scrollbar".into(),
    }
}
/// Existing non-Markdown identifiers retain their exact formatting.
pub(crate) fn scoped_author(prefix: &str, current: Option<&str>, fallback: u64) -> String {
    let logical = current.and_then(|value| value.find("fm-markdown-").map(|start| &value[start..]));
    match logical { Some(logical) => format!("{prefix}-{logical}"), None => format!("{prefix}-{fallback}") }
}
pub(crate) fn range_changed(old: (f32, f32, f32), new: (f32, f32, f32)) -> bool {
    [new.0, new.1, new.2].iter().all(|value| value.is_finite())
        && ((old.0 - new.0).abs() > 0.01 || (old.1 - new.1).abs() > 0.01 || (old.2 - new.2).abs() > 0.01)
}
pub(crate) fn host_matches(expected_session: u64, current_session: u64, same_file: bool, rendered: bool) -> bool {
    expected_session == current_session && same_file && rendered
}
pub(crate) fn visible_parent(parent: u64, fallback: Option<u64>, parent_present: bool) -> u64 {
    if parent_present { parent } else { fallback.unwrap_or(parent) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Request { Focus, Click, Expand, Collapse, Value(f64) }
impl Request {
    pub(crate) fn native(action: Action, data: Option<&ActionData>) -> Option<Self> {
        match action {
            Action::Focus => Some(Self::Focus), Action::Click => Some(Self::Click),
            Action::Expand => Some(Self::Expand), Action::Collapse => Some(Self::Collapse),
            Action::SetValue => match data { Some(ActionData::NumericValue(value)) => Some(Self::Value(*value)), _ => None },
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Effect { Reject, Unchanged, Focus, Changed, Scroll(f32) }
impl Effect { pub(crate) fn accepted(self) -> bool { self != Self::Reject } }

pub(crate) fn apply(state: &mut State, epoch: u64, kind: Kind, request: Request, maximum: f32) -> Effect {
    if !state.live(epoch) { return Effect::Reject }
    let valid = match kind {
        Kind::Directory => !state.model.entries().is_empty(),
        Kind::Heading(block) => state.control_visible(block),
        Kind::Fold(block) => state.control_visible(block) && state.model.has_children(block),
        Kind::Scrollbar => true, Kind::Tree => false,
    };
    if !valid { return Effect::Reject }
    if request == Request::Focus { return Effect::Focus }
    let changed = match kind {
        Kind::Directory => match request {
            Request::Click => state.set_directory_open(epoch, !state.directory_open()),
            Request::Expand => state.set_directory_open(epoch, true),
            Request::Collapse => state.set_directory_open(epoch, false), _ => None,
        },
        Kind::Fold(block) | Kind::Heading(block) => match request {
            Request::Click if matches!(kind, Kind::Heading(_)) => return state.jump(epoch, block, maximum).map_or(Effect::Reject, Effect::Scroll),
            Request::Click => state.set_collapsed(epoch, block, !state.model.is_collapsed(block)),
            Request::Expand => state.set_collapsed(epoch, block, false),
            Request::Collapse => state.set_collapsed(epoch, block, true), _ => None,
        },
        Kind::Scrollbar => {
            if let Request::Value(value) = request {
                if value.is_finite() && maximum.is_finite() && maximum >= 0. {
                    return Effect::Scroll(value.clamp(0., maximum as f64) as f32)
                }
            }
            None
        },
        Kind::Tree => None,
    };
    match changed { Some(true) => Effect::Changed, Some(false) => Effect::Unchanged, None => Effect::Reject }
}

pub(crate) type Run = Rc<dyn Fn(Action, Option<&ActionData>, &mut Window, &mut App) -> bool>;
pub(crate) type Decorate = Rc<dyn Fn(AnyElement, Control, Option<Run>, Option<FocusHandle>) -> AnyElement>;

pub(crate) struct Control {
    pub(crate) kind: Kind,
    pub(crate) id: u64,
    pub(crate) parent: Option<u64>,
    pub(crate) fallback: Option<u64>,
    pub(crate) name: String,
    pub(crate) role: Role,
    pub(crate) selected: Option<bool>,
    pub(crate) expanded: Option<bool>,
    pub(crate) depth: Option<usize>,
    pub(crate) range: Option<(f64, f64, f64)>,
    pub(crate) page: f64,
}
impl Control {
    pub(crate) fn new(ids: Ids, kind: Kind, name: String) -> Self {
        Self { kind, id: ids.node(kind).expect("bounded Markdown block index"), parent: None, fallback: None, name,
            role: match kind { Kind::Tree => Role::Tree, Kind::Heading(_) => Role::TreeItem,
                Kind::Scrollbar => Role::ScrollBar, _ => Role::Button },
            selected: None, expanded: None, depth: None, range: None, page: 1. }
    }
    pub(crate) fn configure(&self, node: &mut Node) {
        node.set_author_id(author(self.kind));
        node.set_label(self.name.clone());
        if let Some(selected) = self.selected { node.set_selected(selected); }
        if let Some(expanded) = self.expanded {
            node.set_expanded(expanded); node.add_action(Action::Expand); node.add_action(Action::Collapse);
        }
        // AccessKit's level is zero-based, matching the model's actual tree depth.
        if let Some(depth) = self.depth { node.set_level(depth); }
        if let Some((value, minimum, maximum)) = self.range {
            node.set_numeric_value(value); node.set_min_numeric_value(minimum); node.set_max_numeric_value(maximum);
            node.set_numeric_value_step(1.); node.set_numeric_value_jump(self.page.max(1.));
            if maximum <= minimum { node.set_disabled(); node.clear_actions(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::outline::Outline;
    use fm_application::preview_model::markdown::parse;
    fn state() -> State {
        let document = parse("# Same\n## Child\n# Same\n", false, || false).unwrap();
        let mut state = State::default(); state.replace(Outline::from_document(&document)); state.set_rendered(true);
        let stamp = state.begin(state.epoch(), 500., 1200.).unwrap();
        for (block, top) in [12., 300., 900.].into_iter().enumerate() { state.heading(stamp, block, top); }
        state.finish(stamp, 0., 1000., 200.); state
    }
    #[test] fn every_control_and_document_has_a_distinct_runtime_id() {
        let first = Ids::fresh(); let second = Ids::fresh();
        let kinds = [Kind::Directory, Kind::Tree, Kind::Scrollbar, Kind::Heading(0), Kind::Fold(0), Kind::Heading(1023), Kind::Fold(1023)];
        let mut ids = std::collections::BTreeSet::new();
        for scope in [first,second] { for kind in kinds { let id = scope.node(kind).unwrap(); assert!(id>=BASE&&id<ROW_BASE); assert!(ids.insert(id)); } }
        let limit = fm_application::preview_model::markdown::MAX_BLOCKS;
        assert!(first.node(Kind::Heading(limit - 1)).is_some());
        assert!(first.node(Kind::Fold(limit - 1)).unwrap() < first.base + STRIDE);
        assert_eq!(first.node(Kind::Heading(limit)), None);
        assert_eq!(first.node(Kind::Fold(usize::MAX)), None);
    }
    #[test] fn logical_ids_survive_repaint_and_document_namespace_changes() {
        assert_eq!(author(Kind::Heading(2)), "fm-markdown-outline-heading-2");
        assert_eq!(author(Kind::Fold(2)), "fm-markdown-outline-fold-2");
        let id = Ids::fresh(); assert_eq!(id.node(Kind::Heading(2)), id.node(Kind::Heading(2)));
        assert_ne!(Ids::fresh().node(Kind::Heading(2)), id.node(Kind::Heading(2)));
    }
    #[test] fn panel_and_pane_rebasing_preserve_logical_markdown_ids() {
        let pane = scoped_author("fm-tab-7-pane-2", Some(&author(Kind::Heading(2))), 19);
        assert_eq!(pane, "fm-tab-7-pane-2-fm-markdown-outline-heading-2");
        assert_eq!(scoped_author("fm-panel-9", Some(&pane), 44), "fm-panel-9-fm-markdown-outline-heading-2");
        assert_eq!(scoped_author("fm-panel-9", Some("fm-70"), 70), "fm-panel-9-70");
        assert_eq!(scoped_author("fm-tab-7-pane-2", None, 70), "fm-tab-7-pane-2-70");
    }
    #[test] fn selection_uses_the_same_measured_click_for_duplicate_titles() {
        let mut state=state(); let epoch=state.epoch();
        assert_eq!(apply(&mut state,epoch,Kind::Heading(0),Request::Click,1000.),Effect::Scroll(12.));
        assert_eq!(apply(&mut state,epoch,Kind::Heading(2),Request::Click,1000.),Effect::Scroll(900.));
    }
    #[test] fn expand_and_collapse_are_idempotent_for_branches() {
        let mut state=state(); let epoch=state.epoch();
        assert_eq!(apply(&mut state,epoch,Kind::Fold(0),Request::Collapse,1000.),Effect::Changed);
        assert_eq!(apply(&mut state,epoch,Kind::Fold(0),Request::Collapse,1000.),Effect::Unchanged);
        assert_eq!(apply(&mut state,epoch,Kind::Heading(0),Request::Expand,1000.),Effect::Changed);
        assert_eq!(apply(&mut state,epoch,Kind::Fold(0),Request::Expand,1000.),Effect::Unchanged);
    }
    #[test] fn closing_directory_removes_row_actions_but_not_body_scroll() {
        let mut state=state(); let epoch=state.epoch();
        assert_eq!(apply(&mut state,epoch,Kind::Directory,Request::Collapse,1000.),Effect::Changed);
        assert_eq!(apply(&mut state,epoch,Kind::Directory,Request::Collapse,1000.),Effect::Unchanged);
        for kind in [Kind::Heading(0),Kind::Fold(0)] { assert_eq!(apply(&mut state,epoch,kind,Request::Focus,1000.),Effect::Reject); }
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(500.),1000.),Effect::Scroll(500.));
        assert_eq!(apply(&mut state,epoch,Kind::Directory,Request::Expand,1000.),Effect::Changed);
        assert_eq!(apply(&mut state,epoch,Kind::Heading(0),Request::Click,1000.),Effect::Reject);
    }
    #[test] fn directory_open_close_preserves_individual_folds() {
        let mut state=state(); let epoch=state.epoch();
        apply(&mut state,epoch,Kind::Fold(0),Request::Collapse,1000.);
        apply(&mut state,epoch,Kind::Directory,Request::Collapse,1000.);
        apply(&mut state,epoch,Kind::Directory,Request::Expand,1000.);
        assert!(state.model.is_collapsed(0));
    }
    #[test] fn nonfinite_scroll_requests_are_rejected_and_finite_requests_clamped() {
        let mut state=state(); let epoch=state.epoch();
        for value in [f64::NAN,f64::INFINITY,f64::NEG_INFINITY] { assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(value),1000.),Effect::Reject); }
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(-3.),1000.),Effect::Scroll(0.));
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(f64::MAX),1000.),Effect::Scroll(1000.));
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(2.),f32::NAN),Effect::Reject);
    }
    #[test] fn old_document_and_source_mode_requests_are_rejected() {
        let mut state=state(); let epoch=state.epoch(); state.set_rendered(false);
        assert_eq!(apply(&mut state,epoch,Kind::Directory,Request::Click,1000.),Effect::Reject);
        state.replace(Outline::default()); state.set_rendered(true);
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Value(2.),1000.),Effect::Reject);
    }
    #[test] fn unsupported_leaf_and_container_actions_do_not_mutate_state() {
        let mut state=state(); let epoch=state.epoch();
        assert_eq!(apply(&mut state,epoch,Kind::Fold(1),Request::Click,1000.),Effect::Reject);
        assert_eq!(apply(&mut state,epoch,Kind::Heading(1),Request::Expand,1000.),Effect::Reject);
        assert_eq!(apply(&mut state,epoch,Kind::Tree,Request::Focus,1000.),Effect::Reject);
        assert_eq!(apply(&mut state,epoch,Kind::Scrollbar,Request::Click,1000.),Effect::Reject);
        assert_eq!(apply(&mut state,epoch,Kind::Heading(0),Request::Value(1.),1000.),Effect::Reject);
    }
    #[test] fn native_requests_require_the_real_numeric_action_payload() {
        assert_eq!(Request::native(Action::SetValue,Some(&ActionData::NumericValue(7.))),Some(Request::Value(7.)));
        assert_eq!(Request::native(Action::SetValue,Some(&ActionData::Value("7".into()))),None);
        assert_eq!(Request::native(Action::Click,None),Some(Request::Click));
    }
    #[test] fn real_accesskit_nodes_expose_selected_expanded_and_range_properties() {
        let ids=Ids::fresh(); let mut heading=Control::new(ids,Kind::Heading(0),"Same".into());
        heading.selected=Some(true); heading.expanded=Some(false); heading.depth=Some(2);
        let mut node=Node::new(heading.role); heading.configure(&mut node);
        assert_eq!(node.role(),Role::TreeItem); assert_eq!(node.is_selected(),Some(true));
        assert_eq!(node.is_expanded(),Some(false)); assert_eq!(node.level(),Some(2));
        assert!(node.supports_action(Action::Expand)&&node.supports_action(Action::Collapse));
        let mut rail=Control::new(ids,Kind::Scrollbar,"Markdown vertical scrollbar".into()); rail.range=Some((75.,0.,1000.)); rail.page=200.;
        let mut node=Node::new(rail.role); rail.configure(&mut node);
        assert_eq!(node.role(),Role::ScrollBar); assert_eq!(node.numeric_value(),Some(75.));
        assert_eq!(node.max_numeric_value(),Some(1000.)); assert_eq!(node.numeric_value_jump(),Some(200.));
    }
    #[test] fn zero_range_scrollbar_is_disabled_without_advertised_actions() {
        let mut rail=Control::new(Ids::fresh(),Kind::Scrollbar,"Markdown vertical scrollbar".into()); rail.range=Some((0.,0.,0.));
        let mut node=Node::new(rail.role); node.add_action(Action::Focus); node.add_action(Action::SetValue); rail.configure(&mut node);
        assert!(node.is_disabled()); assert!(!node.supports_action(Action::Focus)); assert!(!node.supports_action(Action::SetValue));
    }
    #[test] fn range_publication_updates_after_reflow_without_polling_frames() {
        assert!(range_changed((0.,100.,300.),(0.,200.,300.)));
        assert!(range_changed((0.,100.,300.),(1.,100.,300.)));
        assert!(range_changed((0.,100.,300.),(0.,100.,400.)));
        assert!(!range_changed((0.,100.,300.),(0.,100.,300.)));
        assert!(!range_changed((0.,100.,300.),(f32::NAN,100.,300.)));
    }
    #[test] fn native_host_scope_rejects_file_session_and_mode_changes_before_repaint() {
        assert!(host_matches(7,7,true,true));
        assert!(!host_matches(7,8,true,true));
        assert!(!host_matches(7,7,false,true));
        assert!(!host_matches(7,7,true,false));
    }
    #[test] fn clipped_ancestors_fall_back_to_the_visible_tree_without_orphan_nodes() {
        assert_eq!(visible_parent(20,Some(10),true),20);
        assert_eq!(visible_parent(20,Some(10),false),10);
        assert_eq!(visible_parent(73,None,false),73);
    }
}
