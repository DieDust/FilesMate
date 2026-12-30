mod ui_text;
pub use ui_text::UiText;
/// Product builds never read diagnostic environment switches.
#[inline]
pub fn diagnostic_env(_name: &str) -> Option<std::ffi::OsString> {
    #[cfg(any(test, feature = "internal-diagnostics"))]
    { std::env::var_os(_name) }
    #[cfg(not(any(test, feature = "internal-diagnostics")))]
    { None }
}

pub mod directory_timing;
pub mod pipeline_timing;
pub mod item_interaction;
pub mod app_compatibility;
pub mod skin;
mod search_snapshot;
pub use search_snapshot::*;
use serde::{Deserialize, Serialize};
mod directory;
mod view_memory;
pub use view_memory::*;
mod operations;
pub mod platform_path;
mod read_interlock;
mod system_commands;
mod execution_scope;
pub use execution_scope::ExecutionScope;
pub mod context_menu;
pub mod operation_preferences;
pub mod operation_progress;
pub use operation_progress::*;
pub use directory::*;
pub use operations::*;
pub use read_interlock::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
pub use system_commands::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct FileId {
    pub volume: u64,
    pub object: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocatedFile {
    pub id: FileId,
    #[serde(with = "platform_path")]
    pub path: PathBuf,
}
/// Joint provenance of fields and the captured identity. DirectorySnapshot IDs
/// come from the filesystem, but are not permission to operate on the current path.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum EntryVerification {
    #[default]
    HandleVerified,
    DirectorySnapshot,
    Failed(String),
}
impl EntryVerification {
    pub fn verified(&self) -> bool { matches!(self, Self::HandleVerified) }
    pub fn pending(&self) -> bool { matches!(self, Self::DirectorySnapshot) }
    pub fn notice(&self) -> Option<&str> {
        match self {
            Self::HandleVerified => None,
            Self::DirectorySnapshot => Some("目录记录 · 信息待核实"),
            Self::Failed(reason) => Some(reason),
        }
    }
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntryDetails {
    pub verification: EntryVerification,
    pub created_ms: Option<u64>,
    pub accessed_ms: Option<u64>,
    pub attributes: Option<u32>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub details: EntryDetails,
    pub file: LocatedFile,
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified_ms: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Lane {
    Directory,
    Query,
    Preview,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Ticket {
    pub session: u64,
    pub lane: Lane,
    pub generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoadState {
    Unknown,
    Loading,
    Complete,
    Empty,
    Partial(String),
    Failed(String),
    Cancelled,
}
#[derive(Clone, Default)]
pub struct Cancel(Arc<CancelState>);
#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    parent: Option<Cancel>,
}
impl Cancel {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
            || self.0.parent.as_ref().is_some_and(Cancel::is_cancelled)
    }
    /// Worker cancellation never cancels the UI session that owns the worker.
    pub fn child(&self) -> Self {
        Self(Arc::new(CancelState {
            cancelled: AtomicBool::new(false),
            parent: Some(self.clone()),
        }))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum OperationKind {
    Copy,
    Move,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CommandOrigin {
    Toolbar,
    Menu,
    Keyboard,
    List,
    Search,
    Sidebar,
    Tab,
    ExternalDrop,
    Accessibility,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OperationIntent {
    pub id: u64,
    pub origin: CommandOrigin,
    pub kind: OperationKind,
    pub sources: Vec<LocatedFile>,
    pub target: LocatedFile,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum OperationResult {
    Complete {
        #[serde(with = "platform_path")]
        destination: PathBuf,
        source_removed: bool,
    },
    Cancelled,
    Failed {
        message: String,
        #[serde(with = "platform_path::optional")]
        published: Option<PathBuf>,
        source_retained: bool,
    },
    OutcomeUnknown {
        message: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OperationProgress {
    pub operation: u64,
    pub completed_bytes: u64,
    pub total_bytes: u64,
    pub phase: String,
    /// Additive telemetry; legacy payloads without this field remain readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<OperationProgressDetail>,
}
#[derive(Clone, Debug)]
pub enum DragPayload {
    Files(Vec<LocatedFile>),
    ReorderTab(u64),
    ReorderPin(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Skin {
    Light,
    Dark,
    Forest,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThemeSnapshot {
    pub schema: u16,
    pub revision: u64,
    pub skin: Skin,
    pub canvas: u32,
    pub panel: u32,
    pub raised: u32,
    #[serde(default)]
    pub sidebar: u32,
    pub text: u32,
    pub muted: u32,
    pub border: u32,
    pub accent: u32,
    pub selected: u32,
    #[serde(default)]
    pub disabled: u32,
    #[serde(default)]
    pub hover: u32,
    #[serde(default)]
    pub focus: u32,
    #[serde(default)]
    pub search_hit: u32,
    #[serde(default)]
    pub search_hit_text: u32,
    #[serde(default)]
    pub on_accent: u32,
    #[serde(default)]
    pub custom_colors: bool,
    /// Resolved preset identity. Never infer Explorer controls from palette colors.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explorer: bool,
    pub danger: u32,
    pub folder: u32,
    pub font: String,
    pub fallbacks: Vec<String>,
    pub font_size: f32,
    pub details_font_size: f32,
    pub font_weight: u16,
    pub row_height: f32,
    pub gap: f32,
    pub radius: f32,
    pub background_alpha: f32,
    pub animation_ms: u16,
    pub reduce_motion: bool,
}
impl ThemeSnapshot {
    pub fn new(skin: Skin, revision: u64) -> Self {
        let (canvas, panel, raised, text, muted, border, accent, selected, danger, folder) =
            match skin {
                Skin::Light => (
                    0xf5f6f8, 0xffffff, 0xffffff, 0x172033, 0x687386, 0xdce2e8, 0x159a74, 0xe1f2ec,
                    0xb52236, 0x956600,
                ),
                Skin::Dark => (
                    0x242424, 0x2d2d2d, 0x323232, 0xe8e8e8, 0xacacac, 0x484848, 0x96abc7, 0x414852,
                    0xff8d9c, 0xe4bd6d,
                ),
                Skin::Forest => (
                    0x192820, 0x22382c, 0x314b3a, 0xe7f0e8, 0xacc4b4, 0x4b6855, 0x98d3ad, 0x365e45,
                    0xffa0a7, 0xdfcd8c,
                ),
            };
        Self {
            schema: 3,
            revision,
            skin,
            canvas,
            panel,
            raised,
            sidebar: if skin == Skin::Light { 0xf7f8fa } else { canvas },
            text,
            muted,
            border,
            accent,
            selected,
            disabled: if skin == Skin::Light { 0x9ba4b3 } else { skin::blend(muted, panel, 0.58) },
            hover: if skin == Skin::Light { 0xf0f5f3 } else { skin::blend(text, panel, 0.06) },
            focus: accent,
            search_hit: if skin == Skin::Light { 0xcdeedf } else { selected },
            search_hit_text: text,
            on_accent: if skin == Skin::Light { 0xffffff } else { canvas },
            custom_colors: false,
            explorer: false,
            danger,
            folder,
            font: "Segoe UI".into(),
            fallbacks: vec!["Microsoft YaHei UI".into(), "Segoe UI Emoji".into()],
            font_size: 13.,
            details_font_size: 12.,
            font_weight: 400,
            row_height: 28.,
            gap: 8.,
            radius: 10.,
            background_alpha: 1.,
            animation_ms: 120,
            reduce_motion: false,
        }
    }
}

pub const PROTOCOL_MAJOR: u16 = 1;
pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_PAGE: usize = 200;
pub const RESPONSE_QUEUE: usize = 16;
#[derive(Debug, Serialize, Deserialize)]
pub struct Hello {
    pub major: u16,
    pub minor: u16,
    pub max_frame: usize,
    pub capabilities: Vec<String>,
}
impl Hello {
    pub fn negotiate(&self, peer: &Self) -> Result<usize, &'static str> {
        if self.major != PROTOCOL_MAJOR || peer.major != self.major {
            return Err("protocol major mismatch");
        }
        let limit = self.max_frame.min(peer.max_frame).min(MAX_FRAME_BYTES);
        if limit == 0 {
            return Err("empty frame limit");
        }
        Ok(limit)
    }
}
pub fn decode_frame<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    negotiated: usize,
) -> Result<T, String> {
    if bytes.len() > negotiated.min(MAX_FRAME_BYTES) {
        return Err("frame exceeds negotiated limit".into());
    }
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

// UTF-8 storage, UTF-16 platform offsets. Never slice a surrogate or UTF-8 codepoint.
#[derive(Default, Clone, Debug)]
pub struct TextBuffer {
    pub text: String,
    pub selection: std::ops::Range<usize>,
    pub marked: Option<std::ops::Range<usize>>,
    pub anchor: usize,
    pub composition_original: Option<(String, std::ops::Range<usize>, usize)>,
}
impl TextBuffer {
    pub fn from_utf16(&self, offset: usize) -> usize {
        let mut units = 0;
        for (byte, ch) in self.text.char_indices() {
            if units + ch.len_utf16() > offset {
                return byte;
            }
            units += ch.len_utf16();
        }
        self.text.len()
    }
    pub fn to_utf16(&self, byte: usize) -> usize {
        self.text[..self.clamp(byte)].encode_utf16().count()
    }
    pub fn clamp(&self, byte: usize) -> usize {
        let mut b = byte.min(self.text.len());
        while !self.text.is_char_boundary(b) {
            b -= 1;
        }
        b
    }
    pub fn range_from_utf16(&self, r: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let a = self.from_utf16(r.start);
        let b = self.from_utf16(r.end);
        a.min(b)..a.max(b)
    }
    pub fn replace(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        marked: bool,
        selected: Option<std::ops::Range<usize>>,
    ) {
        if marked && text.is_empty() {
            self.cancel_composition();
            return;
        }
        let r = range
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone());
        if marked && self.marked.is_none() {
            self.composition_original = Some((
                self.text[r.clone()].to_owned(),
                self.selection.clone(),
                self.anchor,
            ));
        }
        if !marked {
            self.composition_original = None;
        }
        self.text.replace_range(r.clone(), text);
        self.marked = marked
            .then_some(r.start..r.start + text.len())
            .filter(|r| !r.is_empty());
        let inserted = TextBuffer {
            text: text.into(),
            ..Default::default()
        };
        self.selection = selected
            .map(|r| inserted.range_from_utf16(r))
            .map(|s| s.start + r.start..s.end + r.start)
            .unwrap_or(r.start + text.len()..r.start + text.len());
        self.anchor = self.selection.start;
    }
    pub fn cancel_composition(&mut self) -> bool {
        let Some(marked) = self.marked.take() else {
            return false;
        };
        let (original, selection, anchor) = self
            .composition_original
            .take()
            .unwrap_or_else(|| (String::new(), marked.start..marked.start, marked.start));
        self.text.replace_range(marked, &original);
        self.selection = selection;
        self.anchor = anchor;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_and_frame_limit_reject_before_decode() {
        let a = Hello {
            major: 1,
            minor: 0,
            max_frame: 8,
            capabilities: vec![],
        };
        let mut b = Hello {
            major: 2,
            minor: 0,
            max_frame: 9,
            capabilities: vec![],
        };
        assert!(a.negotiate(&b).is_err());
        b.major = 1;
        assert_eq!(a.negotiate(&b).unwrap(), 8);
        assert!(
            decode_frame::<Hello>(&[0; 9], 8)
                .unwrap_err()
                .contains("limit")
        );
    }
    #[test]
    fn composition_offsets_are_relative_to_inserted_text() {
        let mut b = TextBuffer {
            text: "路径abc".into(),
            selection: 6..9,
            ..Default::default()
        };
        b.replace(None, "中😀文", true, Some(1..3));
        assert_eq!(b.text, "路径中😀文");
        assert_eq!(b.selection, 9..13);
        assert_eq!(b.marked, Some(6..16));
        b.replace(None, "完成", false, None);
        assert_eq!(b.text, "路径完成");
        assert!(b.marked.is_none());
    }
    #[test]
    fn invalid_surrogate_offset_never_panics() {
        let b = TextBuffer {
            text: "😀A".into(),
            ..Default::default()
        };
        assert_eq!(b.from_utf16(1), 0);
        assert_eq!(b.from_utf16(2), 4);
        assert_eq!(b.from_utf16(90), 5);
    }
    #[test]
    fn ime_cancel_restores_original_selection_and_never_clears_another_input() {
        let mut b = TextBuffer {
            text: "前缀😀后缀".into(),
            selection: 6..10,
            anchor: 6,
            ..Default::default()
        };
        b.replace(None, "zhong", true, None);
        b.replace(None, "zhongwen", true, None);
        assert!(b.cancel_composition());
        assert_eq!(b.text, "前缀😀后缀");
        assert_eq!(b.selection, 6..10);
        assert_eq!(b.anchor, 6);
        b.replace(None, "zhong", true, None);
        b.replace(None, "中文", false, None);
        assert_eq!(b.text, "前缀中文后缀");
        assert!(!b.cancel_composition());
        let mut path = TextBuffer {
            text: "E:\\samples".into(),
            selection: 0..10,
            ..Default::default()
        };
        path.replace(None, "", true, None);
        assert_eq!(path.text, "E:\\samples");
    }
}

// Shared read-only media commands and snapshots. File mutation is a separate capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaPhase {
    Opening,
    Paused,
    Playing,
    Ended,
    Failed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VideoEncoding {
    pub codec: String,
    pub frame_rate: Option<(u32, u32)>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MediaStatus {
    pub phase: MediaPhase,
    pub command_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<VideoEncoding>,
    pub can_seek: bool,
    pub volume: f64,
    pub muted: bool,
    pub error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MediaCommand {
    Play,
    Pause,
    Seek(u64),
    Volume(f64),
    Mute(bool),
    Stop,
}
impl MediaCommand {
    pub fn valid(&self) -> bool {
        match self {
            Self::Volume(v) => v.is_finite() && (0.0..=1.0).contains(v),
            Self::Seek(p) => *p <= i64::MAX as u64 / 10_000,
            _ => true,
        }
    }
}
