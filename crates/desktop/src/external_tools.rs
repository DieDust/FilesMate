//! External actions are explicit, file scoped and resolved against the current profile.
//! Selection changes may only notify an existing preview, never start a process.
use crate::Browser;
use fm_contracts::LocatedFile;
use fm_settings::{
    external_tools::{self as tools, Kind, Tool},
    localization::tr,
};
use gpui::{App, Context, Task};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub const FIRST: u64 = 8_810_000;
pub const END: u64 = FIRST + tools::MAX_TOOLS as u64;
pub const GROUP: u64 = END + 1;
pub fn glyph(tool: &Tool) -> crate::ui_catalog::Glyph {
    use crate::ui_catalog::Glyph;
    match tool.kind {
        Kind::Preview => Glyph::Preview,
        Kind::Editor => Glyph::Rename,
        Kind::Action => {
            if tool.command.contains("--action")
                && let Ok(template) = tools::parse(&tool.command)
                && let Some(p) = template.program
                && Path::new(&p.exe)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("CitePix.exe"))
                && p.args.first().is_some_and(|a| a == "--action")
            {
                return match p.args.get(1).map(String::as_str) {
                    Some("ocr") => Glyph::ImageContain,
                    Some("selection-translate") => Glyph::Text,
                    Some("selection-pin") => Glyph::Pin,
                    _ => Glyph::OpenWith,
                };
            }
            Glyph::OpenWith
        }
    }
}

pub fn shortcut(tool: &Tool) -> Option<String> {
    (tool.shortcut != 0).then(|| format!("Ctrl+Shift+{}", tool.shortcut))
}

const PATHS: &[&str] = &[
    r"CitePix\CitePix.exe",
    r"QuickLook\QuickLook.exe",
    r"DAUM\PotPlayer\PotPlayerMini64.exe",
    r"DAUM\PotPlayer\PotPlayerMini.exe",
    r"PotPlayer\PotPlayerMini64.exe",
    r"VideoLAN\VLC\vlc.exe",
    r"mpv\mpv.exe",
    r"SumatraPDF\SumatraPDF.exe",
    r"Notepad++\notepad++.exe",
    r"Notepad--\Notepad--.exe",
    r"Microsoft VS Code\Code.exe",
    r"Sublime Text\sublime_text.exe",
    r"paint.net\PaintDotNet.exe",
    r"SOLIDWORKS Corp\SOLIDWORKS\SLDWORKS.exe",
    r"SOLIDWORKS Corp\eDrawings\EModelViewer.exe",
    r"eDrawings\eDrawings.exe",
    r"Adobe\Photoshop.exe",
    r"System32\mspaint.exe",
    r"System32\notepad.exe",
];

pub fn discover() -> Vec<Tool> {
    let files = PATHS
        .iter()
        .map(|s| s.rsplit('\\').next().unwrap())
        .collect::<Vec<_>>();
    let mut paths = fm_platform_windows::program_catalog::tool_paths(&files);
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
        "USERPROFILE",
        "SystemRoot",
    ] {
        let Some(dir) = std::env::var_os(var).map(PathBuf::from) else {
            continue;
        };
        for rel in PATHS {
            if rel.starts_with("System32") != (var == "SystemRoot") {
                continue;
            }
            match var {
                "USERPROFILE" => paths.push(
                    dir.join(r"scoop\apps")
                        .join(rel.replace('\\', r"\current\")),
                ),
                "LOCALAPPDATA" => {
                    paths.push(dir.join("Programs").join(rel));
                    paths.push(dir.join(rel))
                }
                _ => paths.push(dir.join(rel)),
            }
        }
    }
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let Some(text) = path.to_str().filter(|s| tools::local_path(s)) else {
            continue;
        };
        let Some(name) = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
        else {
            continue;
        };
        if seen.contains(&name) || !path.is_file() {
            continue;
        }
        seen.insert(name);
        result.extend(
            tools::preset(text)
                .into_iter()
                .filter(|t| t.check().is_ok()),
        );
    }
    result.sort_by_key(|t| !t.command.to_lowercase().contains("citepix.exe"));
    result
}

pub fn available(tool: &Tool, files: &[LocatedFile]) -> bool {
    !files.is_empty()
        && files.len() <= 256
        && (files.len() == 1 || tool.multiple())
        && files
            .iter()
            .all(|f| local(&f.path).is_some() && tool.matches(&f.path))
}

fn local(path: &Path) -> Option<&Path> {
    let raw = path.to_str()?;
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    tools::local_path(raw).then_some(Path::new(raw))
}

pub fn actions(files: &[LocatedFile], cx: &App) -> Vec<Tool> {
    let settings = crate::shared_preferences::entity(cx);
    let list = &settings.read(cx).prefs.external_tools;
    let mut out = list
        .iter()
        .filter(|t| available(t, files))
        .cloned()
        .collect::<Vec<_>>();
    out.sort_by_key(|t| match t.kind {
        Kind::Editor => 0,
        Kind::Action => 1,
        Kind::Preview => 2,
    });
    out
}

pub fn still_allowed(tool: &Tool, cx: &App) -> bool {
    tool.enabled
        && crate::shared_preferences::entity(cx)
            .read(cx)
            .prefs
            .external_tools
            .contains(tool)
}

pub fn verify(tool: &Tool) -> Result<tools::Template, &'static str> {
    let t = tool.check()?;
    if t.program
        .as_ref()
        .is_some_and(|p| !Path::new(&p.exe).is_file())
    {
        return Err("tool.missing");
    }
    Ok(t)
}

pub fn launch(tool: &Tool, files: &[LocatedFile], switch: bool) -> Result<(), &'static str> {
    if !available(tool, files) {
        return Err("tool.unavailable");
    }
    let template = tool.check()?;
    let mut paths = Vec::new();
    for file in files {
        let entry = fm_platform_windows::inspect(&file.path).map_err(|_| "tool.unavailable")?;
        if entry.is_dir || entry.file.id != file.id {
            return Err("tool.changed");
        }
        paths.push(local(&file.path).ok_or("tool.unavailable")?);
    }
    if let Some(pipe) = template.pipe {
        let message = if switch { &tool.switch } else { &pipe.message };
        if message.is_empty() {
            return Err("tool.bad_pipe");
        }
        let line = message.replace("{file}", paths[0].to_str().ok_or("tool.unavailable")?);
        match fm_platform_windows::preview_pipe::send(&pipe.name, &line) {
            Ok(()) => return Ok(()),
            Err(e)
                if !switch
                    && e.kind() == std::io::ErrorKind::NotFound
                    && template.program.is_some() => {}
            Err(_) => return Err("tool.pipe_failed"),
        }
    }
    if switch {
        return Err("tool.bad_pipe");
    }
    let program = template.program.ok_or("tool.bad_command")?;
    // If its parent also disappeared, CreateProcess can report an invalid
    // working directory. Keep this distinct from permission/launch errors.
    if !Path::new(&program.exe).is_file() {
        return Err("tool.missing");
    }
    let args = program.expand(&paths)?;
    let mut child = std::process::Command::new(&program.exe);
    if let Some(dir) = Path::new(&program.exe).parent() {
        child.current_dir(dir);
    }
    child
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "tool.missing",
            _ => "tool.failed",
        })
}

#[derive(Default)]
pub struct Session {
    generation: u64,
    following: Option<(Tool, LocatedFile, u64)>,
    timer: Option<Task<()>>,
}

impl Browser {
    pub(crate) fn single_tool_file(&self) -> Option<LocatedFile> {
        if self.is_picker() || !self.directory_projection_current() {
            return None;
        }
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        let (id, entry) = view.primary.as_ref()?;
        (view.selected == 1
            && !entry.is_dir
            && tab
                .primary
                .as_ref()
                .is_some_and(|(row, f)| row == id && f == &entry.file))
        .then(|| entry.file.clone())
    }
    pub(crate) fn run_tool(&mut self, tool: Tool, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        if self.is_picker() || !still_allowed(&tool, cx) || !available(&tool, &files) {
            return;
        }
        if tool.kind == Kind::Preview
            && files.len() == 1
            && self.tabs[self.active]
                .primary
                .as_ref()
                .is_some_and(|(_, f)| f == &files[0])
        {
            self.external_preview(tool, files[0].clone(), cx);
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async move { launch(&tool, &files, false) });
        cx.spawn(async move |weak, cx| {
            if let Err(key) = task.await {
                let _ = weak.update(cx, |s, cx| s.operation_error(tr(key).into(), cx));
            }
        })
        .detach();
    }

    pub(crate) fn external_preview(
        &mut self,
        tool: Tool,
        file: LocatedFile,
        cx: &mut Context<Self>,
    ) {
        let session = self.tabs[self.active].session.id;
        let state = &mut self.external_session;
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.timer = None;
        let closing = state
            .following
            .take()
            .is_some_and(|(t, f, s)| t == tool && s == session && f == file);
        if !closing && !tool.switch.is_empty() {
            state.following = Some((tool.clone(), file.clone(), session))
        }
        let target = file.clone();
        let task = cx
            .background_executor()
            .spawn(async move { launch(&tool, &[target], false) });
        cx.spawn(async move |weak, cx| {
            if let Err(key) = task.await {
                let _ = weak.update(cx, |s, cx| {
                    if s.external_session.generation != generation {
                        return;
                    }
                    s.external_session.following = None;
                    s.external_session.timer = None;
                    let tab = &s.tabs[s.active];
                    if tab.session.id == session
                        && tab
                            .primary
                            .as_ref()
                            .is_some_and(|(_, current)| current == &file)
                    {
                        s.operation_notice(format!("{} {}", tr(key), tr("tool.fallback")), cx);
                        s.show_preview_card(file, false, true, cx);
                    }
                });
            }
        })
        .detach()
    }

    pub(crate) fn follow_tool(&mut self, file: Option<&LocatedFile>, cx: &mut Context<Self>) {
        let state = &mut self.external_session;
        let Some((tool, previous, id)) = state.following.as_mut() else {
            return;
        };
        if self.tabs[self.active].session.id != *id || !still_allowed(tool, cx) {
            state.following = None;
            state.timer = None;
            return;
        }
        let Some(file) = file.filter(|f| available(tool, std::slice::from_ref(f))) else {
            state.timer = None;
            return;
        };
        if previous == file {
            return;
        }
        *previous = file.clone();
        let tool = tool.clone();
        let file = file.clone();
        state.timer = Some(cx.spawn(async move |weak, cx| {
            gpui::Timer::after(Duration::from_millis(120)).await;
            let valid = weak
                .update(cx, |s, cx| {
                    let tab = &s.tabs[s.active];
                    still_allowed(&tool, cx)
                        && tab.primary.as_ref().is_some_and(|(_, f)| f == &file)
                        && tab.view.as_ref().is_some_and(|v| v.selected == 1)
                        && crate::workspace_host::selected_file::is_active(s)
                })
                .unwrap_or(false);
            if valid {
                let _ = cx
                    .background_executor()
                    .spawn(async move { launch(&tool, &[file], true) })
                    .await;
            }
        }));
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use std::{fs, io::Read, os::windows::io::FromRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateNamedPipeW(
            name: *const u16,
            access: u32,
            mode: u32,
            instances: u32,
            output: u32,
            input: u32,
            timeout: u32,
            attributes: *const std::ffi::c_void,
        ) -> *mut std::ffi::c_void;
    }

    fn fixture() -> (tempfile::TempDir, LocatedFile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("图 纸 & {dir}%.png");
        fs::write(&path, b"test").unwrap();
        (dir, fm_platform_windows::locate(&path).unwrap())
    }

    #[test]
    fn real_pipe_gets_one_utf8_message_and_switch_never_launches_a_program() {
        let (_dir, file) = fixture();
        let name = format!("FilesMate.preview.test.{}", std::process::id());
        let tool = Tool {
            kind: Kind::Preview,
            enabled: true,
            command: format!(
                r#"pipe:\\.\pipe\{name} Toggle|{{file}} || "C:\Missing\not-a-real-app.exe" {{file}}"#
            ),
            switch: "Switch|{file}".into(),
            ..Default::default()
        };
        let files = std::slice::from_ref(&file);
        assert_eq!(launch(&tool, files, true), Err("tool.pipe_failed"));
        assert_eq!(launch(&tool, files, false), Err("tool.missing"));
        for (switch, event) in [(false, "Toggle"), (true, "Switch")] {
            let wide: Vec<u16> = format!(r"\\.\pipe\{name}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let handle = unsafe {
                CreateNamedPipeW(wide.as_ptr(), 1, 0, 1, 4096, 4096, 0, std::ptr::null())
            };
            assert_ne!(handle as isize, -1);
            let mut server = unsafe { fs::File::from_raw_handle(handle) };
            launch(&tool, files, switch).unwrap();
            let mut buf = [0u8; 4096];
            let n = server.read(&mut buf).unwrap();
            assert_eq!(
                std::str::from_utf8(&buf[..n]).unwrap(),
                format!("{event}|{}\r\n", local(&file.path).unwrap().display())
            );
        }
    }

    #[test]
    fn replacement_is_rejected_before_handoff() {
        let (dir, file) = fixture();
        let tool = tools::preset(r"C:\Missing\no-such-program.exe").remove(0);
        fs::rename(&file.path, dir.path().join("old.png")).unwrap();
        fs::write(&file.path, b"other").unwrap();
        assert_eq!(launch(&tool, &[file], false), Err("tool.changed"));
    }

    #[test]
    fn single_file_tools_do_not_run_on_mixed_or_multi_selection() {
        let (dir, a) = fixture();
        let path = dir.path().join("b.txt");
        fs::write(&path, b"text").unwrap();
        let b = fm_platform_windows::locate(&path).unwrap();
        let tools = tools::preset(r"C:\CitePix.exe");
        assert!(available(&tools[0], std::slice::from_ref(&a)));
        assert!(!available(&tools[0], std::slice::from_ref(&b)));
        assert!(!available(&tools[2], &[a.clone(), b.clone()]));
        let mut batch = Tool {
            command: r"C:\app.exe {files}".into(),
            enabled: true,
            ..Default::default()
        };
        assert!(available(&batch, &[a.clone(), b.clone()]));
        batch.extensions = "png".into();
        assert!(!available(&batch, &[a, b]));
    }
    #[test]
    fn discovery_produces_valid_distinct_commands() {
        let found = discover();
        assert!(found.iter().all(|t| verify(t).is_ok()));
        let unique = found
            .iter()
            .map(|t| &t.command)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), found.len());
        for item in found {
            println!("detected: {}", item.label())
        }
    }
}
