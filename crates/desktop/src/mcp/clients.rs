//! Opt-in client setup. Worker snapshots keep paths and state only, never client secrets.
pub(super) mod access;
mod config;
mod detect;
pub(super) mod storage;
#[cfg(test)]
mod tests;

use config::Server;
pub(super) use access::{Grant,Mode};
use fm_settings::localization::{self, Language};
use std::{path::PathBuf, sync::Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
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
    pub(super) link: Option<String>,
    pub(super) grant: Option<Grant>,
    pub(super) proposed: Option<Grant>,
}
#[derive(Default)]
pub(crate) struct Setup {
    pub rows: Vec<Row>,
    pub initialized: bool,
    pub busy: bool,
    pub confirm: Option<Client>,
    pub(super) editing: Option<(Client,Grant)>,
    pub message: Option<&'static str>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Scan,
    Connect,
    Disconnect(Client),
    Permissions(Client),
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
    // Only exact, previously managed Skills are replaceable. Preserve edits.
    match format!("{:x}",Sha256::digest(old.as_bytes())).as_str(){
        "000df5694a50f62f5fe53a80dbd2e2b8f2d7139491ea78935796e1ae6d3a9239" => Some(Language::ZhCn),
        "96c4e774cbf0d2e7bf77970574944627b25ff49c401786332bf984546dbebc59" => Some(Language::ZhTw),
        "1111801de72ac150d75544f166a00fd3f00c9474cd0573b842c3014efc8b430f" => Some(Language::En),
        "15fd33494d52943aa47eba5bf21e9cebb9f0a6588f0669f32515895147fcf603" => Some(Language::Ja),
        "3aa2c2f72967263570ba05c95515ea8ef6cc9824cef88cc8b3cb1b1b19c7ff78" => Some(Language::ZhCn),
        "970b32be40d1c2086f362012ce71965c2fa8d64bc6277c410ad6937e3a024e9c" => Some(Language::ZhTw),
        "fe7283bd00a137276a21ca963063cef7bc895418217718102550d789f1425400" => Some(Language::En),
        "1829f2c4a3d1f7aabe241c58196cb3b4ce859e50b860727cdb51494fb2b2cff1" => Some(Language::Ja),
        "b607ca3cd6446136bd4a5af1fd06872caef8345f3071847bdf5e69c26c587ba0" => Some(Language::ZhCn),
        "7f6692236bf13810ac1dc8147299670feefbb7637845a46129e6a3815a8a07ae" => Some(Language::ZhTw),
        "d597da0d095b83536e805015676ad3eb54429ec86ef73e580484758de6ba7abe" => Some(Language::En),
        "f81fb9affce78998209390733091d807262b3efb9e5992758fcaa38d9b8806b1" => Some(Language::Ja),
        "0ddd2e1ba506694a322b85246c1444efcf9b2651276bbc79cb4cc9e61d47bec8" => Some(Language::ZhCn),
        "acd51079626a2f707afb328f80b5a6f440e47f3e9cf1b237d3c0f6465d4208fb" => Some(Language::En),
        "fd8c5152e9d1cbc5b87027d5ec38d0bf380c82eed7d9c236c8fa623760d7a651" => Some(Language::Ja),
        "799d133a703617199d68d44d19284eaefb739e43e10e49a0fcd5d89fa8a9e036" => Some(Language::ZhTw),
        "ba072bb207a29981e84388ba1d1e5e85e4ea93431968507dc7413e4ff01f8610" => Some(Language::ZhCn),
        "582945d139e4d1662682a3c9861c28885cdbbc793fae5c7290f0d1e3b95c4bc3" => Some(Language::ZhTw),
        "bcf1a786e2977c629eea892714d7343ceb12c15c70892cff9a10bd6f2e8d9a28" => Some(Language::En),
        "fde049ec75f018bb3c1b4e7580f3b9246542fef16272d82b34735232f90318cb" => Some(Language::Ja),
        "2d6e4c1fc840d7c3d79d1ee307dca51ab094f873089bdd1b78d7ecc47fca354e" => Some(Language::ZhCn),
        "ae57f5ba55a0e6f1ed1b4d2c56caa003cfe38365f930e571e13b97e833fc6a51" => Some(Language::ZhTw),
        "54e1f9c0cc4e44a45b47f585778cfe748b4c00dfcb01275f350b51e8731afaa9" => Some(Language::En),
        "63cd7ce28bc895681f5a3727b6d8adbd27e5b1abb3063c2bb990ce8a2baf0c19" => Some(Language::Ja),
        _=>None,
    }
}

struct Plan {
    link: Option<String>,
    before: Option<String>,
    previous_skill: Option<String>,
    server: Server,
    status: Status,
}
impl Target {
    fn plan(&self, exe: &str) -> Result<Plan> {
        let before = storage::read(&self.config)?;
        let (server, link) = config::registration(self.client, before.as_deref().unwrap_or(""), exe)?;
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
            link,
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
        if !matches!(config::registration(self.client, &config, exe)?.0, Server::Owned(_)) {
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
    #[cfg(test)]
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
        let new_link = if connect && matches!(plan.server,Server::Absent(_)) {
            Some(self.register(before.unwrap_or(""),exe,&Grant::default())?)
        }else{None};
        let next = match (&plan.server, connect) {
            (Server::Absent(_), true) => new_link.as_ref().map(|(_,s)|s.as_str()),
            (Server::Owned(s), false) => Some(s.as_str()),
            _ => before,
        };
        let result=(|| {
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
        Ok(())
        })();
        if result.is_err() && let Some((id,_))=new_link {access::revoke(&id)?;}
        result?;
        if !connect {
            if let Some(id)=&plan.link {access::revoke(id)?;}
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
        let result = match action {
            Action::Permissions(_) => match (&row.grant,&row.proposed) {
                (Some(old),Some(new))=>row.target.change(&exe,row.link.as_deref(),old,new),
                _=>Err(Problem::Changed),
            },
            Action::Scan=>continue,
            _=>row.target.apply(&exe,row.status,action==Action::Connect,lang),
        };
        if let Err(p) = result {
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
            let (status,link,grant)=match target.plan(&exe){
                Ok(plan)=>{
                    let grant=if matches!(plan.server,Server::Owned(_)){
                        match plan.link.as_deref(){
                            None=>Some(Grant::read_only()),
                            Some(id)=>access::load(id,&exe,false).ok().filter(|b|b.client==target.client && b.config==target.config).map(|b|b.grant)
                        }
                    }else{None};
                    (plan.status,plan.link,grant)
                }
                Err(e)=>(Status::Blocked(e),None,None),
            };
            Row {
                grant,link,proposed:None,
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
            Action::Permissions(_) => Some("mcp.access.saved"),
            Action::Disconnect(_) => Some("mcp.client.removed"),
        }
    };
    (rows, message)
}
