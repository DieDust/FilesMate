//! Secondary list inputs reuse Input/IME, MenuView navigation and the existing scroll owner.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Spec {
    pub owner: u64,
    pub placeholder: &'static str,
    pub empty: &'static str,
    pub hint: Option<&'static str>,
    pub submit_text: bool,
    pub extension_badges: bool,
}

pub(super) struct State {
    pub spec: Spec,
    pub input: Entity<crate::input::Input>,
    pub query: String,
    _subscriptions: Vec<Subscription>,
}
impl MenuView {
    pub(crate) fn configure_secondary(
        &mut self,
        specs: Vec<Spec>,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<Self>,
    ) {
        self.secondary
            .retain(|owner, _| specs.iter().any(|spec| spec.owner == *owner));
        for spec in specs {
            if let Some(state) = self.secondary.get_mut(&spec.owner) {
                state.spec = spec;
                continue;
            }
            let owner = spec.owner;
            let placeholder = spec.placeholder;
            let input = cx.new(|cx| {
                let mut input = crate::input::Input::new(placeholder, theme.clone(), cx);
                input.role = crate::input::InputRole::MenuFilter;
                input
            });
            let observed = cx.observe(&input, move |menu, input, cx| {
                let buffer = &input.read(cx).buffer;
                if buffer.marked.is_some() {
                    return;
                }
                let text = buffer.text.trim().to_lowercase();
                let Some(state) = menu.secondary.get_mut(&owner) else {
                    return;
                };
                if state.query == text {
                    return;
                }
                state.query = text;
                menu.filter_secondary();
                if let Some(scroll) = menu.scrolls.get(1) {
                    scroll.set_offset(point(px(0.), px(0.)));
                }
                cx.notify();
            });
            let submitted = cx.subscribe(
                &input,
                move |menu, input, _: &crate::input::Submitted, cx| {
                    let Some(state) = menu.secondary.get(&owner) else {
                        return;
                    };
                    let buffer = &input.read(cx).buffer;
                    if buffer.marked.is_some() {
                        return;
                    }
                    if state.spec.submit_text {
                        cx.emit(MenuEvent::TextSubmit {
                            owner,
                            value: buffer.text.clone(),
                        });
                    } else if secondary_model::choice_at_cursor(&menu.model, &menu.navigation) {
                        menu.key("enter", cx);
                    }
                },
            );
            self.secondary.insert(
                owner,
                State {
                    spec,
                    input,
                    query: String::new(),
                    _subscriptions: vec![observed, submitted],
                },
            );
        }
        if self.secondary_source.is_none() && !self.secondary.is_empty() {
            self.secondary_source = Some(self.model.clone());
        }
        self.filter_secondary();
    }
    pub(super) fn secondary_owner(&self, path: &[usize]) -> Option<u64> {
        let (&index, parent) = path.split_last()?;
        self.model.at(parent).get(index).map(|item| item.id)
    }
    pub(super) fn active_secondary_owner(&self) -> Option<u64> {
        self.secondary_owner(&self.navigation.branch)
    }
    pub(super) fn project_secondary(&self, source: &Model) -> Model {
        let queries = self
            .secondary
            .iter()
            .map(|(id, state)| {
                let terms = secondary_model::search_terms(&state.query, state.spec.extension_badges);
                (*id, terms)
            })
            .collect();
        let empty = self
            .secondary
            .iter()
            .map(|(id, state)| (*id, state.spec.empty.to_string()))
            .collect();
        secondary_model::filtered(source, &queries, &empty)
    }
    pub(super) fn filter_secondary(&mut self) {
        let Some(source) = &self.secondary_source else {
            return;
        };
        let next = self.project_secondary(source);
        self.navigation = refresh::retain_navigation(&self.model, &next, &self.navigation);
        self.model = next;
        self.rows.borrow_mut().clear();
    }
    pub(crate) fn keeps_open(&self, id: u64) -> bool {
        if self.dismiss_on_choice { return false; }
        matches!(&self.root_layout, super::RootLayout::SortSettings { choices, .. } if choices.contains(&id))
            || self.is_single_choice(id)
            || self.item_path(id).is_some_and(|mut path| {
                let index = path.pop().unwrap();
                self.model
                    .at(&path)
                    .get(index)
                    .is_some_and(|item| item.choice)
                    && self
                        .secondary_owner(&path)
                        .is_some_and(|owner| self.secondary.contains_key(&owner))
            })
    }
    pub(super) fn header_tool(&self, owner: u64, show_tooltips: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let item = self.panel_tools.get(&owner)?;
        let id = item.id;
        let enabled = item.enabled;
        let t = &self.theme;
        let m = super::super::metrics(t);
        let icon = self
            .icons
            .get(&id)
            .copied()
            .unwrap_or(Glyph::Settings.into());
        let control = action(
            ("menu-title-tool", id),
            item.label.clone(),
            icon,
            false,
            enabled,
            false,
            t,
        )
        .w(px(m.control_height))
        .h(px(m.control_height))
        .on_click(cx.listener(move |menu, _, _, cx| {
            menu.activate_id(id, cx);
            cx.stop_propagation();
        }));
        Some(self.decorate(control, item, show_tooltips, cx))
    }
}
