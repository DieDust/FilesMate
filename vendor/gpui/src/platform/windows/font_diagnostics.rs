//! Opt-in, bounded font-identity observations. Never changes shaping or pixels.
//! The caller retains all COM access on the DirectWrite thread; the writer only
//! receives owned strings and integers. Failures discard diagnostics.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, mpsc::{self, SyncSender, TrySendError}, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use windows::{core::{HSTRING, BOOL}, Win32::{Graphics::DirectWrite::{
    IDWriteFontFace3, IDWriteLocalizedStrings, DWRITE_GLYPH_RUN_DESCRIPTION,
    DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME,
}}};

const ENV: &str = "FM_FONT63_DIAG_DIR";
const BASE: &str = "C:/FilesMate-QA/r41-visual04-validation";
const MAX_ROWS: usize = 128;
const MAX_EVENTS: usize = MAX_ROWS - 2; // Header and optional final summary.
const MAX_BYTES: usize = 128 * 1024;
const MAX_ROW_BYTES: usize = 4096;
const MAX_GLYPHS: usize = 64;
const MAX_GLYPH_PAIRS: usize = 512;
const MAX_LABEL_UTF16: usize = 64;
const MAX_NAME_UTF16: usize = 192;
const MAX_SECONDS: u64 = 180;
const QUEUE: usize = MAX_EVENTS; // Entire reserved capture fits without waiting.
static SESSION: OnceLock<Option<Session>> = OnceLock::new();

#[derive(Clone)]
struct Identity { family: String, postscript: String, weight: i32, style: i32 }
enum Event {
    Draw { seq: usize, label: &'static str, font_id: usize, glyphs: Vec<u16>, callback: Identity, selected: Identity },
    Raster { seq: usize, label: &'static str, font_id: usize, glyph: u16, actual: Identity },
}
#[derive(Default)]
struct Seen {
    reserved: usize,
    draws: HashSet<(&'static str, usize)>,
    rasters: HashSet<(usize, u16)>,
    allowed: HashMap<(usize, u16), &'static str>,
}
struct Session { tx: SyncSender<Event>, active: Arc<AtomicBool>, seen: Mutex<Seen> }

fn session() -> Option<&'static Session> {
    SESSION.get_or_init(|| {
        let directory = PathBuf::from(std::env::var_os(ENV)?);
        if directory.as_os_str().len() > 1024 { return None; }
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let active = Arc::new(AtomicBool::new(true));
        let writer_active = active.clone();
        std::thread::Builder::new().name("fm-font63-writer".into()).spawn(move || {
            write_events(directory, rx);
            writer_active.store(false, Ordering::Relaxed);
        }).ok()?;
        Some(Session { tx, active, seen: Mutex::new(Seen::default()) })
    }).as_ref().filter(|s| s.active.load(Ordering::Relaxed))
}

pub(super) fn enabled() -> bool { session().is_some() }

// Exact public labels only. Never use substring/prefix matching on filenames.
// Only the fixed ASCII label ID is emitted; input text/digits are not emitted.
fn public_label(text: &str) -> Option<&'static str> {
    Some(match text.trim() {
        "名称" => "name", "类型" => "type", "大小" => "size",
        "文件" => "file", "文件夹" => "folder", "共" => "count_prefix", "项" => "count_suffix",
        "信息" => "information", "预览" => "preview", "音频文件" => "audio_file",
        "图片尺寸" => "image_dimensions", "文件类型" => "file_type", "修改时间" => "modified",
        "位置" => "location", "目录" => "directory", "只读目录" => "read_only_catalog",
        "未解压" => "not_extracted", "未校验文件内容或" => "not_crc_checked",
        "未校验文件内容或 CRC" => "not_crc_checked",
        "只读目录 · 未解压 · 未校验文件内容或 CRC" => "archive_note",
        "循环" => "loop", "时长" => "duration", "音量" => "volume",
        "播放" => "play", "暂停" => "pause", "停止" => "stop", "静音" => "mute",
        other => {
            let digits = other.strip_prefix('共')?.strip_suffix('项')?.trim();
            if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
            "item_count"
        }
    })
}

fn localized_name(names: IDWriteLocalizedStrings) -> Option<String> {
    unsafe {
        let mut index = 0; let mut exists = BOOL(0);
        names.FindLocaleName(&HSTRING::from("en-us"), &mut index, &mut exists).ok()?;
        if !exists.as_bool() { index = 0; }
        let len = names.GetStringLength(index).ok()? as usize;
        if len > MAX_NAME_UTF16 { return None; }
        let mut buffer = vec![0; len + 1];
        names.GetString(index, &mut buffer).ok()?;
        String::from_utf16(&buffer[..len]).ok()
    }
}
fn identity(face: &IDWriteFontFace3) -> Option<Identity> {
    unsafe {
        let family = localized_name(face.GetFamilyNames().ok()?)?;
        let mut names = None; let mut exists = BOOL(0);
        face.GetInformationalStrings(DWRITE_INFORMATIONAL_STRING_POSTSCRIPT_NAME, &mut names, &mut exists).ok()?;
        if !exists.as_bool() { return None; }
        Some(Identity { family, postscript: localized_name(names?)?, weight: face.GetWeight().0, style: face.GetStyle().0 })
    }
}

/// Safety: `description.string` must be the valid DirectWrite callback string
/// for `description.stringLength` UTF-16 units during this call. It is never
/// retained or sent to another thread.
pub(super) unsafe fn draw(description: &DWRITE_GLYPH_RUN_DESCRIPTION, glyphs: &[u16],
    callback: &IDWriteFontFace3, selected: &IDWriteFontFace3, font_id: usize) {
    let Some(s) = session() else { return; };
    let len = description.stringLength as usize;
    if len == 0 || len > MAX_LABEL_UTF16 || description.string.is_null() || glyphs.is_empty() || glyphs.len() > MAX_GLYPHS { return; }
    let units = unsafe { std::slice::from_raw_parts(description.string.as_ptr(), len) };
    let Ok(text) = String::from_utf16(units) else { return; };
    let Some(label) = public_label(&text) else { return; };
    let seq = {
        let Ok(mut seen) = s.seen.try_lock() else { return; };
        if seen.reserved >= MAX_EVENTS || !seen.draws.insert((label, font_id)) { return; }
        seen.reserved += 1;
        for &glyph in glyphs {
            if seen.allowed.len() >= MAX_GLYPH_PAIRS { break; }
            seen.allowed.entry((font_id, glyph)).or_insert(label);
        }
        seen.reserved
    };
    // At most MAX_EVENTS reserved records can reach these metadata queries.
    // No diagnostic mutex is held during COM calls, and no disk I/O occurs here.
    let (Some(callback), Some(selected)) = (identity(callback), identity(selected)) else { return; };
    send(s, Event::Draw { seq, label, font_id, glyphs: glyphs.to_vec(), callback, selected });
}

pub(super) fn raster(font_id: usize, glyph: u32, actual: &IDWriteFontFace3) {
    let Some(s) = session() else { return; };
    let Ok(glyph) = u16::try_from(glyph) else { return; };
    let (seq, label) = {
        let Ok(mut seen) = s.seen.try_lock() else { return; };
        let Some(label) = seen.allowed.get(&(font_id, glyph)).copied() else { return; };
        if seen.reserved >= MAX_EVENTS || !seen.rasters.insert((font_id, glyph)) { return; }
        seen.reserved += 1;
        (seen.reserved, label)
    };
    let Some(actual) = identity(actual) else { return; };
    send(s, Event::Raster { seq, label, font_id, glyph, actual });
}
fn send(s: &Session, event: Event) {
    match s.tx.try_send(event) {
        Ok(()) | Err(TrySendError::Full(_)) => {}, // Full queue deliberately drops samples.
        Err(TrySendError::Disconnected(_)) => s.active.store(false, Ordering::Relaxed),
    }
}

fn ordinary_directory(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) { return None; }
    for ancestor in path.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).ok()?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 { return None; }
    }
    fs::canonicalize(path).ok()
}
fn output_file(directory: &Path) -> Option<File> {
    let base = ordinary_directory(Path::new(BASE))?;
    let directory = ordinary_directory(directory)?;
    if !directory.starts_with(&base) { return None; }
    // Existing ordinary directories only; never mkdir, append or overwrite.
    OpenOptions::new().write(true).create_new(true).custom_flags(0x0020_0000)
        .open(directory.join(format!("font63-glyphs-{}.jsonl", std::process::id()))).ok()
}

// Small std-only JSON encoder: only fixed keys, integers, and bounded font names.
fn quoted(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len() + 2); out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""), '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"), '\r' => out.push_str("\\r"), '\t' => out.push_str("\\t"),
            c if c <= '\u{1f}' => { let _ = write!(&mut out, "\\u{:04x}", c as u32); },
            c => out.push(c),
        }
    }
    out.push('"'); out
}
fn face_json(face: &Identity) -> String {
    format!("{{\"family\":{},\"postscript\":{},\"weight\":{},\"style\":{}}}",
        quoted(&face.family), quoted(&face.postscript), face.weight, face.style)
}
fn event_json(event: Event) -> String {
    match event {
        Event::Draw { seq, label, font_id, glyphs, callback, selected } => {
            let glyphs = glyphs.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
            format!("{{\"event\":\"draw\",\"seq\":{},\"label_id\":{},\"font_id\":{},\"glyph_ids\":[{}],\"callback_face\":{},\"selected_face\":{}}}",
                seq, quoted(label), font_id, glyphs, face_json(&callback), face_json(&selected))
        },
        Event::Raster { seq, label, font_id, glyph, actual } => {
            format!("{{\"event\":\"raster\",\"seq\":{},\"label_id\":{},\"font_id\":{},\"glyph_id\":{},\"actual_face\":{}}}",
                seq, quoted(label), font_id, glyph, face_json(&actual))
        },
    }
}
fn append(file: &mut File, rows: &mut usize, bytes: &mut usize, text: &str) -> bool {
    let size = text.len() + 1;
    if *rows >= MAX_ROWS || size > MAX_ROW_BYTES || (*bytes).saturating_add(size) > MAX_BYTES { return false; }
    if file.write_all(text.as_bytes()).and_then(|_| file.write_all(b"\n")).is_err() { return false; }
    *rows += 1; *bytes += size; true
}
fn write_events(directory: PathBuf, rx: mpsc::Receiver<Event>) {
    let Some(mut file) = output_file(&directory) else { return; };
    let (mut rows, mut bytes) = (0, 0);
    let header = format!("{{\"event\":\"header\",\"schema\":\"filesmate.gpui-font63.v1\",\"pid\":{},\"max_rows\":{},\"max_bytes\":{},\"lossy\":true}}", std::process::id(), MAX_ROWS, MAX_BYTES);
    if !append(&mut file, &mut rows, &mut bytes, &header) { return; }
    let start = Instant::now();
    while rows < MAX_ROWS - 1 && start.elapsed() < Duration::from_secs(MAX_SECONDS) {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(event) => if !append(&mut file, &mut rows, &mut bytes, &event_json(event)) { return; },
            Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = append(&mut file, &mut rows, &mut bytes, "{\"event\":\"writer_end\",\"complete_capture\":false}");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn whitelist_is_exact_and_does_not_output_count_values() {
        assert_eq!(public_label("名称"), Some("name"));
        assert_eq!(public_label("共 12 项"), Some("item_count"));
        for text in ["C:\\Users\\name\\名称.txt", "私人文件", "名称.txt", "共 abc 项", "共 项"] {
            assert!(public_label(text).is_none());
        }
    }
    #[test] fn json_string_controls_are_escaped() {
        assert_eq!(quoted("a\"b\\c\n\u{1}"), "\"a\\\"b\\\\c\\n\\u0001\"");
    }
}
