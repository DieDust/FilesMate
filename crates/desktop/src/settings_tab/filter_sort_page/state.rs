use super::*;
use crate::input;
use fm_contracts::{TextBuffer, ThemeSnapshot};
use fm_settings::{Preferences, filter_sort_settings::Edit};
use gpui::*;
use std::collections::{BTreeMap, HashSet};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Default)]
pub(super) struct RailFeedback {
    pub hover: Rc<Cell<bool>>,
    pub grab: Rc<Cell<Option<f32>>>,
}
pub(crate) struct State {
    pub(super) session: Option<Session>,
    pub(super) error: Option<String>,
    pub(super) name: Entity<input::Input>,
    pub(super) suffixes: Entity<input::Input>,
    pub(super) query: Entity<input::Input>,
    pub(super) sort_query: Entity<input::Input>,
    pub(super) sort_motion: Rc<std::cell::RefCell<super::sort_motion::Motion>>,
    pub(super) extension: Entity<input::Input>,
    pub(super) creating: bool,
    pub(super) presets_expanded: bool,
    pub(super) renaming: Option<String>,
    loaded: (String, String),
    pub(super) scrolls: [ScrollHandle; 4],
    pub(super) rails: [RailFeedback; 4],
    _subscriptions: Vec<Subscription>,
    identities: BTreeMap<String, u64>,
    next_identity: u64,
}
impl State {
    pub(crate) fn new(
        preferences: &Preferences,
        shared: Entity<crate::shared_preferences::State>,
        theme: Entity<ThemeSnapshot>,
        cx: &mut Context<SettingsUi>,
    ) -> Self {
        let mut inputs =
            [tr("名称"), tr("扩展名"), tr("搜索类别"), tr("添加扩展名"), tr("搜索排序项")].map(|placeholder| {
                cx.new(|cx| {
                    let mut input = input::Input::new(placeholder, theme.clone(), cx);
                    input.role = input::InputRole::SettingsControl;
                    input
                })
            });
        let mut subscriptions: Vec<Subscription> = inputs
            .iter_mut()
            .map(|input| cx.observe(input, |_, _, cx| cx.notify()))
            .collect();
        let [name, suffixes, query, extension, sort_query] = inputs;
        for field in [&name, &suffixes] {
            let shared = shared.clone();
            subscriptions.push(cx.subscribe(field, move |ui, _, _: &input::Submitted, cx| {
                if let Some(state) = ui.filter_sort.as_mut() {
                    state.error = state.save(&shared, cx).err();
                    cx.notify();
                }
            }));
        }
        subscriptions.push(cx.subscribe(&extension, |ui, _, _: &input::Submitted, cx| {
            if let Some(state) = ui.filter_sort.as_mut() {
                state.error = state.flush_extension(cx).err();
                cx.notify();
            }
        }));
        let (session, error) = match Session::open(preferences, Section::SortItems) {
            Ok(session) => (Some(session), None),
            Err(error) => (None, Some(error)),
        };
        let mut state = Self {
            session,
            error,
            name,
            suffixes,
            query,
            sort_query,
            sort_motion: Default::default(),
            extension,
            creating: false,
            presets_expanded: false,
            renaming: None,
            loaded: Default::default(),
            scrolls: std::array::from_fn(|_| ScrollHandle::new()),
            rails: Default::default(),
            _subscriptions: subscriptions,
            identities: BTreeMap::new(),
            next_identity: 8_000_000,
        };
        state.choose_initial(cx);
        state.sync_identifiers();
        state
    }
    pub(super) fn sync_identifiers(&mut self) {
        let mut keys = HashSet::new();
        if let Some(session) = &self.session {
            for category in session.draft().categories() {
                keys.insert(format!("category:{}", category.id));
                for suffix in &category.extensions {
                    keys.insert(format!("suffix:{}:{suffix}", category.id));
                }
            }
            for suffix in &session.draft().management().extensions {
                keys.insert(format!("extension:{suffix}"));
            }
            for column in fm_settings::Column::ALL {
                keys.insert(format!("sort:{}", column.id()));
            }
        }
        self.identities.retain(|key, _| keys.contains(key));
        let mut keys: Vec<_> = keys.into_iter().collect();
        keys.sort();
        for key in keys {
            if !self.identities.contains_key(&key) {
                self.identities.insert(key, self.next_identity);
                self.next_identity = self
                    .next_identity
                    .checked_add(16)
                    .expect("settings UI identity budget");
            }
        }
    }
    pub(super) fn row_id(&self, namespace: &str, key: &str) -> u64 {
        self.identities[&format!("{namespace}:{key}")]
    }
    pub(crate) fn refresh(&mut self, shared: &crate::shared_preferences::State) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        let before = session.state.clone();
        if let Err(error) = shared.refresh_filter_sort_session(session) {
            self.error = Some(error);
        }
        before != session.state
    }
    pub(super) fn blocked(&self) -> bool {
        self.session.as_ref().is_none_or(|session| {
            matches!(
                session.state,
                SaveState::Saving(_) | SaveState::ChangedElsewhere
            )
        })
    }
    fn choose_initial(&mut self, cx: &mut Context<SettingsUi>) {
        if let Some(session) = &mut self.session {
            session.selected_category = session
                .draft()
                .categories()
                .iter()
                .find(|c| c.builtin.is_none())
                .or_else(|| {
                    session
                        .draft()
                        .categories()
                        .iter()
                        .find(|c| c.id == "Documents")
                })
                .map(|c| c.id.clone());
        }
        self.load_selected(cx);
    }
    pub(super) fn load_selected(&mut self, cx: &mut Context<SettingsUi>) {
        let value = self
            .session
            .as_ref()
            .and_then(|session| {
                session
                    .selected_category
                    .as_ref()
                    .and_then(|id| session.draft().categories().iter().find(|c| &c.id == id))
            })
            .map(|c| {
                // The persisted editable suffix field is intentionally empty for builtins.
                // Read their effective domain from the same expression used by filtering.
                use fm_query::filter_facets::{extension_domain, EditError, ExtensionDomain};
                let suffixes = if c.builtin.is_none() {
                    c.extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(" ")
                } else { match c.value().map_err(EditError::Invalid).and_then(|category| extension_domain(&category)) {
                    Ok(ExtensionDomain::Allowed(values)) => values.iter()
                        .map(|e| format!(".{e}")).collect::<Vec<_>>().join(" "),
                    Ok(ExtensionDomain::Any) => tr("全部文件，不限制扩展名").to_owned(),
                    Ok(ExtensionDomain::Inapplicable) if c.builtin.as_deref() == Some("Apps") =>
                        tr("来自已注册应用目录，不按扩展名分类").to_owned(),
                    Ok(ExtensionDomain::Inapplicable) => tr("按文件夹类型匹配，不适用扩展名").to_owned(),
                    Err(error) => error.to_string(),
                }};
                (
                    c.name.clone(),
                    suffixes,
                )
            })
            .unwrap_or_default();
        self.loaded = value.clone();
        set_text(&self.name, value.0, cx);
        set_text(&self.suffixes, value.1, cx);
    }
    pub(super) fn raw_dirty(&self, cx: &App) -> bool {
        self.creating
            || self.name.read(cx).buffer.text != self.loaded.0
            || self.suffixes.read(cx).buffer.text != self.loaded.1
            || !self.extension.read(cx).buffer.text.trim().is_empty()
    }
    pub(super) fn save(
        &mut self,
        shared: &Entity<crate::shared_preferences::State>,
        cx: &mut Context<SettingsUi>,
    ) -> Result<(), String> {
        self.flush_category(cx)?;
        self.flush_extension(cx)?;
        shared.update(cx, |shared, cx| {
            shared.save_filter_sort_session(self.session.as_mut().ok_or(tr("设置尚未加载"))?, cx)
        })
    }
    pub(super) fn composing(&self, cx: &App) -> bool {
        [&self.name, &self.suffixes, &self.extension]
            .iter()
            .any(|input| input.read(cx).buffer.marked.is_some())
    }
    pub(super) fn flush_category(&mut self, cx: &mut Context<SettingsUi>) -> Result<(), String> {
        if self.composing(cx) {
            return Err(tr("请先完成当前输入").into());
        }
        let name = self.name.read(cx).buffer.text.clone();
        let extensions = self.suffixes.read(cx).buffer.text.clone();
        let session = self.session.as_mut().ok_or(tr("设置尚未加载"))?;
        let mut edits = vec![];
        if self.creating {
            edits.push(Edit::AddCategory {
                id: session.draft().suggested_category_id(),
                name,
                extensions,
            });
        } else if let Some(category) = session
            .selected_category
            .as_ref()
            .and_then(|id| session.draft().categories().iter().find(|c| &c.id == id))
        {
            if category.builtin.is_none() {
                if name != self.loaded.0 {
                    edits.push(Edit::RenameCategory {
                        id: category.id.clone(),
                        name,
                    });
                }
                if extensions != self.loaded.1 {
                    edits.push(Edit::SetExtensions {
                        category: Some(category.id.clone()),
                        input: extensions,
                    });
                }
            }
        }
        // Preflight the complete field set so a bad suffix cannot partly rename the draft.
        let mut candidate = session.draft().clone();
        for edit in &edits {
            candidate.edit(edit.clone())?;
        }
        let added = self
            .creating
            .then(|| candidate.categories().last().unwrap().id.clone());
        for edit in edits {
            session.edit(edit)?;
        }
        if let Some(id) = added {
            session.selected_category = Some(id);
            self.creating = false;
        }
        self.load_selected(cx);
        Ok(())
    }
    pub(super) fn flush_extension(&mut self, cx: &mut Context<SettingsUi>) -> Result<(), String> {
        if self.extension.read(cx).buffer.marked.is_some() {
            return Err(tr("请先完成当前输入").into());
        }
        let input = self.extension.read(cx).buffer.text.clone();
        if input.trim().is_empty() && self.renaming.is_none() {
            return Ok(());
        }
        let edit = match self.renaming.clone() {
            Some(old) => Edit::RenameExtension {
                category: None,
                old,
                input,
            },
            None => Edit::AddExtensions {
                category: None,
                input,
            },
        };
        self.session
            .as_mut()
            .ok_or(tr("设置尚未加载"))?
            .edit(edit)?;
        self.renaming = None;
        set_text(&self.extension, String::new(), cx);
        Ok(())
    }
    pub(super) fn select(
        &mut self,
        id: String,
        cx: &mut Context<SettingsUi>,
    ) -> Result<(), String> {
        self.flush_category(cx)?;
        self.session
            .as_mut()
            .ok_or(tr("设置尚未加载"))?
            .selected_category = Some(id);
        self.creating = false;
        self.load_selected(cx);
        Ok(())
    }
    pub(super) fn start_new(&mut self, cx: &mut Context<SettingsUi>) -> Result<(), String> {
        if self.blocked() {
            return Err(tr("请先完成保存或重新加载设置").into());
        }
        self.flush_category(cx)?;
        self.creating = true;
        self.loaded = Default::default();
        set_text(&self.name, String::new(), cx);
        set_text(&self.suffixes, String::new(), cx);
        Ok(())
    }
    pub(super) fn reset(
        &mut self,
        current: &Preferences,
        cx: &mut Context<SettingsUi>,
    ) -> Result<(), String> {
        match &mut self.session {
            Some(session) => session.reload(current)?,
            None => self.session = Some(Session::open(current, Section::Categories)?),
        }
        self.creating = false;
        self.renaming = None;
        self.error = None;
        set_text(&self.extension, String::new(), cx);
        self.choose_initial(cx);
        Ok(())
    }
}
pub(super) fn set_text(input: &Entity<input::Input>, text: String, cx: &mut Context<SettingsUi>) {
    input.update(cx, |input, cx| {
        let end = text.len();
        input.buffer = TextBuffer::default();
        input.buffer.text = text;
        input.buffer.selection = end..end;
        input.buffer.anchor = end;
        cx.notify();
    });
}
