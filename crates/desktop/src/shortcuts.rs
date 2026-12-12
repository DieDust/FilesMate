//! User-defined bindings for the common actions shared by FilesMate views.
use crate::*;
use std::collections::BTreeMap;

const EXTENSION: &str = "filesmate.shortcuts";
const WORKSPACE: &str = "Browser && !QuickSearch && !TagSelectionCard";
const FILE: &str = "Browser && !TextInput && !TagSelectionCard";
const SEARCH: &str = "Browser && !QuickSearch && !PreviewTextReader && !TagSelectionCard";

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Command {
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Address,
    Search,
    Back,
    Forward,
    Parent,
    Refresh,
    Rename,
    Properties,
    Copy,
    Cut,
    Paste,
    NewFolder,
    Undo,
    Redo,
    Inspector,
    QuickPreview,
    FullScreen,
}

impl Command {
    pub const NAVIGATION: &[Self] = &[
        Self::NewTab,
        Self::CloseTab,
        Self::NextTab,
        Self::PreviousTab,
        Self::Address,
        Self::Search,
        Self::Back,
        Self::Forward,
        Self::Parent,
        Self::Refresh,
    ];
    pub const FILES: &[Self] = &[
        Self::Rename,
        Self::Properties,
        Self::Copy,
        Self::Cut,
        Self::Paste,
        Self::NewFolder,
        Self::Undo,
        Self::Redo,
    ];
    pub const PREVIEW: &[Self] = &[Self::Inspector, Self::QuickPreview, Self::FullScreen];

    pub fn all() -> impl Iterator<Item = Self> {
        Self::NAVIGATION
            .iter()
            .chain(Self::FILES)
            .chain(Self::PREVIEW)
            .copied()
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::NewTab => "新建标签页",
            Self::CloseTab => "关闭标签页",
            Self::NextTab => "shortcuts.next_tab",
            Self::PreviousTab => "shortcuts.previous_tab",
            Self::Address => "shortcuts.address",
            Self::Search => "shortcuts.search",
            Self::Back => "后退",
            Self::Forward => "前进",
            Self::Parent => "上一级",
            Self::Refresh => "刷新",
            Self::Rename => "重命名",
            Self::Properties => "属性",
            Self::Copy => "复制",
            Self::Cut => "剪切",
            Self::Paste => "粘贴",
            Self::NewFolder => "新建文件夹",
            Self::Undo => "撤销",
            Self::Redo => "重做",
            Self::Inspector => "预览侧栏",
            Self::QuickPreview => "快速预览",
            Self::FullScreen => "preview.pdf.fullscreen",
        }
    }

    pub fn defaults(self) -> &'static [&'static str] {
        match self {
            Self::NewTab => &["ctrl-t"],
            Self::CloseTab => &["ctrl-w"],
            Self::NextTab => &["ctrl-tab"],
            Self::PreviousTab => &["ctrl-shift-tab"],
            Self::Address => &["f4", "alt-d", "ctrl-l"],
            Self::Search => &["f3", "ctrl-e"],
            Self::Back => &["alt-left"],
            Self::Forward => &["alt-right"],
            Self::Parent => &["alt-up", "backspace"],
            Self::Refresh => &["f5"],
            Self::Rename => &["f2"],
            Self::Properties => &["alt-enter"],
            Self::Copy => &["ctrl-c"],
            Self::Cut => &["ctrl-x"],
            Self::Paste => &["ctrl-v"],
            Self::NewFolder => &["ctrl-shift-n"],
            Self::Undo => &["ctrl-z"],
            Self::Redo => &["ctrl-y"],
            Self::Inspector => &["alt-p"],
            Self::QuickPreview => &["space"],
            Self::FullScreen => &["f11"],
        }
    }

    fn binding(self, key: &str) -> Option<KeyBinding> {
        Some(match self {
            Self::NewTab => KeyBinding::new(key, NewTab, Some(FILE)),
            Self::CloseTab => KeyBinding::new(key, CloseTab, Some(FILE)),
            Self::NextTab => KeyBinding::new(key, NextTopTab, Some(WORKSPACE)),
            Self::PreviousTab => KeyBinding::new(key, PreviousTopTab, Some(WORKSPACE)),
            Self::Address => KeyBinding::new(key, FocusAddress, Some(WORKSPACE)),
            Self::Search => KeyBinding::new(key, FocusViewSearch, Some(SEARCH)),
            Self::Back => KeyBinding::new(key, BackDirectory, Some(FILE)),
            Self::Forward => KeyBinding::new(key, ForwardDirectory, Some(FILE)),
            Self::Parent => KeyBinding::new(
                key,
                ParentDirectory,
                Some("Browser && !TextInput && !PreviewTextReader && !TagSelectionCard"),
            ),
            Self::Refresh => KeyBinding::new(key, Refresh, Some("Browser && !TagSelectionCard")),
            Self::Rename => KeyBinding::new(key, RenameFile, Some(FILE)),
            Self::Properties => KeyBinding::new(key, PropertiesSelected, Some(FILE)),
            Self::Copy => KeyBinding::new(key, CopyFiles, Some(FILE)),
            Self::Cut => KeyBinding::new(key, CutFiles, Some(FILE)),
            Self::Paste => KeyBinding::new(key, PasteFiles, Some(FILE)),
            Self::NewFolder => KeyBinding::new(key, NewFolder, Some(FILE)),
            Self::Undo => KeyBinding::new(key, UndoFiles, Some(FILE)),
            Self::Redo => KeyBinding::new(key, RedoFiles, Some(FILE)),
            Self::Inspector => KeyBinding::new(key, TogglePreviewSidebar, Some(WORKSPACE)),
            // These two live in context-sensitive view handlers with repeat and focus guards.
            Self::QuickPreview | Self::FullScreen => return None,
        })
    }

    pub fn chord(self, stroke: &Keystroke) -> Option<String> {
        if self == Self::Parent && stroke.key == "backspace" && !stroke.modifiers.modified() {
            return Some(stroke.unparse());
        }
        canonical_chord(stroke)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Bindings(BTreeMap<Command, Option<String>>);
impl Global for Bindings {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Conflict {
    Reserved,
    Assigned(Command),
}

impl Bindings {
    pub fn read(prefs: &fm_settings::Preferences) -> Self {
        let config = prefs
            .extensions
            .get(EXTENSION)
            .and_then(|value| serde_json::from_value::<Self>(value.clone()).ok())
            .unwrap_or_default();
        if config.0.iter().all(|(command, key)| {
            key.as_ref().is_none_or(|key| {
                Keystroke::parse(key)
                    .is_ok_and(|stroke| command.chord(&stroke).as_ref() == Some(key))
                    && config.conflict(*command, key).is_none()
            })
        }) {
            config
        } else {
            Self::default()
        }
    }

    pub fn write(&self, prefs: &mut fm_settings::Preferences) {
        if self.0.is_empty() {
            prefs.extensions.remove(EXTENSION);
        } else if let Ok(value) = serde_json::to_value(self) {
            prefs.extensions.insert(EXTENSION.into(), value);
        }
    }

    pub fn keys(&self, command: Command) -> impl Iterator<Item = &str> {
        let override_value = self.0.get(&command);
        let defaults = if override_value.is_some() {
            &[][..]
        } else {
            command.defaults()
        };
        override_value
            .and_then(Option::as_deref)
            .into_iter()
            .chain(defaults.iter().copied())
    }

    pub fn customized(&self, command: Command) -> bool {
        self.0.contains_key(&command)
    }
    pub fn changed(&self) -> bool {
        !self.0.is_empty()
    }

    fn conflict(&self, command: Command, key: &str) -> Option<Conflict> {
        if RESERVED.contains(&key) {
            return Some(Conflict::Reserved);
        }
        Command::all()
            .find(|other| *other != command && self.keys(*other).any(|bound| bound == key))
            .map(Conflict::Assigned)
    }

    pub fn assign(&mut self, command: Command, key: Option<String>) -> Result<(), Conflict> {
        if let Some(conflict) = key.as_deref().and_then(|key| self.conflict(command, key)) {
            return Err(conflict);
        }
        self.0.insert(command, key);
        Ok(())
    }

    pub fn reset(&mut self, command: Command) -> Result<(), Conflict> {
        for key in command.defaults() {
            if let Some(conflict) = self.conflict(command, key) {
                return Err(conflict);
            }
        }
        self.0.remove(&command);
        Ok(())
    }
}

// Platform, text-editor and app commands outside this editor's scope.
const RESERVED: &[&str] = &[
    "alt-f4",
    "alt-tab",
    "alt-shift-tab",
    "alt-space",
    "alt-escape",
    "ctrl-escape",
    "ctrl-alt-delete",
    "ctrl-shift-escape",
    "ctrl-space",
    "ctrl-a",
    "ctrl-f",
    "ctrl-j",
    "ctrl-k",
    "ctrl-n",
    "ctrl-alt-0",
    "ctrl-alt-2",
    "ctrl-alt-o",
    "ctrl-alt-e",
    "ctrl-alt-c",
    "ctrl-shift-c",
    "ctrl-shift-m",
    "ctrl-shift-p",
    "ctrl-d",
    "ctrl-shift-left",
    "ctrl-shift-right",
    "ctrl-,",
    "ctrl-shift-t",
    "ctrl-alt-w",
    "shift-f10",
    "ctrl-shift-z",
    "shift-delete",
    "ctrl-backspace",
    "ctrl-delete",
    "f6",
];

fn canonical_chord(stroke: &Keystroke) -> Option<String> {
    let m = stroke.modifiers;
    if m.platform || m.function {
        return None;
    }
    let key = stroke.key.as_str();
    let function = key
        .strip_prefix('f')
        .and_then(|value| value.parse::<u8>().ok())
        .is_some_and(|index| (1..=12).contains(&index));
    let allowed_combo = key.len() == 1 && key.bytes().all(|ch| ch.is_ascii_alphanumeric())
        || matches!(
            key,
            "left"
                | "right"
                | "up"
                | "down"
                | "tab"
                | "enter"
                | "space"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
        );
    (function || (key == "space" && !m.modified()) || (allowed_combo && (m.control || m.alt)))
        .then(|| stroke.unparse())
}

pub(crate) fn matching(command: Command, key: &Keystroke, cx: &App) -> bool {
    let Some(text) = command.chord(key) else {
        return false;
    };
    cx.try_global::<Bindings>().map_or_else(
        || command.defaults().contains(&text.as_str()),
        |bindings| bindings.keys(command).any(|configured| configured == text),
    )
}

pub(crate) fn label(bindings: &Bindings, command: Command) -> Option<String> {
    let keys = bindings
        .keys(command)
        .map(|key| {
            key.split('-')
                .map(|part| match part {
                    "ctrl" => "Ctrl".into(),
                    "alt" => "Alt".into(),
                    "shift" => "Shift".into(),
                    "space" => fm_settings::localization::tr("shortcuts.space").into(),
                    "enter" => "Enter".into(),
                    "backspace" => "Backspace".into(),
                    "tab" => "Tab".into(),
                    "left" => "←".into(),
                    "right" => "→".into(),
                    "up" => "↑".into(),
                    "down" => "↓".into(),
                    "home" => "Home".into(),
                    "end" => "End".into(),
                    "pageup" => "Page Up".into(),
                    "pagedown" => "Page Down".into(),
                    other => other.to_ascii_uppercase(),
                })
                .collect::<Vec<String>>()
                .join("+")
        })
        .collect::<Vec<_>>();
    (!keys.is_empty()).then(|| keys.join(" / "))
}

pub(crate) fn current_label(command: Command, cx: &App) -> Option<String> {
    label(
        cx.try_global::<Bindings>().unwrap_or(&Bindings::default()),
        command,
    )
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = filesmate, no_json)]
pub(crate) struct NumberedTab { pub number: u8 }

fn tab_number_available(bindings: &Bindings, key: &str) -> bool {
    !Command::all().any(|command| bindings.keys(command).any(|bound| bound == key))
}

#[cfg(test)]
mod polish390_tests {
    use super::{Bindings, Command, tab_number_available};

    #[test]
    fn custom_shortcut_keeps_priority_over_tab_number() {
        let mut bindings = Bindings::default();
        assert!(tab_number_available(&bindings, "ctrl-3"));
        bindings.assign(Command::Refresh, Some("ctrl-3".into())).unwrap();
        assert!(!tab_number_available(&bindings, "ctrl-3"));
        assert!(tab_number_available(&bindings, "ctrl-9"));
        bindings.reset(Command::Refresh).unwrap();
        assert!(tab_number_available(&bindings, "ctrl-3"));
    }
}

fn rebind(next: Bindings, cx: &mut App) {
    if cx.try_global::<Bindings>() == Some(&next) {
        return;
    }
    let is_managed = |binding: &KeyBinding| {
        binding.keystrokes().first().is_some_and(|stroke| {
            Command::all().any(|command| command.defaults().contains(&stroke.unparse().as_str()))
        })
    };
    let fixed_files = host_tags::keyboard::file_bindings()
        .into_iter()
        .filter(|binding| !is_managed(binding));
    let managed = Command::all().flat_map(|command| {
        next.keys(command)
            .filter_map(move |key| command.binding(key))
    });
    let numbers = (1..=9).filter_map(|n| {
        let key = format!("ctrl-{n}");
        tab_number_available(&next, &key).then(|| KeyBinding::new(
            &key, NumberedTab { number: n },
            Some("Browser && !QuickSearch && !TextInput && !PreviewTextReader && !TagSelectionCard"),
        ))
    });
    cx.clear_key_bindings();
    cx.bind_keys(fixed_keys().into_iter().chain(fixed_files).chain(managed)
        .chain(numbers).chain(crate::file_compression::bindings()));
    cx.set_global(next);
}

pub(crate) fn install(cx: &mut App) {
    let owner = settings::entity(cx);
    rebind(Bindings::read(&owner.read(cx).prefs), cx);
    cx.observe(&owner, |owner, cx| {
        rebind(Bindings::read(&owner.read(cx).prefs), cx)
    })
    .detach();
}
