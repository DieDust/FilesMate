//! Native GPUI popup with real pointer and keyboard interaction. The emitted ID
//! is resolved by the host against its captured target; this view never opens a
//! file or executes a Shell extension itself.
#[path = "menu_geometry.rs"]
pub(crate) mod menu_geometry;
#[path = "menu_latency.rs"]
mod latency;
#[path = "menu_tooltips.rs"]
mod tooltips;
#[path = "menu_view_fit.rs"]
mod view_fit;
pub(crate) use menu_geometry::body_limit;
#[path="popup_labels.rs"]mod popup_labels;
pub(crate) use popup_labels::direction_labels;
#[path = "menu_refresh.rs"]
mod refresh;
#[path = "menu_selection.rs"]
mod selection;
#[path = "extension_grid.rs"]
mod extension_grid;
pub(crate) use extension_grid::extension_choices;
#[path="secondary_model.rs"]mod secondary_model;
#[path="menu_secondary.rs"]mod secondary;
pub(crate) use secondary::Spec as SecondaryPanel;
use super::{
    Icon, action,
    layout::{Rect, place_menu_inset, place_submenu_inset},
    model::{Item, Kind, Model, Navigation, Outcome, RootLayout, ViewCard},
};
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Clone, Debug)]
pub enum MenuEvent {
    Invoke(u64),
    Dismissed,
    TextSubmit{owner:u64,value:String},
}

pub struct Accessibility {
    pub id: u64,
    pub label: String,
    pub enabled: bool,
    pub selected: bool,
    pub choice: bool,
    pub submenu: bool,
    pub heading: bool,
    pub description: Option<String>,
    pub focus: FocusHandle,
}
/// Supply the host's existing semantic::element wrapper. IDs remain owned by
/// the host; no second accessibility bridge is created by these components.
pub type Decorator = Rc<dyn Fn(Stateful<Div>, Accessibility) -> AnyElement>;
pub(crate) type RowBehavior = Rc<dyn Fn(Stateful<Div>, u64) -> Stateful<Div>>;
pub(crate) type RowIcon = Rc<dyn Fn(u64, f32) -> Option<AnyElement>>;

pub struct MenuView {
    pub theme: ThemeSnapshot,
    pub model: Model,
    pub navigation: Navigation,
    pub icons: BTreeMap<u64, Icon>,
    /// Optional host-owned secondary action; ordinary menus leave this empty.
    pub lazy_commands:std::collections::BTreeSet<u64>,
    pub context_commands: BTreeMap<u64,u64>,
    pub(crate) row_behavior: Option<RowBehavior>,
    pub(crate) row_icon: Option<RowIcon>,
    pub decorator: Option<Decorator>,
    pub anchor: Point<Pixels>,
    pub opener_bounds:Option<Bounds<Pixels>>,
    pub center_anchor:bool,
    /// Align a dropdown to the measured trigger's right edge and keep the trigger clear.
    pub(crate) end_dropdown: bool,
    /// Independent toggles use the trailing check for state, leaving row fill for navigation.
    pub(crate) checkmarks_only: bool,
    /// Size plain commands to their content and align the popup to the end of its trigger.
    pub(crate) pdf_overflow:bool,
    /// Search's filter fields and their selectable values have persistent card outlines.
    pub(crate) search_filter_cards: bool,
    pub stable_root_position:bool,
    stable_root:Option<(Point<Pixels>,(f32,f32),Rect)>,
    stable_children: Vec<(u64, Rect, bool)>,
    pub(crate) progressive_owner: Option<u64>,
    extension_anchor: Option<refresh::ExtensionAnchor>,
    navigation_active:bool,
    pointer_tracking:bool,
    pub heading:Option<(String,Option<String>)>,
    pub submenu_titles:BTreeMap<u64,String>,
    pub panel_tools:BTreeMap<u64,Item>,
    secondary:BTreeMap<u64,secondary::State>,
    secondary_source:Option<Model>,
    header_focus:Option<u64>,
    search_focus:Option<u64>,
    pub open: bool,
    entry: ui_style::PopupAnimation,
    submenu_openings: ui_style::SubmenuOpenings,
    hover_probe: latency::Pending,
    text_widths: RefCell<MenuTextWidths>,
    pub(crate) animate_entry: bool,
    root_layout: RootLayout,
    /// Some radio menus are single-use pickers, not persistent filter editors.
    pub(crate) dismiss_on_choice: bool,
    compact_view: bool,
    focus: FocusHandle,
    item_focus: RefCell<BTreeMap<u64, FocusHandle>>,
    keyboard_focus_pending: bool,
    focused_item: Option<u64>,
    rows: Rc<RefCell<BTreeMap<Vec<usize>, Bounds<Pixels>>>>,
    scrolls: Vec<ScrollHandle>,
    panel_geometry: Rc<RefCell<BTreeMap<usize, (f32, f32, f32, f32, f32, f32, f32)>>>,
    filter: Option<Entity<crate::input::Input>>,
    source_model: Option<Model>,
    filter_text: String,
    context_filter: bool,
    filter_subscriptions: Vec<Subscription>,
    aim: super::menu_aim::Aim,
    panel_regions: Vec<Rect>,
    deferred_hover: Option<SiblingHover>,
}

struct SiblingHover{
    parent:Vec<usize>,owner:usize,index:usize,id:u64,stamp:std::time::Instant,
}
fn pointer_rect(b:Bounds<Pixels>)->Rect{
    Rect{x:b.left().into(),y:b.top().into(),width:b.size.width.into(),height:b.size.height.into()}
}

// Logical-pixel widths, scoped to this popup. Font, fallbacks, theme revision and DPI invalidate.
#[derive(Default)]
struct MenuTextWidths { font: String, fallbacks: Vec<String>, rev:u64, scale:u32, store:BTreeMap<u32,BTreeMap<String,f32>>, count:usize }
impl EventEmitter<MenuEvent> for MenuView {}

fn filtered_context(source: &Model, query: &str) -> Model {
    if query.is_empty() { return source.clone(); }
    fn matching(items: &[Item], query: &str, out: &mut Vec<Item>) {
        for item in items {
            if let Kind::Submenu(children) = &item.kind {
                let label = item.label.to_lowercase();
                if item.focusable() && query.split_whitespace().all(|part| label.contains(part)) {
                    out.push(item.clone());
                } else {
                    matching(children, query, out);
                }
            } else if item.focusable() {
                let label = item.label.to_lowercase();
                if query.split_whitespace().all(|part| label.contains(part)) {
                    out.push(item.clone());
                }
            }
        }
    }
    let mut items = Vec::new();
    if let Some(quick) = &source.quick { matching(quick, query, &mut items); }
    matching(&source.items, query, &mut items);
    if items.is_empty() { items.push(Item::heading(fm_settings::localization::tr("commands.empty"))); }
    Model::plain(items)
}
impl Focusable for MenuView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if let Some(id)=self.header_focus {
            if let Some(focus)=self.item_focus.borrow().get(&id){return focus.clone();}
        }
        if let Some(owner)=self.search_focus {
            if let Some(state)=self.secondary.get(&owner){return state.input.read(cx).focus.clone();}
        }
        self.filter
            .as_ref()
            .map(|input| input.read(cx).focus.clone())
            .unwrap_or_else(|| self.focus.clone())
    }
}

impl MenuView {
    /// Submenus are sibling panels, so root ancestry alone does not cover all
    /// menu rows and editors. Use their actual focus handles when dismissing.
    pub(crate) fn owns_focus(&self,window:&Window,cx:&App)->bool {
        self.focus.contains_focused(window,cx)
            || self.item_focus.borrow().values().any(|focus|focus.contains_focused(window,cx))
            || self.filter.iter().chain(self.secondary.values().map(|state|&state.input))
                .any(|input|input.read(cx).focus.contains_focused(window,cx))
    }
    pub fn new(
        theme: ThemeSnapshot,
        model: Model,
        anchor: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut navigation = Navigation::default();
        navigation.reset(&model);
        navigation.cursor=model.items.iter().position(|item|item.selected&&item.focusable()).or(navigation.cursor);
        let mut entry = ui_style::PopupAnimation::default();
        entry.begin();
        Self {
            theme,
            model,
            navigation,
            icons: BTreeMap::new(),
            lazy_commands:Default::default(),
            context_commands: BTreeMap::new(),
            row_behavior: None,
            row_icon: None,
            decorator: None,
            anchor,
            opener_bounds:None,
            center_anchor:false,
            end_dropdown: false,
            checkmarks_only: false,
            pdf_overflow:false,
            search_filter_cards:false,
            stable_root_position:false,
            stable_root:None,
            stable_children: Vec::new(),
            progressive_owner: None,
            extension_anchor: None,
            navigation_active:false,
            pointer_tracking:false,
            heading:None,
            submenu_titles:BTreeMap::new(),
            panel_tools:BTreeMap::new(),secondary:BTreeMap::new(),secondary_source:None,
            header_focus:None,search_focus:None,
            open: true,
            entry,
            submenu_openings: Default::default(),
            hover_probe: Default::default(),
            text_widths: Default::default(),
            animate_entry: true,
            root_layout: RootLayout::Commands,
            dismiss_on_choice: false,
            compact_view: false,
            focus: cx.focus_handle(),
            item_focus: Default::default(),
            keyboard_focus_pending: false,
            focused_item: None,
            rows: Default::default(),
            scrolls: Vec::new(),
            panel_geometry: Default::default(),
            filter: None,
            source_model: None,
            filter_text: String::new(),
            context_filter: false,
            filter_subscriptions: Vec::new(),
            aim:Default::default(),
            panel_regions: Vec::new(),
            deferred_hover: None,
        }
    }
    pub fn set_root_layout(&mut self, layout: RootLayout) -> Result<(), &'static str> {
        if !layout.valid_for(&self.model) || self.filter.is_some() {
            return Err("specialized layout must bind every root command exactly once");
        }
        self.root_layout = layout;
        self.compact_view = false;
        Ok(())
    }
    /// Presentation may compact a short View popup without replacing its model,
    /// command bindings, radio groups or the host's declared card layout.
    fn presentation_layout(&self) -> &RootLayout {
        static COMMANDS: RootLayout = RootLayout::Commands;
        if self.compact_view { &COMMANDS } else { &self.root_layout }
    }
    fn view_card_height(&self) -> Option<f32> {
        let RootLayout::View { panes, additional, .. } = &self.root_layout else { return None; };
        let t = &self.theme;
        let m = super::metrics(t);
        Some(view_fit::card_body_height(t.gap, super::view_cards::mode_height(t),
            super::view_cards::pane_height(t), super::MenuRoles::SECONDARY,
            m.menu_height, panes.len(), additional.len()))
    }
    /// Selection paint and host retention use the same explicit radio declaration.
    pub(crate) fn is_single_choice(&self, id: u64) -> bool {
        let Some(mut path)=self.item_path(id) else{return false;};path.pop();
        selection::groups(self.model.at(&path)).iter().any(|group|group.members.contains(&id))
    }
    /// Optional tab-picker query reuses the product's real IME-capable input.
    /// Filtering affects this immutable menu snapshot only, never directory data.
    pub fn enable_filter(&mut self, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) {
        self.enable_named_filter(theme, "搜索标签页", "没有匹配的标签页", cx);
    }
    pub(crate) fn enable_named_filter(&mut self, theme: Entity<ThemeSnapshot>, placeholder: &'static str,
        empty: &'static str, cx: &mut Context<Self>) {
        self.root_layout = RootLayout::Commands;
        self.source_model = Some(self.model.clone());
        let input = cx.new(|cx| {
            let mut input = crate::input::Input::new(placeholder, theme, cx);
            input.role = crate::input::InputRole::MenuFilter;
            input
        });
        self.filter_subscriptions.clear();
        self.filter_subscriptions
            .push(cx.observe(&input, move |s, input, cx| {
                let text = input.read(cx).buffer.text.trim().to_lowercase();
                if text == s.filter_text {
                    return;
                }
                s.filter_text = text;
                if let Some(source) = &s.source_model {
                    if s.context_filter {
                        s.model = filtered_context(source, &s.filter_text);
                    } else {
                        s.model = source.clone();
                    }
                    if !s.context_filter && !s.filter_text.is_empty() {
                        s.model.items.retain(|item| {
                            let label = item.label.to_lowercase();
                            item.focusable() && s.filter_text.split_whitespace().all(|token| label.contains(token))
                        });
                        if s.model.items.is_empty() {
                            s.model.items.push(Item::heading(fm_settings::localization::tr(empty)));
                        }
                    }
                    s.navigation.reset(&s.model);
                    s.rows.borrow_mut().clear();
                    s.scrolls.clear();
                    cx.notify();
                }
            }));
        self.filter_subscriptions.push(cx.subscribe(
            &input,
            |s, _, _: &crate::input::Submitted, cx| {
                s.key("enter", cx);
            },
        ));
        self.filter = Some(input);
    }
    pub(crate) fn enable_context_filter(&mut self, theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) {
        if self.filter.is_none() {
            self.restore_extension_order();
            self.context_filter = true;
            self.enable_named_filter(theme, "commands.search", "commands.empty", cx);
            self.navigation.reset(&self.model);
            self.rows.borrow_mut().clear();
            cx.notify();
        }
    }
    pub fn replace(
        &mut self,
        theme: ThemeSnapshot,
        model: Model,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme = theme;
        self.model = model;
        self.root_layout = RootLayout::Commands;
        self.anchor = anchor;
        self.stable_root = None;
        self.stable_children.clear();
        self.progressive_owner = None;
        self.extension_anchor = None;
        self.filter = None;
        self.source_model = None;
        self.filter_text.clear();
        self.context_filter = false;
        self.filter_subscriptions.clear();
        self.panel_tools.clear();self.secondary.clear();self.secondary_source=None;
        self.header_focus=None;self.search_focus=None;
        self.deferred_hover=None;self.aim.reset();
        self.pointer_tracking=false;
        self.navigation.reset(&self.model);
        self.rows.borrow_mut().clear();
        self.scrolls.clear();
        self.open = true;
        self.entry.begin();
        self.submenu_openings.retain_depth(0);
        self.animate_entry = true;
        window.focus(&self.focus);
        cx.notify();
    }
    pub fn replace_commands(&mut self, model: Model, icons: BTreeMap<u64, Icon>, cx: &mut Context<Self>) {
        self.model = model;
        self.icons = icons;
        self.progressive_owner = None;
        self.extension_anchor = None;
        self.stable_children.clear();
        self.deferred_hover=None;self.aim.reset();
        self.pointer_tracking=false;
        self.navigation.reset(&self.model);
        self.rows.borrow_mut().clear();
        self.scrolls.clear();
        self.panel_geometry.borrow_mut().clear();
        self.focused_item = None;
        cx.notify();
    }
    pub fn update_commands(&mut self, mut model:Model, icons:BTreeMap<u64,Icon>, cx:&mut Context<Self>) {
        // Preserve existing rows, focus, submenu and scroll handles while capabilities arrive.
        if self.secondary.is_empty()&&self.panel_tools.is_empty(){
            model.items=refresh::reconcile_items(&self.model.items,model.items);
        }
        if !self.secondary.is_empty(){
            self.secondary_source=Some(model.clone());
            model=self.project_secondary(&model);
        }
        self.navigation=refresh::retain_navigation(&self.model,&model,&self.navigation);
        self.model=model;self.icons=icons;
        self.rows.borrow_mut().clear();
        cx.notify();
    }
    /// File-context inventories are authoritative snapshots, not predictions.
    /// Keep keyboard identity and scroll handles, but do not append late extensions
    /// after Properties or retain removed/filtered commands as grey duplicates.
    pub fn replace_context_commands(&mut self, model:Model, icons:BTreeMap<u64,Icon>, cx:&mut Context<Self>) {
        let mut model = if self.context_filter {
            let filtered = filtered_context(&model, &self.filter_text);
            self.source_model = Some(model);
            filtered
        } else { model };
        if self.model.items != model.items || self.model.quick != model.quick {
            self.deferred_hover = None;
            self.extension_anchor = self.anchor_extension_refresh(&mut model);
            let navigation = refresh::retain_navigation(&self.model, &model, &self.navigation);
            if self.stable_root_position && let Some(level) = refresh::first_collapsed_panel(
                &self.model, &model, &self.navigation.branch, &navigation.branch,
            ) {
                self.stable_children.truncate(level);
            }
            self.navigation = navigation;
            self.model = model;
            self.rows.borrow_mut().clear();
        }
        self.icons = icons;
        cx.notify();
    }
    pub(crate) fn suspend_context_commands(&mut self, reason: &str, cx: &mut Context<Self>) {
        fn disable(items: &mut [Item], reason: &str) {
            for item in items {
                if item.enabled {
                    item.enabled = false;
                    item.disabled_reason = Some(reason.into());
                }
                if let Kind::Submenu(children) = &mut item.kind {
                    disable(children, reason);
                }
            }
        }
        disable(&mut self.model.items, reason);
        if let Some(quick) = &mut self.model.quick { disable(quick, reason); }
        self.lazy_commands.clear();
        self.keyboard_focus_pending = true;
        cx.notify();
    }

    fn plain_pointer_enabled(&self)->bool {
        static ON:std::sync::OnceLock<bool>=std::sync::OnceLock::new();
        cfg!(windows) && *ON.get_or_init(||!std::env::var_os("FILESMATE_MENU_POINTER").is_some_and(|v|v=="0"))
           && matches!(&self.root_layout,RootLayout::Commands) && self.heading.is_none() && self.filter.is_none()
           && self.panel_tools.is_empty() && self.secondary.is_empty() && self.model.quick.as_ref().is_none_or(|v|v.is_empty())
    }
    fn accept(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        match outcome {
            Outcome::Invoke(id) => {
                if !self.lazy_commands.remove(&id) && !self.keeps_open(id) { self.open = false; }
                cx.emit(MenuEvent::Invoke(id));
            }
            Outcome::Dismiss => {
                self.open = false;
                cx.emit(MenuEvent::Dismissed);
            }
            Outcome::None => return,
            Outcome::Changed => {
                if let Some((&last,parent))=self.navigation.branch.split_last(){
                    if let Some(item)=self.model.at(parent).get(last){
                        if self.lazy_commands.remove(&item.id){cx.emit(MenuEvent::Invoke(item.id));}
                    }
                }
            }
        }
        cx.notify();
    }
    fn finish_sibling(&mut self,cx:&mut Context<Self>){
        let Some(p)=self.deferred_hover.take() else{return};
        if !self.open || !self.navigation.branch.starts_with(&p.parent)
            || self.navigation.branch.get(p.parent.len())!=Some(&p.owner){return}
        let mut target=p.parent.clone();target.push(p.index);
        if !self.rows.borrow().get(&target).is_some_and(|bounds|self.aim.over(pointer_rect(*bounds))){return}
        self.aim.reset();
        self.navigation_active=false;
        self.pointer_tracking=self.plain_pointer_enabled();
        let outcome=self.navigation.hover_expected(&self.model,&p.parent,p.index,p.id,self.open);
        self.accept(outcome,cx);
    }
    fn defer_sibling_hover(&mut self,parent:&[usize],index:usize,id:u64,cx:&mut Context<Self>)->bool{
        self.deferred_hover=None;
        if !self.navigation.branch.starts_with(parent){return false}
        let Some(&owner)=self.navigation.branch.get(parent.len()) else{return false};
        if owner==index{return false}
        let path=&self.navigation.branch[..=parent.len()];
        let Some(bounds)=self.rows.borrow().get(path).copied() else{return false};
        let Some(&child)=self.panel_regions.get(path.len()) else{return false};
        let stamp=std::time::Instant::now();
        if !self.aim.toward(pointer_rect(bounds),child,stamp){return false}
        self.deferred_hover=Some(SiblingHover{parent:parent.to_vec(),owner,index,id,stamp});
        // One timer per candidate. Motion extends it without spawning per pixel.
        cx.spawn(async move|weak,cx|{
            let mut wait=super::menu_aim::SETTLE;
            loop{
                Timer::after(wait).await;
                let Ok(Some(delay))=weak.update(cx,|menu,cx|{
                    if !menu.deferred_hover.as_ref().is_some_and(|p|p.stamp==stamp && p.id==id){return None}
                    if let Some(left)=menu.aim.remaining(std::time::Instant::now()){return Some(left)}
                    menu.finish_sibling(cx);
                    None
                }) else{break};
                wait=delay;
            }
        }).detach();
        true
    }
    pub fn escape(&mut self,cx:&mut Context<Self>) {self.key("escape",cx);}

    pub(crate) fn escape_submenu(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.open || self.navigation.branch.is_empty() {
            return false;
        }
        let composing = self.active_secondary_owner().and_then(|owner| self.secondary.get(&owner))
            .is_some_and(|state| state.input.read(cx).buffer.marked.is_some());
        if !composing { self.escape(cx); }
        true
    }

    fn extension_grid(&self, owner: u64, items: &[Item], width: f32) -> Option<extension_grid::Grid> {
        self.secondary.get(&owner).filter(|s| s.spec.extension_badges).map(|_| {
            let inner = width - 2. * (super::metrics::popup_padding(&self.theme) + 1.);
            extension_grid::Grid::new(items, inner, super::metrics(&self.theme).menu_height)
        })
    }

    fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        self.deferred_hover=None;self.aim.reset();
        self.pointer_tracking=false;
        self.navigation_active=true;
        let owner=self.active_secondary_owner().unwrap_or(0);
        if key=="tab"&&(self.panel_tools.contains_key(&owner)||self.secondary.contains_key(&owner)) {
            if self.header_focus.is_some(){self.header_focus=None;self.search_focus=self.secondary.contains_key(&owner).then_some(owner);}
            else if self.search_focus.is_some(){self.search_focus=None;}
            else{self.header_focus=self.panel_tools.get(&owner).filter(|item|item.enabled).map(|item|item.id);
                if self.header_focus.is_none(){self.search_focus=self.secondary.contains_key(&owner).then_some(owner);}}
            self.keyboard_focus_pending=true;cx.notify();return;
        }
        if matches!(key,"enter"|"space") {
            if let Some(id)=self.header_focus{self.activate_id(id,cx);return;}
        }
        self.header_focus=None;self.search_focus=None;
        let previous_depth = self.navigation.branch.len();
        let horizontal = self
            .navigation
            .cursor
            .filter(|_| self.navigation.branch.is_empty() && self.navigation.quick_cursor.is_none())
            .and_then(|index| self.model.items.get(index))
            .and_then(|item| self.presentation_layout().horizontal_target(item.id, key));
        let items = self.model.at(&self.navigation.branch);
        let grid = self.panel_regions.get(previous_depth)
            .and_then(|rect| self.extension_grid(owner, items, rect.width));
        let target = grid.as_ref().and_then(|g| g.target(items, self.navigation.cursor?, key));
        let outcome = if let Some(index) = target {
            self.navigation.cursor = Some(index);
            Outcome::Changed
        } else if let Some(id) = horizontal {
            if let Some(index) = self
                .model
                .items
                .iter()
                .position(|item| item.id == id && item.focusable())
            {
                self.navigation.cursor = Some(index);
                Outcome::Changed
            } else {
                if matches!(self.presentation_layout(), RootLayout::SortSettings { .. }) {
                    self.navigation.key(&self.model, key)
                } else {
                    Outcome::None
                }
            }
        } else {
            self.navigation.key(&self.model, key)
        };
        if let Some(index) = self.navigation.cursor {
            if let Some(scroll) = self.scrolls.get(self.navigation.branch.len()) {
                if self.navigation.branch.is_empty()
                    && !matches!(self.presentation_layout(), RootLayout::Commands)
                {
                    if let Some(bounds) = self.rows.borrow().get(&vec![index]) {
                        let viewport = scroll.bounds();
                        let delta = if bounds.top() < viewport.top() {
                            viewport.top() - bounds.top()
                        } else if bounds.bottom() > viewport.bottom() {
                            viewport.bottom() - bounds.bottom()
                        } else {
                            px(0.)
                        };
                        let mut offset = scroll.offset();
                        offset.y += delta;
                        scroll.set_offset(offset);
                    }
                } else {
                    let row = grid.as_ref().filter(|_| self.navigation.branch.len() == previous_depth)
                        .map_or(index, |g| g.row_index(index));
                    scroll.scroll_to_item(row);
                }
            }
        }
        self.keyboard_focus_pending = matches!(outcome, Outcome::Changed);
        if self.navigation.branch.len() > previous_depth && matches!(outcome, Outcome::Changed) {
            self.search_focus=self.active_secondary_owner().filter(|owner|self.secondary.contains_key(owner));
        }
        self.accept(outcome, cx);
    }
    /// Route accessibility Invoke through the exact same enabled-state gate and
    /// submenu state transition as mouse/keyboard. IDs must be unique per model.
    pub fn activate_id(&mut self, id: u64, cx: &mut Context<Self>) {
        self.deferred_hover=None;self.aim.reset();
        if !self.open {
            return;
        }
        self.navigation_active = true;
        if let Some(item)=self.panel_tools.values().find(|item|item.id==id) {
            if item.enabled{self.accept(Outcome::Invoke(id),cx);}return;
        }
        if let Some(quick) = &self.model.quick {
            if let Some(item) = quick.iter().find(|i| i.id == id) {
                let outcome = if item.focusable() {
                    Outcome::Invoke(id)
                } else {
                    Outcome::None
                };
                self.accept(outcome, cx);
                return;
            }
        }
        self.focused_item = Some(id);
        if let Some(mut path) = self.item_path(id) {
            let index = path.pop().unwrap();
            let outcome = self.navigation.invoke(&self.model, &path, index);
            self.accept(outcome, cx);
        }
    }
    fn item_path(&self, id: u64) -> Option<Vec<usize>> {
        fn find(items: &[Item], id: u64, path: &mut Vec<usize>) -> bool {
            for (index, item) in items.iter().enumerate() {
                path.push(index);
                if item.id == id && item.focusable() {
                    return true;
                }
                if let Kind::Submenu(children) = &item.kind {
                    if find(children, id, path) {
                        return true;
                    }
                }
                path.pop();
            }
            false
        }
        let mut path = Vec::new();
        find(&self.model.items, id, &mut path).then_some(path)
    }
    fn sync_accessibility_focus(&mut self, window: &Window) {
        let focused = self.item_focus.borrow().iter()
            .find_map(|(id, focus)| focus.is_focused(window).then_some(*id));
        if focused == self.focused_item { return; }
        self.focused_item = focused;
        if self.pointer_tracking && focused.is_some(){self.pointer_tracking=false;self.navigation_active=true;}
        let Some(id) = focused else { return; };
        if let Some(index) = self.model.quick.as_ref()
            .and_then(|items| items.iter().position(|item| item.id == id && item.focusable())) {
            self.navigation.branch.clear();
            self.navigation.cursor = None;
            self.navigation.quick_cursor = Some(index);
        } else if let Some(mut path) = self.item_path(id) {
            if let Some(index) = path.pop() {
                self.navigation.focus(&self.model, &path, index);
            }
        }
    }
    fn item_height(&self, item: &Item) -> f32 {
        let m = super::metrics(&self.theme);
        match item.kind {
            Kind::Separator => m.gap + 1.,
            // Uniform dropdown rows align the scroll viewport at either end.
            Kind::Heading if !self.end_dropdown => (super::MenuRoles::SECONDARY * 1.5 + m.gap).ceil(),
            _ => m.menu_height,
        }
    }
    fn panel_size(&self, items: &[Item], root: bool, window: &Window) -> (f32, f32) {
        let t = &self.theme;
        let m = super::metrics(t);
        let mut widths=self.text_widths.borrow_mut();let scale=window.scale_factor().to_bits();
        if widths.font!=t.font || widths.fallbacks!=t.fallbacks || widths.rev!=t.revision || widths.scale!=scale {
            *widths=MenuTextWidths{font:t.font.clone(),fallbacks:t.fallbacks.clone(),rev:t.revision,scale,..Default::default()};
        }
        let mut measure = |value: &str, size: f32| {
            let key=size.to_bits();
            if let Some(v)=widths.store.get(&key).and_then(|w|w.get(value)){return *v;}
            let text: SharedString = value.to_owned().into();
            let run = TextRun {
                len: text.len(),
                font: ui_style::font(t),
                color: rgb(t.text).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let measured=f32::from(
                window
                    .text_system()
                    .shape_line(text, px(size), &[run], None)
                    .width,
            ).ceil();
            if widths.count>=512 {widths.store.clear();widths.count=0;}
            widths.store.entry(key).or_default().insert(value.to_owned(),measured);widths.count+=1;
            measured
        };
        let has_icons = self.row_icon.is_some() || items.iter().any(|item| self.icons.contains_key(&item.id));
        let width = items
            .iter()
            .filter(|i| !matches!(i.kind, Kind::Separator))
            .map(|item| {
                menu_geometry::padded_row_width(
                    measure(&item.label, if self.pdf_overflow && item.kind==Kind::Heading {super::MenuRoles::SECONDARY}else{super::MenuRoles::LABEL}),
                    item.shortcut.as_ref().map(|s| measure(s, super::MenuRoles::SECONDARY)),
                    has_icons, matches!(item.kind, Kind::Submenu(_)),
                    m.gap, super::MenuRoles::ICON_SLOT, super::MenuRoles::ICON * 0.7, super::metrics::popup_row_padding(t),
                ) + if item.show_choice_mark&&item.choice&&!matches!(item.kind,Kind::Submenu(_)){super::MenuRoles::ICON+m.gap}else{0.}
            })
            .fold(0., f32::max);
        let quick_height = if root && self.model.quick.is_some() {
            m.control_height + m.gap * 1.5 + 1.
        } else {
            0.
        };
        if root {
            let divider = t.gap * 2. + 1.;
            match self.presentation_layout() {
                RootLayout::View { .. } => {
                    let height = self.view_card_height().expect("View presentation retains card layout");
                    return (
                        (width + m.gap * 2.).clamp(300., 312.),
                        height + m.gap * 2. + 2.,
                    );
                }
                RootLayout::Sort { methods, order, .. } => {
                    let height = (methods.len() + order.len() + 1) as f32 * m.menu_height
                        + (super::MenuRoles::SECONDARY * 1.5 + t.gap) * if order.is_empty(){2.}else{3.}
                        + divider * if order.is_empty(){1.}else{2.}
                        + 2.;
                    return (
                        (width + m.gap * 2.).clamp(260., 312.),
                        height + m.gap * 2. + 2.,
                    );
                }
                RootLayout::SortSettings { choices, .. } => {
                    let columns = super::model::SORT_SETTINGS_COLUMNS;
                    let rows = choices.len().div_ceil(columns);
                    let body_width = width.max(136.) * columns as f32 + m.gap * (columns - 1) as f32;
                    let body_height = m.menu_height * (rows + 1) as f32
                        + m.gap * rows.saturating_sub(1) as f32 + divider;
                    return (body_width + m.gap * 2. + 2., body_height + m.gap * 2. + 2.);
                }
                RootLayout::Filter { fields, chips, .. } => {
                    // The localized title and scope share one line. Measure them
                    // together before wrapping chips or placing the child panel.
                    let header = self.heading.as_ref().map_or(0., |(title, scope)| {
                        let title = measure(title, super::MenuRoles::LABEL);
                        let scope = scope.as_deref().map_or(0., |s| {
                            m.gap + measure(s, super::MenuRoles::SECONDARY)
                        });
                        title + scope + 2. * (m.gap + super::metrics::popup_row_padding(t) + 1.)
                            + m.gap // allow for the semibold title
                    });
                    let width = (width + m.gap * 2.).clamp(300., 312.).max(header.ceil().min(400.));
                    // Field wrappers contain full menu rows, which can be taller than chrome inputs.
                    let mut height = fields.len() as f32 * (m.menu_height + m.gap*2.).max(m.input_height)
                        + m.menu_height.max(m.control_height+m.gap)
                        + divider
                        + (fields.len() + 1) as f32 * m.gap*0.5;
                    if !chips.is_empty() {
                        let mut lines = 1.;
                        let mut used = 0.;
                        let available = width - m.gap * 2. - 2.;
                        for chip in chips {
                            let size =
                                (measure(chip, super::MenuRoles::SECONDARY) + m.gap * 2.).min(available);
                            if used > 0. && used + m.gap + size > available {
                                lines += 1.;
                                used = 0.;
                            }
                            used += size + if used > 0. { m.gap } else { 0. };
                        }
                        height += divider
                            + m.gap * 2.
                            + (lines * m.menu_height + (lines - 1.) * m.gap).max(m.control_height);
                    }
                    return (width, height + m.gap * 2. + 2.);
                }
                RootLayout::Commands => {}
            }
        }
        // A fractional DPI scale can round the icon, the flex cell and the
        // shortcut in opposite directions. Leave the label its full advance.
        let width = menu_geometry::panel_width(width + 4., root && !self.pdf_overflow,
            root && self.model.quick.is_some(), root && self.filter.is_some(),
            m.gap, super::action_min_width(t) + 2. * m.gap);
        let query_height = if root && self.filter.is_some() {
            m.input_height + m.gap
        } else {
            0.
        };
        (
            width,
            items.iter().map(|i| self.item_height(i)).sum::<f32>()
                + m.gap * 2.
                + 2.
                + quick_height
                + query_height,
        )
    }
    fn decorate(&self, row: Stateful<Div>, item: &Item, show_tooltips: bool, cx: &mut Context<Self>) -> AnyElement {
        // Accessibility focus must remain in the menu keyboard event tree.
        let focus = self.item_focus.borrow_mut().entry(item.id)
            .or_insert_with(|| cx.focus_handle()).clone();
        let row = tooltips::disabled_hint(row.track_focus(&focus), item, show_tooltips, &self.theme);
        match &self.decorator {
            Some(decorate) => decorate(
                row,
                Accessibility {
                    id: item.id,
                    label: match &self.root_layout {
                        RootLayout::Filter { fields, .. } => fields
                            .iter()
                            .find(|(_, id)| *id == item.id)
                            .map(|(label, _)| format!("{label}：{}", item.label))
                            .unwrap_or_else(|| item.label.clone()),
                        _ => item.label.clone(),
                    },
                    enabled: item.enabled,
                    selected: item.selected,
                    choice: item.choice,
                    submenu: matches!(item.kind, Kind::Submenu(_)),
                    heading: item.kind == Kind::Heading,
                    description: item.disabled_reason.clone().or_else(|| item.shortcut.clone()),
                    focus,
                },
            ),
            None => row.into_any_element(),
        }
    }
    fn panel(&self, path: Vec<usize>, rect: Rect, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let m = super::metrics(t);
        let padding=super::metrics::popup_padding(t);
        // The ordinary command panel has one border and the same inset on all sides.
        // Its animated selection and the row's hover/keyboard fill share one contour.
        let row_radius = if self.pdf_overflow {
            crate::ui_style::PdfChromeRadii::new(t).control
        } else if matches!(self.root_layout, RootLayout::SortSettings { .. }) {
            m.control_radius
        } else if matches!(self.root_layout, RootLayout::Commands)
            && !self.search_filter_cards && self.filter.is_none()
        {
            m.row_radius.min(ui_style::inset_radius(m.card_radius, 1. + padding))
        } else {
            m.row_radius
        };
        let root = path.is_empty();
        let items = self.model.at(&path);
        let has_icons = self.row_icon.is_some() || items.iter().any(|item| self.icons.contains_key(&item.id));
        let panel_index = path.len();
        // A parent panel stays in view while its submenu owns the pointer path.
        let show_tooltips = panel_index == self.navigation.branch.len();
        let owners:Vec<_>=path.iter().enumerate().filter_map(|(depth,index)|self.model.at(&path[..depth]).get(*index).map(|item|item.id)).collect();
        let radio_groups:Vec<_>=selection::groups(items).into_iter().map(|group|{
            let motion=ui_style::ChoiceGroup::new(SharedString::from(format!("menu-selection-{owners:?}-{}",group.key)),group.selected,t);
            let motion=if self.search_filter_cards && !root { motion.card_surfaces() }
                else { motion.menu_surface(row_radius) };
            (group.members,motion)
        }).collect();
        let quick = if root { self.model.quick.clone() } else { None };
        // Bound the scroll viewport explicitly, including at fractional DPI.
        // Rows keep their natural heights; overflow belongs to the list, not the popup.
        let body_height=(rect.height-2.*padding-2.).max(0.);
        let mut content = div().flex().flex_col().flex_1().min_h_0().max_h(px(body_height));
        let heading=if root {self.heading.clone()}else{
            let mut parent=path.clone();let at=parent.pop();
            at.and_then(|at|self.model.at(&parent).get(at)).and_then(|item|
                self.submenu_titles.get(&item.id).cloned().map(|title|(title,None)))
        };
        let owner=self.secondary_owner(&path).unwrap_or(0);
        let grid = self.extension_grid(owner, items, rect.width);
        if let Some((title,subtitle))=heading {
            let count = grid.as_ref()
                .and_then(|_| self.model.items.iter().find(|i| i.id == owner))
                .and_then(extension_grid::selection)
                .map(|values| values.len());
            content=content.child(div().flex_shrink_0().h(px(m.menu_height+m.gap)).px(px(if grid.is_some() { 2. } else { super::metrics::popup_row_padding(t) }))
                .flex().items_center().gap(px(m.gap)).child(div().min_w_0()
                    .when(grid.is_none(), |d| d.flex_1()).truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(subtitle.map(|text|div().min_w_0().truncate().text_size(px(super::MenuRoles::SECONDARY)).text_color(rgb(t.muted)).child(text)))
                .when_some(count, |d, count| d.child(div().flex_shrink_0()
                    .text_size(px(super::MenuRoles::SECONDARY)).text_color(rgb(t.muted))
                    .child(format!("{} {count}", fm_settings::localization::tr("已选")))))
                .when(grid.is_some(), |d| d.child(div().flex_1()))
                .children(self.header_tool(owner,show_tooltips,cx)));
        }
        if let Some(state)=self.secondary.get(&owner){
            content=content.child(div().flex_shrink_0().mb(px(m.gap)).child(state.input.clone()));
            if let Some(hint)=state.spec.hint{content=content.child(div().min_w_0().flex_shrink_0().mb(px(m.gap))
                .text_size(px(super::MenuRoles::SECONDARY)).text_color(rgb(t.muted)).child(fm_settings::localization::tr(hint)));}
        }
        if root {
            if let Some(input) = &self.filter {
                content = content.child(div().mb(px(m.gap)).child(input.clone()));
            }
        }
        let rendered = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                if item.kind == Kind::Separator {
                    return div()
                        .h(px(self.item_height(item)))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .px(px(m.gap))
                        .child(div().w_full().h(px(1.)).bg(rgba((t.border << 8) | 0x60)))
                        .into_any_element();
                }
                if item.kind == Kind::Heading {
                    let row = div().id(("menu-heading", panel_index * 1024 + index))
                        .h(px(self.item_height(item)))
                        .flex_shrink_0()
                        .px(px(m.gap))
                        .flex()
                        .items_center()
                        .text_size(px(super::MenuRoles::SECONDARY))
                        .text_color(rgb(t.muted))
                        .child(item.label.clone());
                    let mut heading = item.clone(); heading.id = 79000 + (panel_index * 1024 + index) as u64;
                    return self.decorate(row, &heading, show_tooltips, cx);
                }
                let marked = item.selected && !self.checkmarks_only;
                let show_cursor = self.navigation_active || if self.checkmarks_only {
                    self.focused_item == Some(item.id)
                } else {
                    self.heading.is_none() && !self.pointer_tracking
                };
                let selected = marked
                    || (show_cursor && self.navigation.quick_cursor.is_none()
                        && self.navigation.branch == path && self.navigation.cursor == Some(index))
                    || (self.navigation.branch.starts_with(&path)
                        && self.navigation.branch.get(path.len()) == Some(&index));
                let animated=item.enabled&&radio_groups.iter().any(|(members,_)|members.contains(&item.id));
                let mut row_path = path.clone();
                row_path.push(index);
                let capture_path = row_path.clone();
                let positions = self.rows.clone();
                let click_path = path.clone();
                let click_id = item.id;
                let hover_path = path.clone();
                let submenu = matches!(item.kind, Kind::Submenu(_));
                let icon = self.icons.get(&item.id).copied();
                let card = root.then(|| self.presentation_layout().view_card(item.id)).flatten();
                let field_label=if root {match &self.root_layout {
                    RootLayout::Filter{fields,..}=>fields.iter().enumerate().find(|(_,(_,id))|*id==item.id)
                        .map(|(index,(label,_))|(index,*label)),_=>None
                }}else{None};
                // Only extension choices change their presentation. Command
                // labels (including the dot) remain intact for filtering and UIA.
                let extension = grid.as_ref().and_then(|_| extension_grid::suffix(item));
                let summary = field_label.and_then(|_| self.secondary.get(&item.id))
                    .filter(|s| s.spec.extension_badges)
                    .and_then(|_| extension_grid::selection(item));
                let filter_value = self.search_filter_cards && !root && item.choice && extension.is_none();
                let filter_field = self.search_filter_cards && field_label.is_some();
                let direction=root && match &self.root_layout {RootLayout::Sort{directions,..}=>directions.contains(&item.id),_=>false};
                let footer=root && match &self.root_layout{RootLayout::Filter{reset,apply,..}=>item.id==*reset||item.id==*apply,_=>false};
                let height = match card {
                    Some(ViewCard::Mode(_)) => super::view_cards::mode_height(t),
                    Some(ViewCard::Pane(_)) => super::view_cards::pane_height(t),
                    None => if field_label.is_some(){(m.menu_height+m.gap*2.).max(m.input_height)}else if footer{m.menu_height.max(m.control_height+m.gap)}else{m.menu_height},
                };
                let row = div()
                    .id(("approved-menu-row", item.id))
                    .relative()
                    .h(px(height))
                    .flex_shrink_0()
                    .w_full();
                let row = if let Some(suffix) = extension {
                    let focus = self.navigation_active && self.navigation.branch == path
                        && self.navigation.cursor == Some(index);
                    let hover = !self.navigation_active;
                    extension_grid::badge(row, item, suffix, focus, hover, height, t)
                } else {
                    row.px(px(super::metrics::popup_row_padding(t)))
                    .flex()
                    .items_center()
                    .gap(px(m.gap))
                    .rounded(px(row_radius))
                    .when(filter_value, |d| d.h(px((height - m.gap / 2.).max(1.))).my(px(m.gap / 4.)))
                    .when(filter_value || filter_field, |d| d.rounded(px(m.control_radius)).border_1()
                        .border_color(rgb(if item.selected { t.accent } else { t.border }))
                        .when(!animated && !selected, |d| d.bg(ui_style::surface(t, t.raised))))
                    .when(field_label.is_some()&&!filter_field&&!selected,|d|d.bg(ui_style::role_surface(t,ui_style::SurfaceRole::SettingsControl)))
                    .when(
                        (marked && !animated) || (card.is_none() && selected && !marked),
                        |d| d.bg(ui_style::role_surface(t, if marked {
                            ui_style::SurfaceRole::FileSelected
                        } else {
                            ui_style::SurfaceRole::ControlHover
                        })),
                    )
                    .when(card.is_some(), |d| {
                        d.border_1()
                            .border_color(rgb(if selected && !item.selected {
                                t.accent
                            } else {
                                t.border
                            }))
                    })
                    .text_color(rgb(if item.enabled { t.text } else { t.muted }))
                    .when(item.enabled, |d| {
                        // While a keyboard/a11y command owns the highlight, a stationary
                        // pointer must not paint a second selected-looking command. Actual
                        // hover entry below restores pointer ownership with a normal redraw.
                        d.cursor_pointer().when(!(self.navigation_active && self.plain_pointer_enabled()),|d|d.hover(|d| {
                            d.bg(if animated&&item.selected {transparent_black()} else {ui_style::role_surface(
                                t,
                                ui_style::SurfaceRole::ControlHover,
                            )})
                        }))
                    })
                    .when_some(card, |d, card| {
                        d.child(super::view_cards::content(
                            card,
                            &item.label,
                            item.enabled,
                            t,
                        ))
                    })
                    .when(card.is_none(), |d| {
                        d.when(has_icons && !footer, |d| {
                            d.child(
                                div()
                                    .w(px(if field_label.is_some(){super::MenuRoles::ICON_SLOT+m.gap}else{super::MenuRoles::ICON_SLOT}))
                                    .h(px(if field_label.is_some(){super::MenuRoles::ICON_SLOT+m.gap}else{super::MenuRoles::ICON}))
                                    .flex_shrink_0().flex().items_center().justify_center()
                                    .children(self.row_icon.as_ref().and_then(|render| render(item.id, super::MenuRoles::ICON))
                                        .or_else(|| icon.map(|icon| icon.render(t, super::MenuRoles::ICON,
                                            if !item.enabled { t.muted } else if selected { t.accent } else { t.text }).into_any_element()))),
                            )
                        })
                        .when_some(field_label,|d,(_,label)|d.child(div().flex_1().min_w(px(super::MenuRoles::LABEL*4.)).truncate().font_weight(FontWeight::MEDIUM).child(label)))
                        .child(if let Some(values) = summary.as_deref() {
                            extension_grid::summary(values, t)
                        } else {
                            div().when(field_label.is_none(),|d|d.flex_1()).when(field_label.is_some(),|d|d.max_w(px(super::MenuRoles::LABEL*9.))).min_w_0().truncate().when(footer || filter_value,|d|d.text_center())
                            .when(filter_value && has_icons, |d| d.mr(px(super::MenuRoles::ICON_SLOT + m.gap)))
                            .when(filter_value && !has_icons, |d| d.mx(px(super::MenuRoles::ICON + m.gap)))
                            .child(item.label.clone())
                        })
                        .when(item.show_choice_mark&&item.choice&&item.selected&&!submenu&&!direction&&field_label.is_none(),|d|
                            d.child(ui_style::glyph(Glyph::Check,super::MenuRoles::ICON,t.accent)
                                .when(filter_value, |g| g.absolute().right(px(super::metrics::popup_row_padding(t)))
                                    .top_0().bottom_0())))
                        .children(item.shortcut.as_ref().map(|s| {
                            div()
                                .ml(px(menu_geometry::SHORTCUT_INSET))
                                .flex_shrink_0()
                                .text_size(px(super::MenuRoles::SECONDARY))
                                .text_color(rgb(t.muted))
                                .child(s.clone())
                        }))
                        .when(submenu, |d| {
                            d.child(ui_style::glyph(
                                Glyph::ChevronRight,
                                super::MenuRoles::ICON * 0.7,
                                t.muted,
                            ))
                        })
                    })
                };
                let row = row.child(
                        canvas(
                            move |bounds, _, _| {
                                positions.borrow_mut().insert(capture_path, bounds);
                            },
                            |_, _, _, _| {},
                        )
                        // Anchor in the row's border box. The default flex
                        // origin starts after padding and shifts the hit area.
                        .absolute().left_0().top_0()
                        .size_full(),
                    )
                    .on_hover(cx.listener(move |s, hovered: &bool, _, cx| {
                        if !*hovered {
                            if s.deferred_hover.as_ref().is_some_and(|p|p.id == click_id) {
                                s.deferred_hover = None;
                            }
                            return;
                        }
                        if s.open && s.model.at(&hover_path).get(index).is_some_and(|item| item.id == click_id) {
                            if s.defer_sibling_hover(&hover_path, index, click_id, cx) {
                                return;
                            }
                            let started = latency::enabled().then(std::time::Instant::now);
                            // Only plain command popups: presentation cards, secondary
                            // panels, quick actions and filter controls retain their renderer.
                            // A cosmetic leaf transition still updates the real Navigation,
                            // including the cursor used by the next keyboard action.
                            let fast=s.plain_pointer_enabled();
                            let entering=fast && (!s.pointer_tracking || s.navigation_active);
                            let structure=fast.then(||(s.navigation.branch.clone(),s.navigation.quick_cursor));
                            s.pointer_tracking=fast;
                            s.navigation_active=false;
                            let outcome = s.navigation.hover_expected(&s.model, &hover_path, index, click_id, s.open);
                            if let Some((prev_branch,prev_quick))=structure {
                                let unchanged=prev_branch==s.navigation.branch && prev_quick==s.navigation.quick_cursor;
                                if !entering && unchanged && matches!(outcome,Outcome::Changed|Outcome::None){return;}
                                if entering && matches!(outcome,Outcome::None){cx.notify();return;}
                            }
                            if matches!(outcome, Outcome::Changed) {
                                if let Some(started) = started { s.hover_probe.push(click_id, started); }
                            }
                            s.accept(outcome, cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Right,cx.listener(move|s,_,_,cx|{
                        if s.open {if let Some(action)=s.context_commands.get(&click_id).copied(){
                            s.open=false;cx.emit(MenuEvent::Invoke(action));cx.notify();
                        }}
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                        s.deferred_hover = None;
                        s.aim.reset();
                        if submenu && let Some(pos) = event.mouse_position() {
                            s.aim.sample((pos.x.into(), pos.y.into()), std::time::Instant::now());
                        }
                        s.navigation_active = event.is_keyboard();
                        let outcome = s.navigation.invoke_expected(&s.model, &click_path, index, click_id, s.open);
                        s.accept(outcome, cx);
                        cx.stop_propagation();
                    }));
                let row = match &self.row_behavior {
                    Some(behavior) => behavior(row, item.id),
                    None => row,
                };
                let row=self.decorate(row, item, show_tooltips, cx);
                if let Some((_,group))=radio_groups.iter().find(|(members,_)|item.enabled&&members.contains(&item.id)) {
                    group.item(item.id,row)
                } else {row}
            })
            .collect::<Vec<_>>();
        if let Some(quick) = quick {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(m.gap * 0.25))
                    .pb(px(m.gap * 0.75))
                    .mb(px(m.gap * 0.75))
                    .border_b_1()
                    .border_color(rgb(t.border))
                    .children(
                        quick
                            .into_iter()
                            .enumerate()
                            .map(|(index, item)| {
                                let icon=self.icons.get(&item.id).copied().unwrap_or(Glyph::More.into());
                                let id = item.id;
                                let enabled = item.enabled;
                                let artwork = self.row_icon.as_ref().and_then(|render|
                                    render(id, super::ChromeRoles::TOOLBAR_ICON));
                                let control = tooltips::quick_action(
                                    &item, icon, artwork, self.navigation.quick_cursor == Some(index), show_tooltips, t,
                                )
                                .h(px(m.control_height))
                                .flex_1()
                                .relative()
                                .when(index > 0, |button| button.child(
                                    div().absolute().left(px(-m.gap * 0.125 - 0.5))
                                        .top(px(4.)).bottom(px(4.)).w(px(1.))
                                        .bg(rgba((t.border << 8) | 0x94)),
                                ))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if enabled {
                                        s.accept(Outcome::Invoke(id), cx);
                                    }
                                    cx.stop_propagation();
                                }));
                                self.decorate(control, &item, show_tooltips, cx)
                            }),
                    ),
            );
        }
        // Put the rail in the popup padding so filtering never shifts the columns.
        let rail_offset = if grid.is_some() && padding >= 5. { 2. } else { -3. };
        let mut list =
            div()
                .id(("menu-panel-scroll", panel_index))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scrolls[panel_index])
                .flex()
                .flex_col()
                .children(if let Some(grid) = grid {
                    grid.compose(items, rendered)
                } else {
                    let layout = if root { self.presentation_layout() } else { &RootLayout::Commands };
                    super::popovers::compose_rows(layout, items, rendered, t)
                }).into_any_element();
        for (_,group) in radio_groups {list=group.finish(list);}
        content=content.child(list);
        // Paint a visible scroll rail from the actual laid-out viewport. Reading
        // the handle at paint time keeps the thumb correct during wheel scrolling.
        let scroll = self.scrolls[panel_index].clone();
        let geometry_log = self.panel_geometry.clone();
        let popup_id=cx.entity_id().as_u64();
        let track_color = t.border;
        let thumb_color = t.muted;
        let reduce_motion=t.reduce_motion;
        let overflow_rail = canvas(|bounds, _, _| bounds, move |_, _, window, cx| {
            let bounds = scroll.bounds();
            let overflow = f32::from(scroll.max_offset().height);
            let view = f32::from(bounds.size.height);
            // Ignore at most one device pixel of fractional border/layout rounding.
            let rail = overflow > 1. / window.scale_factor() + 0.01;
            let measured=(view,overflow,rect.x,rect.y,rect.width,rect.height,window.scale_factor());
            if geometry_log.borrow_mut().insert(panel_index, measured) != Some(measured) {
                crate::record(serde_json::json!({"event":"menu_panel_geometry", "panel":panel_index,
                    "popup":popup_id,"x":rect.x,"y":rect.y,"scale":window.scale_factor(),
                    "width":rect.width,"height":rect.height,"viewport":view,"overflow":overflow,"rail":rail}));
            }
            if !rail { return; }
            let geometry = crate::scrollbar::Geometry::new(view, view + overflow);
            let top = geometry.thumb_top(-f32::from(scroll.offset().y));
            let left = bounds.right() + px(rail_offset);
            let rail_bounds=Bounds::new(point(left,bounds.top()),size(px(3.),bounds.size.height));
            let alpha = crate::scrollbar::quiet_opacity(("menu-rail-fade", panel_index),
                bounds, reduce_motion, window, cx);
            window.paint_quad(fill(rail_bounds, crate::scrollbar::ink(track_color,alpha)));
            window.paint_quad(fill(Bounds::new(point(left, bounds.top() + px(top)), size(px(3.), px(geometry.thumb))), crate::scrollbar::ink(thumb_color,alpha)));
        }).absolute().size_full();
        div()
            .id(("approved-menu-panel", panel_index))
            // Only the real root panel owns default mouse focus. The full-window
            // dismiss layer must let the newly clicked pane retain its focus.
            .when(root, |d| d.track_focus(&self.focus))
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.width))
            .h(px(rect.height))
            .occlude()
            .overflow_hidden()
            .flex()
            .flex_col()
            .p(px(padding))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .rounded(px(if self.pdf_overflow {crate::ui_style::PdfChromeRadii::new(t).frame}else{m.card_radius}))
            .border_1()
            .border_color(rgb(t.border))
            .bg(ui_style::floating_material(t))
            .shadow(ui_style::elevation::shadows(t, ui_style::elevation::Elevation::Popover))
            .child(content)
            .child(overflow_rail)
            .into_any_element()
    }
}

impl Render for MenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        if self.keyboard_focus_pending {
            self.keyboard_focus_pending = false;
            // Escape may arrive through the host action and remove a focused child.
            window.focus(&self.focus_handle(cx));
        }
        if self.extension_anchor.as_ref().is_some_and(|anchor| {
            self.navigation.branch.first().and_then(|i| self.model.items.get(*i))
                .is_none_or(|item| item.id != anchor.owner)
        }) {
            self.restore_extension_order();
        }
        self.sync_accessibility_focus(window);
        let hover_sample = self.hover_probe.take();
        let viewport = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        );
        while self.scrolls.len() <= self.navigation.branch.len() {
            self.scrolls.push(ScrollHandle::new());
        }
        let delta=2.*(super::metrics::popup_padding(&self.theme)-super::metrics(&self.theme).gap);
        let heading=if self.heading.is_some(){super::metrics(&self.theme).menu_height+super::metrics(&self.theme).gap}else{0.};
        let card_height = self.view_card_height().map(|body| body
            + 2. * super::metrics::popup_padding(&self.theme) + 2. + heading);
        let compact = card_height.is_some_and(|height| view_fit::needs_compact(height, viewport.1));
        if compact != self.compact_view {
            self.compact_view = compact;
            self.rows.borrow_mut().clear();
            self.panel_geometry.borrow_mut().clear();
            if let Some(scroll) = self.scrolls.first() { scroll.set_offset(point(px(0.), px(0.))); }
            crate::record(serde_json::json!({"event":"menu_view_presentation",
                "compact":compact,"card_height":card_height,"viewport":viewport.1}));
        }
        let (width,height)=self.panel_size(&self.model.items,true,window);
        let desired=(width+delta,height+delta+heading);
        let root = if let Some(trigger) = self.opener_bounds.filter(|_| self.end_dropdown) {
            super::layout::place_end_dropdown(
                trigger.right().into(), trigger.top().into(), trigger.bottom().into(),
                desired, viewport, super::metrics(&self.theme).menu_height,
            )
        } else {
            let x = f32::from(self.anchor.x);
            let left = if self.pdf_overflow {
                self.opener_bounds.map_or(x, |b| f32::from(b.right()) - desired.0)
            } else if self.center_anchor {
                x - desired.0 / 2.
            } else {
                x
            };
            place_menu_inset((left, self.anchor.y.into()), desired, viewport, 8.)
        };
        let root = if self.stable_root_position {
            let placed = match self.stable_root {
                Some((anchor, previous_viewport, initial))
                    if anchor == self.anchor && previous_viewport == viewport =>
                    super::layout::grow_menu_at_fixed_origin(initial, desired, viewport, 8.),
                _ => { self.stable_children.clear(); root },
            };
            self.stable_root = Some((self.anchor, viewport, placed));
            placed
        } else { root };
        self.panel_regions.clear();
        self.panel_regions.push(root);
        let root_panel = self.panel(Vec::new(), root, cx);
        let root_panel = if self.animate_entry {
            ui_style::appear_menu(self.entry.id("chrome-menu-appear"),
                div().absolute().inset_0().child(root_panel), &self.theme, root.y < f32::from(self.anchor.y))
        } else { root_panel };
        let mut panels = vec![root_panel];
        let mut parent = root;
        let mut path = Vec::new();
        for &index in &self.navigation.branch {
            let items = self.model.at(&path);
            // A filter refresh clears captured row bounds. Match its real heading,
            // field heights and gaps so the submenu stays beside the same row on
            // that first refreshed frame, before layout captures fresh bounds.
            let field_index = if path.is_empty() {
                match &self.root_layout {
                    RootLayout::Filter { fields, .. } => items.get(index).and_then(|item|
                        fields.iter().position(|(_, id)| *id == item.id)),
                    _ => None,
                }
            } else { None };
            let estimated_y = if let Some(field_index) = field_index {
                let m = super::metrics(&self.theme);
                parent.y + 1. + super::metrics::popup_padding(&self.theme)
                    + if self.heading.is_some() { m.menu_height + m.gap } else { 0. }
                    + field_index as f32 * ((m.menu_height + m.gap * 2.).max(m.input_height) + m.gap * 0.5)
                    + self.scrolls.first().map_or(0., |scroll| f32::from(scroll.offset().y))
            } else {
                let m = super::metrics(&self.theme);
                // On the refresh frame row rectangles have been invalidated.
                // Include the command strip, filter, and scroll offset, just
                // as panel() does. Do not detach the replacement from its row.
                let inset = if self.stable_root_position {
                    let header = if path.is_empty() {
                        let quick = if self.model.quick.is_some() { m.control_height + m.gap * 1.5 + 1. } else { 0. };
                        let input = if self.filter.is_some() { m.input_height + m.gap } else { 0. };
                        let title = if self.heading.is_some() { m.menu_height + m.gap } else { 0. };
                        quick + input + title
                    } else { 0. };
                    1. + super::metrics::popup_padding(&self.theme) + header
                        + self.scrolls.get(path.len()).map_or(0., |s| f32::from(s.offset().y))
                } else { m.gap * 0.5 };
                parent.y + inset + items.iter().take(index).map(|i| self.item_height(i)).sum::<f32>()
            };
            path.push(index);
            if self.model.at(&path).is_empty() { break; }
            let y = self
                .rows
                .borrow()
                .get(&path)
                .map_or(estimated_y, |bounds| bounds.origin.y.into());
            let (width,height) = self.panel_size(self.model.at(&path), false, window);
            let delta=2.*(super::metrics::popup_padding(&self.theme)-super::metrics(&self.theme).gap);
            let mut parent_path=path.clone();let at=parent_path.pop();
            let has_heading=at.and_then(|at|self.model.at(&parent_path).get(at)).is_some_and(|item|self.submenu_titles.contains_key(&item.id));
            let owner=at.and_then(|at|self.model.at(&parent_path).get(at)).map(|item|item.id);
            let managed=owner.and_then(|owner|self.secondary.get(&owner));
            let mut desired=if let Some(state)=managed{let m=super::metrics(&self.theme);
                let items = self.model.at(&path);
                let extent = |count, bounds| secondary_model::extent(count, m.menu_height,
                    m.input_height, m.gap, super::metrics::popup_padding(&self.theme),
                    state.spec.hint.is_some(), bounds);
                let (width, one) = extent(1, (viewport.0, f32::MAX));
                if let Some(grid) = self.extension_grid(state.spec.owner, items, width) {
                    let height = one - m.menu_height + grid.body_height();
                    (width, height.min((viewport.1 - 16.).max(1.)))
                } else {
                    extent(items.len(), viewport)
                }
            }else{(width+delta,height+delta+if has_heading{super::metrics(&self.theme).menu_height+super::metrics(&self.theme).gap}else{0.})};
            let rect = if let (true, Some(owner)) = (self.stable_root_position, owner) {
                let level = path.len() - 1;
                if Some(owner) == self.progressive_owner {
                    // Reserve space for classic rows so open submenus stay alongside.
                    desired.0 = desired.0.max(parent.width.min(280.));
                }
                let (initial, opens_left) = match self.stable_children.get(level) {
                    Some(&(id, rect, left)) if id == owner => (rect, left),
                    _ => {
                        self.stable_children.truncate(level);
                        if let Some(scroll) = self.scrolls.get(path.len()) { scroll.set_offset(point(px(0.), px(0.))); }
                        let rect = place_submenu_inset(parent, y, desired, viewport, 8.);
                        let left = rect.x < parent.x;
                        self.stable_children.push((owner, rect, left));
                        (rect, left)
                    }
                };
                let (initial, opens_left) = if self.extension_anchor.as_ref().is_some_and(|a| a.owner == owner) {
                    // Never move an active row to make the final fractional row fit.
                    desired.1 = desired.1.min((viewport.1 - 8. - initial.y).max(1.));
                    desired.0 = desired.0.max(initial.width);
                    (initial, opens_left)
                } else if level > 0 && self.extension_anchor.is_some() {
                    let placed = place_submenu_inset(parent, initial.y, desired, viewport, 8.);
                    (placed, placed.x < parent.x)
                } else {
                    (initial, opens_left)
                };
                super::layout::fit_open_submenu(initial, opens_left, desired, viewport, 8.)
            } else {
                place_submenu_inset(parent, y, desired, viewport, 8.)
            };
            self.panel_regions.push(rect);
            let panel = self.panel(path.clone(), rect, cx);
            let entry = owner.and_then(|owner| self.submenu_openings.entry(
                path.len() - 1, owner, self.animate_entry && !self.navigation_active));
            panels.push(match entry {
                Some(entry) => ui_style::appear_submenu(entry.id("chrome-submenu-appear"), panel, &self.theme),
                None => panel,
            });
            parent = rect;
        }
        let visible_depth = self.panel_regions.len().saturating_sub(1);
        self.stable_children.truncate(visible_depth);
        self.submenu_openings.retain_depth(visible_depth);
        // Place the sibling panels independently so a submenu fade never moves its hit targets.
        let panels = div().absolute().inset_0().children(panels);
        let pointer_owner = cx.weak_entity();
        div()
            .id("approved-menu-overlay")
            .absolute()
            .inset_0()
            .font(ui_style::font(&self.theme))
            .text_size(px(super::MenuRoles::LABEL))
            .text_color(rgb(self.theme.text))
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                let editing=s.secondary.values().map(|state|&state.input).chain(s.filter.iter())
                    .find(|input|input.read(cx).focus.is_focused(window));
                if let Some(input)=editing {
                    if input.read(cx).buffer.marked.is_some(){cx.stop_propagation();return;}
                    // Space belongs to the real text/IME bridge, including extension separators.
                    if e.keystroke.key=="space"{return;}
                }
                use super::key_policy::{self, KeyAction};
                match key_policy::menu(&e.keystroke.key, e.keystroke.modifiers.modified(), e.is_held) {
                    KeyAction::Activate => { s.key(&e.keystroke.key, cx); cx.stop_propagation(); }
                    KeyAction::Consume => cx.stop_propagation(),
                    KeyAction::Ignore => {}
                }
            }))
            .child(
                div()
                    .id("approved-menu-dismiss")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, event:&MouseDownEvent, _, cx| {
                            let same_trigger=s.opener_bounds.is_some_and(|bounds|bounds.contains(&event.position));
                            s.accept(Outcome::Dismiss,cx);
                            // Do not let this same press close and then reopen its owning toolbar button.
                            if same_trigger{cx.stop_propagation();}
                        }),
                    ),
            )
            .child(panels)
            .child(canvas(|_, _, _| {}, move |_, _, window, _| {
                let pointer_owner = pointer_owner.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = pointer_owner.update(cx, |menu, cx| {
                            let now=std::time::Instant::now();
                            menu.aim.sample((event.position.x.into(),event.position.y.into()),now);
                            if menu.deferred_hover.is_some() && menu.aim.remaining(now).is_none(){
                                menu.finish_sibling(cx);
                            }
                        });
                    }
                });
            }).absolute().size_full())
            .children(hover_sample.map(|sample| canvas(
                |_, _, _| {},
                move |_, _, _, _| {
                    let now = std::time::Instant::now();
                    if crate::TRACE.get().is_none() {
                        // Existing explicit timing switch only; no WM observer or file writes during measured interval.
                        eprintln!("fm_qa_menu_hover item={} handler_to_paint_ms={:.3}",sample.item,sample.last_elapsed_ms(now));
                    }
                    crate::record(serde_json::json!({
                        "event": "menu_hover_paint",
                        "item": sample.item,
                        "coalesced_handlers": sample.count,
                        "oldest_handler_to_paint_ms": sample.first_elapsed_ms(now),
                        "latest_handler_to_paint_ms": sample.last_elapsed_ms(now),
                        "clock": "monotonic_wall",
                        "scope": "handler_to_paint_not_os_input_or_display_present"
                    }));
                },
            ).absolute().size_full()))
            .into_any_element()
    }
}
