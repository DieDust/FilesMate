//! Probe well-known per-user locations and PATH, never start an untrusted client.
use super::{Client, Target};
use std::{
    env,
    path::{Path, PathBuf},
};

fn path_var(key: &str) -> Option<PathBuf> {
    env::var_os(key).map(PathBuf::from).filter(|p| local(p))
}

pub(super) fn local(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    p.is_absolute()
        && matches!(p.components().next(),Some(Component::Prefix(c)) if matches!(c.kind(), Prefix::Disk(_)))
        && !p.components().any(|c| c == Component::ParentDir)
}

fn on_path(dirs: &[PathBuf], name: &str) -> bool {
    dirs.iter().any(|d| {
        ["exe", "cmd", "bat", "ps1"]
            .iter()
            .any(|ext| d.join(name).with_extension(ext).is_file())
    })
}

pub(super) fn targets() -> Vec<Target> {
    collect(false)
}

pub(super) fn existing_skills() -> Vec<Target> {
    collect(true)
}

fn collect(existing_only: bool) -> Vec<Target> {
    let Some(home) = path_var("USERPROFILE") else {
        return Vec::new();
    };
    let roaming = path_var("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
    let programs = path_var("LOCALAPPDATA")
        .unwrap_or_else(|| home.join("AppData/Local"))
        .join("Programs");
    let mut dirs = Vec::new();
    if !existing_only {
        dirs = env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .filter(|p| local(p))
            .collect();
        dirs.extend([
            roaming.join("npm"),
            home.join(".local/bin"),
            home.join(".opencode/bin"),
        ]);
    }
    let mut list = Vec::new();
    let mut add = |client: Client, root: &Path, config: PathBuf, installed: &dyn Fn() -> bool| {
        let folder = root.join("skills/filesmate");
        let skill = folder.join("SKILL.md");
        if skill.is_file() || (!existing_only && (config.is_file() || installed())) {
            list.push(Target {
                client,
                config,
                skill,
            });
        }
    };
    let codex = path_var("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    add(Client::Codex, &codex, codex.join("config.toml"), &|| {
        codex.is_dir() || roaming.join("Codex").is_dir() || on_path(&dirs, "codex")
    });
    let claude = path_var("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
    let file = if path_var("CLAUDE_CONFIG_DIR").is_some() {
        claude.join(".claude.json")
    } else {
        home.join(".claude.json")
    };
    add(Client::Claude, &claude, file, &|| {
        claude.join("settings.json").exists() || on_path(&dirs, "claude")
    });
    let cursor = home.join(".cursor");
    add(Client::Cursor, &cursor, cursor.join("mcp.json"), &|| {
        cursor.is_dir()
            || roaming.join("Cursor").is_dir()
            || programs.join("cursor/Cursor.exe").is_file()
            || on_path(&dirs, "cursor")
    });
    let gemini = path_var("GEMINI_CLI_HOME")
        .unwrap_or_else(|| home.clone())
        .join(".gemini");
    add(
        Client::Gemini,
        &gemini,
        gemini.join("settings.json"),
        &|| on_path(&dirs, "gemini"),
    );
    let ag = home.join(".gemini/config");
    let legacy = home.join(".gemini/antigravity");
    let ag = if legacy.join("mcp_config.json").is_file() && !ag.join("mcp_config.json").is_file() {
        legacy
    } else {
        ag
    };
    add(
        Client::Antigravity,
        &ag,
        ag.join("mcp_config.json"),
        &|| {
            roaming.join("Antigravity").is_dir()
                || ag.join("config.json").is_file()
                || programs.join("Antigravity/Antigravity.exe").is_file()
                || on_path(&dirs, "agy")
        },
    );
    let root = path_var("XDG_CONFIG_HOME")
        .unwrap_or_else(|| home.join(".config"))
        .join("opencode");
    let config = if root.join("opencode.jsonc").exists() {
        "opencode.jsonc"
    } else {
        "opencode.json"
    };
    add(Client::OpenCode, &root, root.join(config), &|| {
        root.is_dir() || roaming.join("ai.opencode.desktop").is_dir() || on_path(&dirs, "opencode")
    });
    let wb = home.join(".workbuddy");
    add(Client::WorkBuddy, &wb, wb.join("mcp.json"), &|| {
        wb.is_dir()
            || roaming.join("WorkBuddy").is_dir()
            || programs.join("WorkBuddy/WorkBuddy.exe").is_file()
    });
    let cp = path_var("COPILOT_HOME").unwrap_or_else(|| home.join(".copilot"));
    add(Client::Copilot, &cp, cp.join("mcp-config.json"), &|| {
        on_path(&dirs, "copilot")
            || cp.join("config.json").is_file()
            || roaming.join("Code/User").is_dir()
            || programs.join("Microsoft VS Code/Code.exe").is_file()
    });

    let kivio = home.join(".kivio");
    let app = roaming.join("com.zmair.kivio");
    add(Client::Kivio, &kivio, app.join("settings.json"), &|| {
        kivio.is_dir()
            || app.is_dir()
            || programs.join("Kivio Desktop/Kivio Desktop.exe").is_file()
            || programs.join("Kivio/kivio.exe").is_file()
            || on_path(&dirs, "kivio")
    });
    let dsh_home = env::var_os("DSH_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));
    if local(&dsh_home) {
        // Match the DSH user layer. Do not choose a profile on the user's behalf.
        add(
            Client::DeepSeek,
            &dsh_home,
            dsh_home.join("cordis.patch.yml"),
            &|| dsh_home.is_dir() || on_path(&dirs, "dsh"),
        );
    }
    list
}
