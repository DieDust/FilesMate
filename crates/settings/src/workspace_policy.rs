//! Persistent policy and executable decisions; window/session ownership stays in the host.
use crate::Navigation;
#[path = "home_preferences.rs"]
pub mod home;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

pub const RECENT_CLOSED_MAX: usize = 16;
pub const RECENT_CLOSED_BYTES: usize = 1024 * 1024;
pub const TAB_TITLE_MAX: u8 = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "path", rename_all = "snake_case")]
pub enum StartupTarget {
    Home,
    Restore,
    Directory(PathBuf),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenTarget {
    #[default]
    CurrentTab,
    NewTab,
    NewWindow,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterClose {
    #[default]
    Right,
    Left,
    LastActive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavigationPolicy {
    pub open_target: OpenTarget,
    pub after_close: AfterClose,
    pub recent_closed_limit: usize,
}
impl Default for NavigationPolicy {
    fn default() -> Self {
        Self {
            open_target: OpenTarget::CurrentTab,
            after_close: AfterClose::Right,
            recent_closed_limit: RECENT_CLOSED_MAX,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePreferences {
    /// None is migration compatibility: honor the existing Navigation.restore switch.
    /// A UI selection always stores Some, including explicit Restore.
    pub startup: Option<StartupTarget>,
    pub navigation: NavigationPolicy,
    pub advanced_tabs: bool,
    pub wheel_switches_tabs: bool,
    pub show_tab_icons: bool,
    pub pinned_grid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_title_limit: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_tab_title_limit: Option<u8>,
    pub home: home::HomePreferences,
}
impl Default for WorkspacePreferences {
    fn default() -> Self {
        Self {
            startup: None,
            navigation: NavigationPolicy::default(),
            advanced_tabs: false,
            wheel_switches_tabs: false,
            show_tab_icons: true,
            pinned_grid: false,
            tab_title_limit: None,
            pane_tab_title_limit: None,
            home: home::HomePreferences::default(),
        }
    }
}
#[derive(Clone, Debug)]
pub enum WorkspaceCommand {
    SetStartup(StartupTarget),
    SetOpenTarget(OpenTarget),
    SetAfterClose(AfterClose),
    SetRecentClosedLimit(usize),
    SetAdvancedTabs(bool),
    SetShowTabIcons(bool),
    SetPinnedGrid(bool),
    SetWheelSwitchesTabs(bool),
    SetTabTitleLimit(Option<u8>),
    SetPaneTabTitleLimit(Option<u8>),
    SetHomeComponent(home::Component, bool),
    Reset,
}
impl WorkspacePreferences {
    pub fn validate(&self) -> Result<(), String> {
        self.home.validate()?;
        if [self.tab_title_limit, self.pane_tab_title_limit].into_iter().flatten()
            .any(|limit| !(1..=TAB_TITLE_MAX).contains(&limit)) {
            return Err(crate::localization::tr("workspace.pane_title.limit_hint").into());
        }
        if self.navigation.recent_closed_limit > RECENT_CLOSED_MAX {
            return Err(format!(
                "recent_closed_limit must be between 0 and {RECENT_CLOSED_MAX}"
            ));
        }
        if let Some(StartupTarget::Directory(path)) = &self.startup {
            validate_directory(path)?;
        }
        Ok(())
    }
    /// Apply atomically before handing the result to the existing shared settings writer.
    pub fn apply(&mut self, command: WorkspaceCommand) -> Result<(), String> {
        let mut next = self.clone();
        match command {
            WorkspaceCommand::SetStartup(value) => next.startup = Some(value),
            WorkspaceCommand::SetOpenTarget(value) => next.navigation.open_target = value,
            WorkspaceCommand::SetAfterClose(value) => next.navigation.after_close = value,
            WorkspaceCommand::SetRecentClosedLimit(value) => {
                next.navigation.recent_closed_limit = value
            }
            WorkspaceCommand::SetAdvancedTabs(enabled) => next.advanced_tabs = enabled,
            WorkspaceCommand::SetShowTabIcons(visible) => next.show_tab_icons = visible,
            WorkspaceCommand::SetPinnedGrid(enabled) => next.pinned_grid = enabled,
            WorkspaceCommand::SetWheelSwitchesTabs(enabled) => next.wheel_switches_tabs = enabled,
            WorkspaceCommand::SetTabTitleLimit(limit) => next.tab_title_limit = limit,
            WorkspaceCommand::SetPaneTabTitleLimit(limit) => next.pane_tab_title_limit = limit,
            WorkspaceCommand::SetHomeComponent(component, visible) => next.home.set_visible(component, visible),
            WorkspaceCommand::Reset => {
                let mut home = next.home.clone();
                home.reset_visibility();
                next = Self::default();
                next.home = home;
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub fn startup_plan(&self, navigation: &Navigation, explicit: Option<&Path>) -> StartupPlan {
        let restore = navigation.initialized && !navigation.tabs.is_empty();
        if let Some(path) = explicit {
            if self.restores_for_explicit_target(navigation) {
                return StartupPlan::RestoreDirectory(path.to_owned());
            }
            return StartupPlan::Directory(path.to_owned());
        }
        match &self.startup {
            Some(StartupTarget::Home) => StartupPlan::Home,
            Some(StartupTarget::Directory(path)) => StartupPlan::Directory(path.clone()),
            Some(StartupTarget::Restore) if restore => StartupPlan::Restore,
            Some(StartupTarget::Restore) => StartupPlan::Home,
            None if navigation.restore && restore => StartupPlan::Restore,
            None => StartupPlan::LegacyDefault,
        }
    }
    fn restores_for_explicit_target(&self, navigation: &Navigation) -> bool {
        navigation.initialized && !navigation.tabs.is_empty() && match &self.startup {
            Some(StartupTarget::Restore) => true,
            None => navigation.restore,
            _ => false,
        }
    }
    pub fn this_pc_startup_plan(&self, navigation: &Navigation) -> StartupPlan {
        if self.restores_for_explicit_target(navigation) {
            StartupPlan::RestoreHome
        } else {
            StartupPlan::Home
        }
    }
    /// Ordinary first launches have no bundled sample folders. Keep explicit
    /// paths and saved-session policy, replacing only the preview fallback.
    pub fn ordinary_startup_plan(&self, navigation: &Navigation, explicit: Option<&Path>) -> StartupPlan {
        match self.startup_plan(navigation, explicit) {
            StartupPlan::LegacyDefault => StartupPlan::Home,
            plan => plan,
        }
    }
    /// Resolve only a selected legacy Desktop target; preserve the source file in Store.
    pub fn migrate_explorer(&mut self, value: &serde_json::Value) -> Result<(), String> {
        self.migrate_explorer_with_desktop(
            value,
            fm_platform_windows::shell_commands::features::home::desktop_directory,
        )
    }
    /// Injection seam for redirected/localized Desktop fixtures and failure atomicity.
    pub fn migrate_explorer_with_desktop(
        &mut self,
        value: &serde_json::Value,
        desktop: impl FnOnce() -> Result<PathBuf, String>,
    ) -> Result<(), String> {
        let mut next = self.clone();
        let boolean = |key: &str| -> Result<Option<bool>, String> {
            value
                .get(key)
                .filter(|v| !v.is_null())
                .map(|v| {
                    v.as_bool()
                        .ok_or_else(|| format!("{key} must be a boolean"))
                })
                .transpose()
        };
        if let Some(new_tab) = boolean("openFoldersInNewTab")? {
            next.navigation.open_target = if new_tab {
                OpenTarget::NewTab
            } else {
                OpenTarget::CurrentTab
            };
        }
        if boolean("restoreLastSession")? == Some(true) {
            next.startup = Some(StartupTarget::Restore);
        } else {
            match value.get("startupFolder").and_then(|v| v.as_str()) {
                Some("Home") => next.startup = Some(StartupTarget::Home),
                Some("Desktop") => next.startup = Some(StartupTarget::Directory(desktop()?)),
                _ => {}
            }
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}
impl crate::Preferences {
    pub fn workspace_command(&mut self, command: WorkspaceCommand) -> Result<(), String> {
        let mut next = self.clone();
        next.workspace.apply(command)?;
        let limit = next.workspace.navigation.recent_closed_limit;
        for navigation in [&mut next.navigation, &mut next.search_navigation] {
            let excess = navigation.closed.len().saturating_sub(limit);
            navigation.closed.drain(..excess);
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}
fn validate_directory(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path.as_os_str().is_empty()
        || path
            .as_os_str()
            .to_string_lossy()
            .chars()
            .any(char::is_control)
        || path.as_os_str().to_string_lossy().chars().count() > 32767
    {
        return Err("Startup directory must be an absolute, bounded filesystem path".into());
    }
    // Do not probe a removable/offline directory in the settings writer.
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupPlan {
    Home,
    Restore,
    RestoreHome,
    RestoreDirectory(PathBuf),
    Directory(PathBuf),
    LegacyDefault,
}
/// Typed execution seam: the caller supplies the already-owned host services.
pub trait StartupConsumer {
    type Error;
    fn home(&mut self) -> Result<(), Self::Error>;
    fn restore(&mut self) -> Result<(), Self::Error>;
    fn restore_home(&mut self) -> Result<(), Self::Error> {
        self.restore()?;
        self.home()
    }
    fn directory(&mut self, path: &Path) -> Result<(), Self::Error>;
    fn restore_directory(&mut self, path: &Path) -> Result<(), Self::Error> {
        self.restore()?;
        self.directory(path)
    }
    fn legacy_default(&mut self) -> Result<(), Self::Error>;
}
impl StartupPlan {
    pub fn consume<H: StartupConsumer>(&self, host: &mut H) -> Result<(), H::Error> {
        match self {
            Self::Home => host.home(),
            Self::Restore => host.restore(),
            Self::RestoreHome => host.restore_home(),
            Self::RestoreDirectory(path) => host.restore_directory(path),
            Self::Directory(path) => host.directory(path),
            Self::LegacyDefault => host.legacy_default(),
        }
    }
}
impl NavigationPolicy {
    /// Explicit New Tab/New Window commands win; generic folder opens use preferences.
    pub fn open_destination(self, explicit: Option<OpenTarget>, can_replace: bool) -> OpenTarget {
        match explicit.unwrap_or(self.open_target) {
            OpenTarget::CurrentTab if !can_replace => OpenTarget::NewTab,
            target => target,
        }
    }
    /// `tabs` is the ordered snapshot before removal. Never move focus for a background close.
    pub fn active_after_close(
        self,
        tabs: &[u64],
        active: u64,
        closed: u64,
        return_to: Option<u64>,
        history: &ActivationHistory,
    ) -> Option<u64> {
        let index = tabs.iter().position(|id| *id == closed)?;
        let valid = |id: &u64| *id != closed && tabs.contains(id);
        if active != closed && valid(&active) {
            return Some(active);
        }
        if let Some(id) = return_to.filter(valid) {
            return Some(id);
        }
        if self.after_close == AfterClose::LastActive {
            if let Some(id) = history.order.iter().rev().find(|id| valid(id)) {
                return Some(*id);
            }
        }
        let left = index.checked_sub(1).map(|i| tabs[i]);
        let right = tabs.get(index + 1).copied();
        if self.after_close == AfterClose::Left {
            left.or(right)
        } else {
            right.or(left)
        }
    }
    /// Keep newest entries; zero disables recording and clears only references, never files.
    pub fn trim_closed<T>(self, closed: &mut VecDeque<T>, bytes: impl Fn(&T) -> usize) -> usize {
        let before = closed.len();
        let mut total = closed
            .iter()
            .map(&bytes)
            .fold(0usize, usize::saturating_add);
        while closed.len() > self.recent_closed_limit || total > RECENT_CLOSED_BYTES {
            let Some(old) = closed.pop_front() else {
                break;
            };
            total = total.saturating_sub(bytes(&old));
        }
        before - closed.len()
    }
}
#[derive(Default, Debug)]
pub struct ActivationHistory {
    order: Vec<u64>,
}
impl ActivationHistory {
    pub fn latest(&self) -> Option<u64> {
        self.order.last().copied()
    }

    pub fn activated(&mut self, id: u64, live: &[u64]) {
        self.order.retain(|item| live.contains(item) && *item != id);
        if live.contains(&id) {
            self.order.push(id);
        }
    }
}

#[cfg(test)]
#[path = "workspace_policy_tests.rs"]
mod tests;
