//! Topology only. Navigation, selection, scroll and query data remain in each existing Tab.
//! Stable identities never depend on indexes or on which panel currently has focus.
use fm_contracts::{
    CommandOrigin, FileRequest, LocatedFile, OperationIntent, OperationKind, Ticket,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct WindowId(pub u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct PanelId(pub u64);
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct TabId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageKind {
    Home,
    Directory,
    Search,
    Settings,
    Recycle,
    Space,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowRole {
    Files,
    QuickSearch,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Single,
    Dual,
    Triple,
}
impl Layout {
    pub fn count(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Dual => 2,
            Self::Triple => 3,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TabIdentity {
    pub id: TabId,
    pub kind: PageKind,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Route {
    pub window: WindowId,
    pub panel: PanelId,
    pub tab: TabId,
}
pub struct PanelState<T> {
    pub id: PanelId,
    pub content: T,
    pub tabs: Vec<TabIdentity>,
    pub active: Option<TabId>,
}
pub struct WindowState<T> {
    pub id: WindowId,
    pub role: WindowRole,
    pub panels: Vec<PanelState<T>>,
    pub active: PanelId,
}
impl<T> WindowState<T> {
    pub fn new(id: WindowId, role: WindowRole, panel: PanelId, content: T) -> Self {
        Self {
            id,
            role,
            panels: vec![PanelState {
                id: panel,
                content,
                tabs: Vec::new(),
                active: None,
            }],
            active: panel,
        }
    }
    pub fn layout(&self) -> Layout {
        match self.panels.len() {
            1 => Layout::Single,
            2 => Layout::Dual,
            _ => Layout::Triple,
        }
    }
    pub fn panel(&self, id: PanelId) -> Option<&PanelState<T>> {
        self.panels.iter().find(|p| p.id == id)
    }
    pub fn panel_mut(&mut self, id: PanelId) -> Option<&mut PanelState<T>> {
        self.panels.iter_mut().find(|p| p.id == id)
    }
    pub fn focus(&mut self, panel: PanelId) -> Result<(), &'static str> {
        if self.panel(panel).is_none() {
            return Err("Panel has closed");
        }
        self.active = panel;
        Ok(())
    }
    pub fn add_panel(&mut self, id: PanelId, content: T) -> Result<(), &'static str> {
        if self.role != WindowRole::Files {
            return Err("Quick search cannot host directory panels");
        }
        if self.panels.len() >= 3 {
            return Err("Three panel model limit reached");
        }
        if self.panel(id).is_some() {
            return Err("Panel identity already registered");
        }
        self.panels.push(PanelState {
            id,
            content,
            tabs: Vec::new(),
            active: None,
        });
        self.active = id;
        Ok(())
    }
    /// Caller must first move the complete owned tabs, or explicitly close this panel's sessions.
    pub fn remove_empty_panel(&mut self, id: PanelId) -> Result<PanelState<T>, &'static str> {
        if self.panels.len() == 1 {
            return Err("Last panel closes with its window");
        }
        let index = self
            .panels
            .iter()
            .position(|p| p.id == id)
            .ok_or("Panel has closed")?;
        if !self.panels[index].tabs.is_empty() {
            return Err("Panel still owns tabs");
        }
        let panel = self.panels.remove(index);
        if self.active == id {
            self.active = self.panels[index.min(self.panels.len() - 1)].id;
        }
        Ok(panel)
    }
    pub fn replace_tabs(
        &mut self,
        id: PanelId,
        tabs: Vec<TabIdentity>,
        active: TabId,
    ) -> Result<(), &'static str> {
        if !tabs.iter().any(|t| t.id == active) {
            return Err("Active tab is not in panel");
        }
        let mut ids = std::collections::HashSet::new();
        if tabs.iter().any(|t| !ids.insert(t.id)) {
            return Err("Duplicate tab identity");
        }
        if self
            .panels
            .iter()
            .filter(|p| p.id != id)
            .any(|p| p.tabs.iter().any(|t| ids.contains(&t.id)))
        {
            return Err("Tab is already owned by another panel");
        }
        let panel = self.panel_mut(id).ok_or("Panel has closed")?;
        panel.tabs = tabs;
        panel.active = Some(active);
        Ok(())
    }
    pub fn command_target(&self) -> Option<Route> {
        let panel = self.panel(self.active)?;
        Some(Route {
            window: self.id,
            panel: panel.id,
            tab: panel.active?,
        })
    }
}
#[derive(Default)]
pub struct Workspace<T> {
    pub windows: BTreeMap<WindowId, WindowState<T>>,
}
impl<T> Workspace<T> {
    pub fn owner(&self, tab: TabId) -> Option<Route> {
        self.windows.values().find_map(|w| {
            w.panels.iter().find_map(|p| {
                p.tabs.iter().any(|t| t.id == tab).then_some(Route {
                    window: w.id,
                    panel: p.id,
                    tab,
                })
            })
        })
    }
    pub fn close_window(&mut self, id: WindowId) -> Option<WindowState<T>> {
        self.windows.remove(&id)
    }
    /// Metadata commit follows a successful backend handoff. Content is moved by the adapter.
    pub fn move_tab(
        &mut self,
        tab: TabId,
        to_window: WindowId,
        to_panel: PanelId,
        before: Option<TabId>,
        limit: usize,
    ) -> Result<(), &'static str> {
        let from = self.owner(tab).ok_or("Source tab has closed")?;
        let target = self
            .windows
            .get(&to_window)
            .ok_or("Destination window has closed")?;
        let source = self
            .windows
            .get(&from.window)
            .ok_or("Source window has closed")?;
        let source_panel = source.panel(from.panel).ok_or("Source panel has closed")?;
        let identity = *source_panel.tabs.iter().find(|t| t.id == tab).unwrap();
        if target.role == WindowRole::QuickSearch && identity.kind == PageKind::Directory {
            return Err("Directory tabs require a full file window");
        }
        let target_panel = target
            .panel(to_panel)
            .ok_or("Destination panel has closed")?;
        let same = from.window == to_window && from.panel == to_panel;
        if !same && target_panel.tabs.len() >= limit {
            return Err("Destination tab limit reached");
        }
        if before.is_some_and(|id| !target_panel.tabs.iter().any(|t| t.id == id)) {
            return Err("Insertion tab has closed");
        }
        if same && before == Some(tab) {
            return Ok(());
        }
        let source_panel = self
            .windows
            .get_mut(&from.window)
            .unwrap()
            .panel_mut(from.panel)
            .unwrap();
        let index = source_panel.tabs.iter().position(|t| t.id == tab).unwrap();
        source_panel.tabs.remove(index);
        if source_panel.active == Some(tab) {
            source_panel.active = source_panel
                .tabs
                .get(index.min(source_panel.tabs.len().saturating_sub(1)))
                .map(|t| t.id);
        }
        let target_panel = self
            .windows
            .get_mut(&to_window)
            .unwrap()
            .panel_mut(to_panel)
            .unwrap();
        let index = before
            .and_then(|id| target_panel.tabs.iter().position(|t| t.id == id))
            .unwrap_or(target_panel.tabs.len());
        target_panel.tabs.insert(index, identity);
        target_panel.active = Some(tab);
        Ok(())
    }
}

/// Captured reply route is compared to the current owner, never to the current focus.
/// After a handoff, the adapter builds the current stamp with the destination ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReplyStamp {
    pub route: Route,
    pub ticket: Ticket,
    pub query_generation: u64,
    pub view_revision: u64,
}
pub fn accepts_reply<T>(
    workspace: &Workspace<T>,
    current: ReplyStamp,
    incoming: ReplyStamp,
) -> bool {
    current == incoming
        && incoming.ticket.session == incoming.route.tab.0
        && workspace.owner(incoming.route.tab) == Some(incoming.route)
}

/// Convert a captured multi-selection into the existing versioned operation contract.
/// The caller passes this to the single OperationHub. There is no host executor.
pub fn captured_transfer(
    id: u64,
    origin: CommandOrigin,
    kind: OperationKind,
    sources: Vec<LocatedFile>,
    target: LocatedFile,
) -> Result<FileRequest, &'static str> {
    if sources.is_empty() || sources.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
        return Err("Invalid selection size");
    }
    if sources.iter().any(|s| s.id == target.id) {
        return Err("Source and target identities overlap");
    }
    let mut ids = std::collections::HashSet::new();
    if sources
        .iter()
        .any(|s| !ids.insert((s.id, fm_contracts::path_key(&s.path))))
    {
        return Err("Duplicate source identity");
    }
    Ok(OperationIntent {
        id,
        origin,
        kind,
        sources,
        target,
    }
    .into())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
