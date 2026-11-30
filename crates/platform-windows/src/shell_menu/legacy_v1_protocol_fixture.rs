use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{Read, Write};
pub const VERSION: u16 = 1;
pub const REQUEST_LIMIT: usize = 32 * 1024;
pub const RESPONSE_LIMIT: usize = 512 * 1024;
pub const ID_FIRST: u32 = 1;
pub const ID_LAST: u32 = 0x6fff;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Audit,
    Interactive,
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
    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION || self.token == 0 || self.parent_pid == 0 {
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
            || (self.mode == Mode::Interactive && self.owner == 0)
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
    Show { token: u64, x: i32, y: i32 },
    Choose { token: u64, index: u32, x: i32, y: i32 },
    Invoke { token: u64, offset: u32 },
    Close { token: u64 },
}
impl Command {
    pub fn token(&self) -> u64 {
        match self {
            Self::Show { token, .. }
            | Self::Choose { token, .. } | Self::Invoke { token, .. } | Self::Close { token } => *token,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: u32,
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub owner_drawn: bool,
    /// Presentation-only canonical verb. Never grants invocation authority.
    #[serde(default)]
    pub canonical_verb: Option<String>,
    pub submenu: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub token: u64,
    pub items: Vec<Item>,
    pub total_top_level: usize,
    pub truncated: bool,
    pub allocated_commands: u32,
    pub context_menu2: bool,
    pub context_menu3: bool,
    /// Always true in this release. Raw COM menu behavior is preserved natively.
    pub native_required: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Event {
    Ready(Snapshot),
    Selected {
        token: u64,
        offset: u32,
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
            Self::Ready(snapshot) => snapshot.token,
            Self::Selected { token, .. }
            | Self::InvokeStarted { token }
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
            Self::Ready(s)
                if s.items.len() > 128
                    || s.items.iter().any(|i| i.label.len() > 8192 || i.canonical_verb.as_ref().is_some_and(|v| v.len() > 1024))
                    || s.allocated_commands > ID_LAST
                    || !s.native_required =>
            {
                Err("Invalid native snapshot".into())
            }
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
