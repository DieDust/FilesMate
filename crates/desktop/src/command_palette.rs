//! Spotlight-style Command Palette (Ctrl+Shift+P) & Yazi/Zoxide-inspired Frecency Folder Jump (Ctrl+J).
//! Zero background polling; lightweight bounded frecency table (max 200 entries).
use crate::{Browser, archive_extract, file_dialog, file_hash, input, ui_catalog::Glyph, ui_style};
use fm_contracts::Cancel;
use gpui::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_FRECENCY_ENTRIES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaletteMode {
    Commands,
    FrecencyJump,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FrecencyEntry {
    path: PathBuf,
    visits: f64,
    last_ts: u64,
}

#[derive(Default)]
struct FrecencyStore {
    entries: Vec<FrecencyEntry>,
    loaded: bool,
    storage_path: Option<PathBuf>,
}

impl Global for FrecencyStore {}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn frecency_score(entry: &FrecencyEntry, now: u64) -> f64 {
    let age_hours = now.saturating_sub(entry.last_ts) as f64 / 3600.0;
    let decay = if age_hours < 1.0 {
        4.0
    } else if age_hours < 24.0 {
        2.0
    } else if age_hours < 24.0 * 7.0 {
        1.0
    } else {
        0.5
    };
    entry.visits * decay
}

fn store_path_from_prefs(_cx: &App) -> Option<PathBuf> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(local).join("FilesMate");
        let _ = std::fs::create_dir_all(&dir);
        return Some(dir.join("frecency-folders.json"));
    }
    None
}

fn ensure_loaded(cx: &mut App) {
    if !cx.has_global::<FrecencyStore>() {
        cx.set_global(FrecencyStore::default());
    }
    if cx.global::<FrecencyStore>().loaded {
        return;
    }
    let path = store_path_from_prefs(cx);
    let loaded_entries = path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<FrecencyEntry>>(&bytes).ok())
        .unwrap_or_default();
    let store = cx.global_mut::<FrecencyStore>();
    store.storage_path = path;
    store.entries = loaded_entries;
    store.loaded = true;
}

/// Record a directory visit to power Yazi/Zoxide-style Frecency Folder Jump (Ctrl+J).
pub(crate) fn record_directory_visit(dir: &Path, cx: &mut App) {
    if dir.as_os_str().is_empty() || !dir.is_dir() {
        return;
    }
    ensure_loaded(cx);
    let now = now_secs();
    let key = dir.to_string_lossy().to_ascii_lowercase();
    let store = cx.global_mut::<FrecencyStore>();
    if let Some(existing) = store
        .entries
        .iter_mut()
        .find(|e| e.path.to_string_lossy().to_ascii_lowercase() == key)
    {
        existing.visits = (existing.visits + 1.0).min(10_000.0);
        existing.last_ts = now;
    } else {
        store.entries.push(FrecencyEntry {
            path: dir.to_path_buf(),
            visits: 1.0,
            last_ts: now,
        });
    }
    if store.entries.len() > MAX_FRECENCY_ENTRIES {
        store.entries.sort_by(|a, b| {
            frecency_score(b, now)
                .partial_cmp(&frecency_score(a, now))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        store.entries.truncate(MAX_FRECENCY_ENTRIES);
    }
}

/// Persist frecency history cleanly on exit (small bounded JSON, < 16 KiB).
pub(crate) fn flush_frecency(cx: &App) {
    let Some(store) = cx.try_global::<FrecencyStore>() else {
        return;
    };
    let Some(path) = &store.storage_path else {
        return;
    };
    if store.entries.is_empty() {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(&store.entries) {
        let _ = std::fs::write(path, bytes);
    }
}

/// Fuzzy match score: exact substring match scores highest, followed by subsequence matching.
pub(crate) fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(1);
    }
    let hay = text.to_ascii_lowercase();
    if let Some(pos) = hay.find(&q) {
        let prefix_bonus = if pos == 0 { 120 } else { 0 };
        return Some(200 + prefix_bonus - (pos as i32).min(100));
    }
    let mut h_chars = hay.chars().enumerate();
    let mut score = 50i32;
    let mut prev: Option<usize> = None;
    for qc in q.chars() {
        if qc.is_whitespace() {
            continue;
        }
        let mut found = None;
        for (idx, hc) in h_chars.by_ref() {
            if hc == qc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        if let Some(p) = prev {
            if idx == p + 1 {
                score += 12;
            }
        }
        prev = Some(idx);
    }
    Some(score)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyVariant {
    FullPath,
    FileName,
    FileStem,
    ParentDir,
    ForwardSlash,
    QuotedPath,
}

pub(crate) fn format_copy_variant(path: &Path, variant: CopyVariant) -> String {
    match variant {
        CopyVariant::FullPath => path.display().to_string(),
        CopyVariant::FileName => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        CopyVariant::FileStem => path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        CopyVariant::ParentDir => path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(path)
            .display()
            .to_string(),
        CopyVariant::ForwardSlash => path.display().to_string().replace('\\', "/"),
        CopyVariant::QuotedPath => format!("\"{}\"", path.display()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommandId {
    HashSelected,
    ExtractZipSubfolder,
    ExtractZipCurrent,
    CopyFullPath,
    CopyFileName,
    CopyFileStem,
    CopyParentDir,
    CopyForwardSlash,
    CopyQuotedPath,
    OpenTerminalHere,
    JumpWithFileDialog,
    SwitchToFrecencyJump,
    ToggleHiddenFiles,
    TogglePreviewPane,
    ToggleSplitPane,
    NewFolder,
    NewTab,
    RefreshDir,
    OpenQuickSearch,
    ToggleSkinTheme,
    OpenSettings,
    OpenDialogCompanionSettings,
}

struct PaletteCommand {
    id: CommandId,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static str,
    shortcut: &'static str,
    glyph: Glyph,
}

struct JumpCandidate {
    path: PathBuf,
    label: String,
    badge: &'static str,
    score: f64,
}

pub(crate) struct PaletteState {
    pub open: bool,
    pub mode: PaletteMode,
    pub input: Entity<input::Input>,
    pub selected: usize,
    pub scroll: ScrollHandle,
    pub pending_focus: bool,
    _sub: Subscription,
}

impl PaletteState {
    pub(crate) fn new(
        theme: Entity<fm_contracts::ThemeSnapshot>,
        cx: &mut Context<Browser>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut i = input::Input::new("输入命令或文件夹名筛选...", theme, cx);
            i.role = input::InputRole::MenuFilter;
            i
        });
        let sub = cx.observe(&input, |browser, _, cx| {
            browser.command_palette.selected = 0;
            cx.notify();
        });
        Self {
            open: false,
            mode: PaletteMode::Commands,
            input,
            selected: 0,
            scroll: ScrollHandle::new(),
            pending_focus: false,
            _sub: sub,
        }
    }
}

fn launch_terminal_at(dir: &Path) -> Result<(), String> {
    use std::process::Command;
    // Prefer Windows Terminal (wt.exe) if installed, falling back cleanly to PowerShell.
    if Command::new("wt.exe").arg("-d").arg(dir).spawn().is_ok() {
        return Ok(());
    }
    Command::new("powershell.exe")
        .arg("-NoExit")
        .arg("-Command")
        .arg(format!(
            "Set-Location -LiteralPath '{}'",
            dir.display().to_string().replace('\'', "''")
        ))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("无法打开终端：{e}"))
}

impl Browser {
    pub(crate) fn open_command_palette_deferred(&mut self, mode: PaletteMode, cx: &mut Context<Self>) {
        ensure_loaded(cx);
        self.menu = false;
        self.command_palette.open = true;
        self.command_palette.mode = mode;
        self.command_palette.selected = 0;
        self.command_palette.pending_focus = true;
        let placeholder = match mode {
            PaletteMode::Commands => "输入命令（如 校验 / 解压 / 终端 / 复制 / 隐藏 / 分栏）…",
            PaletteMode::FrecencyJump => "快速跳转高频目录（如 Downloads / Projects / 桌面）…",
        };
        self.command_palette.input.update(cx, |i, cx| {
            i.set_placeholder(placeholder);
            i.buffer.text.clear();
            i.buffer.selection = 0..0;
            i.buffer.anchor = 0;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn open_command_palette(&mut self, mode: PaletteMode, w: &mut Window, cx: &mut Context<Self>) {
        self.open_command_palette_deferred(mode, cx);
        self.command_palette.pending_focus = false;
        let focus = self.command_palette.input.read(cx).focus.clone();
        w.focus(&focus);
    }

    pub(crate) fn close_command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.open {
            self.command_palette.open = false;
            self.command_palette.pending_focus = false;
            w.focus(&self.focus);
            cx.notify();
        }
    }

    fn palette_selected_file(&self) -> Option<PathBuf> {
        let tab = self.tabs.get(self.active)?;
        let primary = tab.view.as_ref()?.primary.as_ref()?;
        Some(primary.1.file.path.clone())
    }

    fn palette_current_dir(&self) -> PathBuf {
        self.tabs
            .get(self.active)
            .map(|t| t.session.directory.clone())
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("C:\\"))
            })
    }

    fn palette_commands(&self) -> Vec<PaletteCommand> {
        let selected = self.palette_selected_file();
        let selected_is_file = selected.as_ref().is_some_and(|p| p.is_file());
        let selected_is_zip = selected.as_ref().is_some_and(|p| archive_extract::is_zip(p));

        let mut cmds = Vec::new();
        if selected_is_zip {
            cmds.push(PaletteCommand {
                id: CommandId::ExtractZipSubfolder,
                title: "解压 ZIP 到同名文件夹",
                subtitle: "安全流式解压（自动防重名与路径穿越校验）",
                keywords: "extract unzip zip 解压 压缩包 同名文件夹",
                shortcut: "",
                glyph: Glyph::Folder,
            });
            cmds.push(PaletteCommand {
                id: CommandId::ExtractZipCurrent,
                title: "解压 ZIP 到当前文件夹",
                subtitle: "直接释放到压缩包所在目录",
                keywords: "extract unzip zip 解压 压缩包 当前目录",
                shortcut: "",
                glyph: Glyph::Folder,
            });
        }
        if selected_is_file {
            cmds.push(PaletteCommand {
                id: CommandId::HashSelected,
                title: "计算文件校验值 (MD5 / SHA-1 / SHA-256 / SHA-512)",
                subtitle: "单遍流式计算哈希并支持粘贴自动比对",
                keywords: "hash checksum md5 sha1 sha256 sha512 校验 哈希 验证",
                shortcut: "",
                glyph: Glyph::Check,
            });
        }
        cmds.extend([
            PaletteCommand {
                id: CommandId::SwitchToFrecencyJump,
                title: "高频目录快速跳转 (Zoxide 风格)",
                subtitle: "按访问频率与模糊匹配秒开常用文件夹",
                keywords: "jump zoxide frecency 跳转 常用 目录 文件夹",
                shortcut: "Ctrl+J",
                glyph: Glyph::Search,
            },
            PaletteCommand {
                id: CommandId::OpenTerminalHere,
                title: "在当前目录打开终端 (Windows Terminal / PowerShell)",
                subtitle: "立即在当前文件夹路径打开命令行",
                keywords: "terminal powershell wt cmd shell 终端 命令行",
                shortcut: "",
                glyph: Glyph::Application,
            },
            PaletteCommand {
                id: CommandId::JumpWithFileDialog,
                title: "用 FilesMate 文件夹选择器跳转…",
                subtitle: "打开 FilesMate 统一风格目录选择框",
                keywords: "folder picker dialog 选择 文件夹 对话框",
                shortcut: "",
                glyph: Glyph::Open,
            },
            PaletteCommand {
                id: CommandId::CopyFullPath,
                title: "智能复制：完整路径",
                subtitle: "复制当前选中项或当前目录的完整路径",
                keywords: "copy full path 复制 完整 路径",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::CopyFileName,
                title: "智能复制：仅文件名",
                subtitle: "只复制文件或文件夹名称（含扩展名）",
                keywords: "copy filename name 复制 文件名 名称",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::CopyFileStem,
                title: "智能复制：文件名（不含扩展名）",
                subtitle: "仅复制主文件名（Yazi 风格）",
                keywords: "copy stem basename 复制 主文件名 无扩展名",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::CopyParentDir,
                title: "智能复制：所在文件夹路径",
                subtitle: "复制父目录路径到剪贴板",
                keywords: "copy parent folder dir 复制 父目录 所在文件夹",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::CopyForwardSlash,
                title: "智能复制：正斜杠路径 (/)",
                subtitle: "将反斜杠转为 / 方便粘贴到代码或终端",
                keywords: "copy unix slash forward path 复制 正斜杠 代码",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::CopyQuotedPath,
                title: "智能复制：带双引号路径 (\"...\")",
                subtitle: "自动包裹引号，防止空格路径在脚本中断开",
                keywords: "copy quoted path 复制 引号 路径",
                shortcut: "",
                glyph: Glyph::Copy,
            },
            PaletteCommand {
                id: CommandId::ToggleHiddenFiles,
                title: "切换隐藏文件显示",
                subtitle: "显示或隐藏系统/隐藏属性文件",
                keywords: "hidden files toggle 隐藏 文件 显示",
                shortcut: "",
                glyph: Glyph::View,
            },
            PaletteCommand {
                id: CommandId::TogglePreviewPane,
                title: "切换右侧预览/信息栏",
                subtitle: "展开或收起右侧文件预览面板",
                keywords: "preview sidebar inspector 预览 侧边栏 信息栏",
                shortcut: "Alt+P",
                glyph: Glyph::Preview,
            },
            PaletteCommand {
                id: CommandId::ToggleSplitPane,
                title: "切换双栏分窗视图",
                subtitle: "左右并排浏览与拖放两个目录",
                keywords: "split dual pane 分栏 双栏 分窗",
                shortcut: "Ctrl+Alt+2",
                glyph: Glyph::View,
            },
            PaletteCommand {
                id: CommandId::NewFolder,
                title: "新建文件夹",
                subtitle: "在当前目录创建新文件夹",
                keywords: "new folder mkdir 新建 文件夹",
                shortcut: "Ctrl+Shift+N",
                glyph: Glyph::NewFolder,
            },
            PaletteCommand {
                id: CommandId::NewTab,
                title: "新建标签页",
                subtitle: "在顶栏打开新的目录标签页",
                keywords: "new tab 新建 标签页",
                shortcut: "Ctrl+T",
                glyph: Glyph::Add,
            },
            PaletteCommand {
                id: CommandId::RefreshDir,
                title: "刷新当前目录",
                subtitle: "重新扫描并同步当前目录列表",
                keywords: "refresh reload 刷新 重载",
                shortcut: "F5",
                glyph: Glyph::Refresh,
            },
            PaletteCommand {
                id: CommandId::OpenQuickSearch,
                title: "打开全局快速搜索",
                subtitle: "秒搜本地文件与正文内容",
                keywords: "search quick launcher 搜索 查找",
                shortcut: "",
                glyph: Glyph::Search,
            },
            PaletteCommand {
                id: CommandId::ToggleSkinTheme,
                title: "快速切换浅色 / 深色外观",
                subtitle: "一键切换默认浅色与深色皮肤",
                keywords: "theme skin dark light 皮肤 主题 深色 浅色",
                shortcut: "",
                glyph: Glyph::Theme,
            },
            PaletteCommand {
                id: CommandId::OpenDialogCompanionSettings,
                title: "设置：系统文件对话框助手",
                subtitle: "配置第三方软件打开/保存框停靠助手",
                keywords: "dialog companion system settings 对话框 助手 设置",
                shortcut: "",
                glyph: Glyph::Settings,
            },
            PaletteCommand {
                id: CommandId::OpenSettings,
                title: "打开 FilesMate 设置",
                subtitle: "管理常规、外观、文件、索引与快捷键",
                keywords: "settings preferences 设置 偏好",
                shortcut: "Ctrl+,",
                glyph: Glyph::Settings,
            },
        ]);
        cmds
    }

    fn palette_jump_candidates(&self, query: &str, cx: &App) -> Vec<JumpCandidate> {
        let now = now_secs();
        let mut seen = HashSet::new();
        let mut raw = Vec::new();

        // 1. Open FilesMate tabs
        for dir in file_dialog::open_tab_directories(cx) {
            if dir.is_dir() {
                let key = dir.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    let label = dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| dir.display().to_string());
                    raw.push(JumpCandidate {
                        path: dir,
                        label,
                        badge: "已打开",
                        score: 80.0,
                    });
                }
            }
        }

        // 2. Recorded frecency directories
        if let Some(store) = cx.try_global::<FrecencyStore>() {
            for entry in &store.entries {
                if entry.path.is_dir() {
                    let key = entry.path.to_string_lossy().to_ascii_lowercase();
                    if seen.insert(key) {
                        let label = entry
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| entry.path.display().to_string());
                        raw.push(JumpCandidate {
                            path: entry.path.clone(),
                            label,
                            badge: "高频",
                            score: frecency_score(entry, now) * 10.0,
                        });
                    }
                }
            }
        }

        // 3. Pinned bookmarks
        let prefs = &self.preferences.read(cx).prefs;
        for pin in &prefs.navigation.pins {
            if pin.directory.path.is_dir() {
                let key = pin.directory.path.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    raw.push(JumpCandidate {
                        path: pin.directory.path.clone(),
                        label: crate::known_folder_labels::pin_caption(pin).to_owned(),
                        badge: "已固定",
                        score: 50.0,
                    });
                }
            }
        }

        // 4. Common folders
        for (folder, label) in [
            (fm_settings::DefaultPinnedFolder::Desktop, "桌面"),
            (fm_settings::DefaultPinnedFolder::Downloads, "下载"),
            (fm_settings::DefaultPinnedFolder::Documents, "文档"),
            (fm_settings::DefaultPinnedFolder::Pictures, "图片"),
        ] {
            if let Ok(path) = crate::known_folder_labels::current_path(folder) {
                if path.is_dir() {
                    let key = path.to_string_lossy().to_ascii_lowercase();
                    if seen.insert(key) {
                        raw.push(JumpCandidate {
                            path,
                            label: label.to_owned(),
                            badge: "常用",
                            score: 35.0,
                        });
                    }
                }
            }
        }

        let mut scored: Vec<(f64, JumpCandidate)> = raw
            .into_iter()
            .filter_map(|cand| {
                let hay = format!("{} {}", cand.label, cand.path.display());
                let m = fuzzy_score(query, &hay)?;
                Some((m as f64 + cand.score, cand))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(40).map(|(_, c)| c).collect()
    }

    fn execute_palette_command(&mut self, id: CommandId, w: &mut Window, cx: &mut Context<Self>) {
        if id == CommandId::SwitchToFrecencyJump {
            self.open_command_palette(PaletteMode::FrecencyJump, w, cx);
            return;
        }
        self.close_command_palette(w, cx);
        let selected = self.palette_selected_file();
        let current_dir = self.palette_current_dir();
        let target_path = selected.clone().unwrap_or_else(|| current_dir.clone());

        match id {
            CommandId::HashSelected => {
                if let Some(file) = selected.filter(|p| p.is_file()) {
                    let theme = self.theme.clone();
                    cx.defer(move |cx| file_hash::open_dialog(file, theme, cx));
                }
            }
            CommandId::ExtractZipSubfolder | CommandId::ExtractZipCurrent => {
                if let Some(zip_path) = selected.filter(|p| archive_extract::is_zip(p)) {
                    let mode = if id == CommandId::ExtractZipSubfolder {
                        archive_extract::ExtractMode::IntoSubfolder
                    } else {
                        archive_extract::ExtractMode::IntoCurrent
                    };
                    self.run_zip_extract(zip_path, mode, cx);
                }
            }
            CommandId::CopyFullPath => self.copy_variant_with_notice(&target_path, CopyVariant::FullPath, "已复制完整路径", cx),
            CommandId::CopyFileName => self.copy_variant_with_notice(&target_path, CopyVariant::FileName, "已复制文件名", cx),
            CommandId::CopyFileStem => self.copy_variant_with_notice(&target_path, CopyVariant::FileStem, "已复制主文件名", cx),
            CommandId::CopyParentDir => self.copy_variant_with_notice(&target_path, CopyVariant::ParentDir, "已复制所在文件夹路径", cx),
            CommandId::CopyForwardSlash => self.copy_variant_with_notice(&target_path, CopyVariant::ForwardSlash, "已复制正斜杠路径", cx),
            CommandId::CopyQuotedPath => self.copy_variant_with_notice(&target_path, CopyVariant::QuotedPath, "已复制带引号路径", cx),
            CommandId::OpenTerminalHere => {
                let dir = if target_path.is_dir() { target_path } else { current_dir };
                if let Err(err) = launch_terminal_at(&dir) {
                    self.operation_error(err, cx);
                }
            }
            CommandId::JumpWithFileDialog => {
                let reply = file_dialog::prompt_for_paths_with_dir(
                    PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("选择要跳转的文件夹".into()),
                    },
                    Some(current_dir),
                    cx,
                );
                cx.spawn(async move |host, cx| {
                    if let Ok(Ok(Some(paths))) = reply.await {
                        if let Some(dir) = paths.into_iter().next() {
                            let _ = host.update(cx, |host, cx| host.navigate(dir, cx));
                        }
                    }
                })
                .detach();
            }
            CommandId::ToggleHiddenFiles => {
                self.toggle_hidden_files(cx);
            }
            CommandId::TogglePreviewPane => {
                crate::workspace_host::toggle_inspector(self, cx);
            }
            CommandId::ToggleSplitPane => {
                crate::workspace_host::request_split(self, cx);
            }
            CommandId::NewFolder => {
                self.new_item(true, cx);
            }
            CommandId::NewTab => {
                self.new_navigation_tab(cx);
            }
            CommandId::RefreshDir => {
                self.refresh_active(cx);
            }
            CommandId::OpenQuickSearch => {
                self.open_search(cx);
            }
            CommandId::ToggleSkinTheme => {
                let is_dark = self.preferences.read(cx).prefs.skin == fm_contracts::Skin::Dark;
                let next_skin = if is_dark {
                    fm_contracts::Skin::Light
                } else {
                    fm_contracts::Skin::Dark
                };
                self.preferences.update(cx, |state, cx| {
                    state.change(|p| p.skin = next_skin, cx);
                });
            }
            CommandId::OpenSettings | CommandId::OpenDialogCompanionSettings => {
                self.open_settings(cx);
            }
            CommandId::SwitchToFrecencyJump => {}
        }
    }

    fn copy_variant_with_notice(
        &mut self,
        path: &Path,
        variant: CopyVariant,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        let text = format_copy_variant(path, variant);
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.operation_notice(format!("{label}：{text}"), cx);
    }

    pub(crate) fn run_zip_extract(
        &mut self,
        zip_path: PathBuf,
        mode: archive_extract::ExtractMode,
        cx: &mut Context<Self>,
    ) {
        let name = zip_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "压缩包".into());
        self.operation_notice(format!("正在后台解压 {name}…"), cx);
        let task = cx
            .background_executor()
            .spawn(async move { archive_extract::extract_zip(&zip_path, mode, &Cancel::default()) });
        cx.spawn(async move |host, cx| {
            let outcome = task.await;
            let _ = host.update(cx, |host, cx| {
                match outcome {
                    Ok(summary) => {
                        host.operation_notice(
                            format!(
                                "解压完成：共 {} 个文件 → {}",
                                summary.files_extracted,
                                summary
                                    .destination
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| summary.destination.display().to_string())
                            ),
                            cx,
                        );
                        host.refresh_active(cx);
                    }
                    Err(err) => {
                        host.operation_error(format!("解压失败：{err}"), cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn render_command_palette(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.command_palette.open {
            return None;
        }
        if self.command_palette.pending_focus {
            self.command_palette.pending_focus = false;
            let focus = self.command_palette.input.read(cx).focus.clone();
            window.focus(&focus);
        }
        let t = self.theme.read(cx).clone();
        let radii = ui_style::CornerRadii::new(&t);
        let divider = ui_style::blend(t.border, t.panel, 0.56);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.10);
        let selected_bg = ui_style::blend(t.accent, t.panel, 0.18);
        let query = self.command_palette.input.read(cx).buffer.text.clone();
        let mode = self.command_palette.mode;

        enum RowAction {
            Command(CommandId),
            Jump(PathBuf),
        }

        let mut rows: Vec<(Glyph, String, String, String, RowAction)> = Vec::new();
        match mode {
            PaletteMode::Commands => {
                let mut matched: Vec<(i32, PaletteCommand)> = self
                    .palette_commands()
                    .into_iter()
                    .filter_map(|cmd| {
                        let hay = format!("{} {} {}", cmd.title, cmd.subtitle, cmd.keywords);
                        let score = fuzzy_score(&query, &hay)?;
                        Some((score, cmd))
                    })
                    .collect();
                matched.sort_by(|a, b| b.0.cmp(&a.0));
                for (_, cmd) in matched {
                    rows.push((
                        cmd.glyph,
                        cmd.title.to_owned(),
                        cmd.subtitle.to_owned(),
                        cmd.shortcut.to_owned(),
                        RowAction::Command(cmd.id),
                    ));
                }
            }
            PaletteMode::FrecencyJump => {
                for cand in self.palette_jump_candidates(&query, cx) {
                    rows.push((
                        Glyph::Folder,
                        cand.label,
                        cand.path.display().to_string(),
                        cand.badge.to_owned(),
                        RowAction::Jump(cand.path),
                    ));
                }
            }
        }

        let total = rows.len();
        if total > 0 && self.command_palette.selected >= total {
            self.command_palette.selected = total - 1;
        }
        let active_idx = self.command_palette.selected;

        let active_action_id: Option<CommandId> = rows.get(active_idx).and_then(|r| match &r.4 {
            RowAction::Command(id) => Some(*id),
            RowAction::Jump(_) => None,
        });
        let active_jump_path: Option<PathBuf> = rows.get(active_idx).and_then(|r| match &r.4 {
            RowAction::Jump(p) => Some(p.clone()),
            RowAction::Command(_) => None,
        });

        let mut list = div()
            .id("command-palette-list")
            .track_scroll(&self.command_palette.scroll)
            .w_full()
            .max_h(px(340.))
            .overflow_y_scroll()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.));

        if rows.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(t.muted))
                    .child(if mode == PaletteMode::Commands {
                        "未找到匹配的命令"
                    } else {
                        "没有匹配的常用文件夹"
                    }),
            );
        } else {
            for (idx, (glyph, title, subtitle, badge, action)) in rows.into_iter().enumerate() {
                let selected = idx == active_idx;
                let row_el = div()
                    .id(("palette-item", idx))
                    .w_full()
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(radii.row.max(7.)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(selected, |d| {
                        d.bg(rgb(selected_bg))
                            .border_1()
                            .border_color(rgba((t.accent << 8) | 0x45))
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(rgb(hover_bg))))
                    .on_click(cx.listener(move |host, _, window, cx| match &action {
                        RowAction::Command(id) => host.execute_palette_command(*id, window, cx),
                        RowAction::Jump(dir) => {
                            let target = dir.clone();
                            host.close_command_palette(window, cx);
                            host.navigate(target, cx);
                        }
                    }))
                    .child(
                        div()
                            .size(px(28.))
                            .flex_none()
                            .rounded(px(7.))
                            .bg(rgba((t.accent << 8) | if selected { 0x26 } else { 0x14 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(glyph, 14., if selected { t.accent } else { t.muted })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(t.font_size))
                                    .text_color(rgb(t.text))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px((t.font_size - 2.0).max(11.)))
                                    .text_color(rgb(t.muted))
                                    .child(subtitle),
                            ),
                    )
                    .when(!badge.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(rgb(divider))
                                .bg(rgb(t.raised))
                                .text_size(px(11.))
                                .text_color(rgb(t.muted))
                                .child(badge),
                        )
                    });
                list = list.child(row_el);
            }
        }

        let mode_pill = |target: PaletteMode, label: &'static str, hint: &'static str| {
            let active = mode == target;
            div()
                .id(("palette-mode", usize::from(target == PaletteMode::FrecencyJump)))
                .h(px(26.))
                .px(px(10.))
                .rounded(px(999.))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .when(active, |d| {
                    d.bg(rgb(t.accent))
                        .text_color(rgb(0xffffff))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active, |d| {
                    d.bg(rgb(t.raised))
                        .text_color(rgb(t.muted))
                        .hover(move |s| s.bg(rgb(hover_bg)))
                })
                .on_click(cx.listener(move |host, _, window, cx| {
                    host.open_command_palette(target, window, cx);
                }))
                .child(label)
                .child(
                    div()
                        .text_size(px(10.5))
                        .opacity(0.8)
                        .child(hint),
                )
        };

        let card_r = ui_style::Metrics::new(&t).card_radius.max(12.);
        let card = div()
            .id("filesmate-command-palette-card")
            .w(px(580.))
            .max_w_full()
            .rounded(px(card_r))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.72)))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        host.close_command_palette(window, cx);
                        cx.stop_propagation();
                    }
                    "down" => {
                        if total > 0 {
                            host.command_palette.selected = (host.command_palette.selected + 1) % total;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    "up" => {
                        if total > 0 {
                            host.command_palette.selected =
                                (host.command_palette.selected + total - 1) % total;
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    "tab" => {
                        let next = if mode == PaletteMode::Commands {
                            PaletteMode::FrecencyJump
                        } else {
                            PaletteMode::Commands
                        };
                        host.open_command_palette(next, window, cx);
                        cx.stop_propagation();
                    }
                    "enter" => {
                        if let Some(id) = active_action_id {
                            host.execute_palette_command(id, window, cx);
                        } else if let Some(path) = active_jump_path.clone() {
                            host.close_command_palette(window, cx);
                            host.navigate(path, cx);
                        }
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .w_full()
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(rgb(divider))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(mode_pill(PaletteMode::Commands, "快捷命令", "Ctrl+K"))
                                    .child(mode_pill(PaletteMode::FrecencyJump, "高频目录跳转", "Ctrl+J")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(t.muted))
                                    .child("Tab 切换 · ↑↓ 选择 · Enter 执行"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(34.))
                            .child(self.command_palette.input.clone()),
                    ),
            )
            .child(list);

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(72.))
                .px(px(16.))
                .flex()
                .items_start()
                .justify_center()
                .bg(rgba(0x00000040))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|host, _, window, cx| {
                        host.close_command_palette(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn fuzzy_matcher_ranks_prefix_above_subsequence() {
        let prefix = fuzzy_score("sha", "SHA-256 校验值").unwrap();
        let subseq = fuzzy_score("s25", "SHA-256 校验值").unwrap();
        assert!(prefix > subseq);
        assert!(fuzzy_score("xyz", "SHA-256 校验值").is_none());
    }

    #[::core::prelude::v1::test]
    fn smart_copy_variants_format_windows_paths_cleanly() {
        let p = Path::new(r"C:\Users\6died\Demo Folder\report.pdf");
        assert_eq!(format_copy_variant(p, CopyVariant::FileName), "report.pdf");
        assert_eq!(format_copy_variant(p, CopyVariant::FileStem), "report");
        assert_eq!(format_copy_variant(p, CopyVariant::ParentDir), r"C:\Users\6died\Demo Folder");
        assert_eq!(
            format_copy_variant(p, CopyVariant::ForwardSlash),
            "C:/Users/6died/Demo Folder/report.pdf"
        );
        assert_eq!(
            format_copy_variant(p, CopyVariant::QuotedPath),
            r#""C:\Users\6died\Demo Folder\report.pdf""#
        );
    }

    #[::core::prelude::v1::test]
    fn frecency_decay_prefers_recent_frequent_directories() {
        let now = 1_700_000_000;
        let fresh = FrecencyEntry {
            path: PathBuf::from(r"C:\Fresh"),
            visits: 3.0,
            last_ts: now - 60,
        };
        let stale = FrecencyEntry {
            path: PathBuf::from(r"C:\Stale"),
            visits: 10.0,
            last_ts: now - 14 * 86400,
        };
        assert!(frecency_score(&fresh, now) > frecency_score(&stale, now));
    }
}
