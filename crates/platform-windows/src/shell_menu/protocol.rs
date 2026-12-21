use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{Read, Write};
// v4 frames allow sequential menus in the same isolated process.
pub const VERSION: u16 = 5;
pub const REQUEST_LIMIT: usize = 32 * 1024;
pub const RESPONSE_LIMIT: usize = 512 * 1024;
pub const ID_FIRST: u32 = 1;
pub const ID_LAST: u32 = 0x6fff;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Audit,
    Interactive,
    /// An explicit native popup needs no projected labels, icons or submenus.
    PopupOnly,
}
impl Mode {
    pub(crate) fn can_reuse_worker(self) -> bool {
        matches!(self, Self::Interactive | Self::PopupOnly)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Items,
    DirectoryBackground,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u16,
    pub token: u64,
    pub parent_pid: u32,
    pub owner: i64,
    pub mode: Mode,
    pub target: Target,
    pub files: Vec<LocatedFile>,
    pub roots: Vec<LocatedFile>,
    pub extended: bool,
}
impl Request {
    pub(crate) fn can_reuse_worker(&self) -> bool {
        // Some shell extensions keep directory background verbs in process
        // state even after the HMENU is destroyed. Reusing that process can
        // duplicate commands on the next native background popup.
        self.mode.can_reuse_worker()
            && !(self.mode == Mode::PopupOnly && self.target == Target::DirectoryBackground)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err("Windows menu helper version mismatch; reinstall matching FilesMate and menu helper. No command was invoked.".into());
        }
        if self.token == 0 || self.parent_pid == 0 {
            return Err("Invalid menu protocol/version/token".into());
        }
        if self.files.is_empty()
            || self.files.len() > 64
            || self.roots.is_empty()
            || self.roots.len() > 16
        {
            return Err("Menu requires 1-64 items and 1-16 captured roots".into());
        }
        if self.target == Target::DirectoryBackground && self.files.len() != 1 {
            return Err("Background requires one directory".into());
        }
        if self.roots.iter().any(|root| !root.path.is_absolute()) {
            return Err("Captured Shell roots must be absolute".into());
        }
        if (self.mode == Mode::Audit && self.owner != 0)
            || (self.mode != Mode::Audit && self.owner == 0)
        {
            return Err(
                "Interactive menus require a live owner; audit has no visible owner".into(),
            );
        }
        for (index, file) in self.files.iter().enumerate() {
            if !file.path.is_absolute() || self.files[..index].iter().any(|p| p.path == file.path) {
                return Err("Menu paths must be absolute and unique".into());
            }
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > REQUEST_LIMIT {
            return Err("Menu request exceeds 32 KiB".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Command {
    Expand { token:u64, node:u32 },
    ChooseNode { token:u64, node:u32 },
    Show { token: u64, x: i32, y: i32, #[serde(default)] paste_label: Option<String> },
    Choose { token: u64, index: u32, x: i32, y: i32 },
    Invoke { token: u64, offset: u32 },
    Close { token: u64 },
}
impl Command {
    pub fn token(&self) -> u64 {
        match self {
            Self::Expand { token, .. } | Self::ChooseNode { token, .. } | Self::Show { token, .. }
            | Self::Choose { token, .. } | Self::Invoke { token, .. } | Self::Close { token } => *token,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Input {
    Open(Request),
    Command(Command),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u32,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub owner_drawn: bool,
    /// The helper found a usable caption and an unambiguous current command.
    #[serde(default, skip_serializing_if = "false_value")]
    pub owner_drawn_text: bool,
    /// Presentation-only canonical verb. Never grants invocation authority.
    #[serde(default)]
    pub canonical_verb: Option<String>,
    /// Some classic commands report the package's registered class while
    /// IExplorerCommand reports its own canonical name. For display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    // A JSON value tree cannot represent every 128-bit integer. Keep the
    // registration GUID lossless in both framed IPC and diagnostic tooling.
    pub package_class: Option<[u8; 16]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<MenuIcon>,
    pub submenu: bool,
}

pub(crate) const MENU_ICON_BYTES: usize = 64 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuIcon {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for MenuIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{} menu icon", self.width, self.height)
    }
}

impl MenuIcon {
    pub fn valid(&self) -> bool {
        (1..=48).contains(&self.width) && (1..=48).contains(&self.height)
            && self.bgra.len() == (self.width * self.height * 4) as usize
    }
}

fn icon_bytes(items: impl IntoIterator<Item = Option<usize>>) -> bool {
    items.into_iter().try_fold(0, |total, size| Some(total + size?))
        .is_some_and(|bytes| bytes <= MENU_ICON_BYTES)
}

fn icon_size(item: &Item) -> Option<usize> {
    match item.icon.as_ref() {
        Some(image) if image.valid() => Some(image.bgra.len()),
        Some(_) => None,
        None => Some(0),
    }
}

fn false_value(value: &bool) -> bool { !*value }

impl Item {
    pub(crate) fn has_owner_drawn_caption(&self) -> bool {
        // Native capture has a fixed buffer. Reject a possibly truncated or lossy
        // caption and a mnemonic/accelerator without visible command text.
        let caption = self.label.split('\t').next().unwrap_or_default();
        self.label.encode_utf16().count() < 1023
            && !self.label.contains('\u{fffd}')
            && caption.chars().any(|c| c != '&' && !c.is_whitespace() && !c.is_control()
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'))
    }

    pub fn projected_command_enabled(&self) -> bool {
        self.enabled && !self.submenu && !self.separator && !self.label.trim().is_empty()
            && (!self.owner_drawn || (self.owner_drawn_text && self.has_owner_drawn_caption()))
    }

    pub fn owner_drawn_needs_native_menu(&self) -> bool {
        self.enabled && self.owner_drawn && !self.separator && !self.projected_command_enabled()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub token: u64,
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub application_names: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub registered_verbs: std::collections::BTreeMap<String, String>,
    pub total_top_level: usize,
    pub truncated: bool,
    pub allocated_commands: u32,
    pub context_menu2: bool,
    pub context_menu3: bool,
    /// Always true in this release. Raw COM menu behavior is preserved natively.
    pub native_required: bool,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PackageBranch {
    pub root: u32,
    pub items: Vec<(u32, Item)>,
}

/// A foreground menu selection delegated to the original FilesMate window.
/// No shell command offset is issued or authorized for this branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostAction {
    Properties,
    Paste { sequence: u32 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Event {
    HostSelected { token: u64, action: HostAction },
    /// Display-only first package rows. They cannot authorize invocation.
    PackagedReady(Snapshot, Vec<PackageBranch>),
    ClassicReady(Snapshot),
    Ready(Snapshot),
    Expanded { token:u64, node:u32, items:Vec<(u32,Item)>, truncated:bool },
    ExpansionFailed { token:u64, node:u32, message:String },
    Selected {
        token: u64,
        offset: u32,
        #[serde(default, skip_serializing_if = "false_value")]
        native_new_folder: bool,
    },
    InvokeStarted {
        token: u64,
    },
    Submitted {
        token: u64,
    },
    Closed {
        token: u64,
    },
    Failed {
        token: u64,
        message: String,
        invocation_may_have_started: bool,
    },
}
impl Event {
    pub fn token(&self) -> u64 {
        match self {
            Self::PackagedReady(snapshot, _) | Self::ClassicReady(snapshot) | Self::Ready(snapshot) => snapshot.token,
            Self::Expanded {token,..} | Self::ExpansionFailed {token,..} | Self::Selected { token, .. }
            | Self::HostSelected { token, .. } | Self::InvokeStarted { token }
            | Self::Submitted { token }
            | Self::Closed { token }
            | Self::Failed { token, .. } => *token,
        }
    }
    pub(crate) fn validate(&self, token: u64) -> Result<(), String> {
        if self.token() != token {
            return Err("Stale or mismatched Shell menu response".into());
        }
        match self {
            Self::PackagedReady(s, branches) if !s.package_preview() || !valid_package_branches(s, branches) => Err("Invalid extension preview".into()),
            Self::PackagedReady(s, _) | Self::ClassicReady(s) | Self::Ready(s)
                if s.items.len() > 128
                    || s.items.iter().any(|i| i.label.len() > 8192 || i.canonical_verb.as_ref().is_some_and(|v| v.len() > 1024))
                    || !icon_bytes(s.items.iter().map(icon_size))
                    || s.registered_verbs.len() > 128
                    || s.allocated_commands > ID_LAST
                    || !s.native_required =>
            {
                Err("Invalid native snapshot".into())
            }
            Self::Expanded {node,items,..} if *node>=4224 || items.len()>128 || !icon_bytes(items.iter().map(|(_, item)| icon_size(item))) || items.iter().enumerate().any(|(index,(id,i))|*id<=*node || *id<128 || *id>=4224 || items[..index].iter().any(|(before,_)|before==id) || i.label.len()>8192 || i.canonical_verb.as_ref().is_some_and(|v|v.len()>1024)) => Err("Invalid projected branch".into()),
            Self::ExpansionFailed {message,..} if message.len()>8192 => Err("Oversized expansion error".into()),
            Self::Selected { offset, .. } if *offset >= ID_LAST => {
                Err("Invalid menu offset".into())
            }
            Self::Failed { message, .. } if message.len() > 8192 => Err("Oversized error".into()),
            _ => Ok(()),
        }
    }
}
pub(crate) fn write_frame(
    value: &impl Serialize,
    out: &mut impl Write,
    limit: usize,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("IPC frame too large".into());
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|_| out.write_all(&bytes))
        .and_then(|_| out.flush())
        .map_err(|e| e.to_string())
}
pub(crate) fn read_frame<T: DeserializeOwned>(
    input: &mut impl Read,
    limit: usize,
) -> Result<T, String> {
    let mut size = [0u8; 4];
    input.read_exact(&mut size).map_err(|e| e.to_string())?;
    let size = u32::from_le_bytes(size) as usize;
    if size == 0 || size > limit {
        return Err("IPC frame size invalid".into());
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path="version_tests.rs"]
mod version_tests;

impl Snapshot {
    fn package_preview(&self) -> bool {
        self.allocated_commands == 0
            && self.total_top_level == self.items.len()
            && (1..=64).contains(&self.items.len())
            && !self.truncated
            && self.application_names.is_empty()
            && self.registered_verbs.is_empty()
            && !self.context_menu2
            && !self.context_menu3
            && self.items.iter().all(|item| {
                item.package_label()
                    && item
                        .canonical_verb
                        .as_deref()
                        .and_then(|v| v.strip_prefix("packaged:"))
                        .is_some_and(|id| {
                            id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
                        })
            })
    }

    /// The real menu may now supply native IDs and artwork, never different
    /// text, state, ordering or identity for an already presented root.
    pub fn binds_package_preview(&self, first: &Self) -> bool {
        self.token == first.token
            && first.package_preview()
            && self.items.len() >= first.items.len()
            && first
                .items
                .iter()
                .zip(&self.items)
                .all(|(a, b)| b.matches_package_header(a))
    }
}
impl Item {
    fn package_label(&self) -> bool {
        self.id == 0
            && self.icon.is_none()
            && !self.owner_drawn
            && !self.owner_drawn_text
            && !self.separator
            && !self.label.trim().is_empty()
            && self.label.len() <= 512
            && !self.label.chars().any(char::is_control)
    }

    pub(crate) fn matches_package_header(&self, header: &Self) -> bool {
        self.canonical_verb == header.canonical_verb
            && self.package_class == header.package_class
            && self.label == header.label
            && self.enabled == header.enabled
            && self.checked == header.checked
            && self.submenu == header.submenu
            && !self.separator
            && !self.owner_drawn
            && !self.owner_drawn_text
    }
}

// Projected child keys start after the reserved root range. No Shell command
// IDs may arrive in this frame. A branch is all-or-nothing and unique per root.
pub(super) const PREVIEW_CHILD_LIMIT: usize = 128;

fn valid_package_branches(snapshot: &Snapshot, branches: &[PackageBranch]) -> bool {
    let mut next = super::projection::MAX_ROWS as u32;
    let mut last = None;
    for branch in branches {
        if last.is_some_and(|root| root >= branch.root)
            || !(1..=24).contains(&branch.items.len())
            || !snapshot
                .items
                .get(branch.root as usize)
                .is_some_and(|r| r.enabled && r.submenu)
        {
            return false;
        }
        last = Some(branch.root);
        for (node, item) in &branch.items {
            if *node != next
                || !item.package_label()
                || item.canonical_verb.is_some()
                || item.package_class.is_some()
            {
                return false;
            }
            next += 1;
        }
    }
    next as usize <= super::projection::MAX_ROWS + PREVIEW_CHILD_LIMIT
}
