//! Opt-in client setup. Worker snapshots keep paths and state only, never client secrets.
mod config;
mod detect;
mod storage;
#[cfg(test)]
mod tests;

use config::Server;
use fm_settings::localization::{self, Language};
use std::{path::PathBuf, sync::Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Client {
    Codex,
    Claude,
    Cursor,
    Gemini,
    Antigravity,
    OpenCode,
    WorkBuddy,
    Copilot,
    Kivio,
    DeepSeek,
}
impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Cursor => "Cursor",
            Self::Gemini => "Gemini CLI",
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::WorkBuddy => "WorkBuddy",
            Self::Copilot => "GitHub Copilot · VS Code / CLI",
            Self::Kivio => "Kivio",
            Self::DeepSeek => "DeepSeek Harness",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    Invalid,
    Conflict,
    Skill,
    Access,
    Location,
    Changed,
    Rollback,
}
impl Problem {
    pub fn key(self) -> &'static str {
        match self {
            Self::Invalid => "mcp.client.invalid",
            Self::Conflict => "mcp.client.conflict",
            Self::Skill => "mcp.client.skill_conflict",
            Self::Access => "mcp.client.access",
            Self::Location => "mcp.client.location",
            Self::Changed => "mcp.client.changed",
            Self::Rollback => "mcp.client.rollback",
        }
    }
}
type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub client: Client,
    pub config: PathBuf,
    pub skill: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Available,
    Linked,
    Manual,
    AddSkill,
    Repair,
    Blocked(Problem),
}
impl Status {
    pub fn selectable(self) -> bool {
        matches!(self, Self::Available | Self::AddSkill | Self::Repair)
    }
    pub fn removable(self) -> bool {
        matches!(self, Self::Linked | Self::Manual | Self::Repair)
    }
}
#[derive(Clone)]
pub(crate) struct Row {
    pub target: Target,
    pub status: Status,
    pub selected: bool,
    pub failure: Option<Problem>,
}
#[derive(Default)]
pub(crate) struct Setup {
    pub rows: Vec<Row>,
    pub initialized: bool,
    pub busy: bool,
    pub confirm: Option<Client>,
    pub message: Option<&'static str>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Scan,
    Connect,
    Disconnect(Client),
}

// The four original resource strings are frozen. Equality is intentionally
// byte-for-byte: never infer ownership from a title, path or partial match.
fn skill_397(lang: Language) -> String {
    let text = |key| localization::text(lang, key);
    format!(
        "---\nname: filesmate\ndescription: {}\n---\n\n# FilesMate\n\n{}\n\n{}\n\n{}\n",
        text("mcp.skill.description"),
        text("mcp.skill.route"),
        text("mcp.skill.analyze"),
        text("mcp.skill.review")
    )
}

fn skill(lang: Language) -> String {
    match lang {
        Language::ZhCn => include_str!("clients/skills/zh-CN.md"),
        Language::ZhTw => include_str!("clients/skills/zh-TW.md"),
        Language::En => include_str!("clients/skills/en-US.md"),
        Language::Ja => include_str!("clients/skills/ja-JP.md"),
    }
    .replace("\r\n", "\n")
}

fn legacy_language(old: &str) -> Option<Language> {
    use sha2::{Digest,Sha256};
    if old.len()<=1024 {
        return Language::ALL.into_iter().find(|&lang| old==skill_397(lang));
    }
    // Only the exact, managed pre-search Skill is replaceable. Preserve edits.
    match format!("{:x}",Sha256::digest(old.as_bytes())).as_str(){
        "0ddd2e1ba506694a322b85246c1444efcf9b2651276bbc79cb4cc9e61d47bec8" => Some(Language::ZhCn),
        "acd51079626a2f707afb328f80b5a6f440e47f3e9cf1b237d3c0f6465d4208fb" => Some(Language::En),
        "fd8c5152e9d1cbc5b87027d5ec38d0bf380c82eed7d9c236c8fa623760d7a651" => Some(Language::Ja),
        "799d133a703617199d68d44d19284eaefb739e43e10e49a0fcd5d89fa8a9e036" => Some(Language::ZhTw),
        _=>None,
    }
}

struct Plan {
    before: Option<String>,
    previous_skill: Option<String>,
    server: Server,
    status: Status,
}
impl Target {
    fn plan(&self, exe: &str) -> Result<Plan> {
        let before = storage::read(&self.config)?;
        let server = config::plan(self.client, before.as_deref().unwrap_or(""), exe)?;
        let previous_skill = storage::read(&self.skill)?;
        if let Some(old) = previous_skill.as_ref() {
            if !Language::ALL.iter().any(|&lang| skill(lang) == *old)
                && legacy_language(old).is_none()
            {
                return Err(Problem::Skill);
            }
        } else if self.skill.parent().is_some_and(|dir| {
            dir.exists() && !dir.read_dir().is_ok_and(|mut files| files.next().is_none())
        }) {
            return Err(Problem::Skill);
        }
        let status = match (&server, previous_skill.is_some()) {
            (Server::Absent(_), false) => Status::Available,
            (Server::Owned(_), true) => Status::Linked,
            (Server::Manual, true) => Status::Manual,
            (Server::Manual, false) => Status::AddSkill,
            _ => Status::Repair,
        };
        Ok(Plan {
            before,
            previous_skill,
            server,
            status,
        })
    }
    fn upgrade_skill(&self, exe: &str) -> Result<bool> {
        let Some(old) = storage::read(&self.skill)? else {
            return Ok(false);
        };
        let Some(lang) = legacy_language(&old) else {
            return Ok(false);
        };
        let Some(config) = storage::read(&self.config)? else {
            return Ok(false);
        };
        if !matches!(config::plan(self.client, &config, exe)?, Server::Owned(_)) {
            return Ok(false);
        }
        let new = skill(lang);
        if old == new { return Ok(false); }
        storage::swap(&self.skill, Some(&old), Some(&new))?;
        // The external client may have edited its registration concurrently.
        if storage::read(&self.config).as_ref().map(|s| s.as_deref()) != Ok(Some(config.as_str())) {
            storage::swap(&self.skill, Some(&new), Some(&old)).map_err(|_| Problem::Rollback)?;
            return Err(Problem::Changed);
        }
        Ok(true)
    }
    fn inspect(&self, exe: &str) -> Status {
        self.plan(exe)
            .map(|p| p.status)
            .unwrap_or_else(Status::Blocked)
    }
    fn apply(&self, exe: &str, expected: Status, connect: bool, lang: Language) -> Result<()> {
        let plan = self.plan(exe)?;
        if plan.status != expected
            || !(if connect {
                expected.selectable()
            } else {
                expected.removable()
            })
        {
            return Err(Problem::Changed);
        }
        let before = plan.before.as_deref();
        let next = match (&plan.server, connect) {
            (Server::Absent(s), true) | (Server::Owned(s), false) => Some(s.as_str()),
            _ => before,
        };
        if next != before {
            let check = config::plan(self.client, next.unwrap_or(""), exe)?;
            if !matches!(
                (check, connect),
                (Server::Owned(_), true) | (Server::Absent(_), false)
            ) {
                return Err(Problem::Invalid);
            }
        }
        let old = plan.previous_skill.as_deref();
        let legacy = old.and_then(legacy_language);
        let installed = skill(legacy.unwrap_or(lang));
        let new = connect.then_some(old.filter(|_| legacy.is_none()).unwrap_or(&installed));
        // Publish the server last. If registration fails, revert just our own skill.
        storage::swap(&self.skill, old, new)?;
        let result = if next == before
            && storage::read(&self.config).as_ref().map(|s| s.as_deref()) != Ok(before)
        {
            Err(Problem::Changed)
        } else {
            storage::swap(&self.config, before, next)
        };
        if let Err(err) = result {
            storage::swap(&self.skill, new, old).map_err(|_| Problem::Rollback)?;
            return Err(err);
        }
        if !connect {
            // Never recurse into a skill directory or remove user-added files.
            if let Some(folder) = self.skill.parent() {
                let _ = std::fs::remove_dir(folder);
            }
        }
        Ok(())
    }
}

static SERIAL: Mutex<()> = Mutex::new(());

pub(crate) fn upgrade_managed() {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let exe = super::ui::exe_path_string();
    for target in detect::existing_skills() {
        // No registration changes, no new files. Retry busy clients on next launch.
        let _ = target.upgrade_skill(&exe);
    }
}

pub(crate) fn run(
    action: Action,
    chosen: Vec<Row>,
    lang: Language,
) -> (Vec<Row>, Option<&'static str>) {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let exe = super::ui::exe_path_string();
    let mut failures = Vec::new();
    for row in chosen {
        if let Err(p) = row
            .target
            .apply(&exe, row.status, action == Action::Connect, lang)
        {
            failures.push((row.target, p));
        }
    }
    let mut targets = detect::targets();
    for (target, _) in &failures {
        if !targets.contains(target) {
            targets.push(target.clone())
        }
    }
    let rows = targets
        .into_iter()
        .map(|target| {
            let failure = failures.iter().find(|f| f.0 == target).map(|f| f.1);
            if action == Action::Scan && target.skill.is_file() {
                let _ = target.upgrade_skill(&exe);
            }
            let status = target.inspect(&exe);
            Row {
                target,
                status,
                selected: false,
                failure,
            }
        })
        .collect();
    let message = if !failures.is_empty() {
        Some("mcp.client.failed")
    } else {
        match action {
            Action::Scan => None,
            Action::Connect => Some("mcp.client.connected"),
            Action::Disconnect(_) => Some("mcp.client.removed"),
        }
    };
    (rows, message)
}
