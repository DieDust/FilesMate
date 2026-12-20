//! A registration is the authority, never MCP clientInfo or tool arguments.
//! Each new link gets a fresh id. Grants live outside client configs and backups.
use super::{Client, Problem, Result, Server, Target, config, storage};
use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const PREFIX: &str = "--mcp-link=";
pub(crate) fn valid(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn nonce() -> Result<String> {
    windows::core::GUID::new()
        .map(|v| format!("{:032x}", v.to_u128()))
        .map_err(|_| Problem::Access)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    ReadOnly,
    #[default]
    Safe,
    Automatic,
}
impl Mode {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::ReadOnly => "mcp.access.read",
            Self::Safe | Self::Automatic => "mcp.access.write",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct AutoApprove {
    pub mkdir: bool,
    pub copy: bool,
    pub move_items: bool,
    pub rename: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grant {
    pub mode: Mode,
    pub recycle: bool,
    pub folder: Option<LocatedFile>,
    // A missing folder on a damaged legacy automatic grant is NOT an opt-in.
    // Omit the new field for old-style grants so they still round-trip.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_local: bool,
    // Absence means a pre-412 registration. Preserve the exact previous policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoApprove>,
}
impl Default for Grant {
    fn default() -> Self {
        Self {
            mode: Mode::Safe,
            recycle: false,
            folder: None,
            all_local: false,
            auto: Some(AutoApprove {
                mkdir: true,
                ..Default::default()
            }),
        }
    }
}
impl Grant {
    pub(crate) fn read_only() -> Self {
        Self {
            mode: Mode::ReadOnly,
            recycle: false,
            folder: None,
            all_local: false,
            auto: None,
        }
    }
    pub(crate) fn approvals(&self) -> AutoApprove {
        self.auto.unwrap_or_else(|| {
            let legacy = self.mode == Mode::Automatic;
            AutoApprove {
                mkdir: legacy,
                copy: legacy,
                ..Default::default()
            }
        })
    }
    // Keep the original wire modes for existing clients, but expose one
    // writable editor. Only an explicit edit can grant unscoped automation.
    pub(crate) fn set_writable(&mut self, writable: bool, original: Option<&Grant>) {
        if writable == (self.mode != Mode::ReadOnly) {
            return;
        }
        *self = if !writable {
            Self::read_only()
        } else if let Some(g) = original.filter(|g| g.mode != Mode::ReadOnly) {
            g.clone()
        } else {
            Self {
                mode: Mode::Safe,
                auto: Some(AutoApprove::default()),
                ..Self::default()
            }
        };
    }

    pub(crate) fn set_actions(&mut self, actions: AutoApprove) {
        if self.mode != Mode::ReadOnly {
            self.auto = Some(actions);
            self.sync_scope();
        }
    }

    pub(crate) fn set_folder(&mut self, folder: Option<LocatedFile>) {
        if self.mode != Mode::ReadOnly {
            // A legacy Safe grant with no flags must not acquire the old
            // Automatic defaults just because the user picked a folder.
            if self.auto.is_none() && self.mode == Mode::Safe {
                self.auto = Some(self.approvals());
            }
            self.folder = folder;
            self.sync_scope();
        }
    }

    fn sync_scope(&mut self) {
        let a = self.approvals();
        self.all_local = self.folder.is_none() && (a.copy || a.move_items || a.rename);
        self.mode = if self.folder.is_some() || self.all_local {
            Mode::Automatic
        } else {
            Mode::Safe
        };
    }

    pub(in crate::mcp) fn check(&self) -> Result<()> {
        let a = self.approvals();
        if self.mode == Mode::ReadOnly && (self.recycle || a.mkdir)
            || self.mode != Mode::Automatic && (a.copy || a.move_items || a.rename)
            || (self.mode == Mode::Automatic) != (self.folder.is_some() || self.all_local)
            || (self.folder.is_some() && self.all_local)
        {
            return Err(Problem::Invalid);
        }
        Ok(())
    }
    pub(crate) fn folder(path: &Path) -> Result<LocatedFile> {
        storage::check(path)?;
        if path.parent().is_none() || !path.is_dir() {
            return Err(Problem::Location);
        }
        fm_platform_windows::locate(path).map_err(|_| Problem::Location)
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub client: Client,
    pub config: PathBuf,
    pub exe: String,
    pub grant: Grant,
    pub revision: String,
}
fn file(id: &str) -> Result<PathBuf> {
    if !valid(id) {
        return Err(Problem::Invalid);
    }
    #[cfg(not(test))]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or(Problem::Location)?;
    #[cfg(test)]
    let base = {
        static QA: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        QA.get_or_init(|| tempfile::tempdir().unwrap())
            .path()
            .to_owned()
    };
    Ok(base
        .join("FilesMate")
        .join("McpPermissions")
        .join(format!("{id}.json")))
}
// Jobs share the protected, per-user permission directory, outside backups.
pub(in crate::mcp) fn jobs_dir() -> Result<PathBuf> {
    Ok(file("00000000000000000000000000000000")?.with_file_name("jobs-v1"))
}

fn stored(id: &str) -> Result<(Binding, String)> {
    let text = storage::read(&file(id)?)?.ok_or(Problem::Changed)?;
    let b: Binding = serde_json::from_str(&text).map_err(|_| Problem::Invalid)?;
    b.grant.check()?;
    Ok((b, text))
}
pub(crate) fn load(id: &str, exe: &str, verify: bool) -> Result<Binding> {
    let (b, _) = stored(id)?;
    if b.exe != exe {
        return Err(Problem::Changed);
    }
    if verify {
        let text = storage::read(&b.config)?.ok_or(Problem::Changed)?;
        if config::registration(b.client, &text, exe)?.1.as_deref() != Some(id) {
            return Err(Problem::Changed);
        }
    }
    Ok(b)
}
pub(super) fn revoke(id: &str) -> Result<()> {
    let path = file(id)?;
    let old = storage::read(&path)?;
    storage::swap(&path, old.as_deref(), None)
}
impl Target {
    fn save_grant(&self, id: &str, exe: &str, grant: &Grant, prev: Option<&Grant>) -> Result<()> {
        grant.check()?;
        if let Some(folder) = &grant.folder
            && Grant::folder(&folder.path)? != *folder
        {
            return Err(Problem::Changed);
        }
        let old = if let Some(before) = prev {
            let (b, text) = stored(id)?;
            if b.exe != exe
                || b.client != self.client
                || b.config != self.config
                || &b.grant != before
            {
                return Err(Problem::Changed);
            }
            Some(text)
        } else {
            None
        };
        let data = Binding {
            client: self.client,
            config: self.config.clone(),
            exe: exe.to_owned(),
            grant: grant.clone(),
            revision: nonce()?,
        };
        let text = serde_json::to_string(&data).map_err(|_| Problem::Invalid)?;
        storage::swap(&file(id)?, old.as_deref(), Some(&text))
    }
    pub(super) fn register(
        &self,
        empty: &str,
        exe: &str,
        grant: &Grant,
    ) -> Result<(String, String)> {
        let id = nonce()?;
        let flag = format!("{PREFIX}{id}");
        let Server::Absent(text) = config::plan_with(self.client, empty, exe, &flag)? else {
            return Err(Problem::Changed);
        };
        if config::registration(self.client, &text, exe)?.1.as_deref() != Some(&id) {
            return Err(Problem::Invalid);
        }
        self.save_grant(&id, exe, grant, None)?;
        Ok((id, text))
    }
    pub(super) fn change(
        &self,
        exe: &str,
        link: Option<&str>,
        before: &Grant,
        new: &Grant,
    ) -> Result<()> {
        let plan = self.plan(exe)?;
        if plan.link.as_deref() != link {
            return Err(Problem::Changed);
        }
        let Server::Owned(empty) = plan.server else {
            return Err(Problem::Conflict);
        };
        if let Some(id) = link {
            return self.save_grant(id, exe, new, Some(before));
        }
        // Explicit migration only. An update never promotes a legacy read-only client.
        if *before != Grant::read_only() {
            return Err(Problem::Changed);
        }
        let (id, text) = self.register(&empty, exe, new)?;
        if let Err(e) = storage::swap(&self.config, plan.before.as_deref(), Some(&text)) {
            revoke(&id)?;
            return Err(e);
        }
        Ok(())
    }
}

pub(crate) fn plain_local(path: &Path) -> bool {
    storage::check(path).is_ok()
}
pub(crate) fn protected(path: &Path, bound: Option<&Binding>) -> bool {
    // Never let a write edit or replace the permission store, including by
    // targeting an ancestor. Also protect the initiating client registration.
    let norm = |p: &Path| PathBuf::from(p.to_string_lossy().replace('/', "\\").to_lowercase());
    let path = norm(path);
    let overlaps = |p: &Path| {
        let other = norm(p);
        other.starts_with(&path) || path.starts_with(&other)
    };
    if let Ok(base) = file("00000000000000000000000000000000")
        && let Some(parent) = base.parent()
        && overlaps(parent)
    {
        return true;
    }
    if bound.is_some_and(|b| overlaps(&b.config)) {
        return true;
    }
    false
}
