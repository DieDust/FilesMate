//! Immutable command descriptions plus transient menu navigation. Command IDs
//! belong to the host, including Shell Direct/More. No command is executed here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Command,
    Submenu(Vec<Item>),
    Separator,
    Heading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: u64,
    pub label: String,
    pub shortcut: Option<String>,
    pub disabled_reason: Option<String>,
    pub enabled: bool,
    pub selected: bool,
    pub choice: bool,
    /// Paint a trailing check for selected choices that use a glyph.
    pub show_choice_mark: bool,
    /// Explicit radio identity. Independent checkboxes must leave this unset.
    pub selection_group: Option<u64>,
    pub kind: Kind,
}
impl Item {
    pub fn command(id: u64, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            shortcut: None,
            disabled_reason: None,
            enabled: true,
            selected: false,
            choice: false,
            show_choice_mark: true,
            selection_group: None,
            kind: Kind::Command,
        }
    }
    pub fn submenu(id: u64, label: impl Into<String>, children: Vec<Item>) -> Self {
        Self {
            kind: Kind::Submenu(children),
            ..Self::command(id, label)
        }
    }
    pub fn shell_options(id:u64,label:&str,mut choices:Vec<Item>,native:Item)->Self {
        if choices.is_empty(){return native;}
        choices.push(Self::separator());choices.push(native);
        Self::submenu(id,label,choices)
    }
    pub fn separator() -> Self {
        Self {
            enabled: false,
            kind: Kind::Separator,
            ..Self::command(0, "")
        }
    }
    pub fn heading(label: impl Into<String>) -> Self {
        Self {
            enabled: false,
            kind: Kind::Heading,
            ..Self::command(0, label)
        }
    }
    pub fn disabled_reason(mut self, reason: Option<String>) -> Self { self.disabled_reason=reason; self }
    pub fn enabled(mut self, value: bool) -> Self {
        self.enabled = value;
        self
    }
    pub fn selected(mut self, value: bool) -> Self {
        self.selected = value;
        self.choice = true;
        self
    }
    pub(crate) fn highlight_only(mut self) -> Self {
        self.show_choice_mark = false;
        self
    }
    pub fn radio(mut self, group: u64) -> Self {
        self.choice = true;
        self.selection_group = Some(group);
        self
    }
    pub fn shortcut(mut self, value: impl Into<String>) -> Self {
        self.shortcut = Some(value.into());
        self
    }
    pub fn focusable(&self) -> bool {
        self.enabled && matches!(self.kind, Kind::Command | Kind::Submenu(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Levels(u8),
    All,
}

impl Depth {
    pub fn from_setting(value: u8) -> Self {
        if value == 0 {
            Self::All
        } else {
            Self::Levels(value.clamp(1, 5))
        }
    }
    pub fn setting(self) -> u8 {
        match self {
            Self::Levels(v) => v.clamp(1, 5),
            Self::All => 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RecursiveFolder {
    pub expanded: bool,
    pub depth: Depth,
    pub expand_id: u64,
    pub collapse_id: u64,
    pub depth_menu_id: u64,
    /// 1..5 followed by all. The host maps these to its captured folder identity.
    pub depth_ids: [u64; 6],
}

impl RecursiveFolder {
    pub fn items(&self) -> Vec<Item> {
        vec![
            Item::command(
                if self.expanded {
                    self.collapse_id
                } else {
                    self.expand_id
                },
                if self.expanded {
                    fm_settings::localization::tr("折叠文件夹")
                } else {
                    fm_settings::localization::tr("展开文件夹")
                },
            ),
            Item::submenu(
                self.depth_menu_id,
                fm_settings::localization::tr("展开层数"),
                self.depth_ids
                    .iter()
                    .enumerate()
                    .map(|(index, id)| {
                        let depth = if index == 5 {
                            Depth::All
                        } else {
                            Depth::Levels(index as u8 + 1)
                        };
                        Item::command(
                            *id,
                            if index == 5 {
                                fm_settings::localization::tr("全部").into()
                            } else {
                                fm_settings::localization::format("{} 层", &[("0", format!("{}", index + 1))])
                            },
                        )
                        .selected(depth == self.depth)
                    })
                    .collect(),
            ),
        ]
    }
}

#[derive(Clone, Debug)]
pub struct Model {
    /// Zero to five captured leaf commands. Icons follow command identity, not slot.
    pub quick: Option<Vec<Item>>,
    pub items: Vec<Item>,
}
impl Model {
    pub fn plain(items: Vec<Item>) -> Self {
        Self { quick: None, items }
    }
    pub fn context(
        quick: [Item; 5],
        mut primary: Vec<Item>,
        recursive: Option<RecursiveFolder>,
        direct: Vec<Item>,
        more: Option<Item>,
        properties: Item,
    ) -> Self {
        // Keep common edit commands in the existing accessible five-icon strip.
        // Their identities, disabled reasons and shortcuts are unchanged.
        if let Some(recursive) = recursive {
            primary.push(Item::separator());
            primary.extend(recursive.items());
        }
        if !direct.is_empty() {
            primary.push(Item::separator());
            primary.extend(direct);
        }
        primary.push(Item::separator());
        primary.push(properties);
        // FilesMate actions end at its own Properties page. The sole native-menu
        // escape hatch is a distinct final row, reachable with End in a long list.
        if let Some(more) = more {
            primary.push(Item::separator());
            primary.push(more);
        }
        Self {
            quick: Some(quick.into()),
            items: primary,
        }
    }
    pub fn at(&self, path: &[usize]) -> &[Item] {
        let mut items = self.items.as_slice();
        for index in path {
            match items.get(*index).map(|i| &i.kind) {
                Some(Kind::Submenu(children)) => items = children,
                _ => return &[],
            }
        }
        items
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    None,
    Changed,
    Invoke(u64),
    Dismiss,
}

/// Presentation bindings only. Every root command must remain visible, and
/// the host retains the command IDs and selected/enabled values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewPreview {
    Details,
    List,
    Icons,
    Recursive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewCard {
    Mode(ViewPreview),
    Pane(usize),
}

pub(super) const SORT_SETTINGS_COLUMNS: usize = 2;

#[derive(Clone, Debug, Default)]
pub enum RootLayout {
    #[default]
    Commands,
    Sort {
        methods: Vec<u64>,
        directions: [u64; 2],
        order: Vec<u64>,
    },
    SortSettings {
        choices: Vec<u64>,
        footer: u64,
    },
    Filter {
        fields: Vec<(&'static str, u64)>,
        chips: Vec<String>,
        reset: u64,
        apply: u64,
    },
    View {
        /// Detailed, list, icons and recursive presentation; business IDs stay host-owned.
        modes: [(u64, ViewPreview); 4],
        /// All pane layouts share one grid. Unsupported host capabilities stay disabled.
        panes: Vec<u64>,
        additional: Vec<u64>,
    },
}
impl RootLayout {
    pub fn view_card(&self, id: u64) -> Option<ViewCard> {
        let Self::View { modes, panes, .. } = self else {
            return None;
        };
        modes
            .iter()
            .find(|(command, _)| *command == id)
            .map(|(_, preview)| ViewCard::Mode(*preview))
            .or_else(|| {
                panes
                    .iter()
                    .position(|command| *command == id)
                    .map(ViewCard::Pane)
            })
    }
    pub fn valid_for(&self, model: &Model) -> bool {
        if let Self::View { modes, panes, .. } = self {
            let previews: std::collections::BTreeSet<_> =
                modes.iter().map(|(_, kind)| *kind as u8).collect();
            if previews.len() != 4
                || modes.iter().map(|(id, _)| id).chain(panes).any(|id| {
                    !model
                        .items
                        .iter()
                        .any(|item| item.id == *id && item.kind == Kind::Command)
                })
            {
                return false;
            }
        }
        let ids: Vec<u64> = match self {
            Self::Commands => return true,
            Self::Sort {
                methods,
                directions,
                order,
            } => methods
                .iter()
                .chain(directions)
                .chain(order)
                .copied()
                .collect(),
            Self::SortSettings { choices, footer } => {
                if choices.is_empty() { return false; }
                choices.iter().copied().chain([*footer]).collect()
            }
            Self::Filter {
                fields,
                reset,
                apply,
                ..
            } => fields
                .iter()
                .map(|(_, id)| *id)
                .chain([*reset, *apply])
                .collect(),
            Self::View {
                modes,
                panes,
                additional,
            } => modes
                .iter()
                .map(|(id, _)| *id)
                .chain(panes.iter().copied())
                .chain(additional.iter().copied())
                .collect(),
        };
        let unique: std::collections::BTreeSet<_> = ids.iter().copied().collect();
        let visible: std::collections::BTreeSet<_> = model
            .items
            .iter()
            .filter(|item| matches!(item.kind, Kind::Command | Kind::Submenu(_)))
            .map(|item| item.id)
            .collect();
        model.quick.is_none() && unique.len() == ids.len() && unique == visible
    }
    pub fn horizontal_target(&self, current: u64, key: &str) -> Option<u64> {
        if let Self::SortSettings { choices, footer } = self {
            if current == *footer {
                return if key == "up" { choices.last().copied() } else { None };
            }
            let index = choices.iter().position(|id| *id == current)?;
            let column = index % SORT_SETTINGS_COLUMNS;
            return match key {
                "left" if column > 0 => Some(choices[index - 1]),
                "right" if column + 1 < SORT_SETTINGS_COLUMNS => {
                    Some(choices.get(index + 1).copied().unwrap_or(current))
                }
                "up" => Some(index.checked_sub(SORT_SETTINGS_COLUMNS).map_or(current, |at| choices[at])),
                "down" => Some(choices.get(index + SORT_SETTINGS_COLUMNS).copied().unwrap_or(*footer)),
                "left" | "right" => Some(current),
                _ => None,
            };
        }
        if let Self::View { modes, panes, additional } = self {
            let index = panes.iter().position(|id| *id == current)?;
            let row_start = index / 3 * 3;
            let row_end = (row_start + 2).min(panes.len() - 1);
            return match key {
                "left" => Some(panes[index.saturating_sub(1).max(row_start)]),
                "right" => Some(panes[(index + 1).min(row_end)]),
                "up" => index.checked_sub(3).map(|at| panes[at])
                    .or_else(|| modes.last().map(|(id, _)| *id)),
                "down" => panes.get(index + 3).copied().or_else(|| additional.first().copied()),
                _ => None,
            };
        }
        let Self::Sort { directions, .. } = self else {
            return None;
        };
        if !directions.contains(&current) {
            return None;
        }
        match key {
            "left" => Some(directions[0]),
            "right" => Some(directions[1]),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Navigation {
    /// Ancestors of the panel currently receiving keyboard navigation.
    pub branch: Vec<usize>,
    pub cursor: Option<usize>,
    pub quick_cursor: Option<usize>,
}

impl Navigation {
    pub fn reset(&mut self, model: &Model) {
        self.branch.clear();
        self.quick_cursor = None;
        self.cursor = model.items.iter().position(Item::focusable);
    }
    /// Focusing an already open submenu's parent must not collapse its child.
    /// A different row still transfers focus without implicitly opening a submenu.
    pub fn focus(&mut self, model: &Model, parent: &[usize], index: usize) -> Outcome {
        if !model.at(parent).get(index).is_some_and(Item::focusable) { return Outcome::None; }
        let mut item_path = parent.to_vec(); item_path.push(index);
        self.quick_cursor = None;
        if !self.branch.starts_with(&item_path) {
            self.branch = parent.to_vec(); self.cursor = Some(index);
        }
        Outcome::Changed
    }
    pub fn hover(&mut self, model: &Model, parent: &[usize], index: usize) -> Outcome {
        let Some(item) = model.at(parent).get(index).filter(|i| i.focusable()) else {
            return Outcome::None;
        };
        let before=(self.quick_cursor,self.branch.clone(),self.cursor);
        self.quick_cursor = None;
        self.branch = parent.to_vec();
        self.cursor = Some(index);
        if let Kind::Submenu(children) = &item.kind {
            self.branch.push(index);
            self.cursor = children.iter().position(Item::focusable);
        }
        if before==(self.quick_cursor,self.branch.clone(),self.cursor){Outcome::None}else{Outcome::Changed}
    }
    pub fn hover_expected(&mut self, model:&Model, parent:&[usize], index:usize, expected:u64, open:bool)->Outcome {
        if !open || !model.at(parent).get(index).is_some_and(|item|item.id==expected){return Outcome::None;}
        self.hover(model,parent,index)
    }
    /// A callback belongs to the rendered command, never merely its old slot.
    pub fn invoke_expected(&mut self, model: &Model, parent: &[usize], index: usize, expected: u64, open: bool) -> Outcome {
        if !open || !model.at(parent).get(index).is_some_and(|item| item.id == expected) {
            return Outcome::None;
        }
        self.invoke(model, parent, index)
    }
    pub fn invoke(&mut self, model: &Model, parent: &[usize], index: usize) -> Outcome {
        match model.at(parent).get(index).filter(|i| i.focusable()) {
            Some(Item {
                id,
                kind: Kind::Command,
                ..
            }) => Outcome::Invoke(*id),
            Some(Item {
                kind: Kind::Submenu(_),
                ..
            }) => self.hover(model, parent, index),
            _ => Outcome::None,
        }
    }
    pub fn key(&mut self, model: &Model, key: &str) -> Outcome {
        if key == "escape" {
            if !self.branch.is_empty() {
                self.cursor = self.branch.pop();
                return Outcome::Changed;
            }
            return Outcome::Dismiss;
        }
        if key == "tab" {
            if self.quick_cursor.take().is_some() {
                return Outcome::Changed;
            }
            self.quick_cursor = model
                .quick
                .as_ref()
                .and_then(|items| items.iter().position(Item::focusable));
            return Outcome::Changed;
        }
        if let Some(current) = self.quick_cursor {
            let Some(quick) = &model.quick else {
                return Outcome::None;
            };
            if matches!(key, "enter" | "space") {
                return if quick.get(current).is_some_and(Item::focusable) {
                    Outcome::Invoke(quick[current].id)
                } else {
                    Outcome::None
                };
            }
            if key == "down" {
                self.quick_cursor = None;
                return Outcome::Changed;
            }
            let enabled: Vec<usize> = quick
                .iter()
                .enumerate()
                .filter_map(|(i, item)| item.focusable().then_some(i))
                .collect();
            if enabled.is_empty() {
                return Outcome::None;
            }
            let i = enabled.iter().position(|v| *v == current).unwrap_or(0);
            self.quick_cursor = match key {
                "left" => Some(enabled[(i + enabled.len() - 1) % enabled.len()]),
                "right" => Some(enabled[(i + 1) % enabled.len()]),
                _ => return Outcome::None,
            };
            return Outcome::Changed;
        }
        if key == "left" && !self.branch.is_empty() {
            self.cursor = self.branch.pop();
            return Outcome::Changed;
        }
        let items = model.at(&self.branch);
        let enabled: Vec<usize> = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| item.focusable().then_some(i))
            .collect();
        if enabled.is_empty() {
            return Outcome::None;
        }
        let current = self
            .cursor
            .and_then(|i| enabled.iter().position(|v| *v == i));
        self.cursor = match key {
            "up" => Some(
                enabled[current.map_or(enabled.len() - 1, |i| {
                    (i + enabled.len() - 1) % enabled.len()
                })],
            ),
            "down" => Some(enabled[current.map_or(0, |i| (i + 1) % enabled.len())]),
            "home" => Some(enabled[0]),
            "end" => enabled.last().copied(),
            "right" | "enter" | "space" => {
                let Some(index) = self.cursor else {
                    return Outcome::None;
                };
                if key == "right" && !matches!(items[index].kind, Kind::Submenu(_)) {
                    return Outcome::None;
                }
                return self.invoke(model, &self.branch.clone(), index);
            }
            _ => return Outcome::None,
        };
        Outcome::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sort_settings_navigate_two_columns_and_a_full_width_footer() {
        let layout = RootLayout::SortSettings { choices: vec![1, 2, 3, 4, 5], footer: 6 };
        let model = Model::plain((1..=6).map(|id| Item::command(id, id.to_string())).collect());
        assert!(layout.valid_for(&model));
        for (from, key, to) in [(1, "right", 2), (2, "down", 4), (4, "left", 3),
            (3, "down", 5), (5, "right", 5), (5, "down", 6), (6, "up", 5), (2, "up", 2)] {
            assert_eq!(layout.horizontal_target(from, key), Some(to));
        }
    }
    #[test] fn empty_shell_inventory_does_not_create_a_one_item_submenu() {
        let native=Item::command(17,"Windows menu").enabled(false).disabled_reason(Some("Checking".into()));
        assert_eq!(Item::shell_options(99,"Extensions",vec![],native.clone()),native);
        let nested=Item::shell_options(99,"Extensions",vec![Item::command(18,"Extension")],native);
        let Kind::Submenu(children)=nested.kind else{panic!("extensions must remain grouped")};
        assert_eq!(children.iter().filter(|c|c.focusable()).count(),1);
        assert_eq!(children.last().unwrap().id,17);
    }
    #[test]
    fn context_compact_strip_preserves_identity_shortcuts_and_disabled_commands() {
        let quick=std::array::from_fn(|i|Item::command(100+i as u64,"action").shortcut(["Ctrl+X","Ctrl+C","Ctrl+V","Delete","F2"][i]).enabled(i!=2));
        let model=Model::context(quick,vec![Item::command(10,"Open"),Item::separator(),Item::command(20,"Copy path")],None,vec![],None,Item::command(99,"Properties"));
        assert!(model.quick.is_some());
        let ids=model.items.iter().filter(|i|matches!(i.kind,Kind::Command)).map(|i|i.id).collect::<Vec<_>>();
        assert_eq!(ids,vec![10,20,99]);
        assert_eq!(model.quick.as_ref().unwrap()[2].shortcut.as_deref(),Some("Ctrl+V"));
        let mut nav=Navigation::default();nav.reset(&model);
        nav.key(&model,"tab"); nav.key(&model,"right"); nav.key(&model,"right");
        assert_eq!(nav.key(&model,"enter"),Outcome::Invoke(103));
        nav.key(&model,"tab");
        assert_eq!(nav.key(&model,"enter"),Outcome::Invoke(10));
        for pair in model.items.windows(2) {assert!(!(matches!(pair[0].kind,Kind::Separator)&&matches!(pair[1].kind,Kind::Separator)));}
    }
    #[test] fn parent_focus_keeps_an_open_pointer_submenu() {
        let model=Model::plain(vec![Item::submenu(1,"Type",vec![Item::command(2,"All"),Item::command(3,"Documents")]),Item::command(4,"Apply")]);
        let mut nav=Navigation::default();nav.hover(&model,&[],0);nav.hover(&model,&[0],1);
        nav.focus(&model,&[],0);assert_eq!(nav.branch,vec![0]);assert_eq!(nav.cursor,Some(1));
        nav.focus(&model,&[],1);assert!(nav.branch.is_empty());assert_eq!(nav.cursor,Some(1));
    }
    #[test] fn focus_does_not_open_a_collapsed_submenu_or_accept_disabled_rows() {
        let model=Model::plain(vec![Item::submenu(1,"Type",vec![Item::command(2,"All")]),Item::command(3,"Blocked").enabled(false)]);
        let mut nav=Navigation::default();nav.focus(&model,&[],0);assert!(nav.branch.is_empty());
        assert_eq!(nav.focus(&model,&[],1),Outcome::None);assert_eq!(nav.cursor,Some(0));
    }

    #[test]
    fn specialized_layout_requires_every_command_once() {
        let model = Model::plain(vec![
            Item::command(1, "Name"),
            Item::command(2, "Ascending"),
            Item::command(3, "Descending").enabled(false),
            Item::command(4, "Folders first"),
        ]);
        let valid = RootLayout::Sort {
            methods: vec![1],
            directions: [2, 3],
            order: vec![4],
        };
        assert!(valid.valid_for(&model));
        assert!(
            !RootLayout::Sort {
                methods: vec![1],
                directions: [2, 2],
                order: vec![4]
            }
            .valid_for(&model)
        );
        assert!(
            !RootLayout::Sort {
                methods: vec![],
                directions: [2, 3],
                order: vec![4]
            }
            .valid_for(&model)
        );
    }
    #[test]
    fn direction_segment_has_a_horizontal_focus_axis() {
        let layout = RootLayout::Sort {
            methods: vec![1],
            directions: [2, 3],
            order: vec![4],
        };
        assert_eq!(layout.horizontal_target(2, "right"), Some(3));
        assert_eq!(layout.horizontal_target(3, "left"), Some(2));
        assert_eq!(layout.horizontal_target(1, "right"), None);
    }
    #[test]
    fn view_bindings_preserve_disabled_panes_and_reject_missing_or_duplicate_previews() {
        let model = Model::plain(
            (1..=8)
                .map(|id| Item::command(id, "View").enabled(id != 7))
                .collect(),
        );
        let mut layout = RootLayout::View {
            modes: [
                (1, ViewPreview::Details),
                (2, ViewPreview::List),
                (3, ViewPreview::Icons),
                (4, ViewPreview::Recursive),
            ],
            panes: vec![5, 6, 7],
            additional: vec![8],
        };
        assert!(layout.valid_for(&model));
        assert_eq!(
            layout.view_card(4),
            Some(ViewCard::Mode(ViewPreview::Recursive))
        );
        assert_eq!(layout.view_card(7), Some(ViewCard::Pane(2)));
        assert_eq!(layout.horizontal_target(5, "right"), Some(6));
        assert_eq!(layout.horizontal_target(7, "right"), Some(7));
        assert_eq!(layout.horizontal_target(1, "right"), None);
        if let RootLayout::View { additional, .. } = &mut layout {
            additional.clear();
        }
        assert!(!layout.valid_for(&model));
        if let RootLayout::View {
            modes, additional, ..
        } = &mut layout
        {
            additional.push(8);
            modes[3].1 = ViewPreview::Details;
        }
        assert!(!layout.valid_for(&model));
    }
    #[test]
    fn six_pane_layouts_share_one_grid_and_keep_keyboard_focus_inside_each_row() {
        let model = Model::plain((1..=11).map(|id| Item::command(id, "View")).collect());
        let layout = RootLayout::View {
            modes: [(1, ViewPreview::Details), (2, ViewPreview::List),
                (3, ViewPreview::Icons), (4, ViewPreview::Recursive)],
            panes: vec![5, 6, 7, 8, 9, 10], additional: vec![11],
        };
        assert!(layout.valid_for(&model));
        for (index, id) in (5..=10).enumerate() {
            assert_eq!(layout.view_card(id), Some(ViewCard::Pane(index)));
        }
        assert_eq!(layout.horizontal_target(7, "right"), Some(7));
        assert_eq!(layout.horizontal_target(8, "left"), Some(8));
        assert_eq!(layout.horizontal_target(5, "down"), Some(8));
        assert_eq!(layout.horizontal_target(9, "up"), Some(6));
        assert_eq!(layout.horizontal_target(5, "up"), Some(4));
        assert_eq!(layout.horizontal_target(10, "down"), Some(11));
    }
    fn folder(expanded: bool) -> RecursiveFolder {
        RecursiveFolder {
            expanded,
            depth: Depth::Levels(3),
            expand_id: 20,
            collapse_id: 21,
            depth_menu_id: 22,
            depth_ids: [31, 32, 33, 34, 35, 36],
        }
    }
    #[test]
    fn recursive_state_is_one_toggle_and_six_natural_choices() {
        let rows = folder(false).items();
        assert_eq!(rows[0].id, 20);
        assert_eq!(folder(true).items()[0].id, 21);
        let Kind::Submenu(levels) = &rows[1].kind else {
            panic!()
        };
        assert_eq!(levels.len(), 6);
        assert_eq!(
            levels
                .iter()
                .filter(|i| i.selected)
                .map(|i| i.id)
                .collect::<Vec<_>>(),
            vec![33]
        );
        assert_eq!(levels[5].label, "全部");
    }
    #[test]
    fn regular_context_has_no_recursive_controls_and_properties_are_last() {
        let quick = std::array::from_fn(|i| Item::command(i as u64 + 1, "action"));
        let model = Model::context(
            quick,
            vec![Item::command(10, "打开")],
            None,
            vec![Item::command(90, "Direct")],
            Some(Item::submenu(91, "更多", vec![])),
            Item::command(99, "属性"),
        );
        assert!(model.quick.is_some());
        for id in 1..=5 {assert_eq!(model.quick.as_ref().unwrap().iter().filter(|item|item.id==id).count(),1); assert!(!model.items.iter().any(|item|item.id==id));}
        assert_eq!(model.items.last().unwrap().id, 91);
        assert!(!model.items.iter().any(|i| i.label == "展开层数"));
    }
    #[test]
    fn keyboard_skips_disabled_rows_and_returns_to_submenu_owner() {
        let model = Model::plain(vec![
            Item::heading("group"),
            Item::command(1, "disabled").enabled(false),
            Item::submenu(2, "submenu", vec![Item::command(3, "child")]),
            Item::separator(),
            Item::command(4, "last"),
        ]);
        let mut n = Navigation::default();
        n.reset(&model);
        assert_eq!(n.cursor, Some(2));
        assert_eq!(n.key(&model, "right"), Outcome::Changed);
        assert_eq!(n.branch, vec![2]);
        assert_eq!(n.key(&model, "enter"), Outcome::Invoke(3));
        n.key(&model, "left");
        assert_eq!(n.cursor, Some(2));
        n.key(&model, "up");
        assert_eq!(n.cursor, Some(4));
        assert_eq!(n.invoke(&model, &[], 1), Outcome::None);
        assert_eq!(n.key(&model, "escape"), Outcome::Dismiss);
    }
    #[test]
    fn quick_strip_is_keyboard_reachable_and_disabled_items_do_not_invoke() {
        let mut model = Model::plain(vec![Item::command(9, "open")]);
        model.quick = Some((0..5).map(|i| {
            Item::command(i as u64, "quick").enabled(i != 1)
        }).collect());
        let mut n = Navigation::default();
        n.reset(&model);
        n.key(&model, "tab");
        assert_eq!(n.key(&model, "enter"), Outcome::Invoke(0));
        n.key(&model, "right");
        assert_eq!(n.key(&model, "enter"), Outcome::Invoke(2));
        n.key(&model, "tab");
        assert_eq!(n.key(&model, "enter"), Outcome::Invoke(9));
    }
    #[test]
    fn escape_closes_one_level_before_dismissing_root() {
        let model = Model::plain(folder(false).items());
        let mut n = Navigation::default();
        n.reset(&model);
        n.key(&model, "end");
        n.key(&model, "right");
        assert_eq!(n.key(&model, "escape"), Outcome::Changed);
        assert!(n.branch.is_empty());
        assert_eq!(n.cursor, Some(1));
        assert_eq!(n.key(&model, "escape"), Outcome::Dismiss);
    }
}

#[cfg(test)]
mod native_entry_tests {
    use super::*;
    fn context(direct:Vec<Item>, native:Item)->Model {
        Model::context(std::array::from_fn(|i|Item::command(100+i as u64,"quick")),
            vec![Item::command(10,"Open")],None,direct,Some(native),Item::command(99,"Properties"))
    }
    #[test]
    fn one_native_entry_follows_own_properties_and_preserves_its_route() {
        let model=context(vec![],Item::command(17,"Show more Windows options"));
        assert_eq!(model.items.last().unwrap().id,17);
        assert_eq!(model.items.iter().filter(|i|i.id==17).count(),1);
        let ids=model.items.iter().filter(|i|matches!(i.kind,Kind::Command)).map(|i|i.id).collect::<Vec<_>>();
        assert!(ids.ends_with(&[99,17]));
        let mut nav=Navigation::default();nav.reset(&model);
        assert_eq!(nav.key(&model,"end"),Outcome::Changed);
        assert_eq!(nav.key(&model,"enter"),Outcome::Invoke(17));
    }
    #[test]
    fn long_direct_inventory_keeps_real_submenu_and_native_entry_last() {
        let mut direct=(0..128).map(|i|Item::command(73000+i,"Extension")).collect::<Vec<_>>();
        direct.push(Item::submenu(74000,"Vendor submenu",vec![Item::command(74001,"Vendor action")]));
        let model=context(direct,Item::command(17,"Windows menu"));
        assert_eq!(model.items.last().unwrap().id,17);
        assert!(model.items.iter().any(|i|i.id==74000&&matches!(i.kind,Kind::Submenu(_))));
        assert_eq!(model.items.iter().filter(|i|i.id==17).count(),1);
    }
    #[test]
    fn checking_native_entry_retains_reason_without_fake_invocation() {
        let model=context(vec![],Item::command(17,"Checking Windows menu").enabled(false).disabled_reason(Some("Still preparing".into())));
        assert_eq!(model.items.last().unwrap().disabled_reason.as_deref(),Some("Still preparing"));
        let mut nav=Navigation::default();nav.reset(&model);nav.key(&model,"end");
        assert_eq!(nav.key(&model,"enter"),Outcome::Invoke(99));
    }
}

#[cfg(test)]mod compact_hover_tests{
 use super::*;
 #[test]fn identical_hover_does_not_request_another_repaint(){
 let model=Model::plain(vec![Item::command(1,"Open"),Item::submenu(2,"More",vec![Item::command(3,"Child")])]);let mut nav=Navigation::default();nav.reset(&model);
 assert_eq!(nav.hover(&model,&[],0),Outcome::None);assert_eq!(nav.hover(&model,&[],1),Outcome::Changed);assert_eq!(nav.hover(&model,&[],1),Outcome::None);
 }
}

#[cfg(test)]mod guarded_hover_tests{
 use super::*;
 #[test]fn stale_and_closed_hover_cannot_open_another_branch(){
 let model=Model::plain(vec![Item::submenu(2,"New",vec![Item::command(3,"Child")])]);let mut nav=Navigation::default();nav.reset(&model);
 assert_eq!(nav.hover_expected(&model,&[],0,1,true),Outcome::None);assert!(nav.branch.is_empty());
 assert_eq!(nav.hover_expected(&model,&[],0,2,false),Outcome::None);assert!(nav.branch.is_empty());
 assert_eq!(nav.hover_expected(&model,&[],0,2,true),Outcome::Changed);assert_eq!(nav.branch,vec![0]);
 }
}
