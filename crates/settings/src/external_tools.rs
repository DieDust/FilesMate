//! File-specific actions. Templates are parsed before inserting any user filenames.
//! No shell, environment expansion, registry associations, or executable search via PATH.
use crate::localization::tr;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const MAX_TOOLS: usize = 48;
pub const IMAGES: &str = "png jpg jpeg webp bmp gif tif tiff avif heic";
pub const MEDIA: &str = "mp4 mkv avi mov m4v webm wmv flv ts mpg mpeg mp3 flac wav m4a aac ogg";
pub const TEXT: &str = "txt md log csv json xml yaml yml ini toml rs py js css html cpp h";
pub const CAD: &str = "sldprt sldasm slddrw dwg dxf step stp";
pub const PDF: &str = "pdf";

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Action,
    Editor,
    Preview,
}
impl Kind {
    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Action => "tool.action",
            Self::Editor => "tool.editor",
            Self::Preview => "tool.preview",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub name: String,
    pub command: String,
    pub extensions: String,
    pub kind: Kind,
    pub enabled: bool,
    pub switch: String,
    pub shortcut: u8,
}

pub const CITE: [&str; 4] = ["edit-image", "ocr", "selection-translate", "selection-pin"];
pub const QUICK_PIPE: &str =
    r"pipe:\\.\pipe\QuickLook.App.Pipe.{sid} QuickLook.App.PipeMessages.Toggle|{file}|";
pub const QUICK_SWITCH: &str = "QuickLook.App.PipeMessages.Switch|{file}|";

pub fn preset(path: &str) -> Vec<Tool> {
    let file = basename(path).to_ascii_lowercase();
    let make = |kind, extensions: &str, command: String| Tool {
        kind,
        extensions: extensions.into(),
        command,
        enabled: true,
        ..Tool::default()
    };
    if file == "citepix.exe" {
        return CITE
            .iter()
            .enumerate()
            .map(|(i, action)| {
                let args = if i < 2 { " --file {file}" } else { "" };
                make(
                    if i == 0 { Kind::Editor } else { Kind::Action },
                    if i < 2 { IMAGES } else { "" },
                    format!("\"{path}\" --action {action}{args}"),
                )
            })
            .collect();
    }
    let (kind, ext) = match file.as_str() {
        "quicklook.exe" => {
            return vec![Tool {
                switch: QUICK_SWITCH.into(),
                ..make(
                    Kind::Preview,
                    "",
                    format!("{QUICK_PIPE} || \"{path}\" {{file}}"),
                )
            }];
        }
        "vlc.exe" | "potplayermini64.exe" | "potplayermini.exe" | "mpv.exe" => {
            (Kind::Preview, MEDIA)
        }
        "sumatrapdf.exe" => (Kind::Preview, PDF),
        "edrawings.exe" | "emodelviewer.exe" => (Kind::Preview, CAD),
        "mspaint.exe" | "photoshop.exe" | "paintdotnet.exe" => (Kind::Editor, IMAGES),
        "notepad++.exe" | "notepad--.exe" | "notepad.exe" | "code.exe" | "sublime_text.exe" => {
            (Kind::Editor, TEXT)
        }
        "sldworks.exe" => (Kind::Editor, "sldprt sldasm slddrw"),
        _ => (Kind::Action, ""),
    };
    vec![make(kind, ext, format!("\"{path}\" {{file}}"))]
}

fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or("")
}
pub fn local_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'\\' | b'/')
        && !path[2..].contains([':', '"', '\0', '\n', '\r'])
}
pub fn extensions(raw: &str) -> Result<String, &'static str> {
    let mut list = Vec::new();
    for token in raw
        .split(|c: char| c.is_whitespace() || ",;，；、".contains(c))
        .filter(|s| !s.is_empty())
    {
        if token == "*" || token == "*.*" {
            if raw.trim() == token {
                return Ok(String::new());
            }
            return Err("tool.bad_types");
        }
        let ext = token
            .strip_prefix("*.")
            .or_else(|| token.strip_prefix('.'))
            .unwrap_or(token)
            .to_lowercase();
        if ext.is_empty()
            || ext.len() > 48
            || !ext
                .chars()
                .all(|c| c.is_alphanumeric() || "_+-".contains(c))
            || list.len() >= 96
        {
            return Err("tool.bad_types");
        }
        if !list.contains(&ext) {
            list.push(ext)
        }
    }
    if list.is_empty() && !raw.trim().is_empty() {
        return Err("tool.bad_types");
    }
    Ok(list.join(" "))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub exe: String,
    pub args: Vec<String>,
    has_file: bool,
    batch: bool,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Pipe {
    pub name: String,
    pub message: String,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Template {
    pub pipe: Option<Pipe>,
    pub program: Option<Program>,
}
type Parsed<T> = Result<T, &'static str>;

fn arguments(text: &str) -> Parsed<Vec<String>> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut slashes = 0;
    for c in text.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '"' {
            current.extend(std::iter::repeat_n('\\', slashes / 2));
            if slashes % 2 == 1 {
                current.push('"')
            } else {
                quoted = !quoted
            }
            slashes = 0;
            started = true;
            continue;
        }
        current.extend(std::iter::repeat_n('\\', slashes));
        started |= slashes > 0;
        slashes = 0;
        if !quoted && c.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false
            }
        } else {
            current.push(c);
            started = true
        }
    }
    current.extend(std::iter::repeat_n('\\', slashes));
    if quoted {
        return Err("tool.bad_command");
    }
    if started || slashes > 0 {
        args.push(current)
    }
    Ok(args)
}

fn program(text: &str) -> Parsed<Program> {
    let (path, tail) = if let Some(quoted) = text.strip_prefix('"') {
        let (path, tail) = quoted.split_once('"').ok_or("tool.bad_command")?;
        if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
            return Err("tool.bad_command");
        }
        (path, tail)
    } else {
        let i = text
            .to_ascii_lowercase()
            .match_indices(".exe")
            .find(|(i, _)| {
                text[*i + 4..].is_empty() || text[*i + 4..].starts_with(char::is_whitespace)
            })
            .ok_or("tool.bad_command")?
            .0
            + 4;
        text.split_at(i)
    };
    if !local_path(path)
        || !path.to_ascii_lowercase().ends_with(".exe")
        || path.contains(['{', '}', '|'])
    {
        return Err("tool.bad_command");
    }
    let args = arguments(tail)?;
    let mut has_file = false;
    let mut single = false;
    let mut batch = false;
    for a in &args {
        if a == "{files}" || a == "{sources}" {
            batch = true;
            continue;
        }
        substitute(a, |key| {
            single = true;
            has_file |= key == "file";
            Some("")
        })?;
    }
    if single && batch {
        return Err("tool.bad_token");
    }
    Ok(Program {
        exe: path.into(),
        args,
        has_file,
        batch,
    })
}

// A single pass: a literal placeholder in a selected filename is never expanded.
fn substitute<'a>(
    mut text: &str,
    mut value: impl FnMut(&str) -> Option<&'a str>,
) -> Parsed<String> {
    let mut out = String::new();
    while let Some(i) = text.find(['{', '}']) {
        out.push_str(&text[..i]);
        text = &text[i..];
        if text.starts_with("{{") || text.starts_with("}}") {
            out.push(text.as_bytes()[0] as char);
            text = &text[2..];
            continue;
        }
        if !text.starts_with('{') {
            return Err("tool.bad_token");
        }
        let (key, rest) = text[1..].split_once('}').ok_or("tool.bad_token")?;
        if !matches!(key, "file" | "dir" | "name" | "stem" | "ext") {
            return Err("tool.bad_token");
        }
        out.push_str(value(key).ok_or("tool.bad_token")?);
        text = rest;
    }
    out.push_str(text);
    Ok(out)
}
impl Program {
    pub fn expand(&self, paths: &[&Path]) -> Parsed<Vec<String>> {
        let path = paths.first().ok_or("tool.unavailable")?;
        let mut result = Vec::new();
        for arg in &self.args {
            if matches!(arg.as_str(), "{files}" | "{sources}") {
                for p in paths {
                    result.push(p.to_str().ok_or("tool.unavailable")?.into());
                }
            } else {
                result.push(substitute(arg, |key| match key {
                    "file" => path.to_str(),
                    "dir" => path.parent()?.to_str(),
                    "name" => path.file_name()?.to_str(),
                    "stem" => path.file_stem()?.to_str(),
                    "ext" => Some(path.extension().and_then(|s| s.to_str()).unwrap_or("")),
                    _ => None,
                })?);
            }
        }
        if result
            .iter()
            .map(|s| s.encode_utf16().count() + 3)
            .sum::<usize>()
            + self.exe.encode_utf16().count()
            > 32760
        {
            return Err("tool.too_long");
        }
        Ok(result)
    }
}

pub fn parse(command: &str) -> Parsed<Template> {
    let text = command.trim();
    if text.len() > 8192 || text.contains(['\r', '\n', '\0']) {
        return Err("tool.bad_command");
    }
    let Some(pipe) = text.strip_prefix(r"pipe:\\.\pipe\") else {
        return Ok(Template {
            pipe: None,
            program: Some(program(text)?),
        });
    };
    let (head, tail) = pipe
        .split_once(" || ")
        .map_or((pipe, None), |(h, t)| (h, Some(t.trim())));
    let (name, message) = head.split_once(' ').ok_or("tool.bad_pipe")?;
    if name.is_empty()
        || name.len() > 160
        || !name
            .replace("{sid}", "")
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        || !valid_message(message)
    {
        return Err("tool.bad_pipe");
    }
    Ok(Template {
        pipe: Some(Pipe {
            name: name.into(),
            message: message.into(),
        }),
        program: tail.map(program).transpose()?,
    })
}
fn valid_message(text: &str) -> bool {
    text.len() <= 2048
        && !text.contains(['\0', '\r', '\n'])
        && text.contains("{file}")
        && !text.replace("{file}", "").contains(['{', '}'])
}

impl Tool {
    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let Ok(t) = parse(&self.command) else {
            return tr("tool.action").into();
        };
        let Some(prog) = t.program else {
            return t.pipe.unwrap().name;
        };
        let file = basename(&prog.exe);
        if file.eq_ignore_ascii_case("CitePix.exe")
            && prog.args.first().is_some_and(|a| a == "--action")
        {
            let key = match prog.args.get(1).map(String::as_str) {
                Some("edit-image") => "tool.cite_edit",
                Some("ocr") => "tool.cite_ocr",
                Some("selection-translate") => "tool.cite_translate",
                Some("selection-pin") => "tool.cite_pin",
                _ => return "CitePix".into(),
            };
            return format!("CitePix · {}", tr(key));
        }
        match file.to_ascii_lowercase().as_str() {
            "potplayermini64.exe" | "potplayermini.exe" => "PotPlayer".into(),
            "code.exe" => "Visual Studio Code".into(),
            "mspaint.exe" => tr("tool.paint").into(),
            "notepad.exe" => tr("tool.notepad").into(),
            "vlc.exe" => "VLC".into(),
            _ => file[..file.len() - 4].to_owned(),
        }
    }
    pub fn multiple(&self) -> bool {
        (self.command.contains("{files}") || self.command.contains("{sources}"))
            && parse(&self.command)
                .ok()
                .and_then(|t| t.program)
                .is_some_and(|p| p.batch)
    }
    pub fn matches(&self, path: &Path) -> bool {
        self.enabled
            && (self.extensions.is_empty()
                || path
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|ext| {
                        self.extensions.split_whitespace().any(|v| {
                            v.eq_ignore_ascii_case(ext)
                                || (!ext.is_ascii() && v == ext.to_lowercase())
                        })
                    }))
    }
    pub fn check(&self) -> Parsed<Template> {
        if self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
            || self.shortcut > 9
        {
            return Err("tool.bad_name");
        }
        if extensions(&self.extensions)? != self.extensions {
            return Err("tool.bad_types");
        }
        let t = parse(&self.command)?;
        if (t.pipe.is_some() && self.kind != Kind::Preview)
            || (!self.switch.is_empty() && (t.pipe.is_none() || !valid_message(&self.switch)))
        {
            return Err("tool.bad_pipe");
        }
        if self.kind != Kind::Action && t.program.as_ref().is_some_and(|p| !p.has_file) {
            return Err("tool.need_file");
        }
        Ok(t)
    }
}

pub fn validate(items: &[Tool]) -> Parsed<()> {
    if items.len() > MAX_TOOLS {
        return Err("tool.limit");
    }
    for (i, t) in items.iter().enumerate() {
        t.check()?;
        if t.enabled
            && items[..i].iter().any(|a| {
                a.enabled
                    && (a.command == t.command && a.extensions == t.extensions && a.kind == t.kind
                        || (a.shortcut > 0 && a.shortcut == t.shortcut))
            })
        {
            return Err("tool.duplicate");
        }
    }
    Ok(())
}

pub fn preferred<'a>(items: &'a [Tool], path: &Path, kind: Kind) -> Option<&'a Tool> {
    items
        .iter()
        .filter(|t| t.kind == kind && t.matches(path))
        .max_by_key(|t| (!t.extensions.is_empty()) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_cite_commands_keep_target_and_selection_separate() {
        let items = preset(r"C:\Program Files\CitePix\CitePix.exe");
        assert_eq!(items.len(), 4);
        for (i, t) in items.iter().enumerate() {
            let p = t.check().unwrap().program.unwrap();
            let path = Path::new(r"C:\我的 图\test & {dir} %.png");
            let argv = p.expand(&[path]).unwrap();
            assert_eq!(argv[1], CITE[i]);
            if i < 2 {
                assert_eq!(argv[3], path.to_str().unwrap());
                assert!(!t.matches(Path::new("test.mp4")))
            } else {
                assert_eq!(argv.len(), 2)
            }
        }
    }
    #[test]
    fn quoted_paths_are_one_argument_without_shell_interpolation() {
        let p =
            parse(r#"C:\Program Files\Tool\view.exe --profile "A B" "" "{file}" --out={file}.bak"#)
                .unwrap()
                .program
                .unwrap();
        assert_eq!(p.exe, r"C:\Program Files\Tool\view.exe");
        let name = r"C:\a b\%TEMP% & ! ^ (1) {file}.jpg";
        assert_eq!(
            p.expand(&[Path::new(name)]).unwrap(),
            ["--profile", "A B", "", name, &format!("--out={name}.bak")]
        );
    }
    #[test]
    fn batch_preserves_argument_boundaries() {
        let p = parse(r#"C:\test.exe -a {files}"#).unwrap().program.unwrap();
        assert_eq!(
            p.expand(&[Path::new("a a.txt"), Path::new("b %.txt")])
                .unwrap(),
            ["-a", "a a.txt", "b %.txt"]
        );
        assert!(parse(r"C:\test.exe x={files}").is_err());
    }
    #[test]
    fn literal_braces_do_not_change_selection_or_preview_requirements() {
        let mut t = Tool {
            command: r"C:\viewer.exe {{files}}".into(),
            ..Tool::default()
        };
        assert!(!t.multiple());
        t.command = r"C:\viewer.exe {files} {{dir}}".into();
        assert!(t.multiple());
        t.command = r"C:\viewer.exe {files} {dir}".into();
        assert_eq!(t.check(), Err("tool.bad_token"));
        t.kind = Kind::Preview;
        t.command = r"C:\viewer.exe {{file}}".into();
        assert_eq!(t.check(), Err("tool.need_file"));
    }
    #[test]
    fn explicit_types_win_then_latest_rule() {
        let mut items = preset(r"C:\QuickLook.exe");
        items.extend(preset(r"C:\VLC.exe"));
        items.extend(preset(r"C:\PotPlayerMini64.exe"));
        let path = Path::new("one.MP4");
        assert_eq!(preferred(&items, path, Kind::Preview), Some(&items[2]));
        items[2].enabled = false;
        assert_eq!(preferred(&items, path, Kind::Preview), Some(&items[1]));
        assert_eq!(
            preferred(&items, Path::new("file.pdf"), Kind::Preview),
            Some(&items[0])
        );
        assert!(preferred(&items, path, Kind::Editor).is_none());
        assert_eq!(extensions("*.JPG;.jpg，png  WEBP").unwrap(), "jpg png webp");
        assert!(extensions("*,exe").is_err());
    }
    #[test]
    fn bad_templates_and_remote_pipes_are_rejected() {
        for text in [
            r"file.exe {file}",
            r"\\host\share\a.exe {file}",
            r"C:\test.cmd {file}",
            r"C:\app.exe {guess}",
            r#"C:\app.exe "{file}"x""#,
            r"pipe:\\host\pipe\remote Toggle|{file}",
            r"pipe:\\.\pipe\a\b Switch|{file}",
            "C:\\app.exe\nx",
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
        let q = preset(r"C:\QuickLook.exe").remove(0);
        assert!(q.check().unwrap().pipe.is_some());
        let mut no_file = q.clone();
        no_file.command = r"C:\x.exe".into();
        no_file.switch.clear();
        assert_eq!(no_file.check(), Err("tool.need_file"));
    }
    #[test]
    fn an_explicit_empty_list_is_equivalent_to_an_absent_one_only_in_preferences() {
        use serde_json::json;
        let empty = json!({"preferences":{}});
        assert!(
            crate::preserved_json_fields(&json!({"preferences":{"external_tools":[]}}), &empty)
                .is_ok()
        );
        for original in [
            json!({"preferences":{"external_tools":[{}]}}),
            json!({"preferences":{"unknown":[]}}),
            json!({"preferences":{"external_tools":null}}),
        ] {
            assert!(crate::preserved_json_fields(&original, &empty).is_err());
        }
    }
    #[test]
    fn old_profiles_and_command_round_trip() {
        let mut prefs: crate::Preferences = serde_json::from_str("{}").unwrap();
        assert!(prefs.external_tools.is_empty());
        assert!(
            serde_json::to_value(&prefs)
                .unwrap()
                .get("external_tools")
                .is_none()
        );
        prefs.external_tools = preset(r"C:\CitePix.exe");
        prefs.validate().unwrap();
        let back: crate::Preferences =
            serde_json::from_value(serde_json::to_value(&prefs).unwrap()).unwrap();
        assert_eq!(back.external_tools, prefs.external_tools);
        prefs.external_tools[0].shortcut = 1;
        prefs.external_tools[1].shortcut = 1;
        assert_eq!(validate(&prefs.external_tools), Err("tool.duplicate"));
    }
}
