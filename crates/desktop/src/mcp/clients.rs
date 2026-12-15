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

fn skill(lang: Language) -> String {
    let text = |key| localization::text(lang, key);
    format!(
        "---\nname: filesmate\ndescription: {}\n---\n\n# FilesMate\n\n{}\n\n{}\n\n{}\n",
        text("mcp.skill.description"),
        text("mcp.skill.route"),
        text("mcp.skill.analyze"),
        text("mcp.skill.review")
    )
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
            if !Language::ALL.iter().any(|&lang| skill(lang) == *old) {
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
        let installed = skill(lang);
        let new = if connect {
            old.or(Some(&installed))
        } else {
            None
        };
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

pub(crate) fn run(
    action: Action,
    chosen: Vec<Row>,
    lang: Language,
) -> (Vec<Row>, Option<&'static str>) {
    static SERIAL: Mutex<()> = Mutex::new(());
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
