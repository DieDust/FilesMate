//! Unified Command Palette (Ctrl+K) & Quick Folder Jump (Ctrl+J).
//! Clean Spotlight-inspired overlay matching FilesMate's Launcher design language:
//! single-row search header with segmented mode switch, left-accent active indicator,
//! grouped practical commands/locations, Ctrl+Enter new-tab jump, and bounded frecency store.
use crate::{Browser, archive_extract, file_dialog, file_hash, input, ui_catalog::Glyph, ui_style};
use fm_contracts::Cancel;
use fm_settings::localization::tr;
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
    let dir = fm_application::data_directory();
    if !dir.as_os_str().is_empty() {
        let _ = std::fs::create_dir_all(&dir);
        return Some(dir.join("frecency-folders.json"));
    }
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
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|l| PathBuf::from(l).join("FilesMate").join("frecency-folders.json"))
                .and_then(|p| std::fs::read(p).ok())
        })
        .and_then(|bytes| serde_json::from_slice::<Vec<FrecencyEntry>>(&bytes).ok())
        .unwrap_or_default();
    let store = cx.global_mut::<FrecencyStore>();
    store.storage_path = path;
    store.entries = loaded_entries;
    store.loaded = true;
}

fn ranked_folders(entries: &[FrecencyEntry], now: u64) -> Vec<&FrecencyEntry> {
    let mut ranked: Vec<_> = entries.iter().collect();
    ranked.sort_by(|a, b| frecency_score(b, now).total_cmp(&frecency_score(a, now))
        .then_with(|| b.last_ts.cmp(&a.last_ts)));
    ranked
}

pub(crate) fn top_frecency_folders(limit: usize, cx: &mut App) -> Vec<PathBuf> {
    ensure_loaded(cx);
    ranked_folders(&cx.global::<FrecencyStore>().entries, now_secs())
        .into_iter().take(limit).map(|e| e.path.clone()).collect()
}

fn home_folders(entries: &[FrecencyEntry], now: u64, mut seen: HashSet<String>, limit: usize) -> Vec<(PathBuf, u64)> {
    // No filesystem probes here. A mapped drive may be offline. Revalidate a
    // directory on the background executor only when the user opens it.
    ranked_folders(entries, now).into_iter()
        .filter(|e| e.visits > 0. && e.path.is_absolute() && seen.insert(fm_contracts::path_key(&e.path)))
        .take(limit)
        .map(|e| (e.path.clone(), e.last_ts.saturating_mul(1000)))
        .collect()
}

pub(crate) fn frequent_home_folders(pinned: HashSet<String>, cx: &mut App) -> Vec<(PathBuf, u64)> {
    ensure_loaded(cx);
    home_folders(&cx.global::<FrecencyStore>().entries, now_secs(), pinned, 20)
}

/// Record a directory visit to power Quick Folder Jump (Ctrl+J).
pub(crate) fn record_directory_visit(directory: &fm_contracts::LocatedFile, cx: &mut App) {
    let dir = &directory.path;
    if dir.as_os_str().is_empty() {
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

pub(crate) fn export_frecency(cx: &App) -> Option<serde_json::Value> {
    let store = cx.try_global::<FrecencyStore>().filter(|store| store.loaded)?;
    serde_json::to_value(&store.entries).ok()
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
    SpaceMap,
    ExtractZipSubfolder,
    ExtractZipCurrent,
    OpenTerminalHere,
    CopyFullPath,
    CopyFileName,
    CopyFileStem,
    CopyParentDir,
    CopyForwardSlash,
    CopyQuotedPath,
    NewFolder,
    NewTab,
    TogglePreviewPane,
    ToggleSplitPane,
    ToggleHiddenFiles,
    ToggleSkinTheme,
    RefreshDir,
    SwitchToFrecencyJump,
    OpenQuickSearch,
    OpenQuickTransfer,
    ToggleCollection,
    OpenRemoteFiles,
    OpenTagManager,
    OpenRecycleBin,
    BatchRenameSelected,
    OpenSettings,
    RelaunchAsAdmin,
    OpenDiagnosticsConsole,
    ToggleDebugMode,
    ExportDiagnosticsReport,
}

struct PaletteCommand {
    id: CommandId,
    group: &'static str,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static str,
    shortcut: &'static str,
    state_pill: Option<(&'static str, bool)>,
    glyph: Glyph,
    /// When true, only shown when user types a filter query (keeps default palette uncluttered).
    search_only: bool,
}

struct JumpCandidate {
    path: PathBuf,
    label: String,
    group: &'static str,
    badge: &'static str,
    score: f64,
}

pub(crate) struct PaletteState {
    pub open: bool,
    pub mode: PaletteMode,
    pub input: Entity<input::Input>,
    pub selected: usize,
    pub scroll: ScrollHandle,
    _sub: Subscription,
}

impl PaletteState {
    pub(crate) fn new(
        theme: Entity<fm_contracts::ThemeSnapshot>,
        cx: &mut Context<Browser>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut i = input::Input::new(tr("搜索命令或功能…"), theme, cx);
            i.chrome = false;
            i.role = input::InputRole::ChromeField;
            i
        });
        let mut previous_query = String::new();
        let sub = cx.observe(&input, move |browser, input, cx| {
            let query = &input.read(cx).buffer.text;
            if *query != previous_query {
                previous_query.clone_from(query);
                browser.command_palette.selected = 0;
                browser.command_palette.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        });
        Self {
            open: false,
            mode: PaletteMode::Commands,
            input,
            selected: 0,
            scroll: ScrollHandle::new(),
            _sub: sub,
        }
    }
}

fn launch_terminal_at(dir: &Path) -> Result<(), String> {
    use std::process::Command;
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
        .map_err(|e| fm_settings::localization::format("无法打开终端：{e}", &[("e", e.to_string())]))
}

fn compact_path_display(path: &Path) -> String {
    let s = path.display().to_string();
    if s.chars().count() <= 54 {
        return s;
    }
    let parts: Vec<&str> = s.split('\\').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 4 {
        format!(
            "{}\\…\\{}\\{}",
            parts[0],
            parts[parts.len() - 2],
            parts[parts.len() - 1]
        )
    } else {
        s
    }
}

impl Browser {
    pub(crate) fn open_command_palette_deferred(&mut self, mode: PaletteMode, cx: &mut Context<Self>) {
        ensure_loaded(cx);
        self.menu = false;
        self.restore_list_focus = false;
        self.command_palette.open = true;
        self.command_palette.mode = mode;
        self.command_palette.selected = 0;
        let placeholder = match mode {
            PaletteMode::Commands => tr("输入关键词（终端 / 快传 / 收纳 / 校验 / 解压，或 #标签名）…"),
            PaletteMode::FrecencyJump => tr("输入文件夹名直达，#标签名 跳转标签，@书签名 筛选固定…"),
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
        let focus = self.command_palette.input.read(cx).focus.clone();
        w.focus(&focus);
    }

    pub(crate) fn close_command_palette(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.open {
            self.command_palette.open = false;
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

    fn palette_commands(&self, cx: &App) -> Vec<PaletteCommand> {
        let selected = self.palette_selected_file();
        let selected_is_file = selected.as_ref().is_some_and(|p| p.is_file());
        let selected_is_zip = selected.as_ref().is_some_and(|p| archive_extract::is_zip(p));
        let prefs = &self.preferences.read(cx).prefs;
        let show_hidden = prefs.view.show_hidden;
        let is_dark = prefs.skin == fm_contracts::Skin::Dark;
        let preview_on = self.preview_sidebar;
        let elevated = fm_platform_windows::elevation::is_elevated();
        let debug = crate::debug_console::is_debug_mode();

        let mut cmds = Vec::with_capacity(32);
        if selected_is_zip {
            cmds.push(PaletteCommand {
                id: CommandId::ExtractZipSubfolder,
                group: "当前项",
                title: "解压到同名文件夹",
                subtitle: "流式解压并自动防路径穿越",
                keywords: "extract unzip zip 解压 压缩包 同名文件夹",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::ExtractFolder,
                search_only: false,
            });
            cmds.push(PaletteCommand {
                id: CommandId::ExtractZipCurrent,
                group: "当前项",
                title: "解压到当前目录",
                subtitle: "直接释放到压缩包所在位置",
                keywords: "extract unzip zip 解压 压缩包 当前目录",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::ExtractHere,
                search_only: false,
            });
        }
        if self.tabs.get(self.active).is_some_and(|t| t.kind==crate::TabKind::Directory && !t.unavailable && !t.sleeping) {
            cmds.push(PaletteCommand {
                id: CommandId::SpaceMap,
                group: "当前项",
                title: "磁盘空间分析",
                subtitle: "分析文件夹和大文件的空间占比",
                keywords: "disk space analyzer treemap storage usage 大文件 磁碟空間分析 ディスク使用量",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::SpaceMap,
                search_only: false,
            });
        }
        if selected_is_file {
            cmds.push(PaletteCommand {
                id: CommandId::HashSelected,
                group: "当前项",
                title: "校验文件哈希",
                subtitle: "MD5 · SHA-1 · SHA-256 · SHA-512 一键比对",
                keywords: "hash checksum md5 sha1 sha256 sha512 校验 哈希 验证",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Checksum,
                search_only: false,
            });
        }
        cmds.extend([
            PaletteCommand {
                id: CommandId::OpenTerminalHere,
                group: "当前项",
                title: "在当前目录打开终端",
                subtitle: "Windows Terminal / PowerShell",
                keywords: "terminal powershell wt cmd shell 终端 命令行",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Terminal,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::CopyFullPath,
                group: "当前项",
                title: "复制完整路径",
                subtitle: "选中项或当前目录的完整路径",
                keywords: "copy full path 复制 完整 路径",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::CopyPath,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::CopyFileName,
                group: "当前项",
                title: "复制文件名",
                subtitle: "仅名称（含扩展名）",
                keywords: "copy filename name 复制 文件名 名称",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Document,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::NewFolder,
                group: "当前项",
                title: "新建文件夹",
                subtitle: "在当前目录快速创建",
                keywords: "new folder mkdir 新建 文件夹",
                shortcut: "Ctrl+Shift+N",
                state_pill: None,
                glyph: Glyph::NewFolder,
                search_only: false,
            },
            // Extra copy variants: searchable on demand without bloating the default list
            PaletteCommand {
                id: CommandId::CopyFileStem,
                group: "更多复制",
                title: "复制主文件名（不含扩展名）",
                subtitle: "去掉扩展名后的纯名称",
                keywords: "copy stem basename 复制 主文件名 无扩展名",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Text,
                search_only: true,
            },
            PaletteCommand {
                id: CommandId::CopyParentDir,
                group: "更多复制",
                title: "复制所在文件夹路径",
                subtitle: "复制父目录路径",
                keywords: "copy parent folder dir 复制 父目录 所在文件夹",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::FolderText,
                search_only: true,
            },
            PaletteCommand {
                id: CommandId::CopyForwardSlash,
                group: "更多复制",
                title: "复制正斜杠路径 (/)",
                subtitle: "反斜杠自动转为 /",
                keywords: "copy unix slash forward path 复制 正斜杠 代码",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Link,
                search_only: true,
            },
            PaletteCommand {
                id: CommandId::CopyQuotedPath,
                group: "更多复制",
                title: "复制带双引号路径",
                subtitle: "为含空格的路径加上双引号",
                keywords: "copy quoted path 复制 引号 路径",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Quotes,
                search_only: true,
            },
            // View & Layout
            PaletteCommand {
                id: CommandId::TogglePreviewPane,
                group: "视图与布局",
                title: "右侧预览面板",
                subtitle: "展开或收起侧边预览栏",
                keywords: "preview sidebar inspector 预览 侧边栏 信息栏",
                shortcut: "Alt+P",
                state_pill: Some((if preview_on { "已开启" } else { "已关闭" }, preview_on)),
                glyph: Glyph::Preview,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ToggleSplitPane,
                group: "视图与布局",
                title: "双栏分窗",
                subtitle: "左右并排浏览与拖拽文件",
                keywords: "split dual pane 分栏 双栏 分窗",
                shortcut: "Ctrl+Alt+2",
                state_pill: None,
                glyph: Glyph::SplitVertical,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ToggleHiddenFiles,
                group: "视图与布局",
                title: "显示隐藏文件",
                subtitle: "切换隐藏与系统属性文件可见性",
                keywords: "hidden files toggle 隐藏 文件 显示",
                shortcut: "",
                state_pill: Some((if show_hidden { "已显示" } else { "已隐藏" }, show_hidden)),
                glyph: Glyph::Hidden,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ToggleSkinTheme,
                group: "视图与布局",
                title: "切换浅色 / 深色主题",
                subtitle: "即时切换窗口外观配色",
                keywords: "theme skin dark light 皮肤 主题 深色 浅色 外观",
                shortcut: "",
                state_pill: Some((if is_dark { "当前深色" } else { "当前浅色" }, is_dark)),
                glyph: Glyph::Theme,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::RefreshDir,
                group: "视图与布局",
                title: "刷新当前目录",
                subtitle: "重新读取目录列表",
                keywords: "refresh reload 刷新 重载",
                shortcut: "F5",
                state_pill: None,
                glyph: Glyph::Refresh,
                search_only: false,
            },
            // Navigation & Tools
            PaletteCommand {
                id: CommandId::SwitchToFrecencyJump,
                group: "导航与工具",
                title: "快速直达文件夹",
                subtitle: "在常用目录、标签和固定书签间一键跳转",
                keywords: "jump frecency 跳转 直达 常用 目录 文件夹",
                shortcut: "Ctrl+J",
                state_pill: None,
                glyph: Glyph::Folder,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::NewTab,
                group: "导航与工具",
                title: "新建标签页",
                subtitle: "在顶栏新增一个浏览标签",
                keywords: "new tab 新建 标签页",
                shortcut: "Ctrl+T",
                state_pill: None,
                glyph: Glyph::Add,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenQuickSearch,
                group: "导航与工具",
                title: "打开全局快速搜索",
                subtitle: "搜索本地文件与内容",
                keywords: "search quick launcher 搜索 查找",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Search,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenQuickTransfer,
                group: "导航与工具",
                title: "打开快速传送窗口",
                subtitle: "局域网互传、扫码收发或上传至 WebDAV / SFTP",
                keywords: "transfer send share lan localsend qr webdav sftp 快传 传输 发送 手机 扫码",
                shortcut: "",
                state_pill: self.preferences.read(cx).prefs.transfer.enabled.then_some(("已启用", true)),
                glyph: Glyph::QuickSend,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ToggleCollection,
                group: "导航与工具",
                title: "打开 / 隐藏收纳栏",
                subtitle: "跨目录暂存常用文件，批量复制、移动或快传",
                keywords: "collection shelf stash basket 收纳 暂存 收藏",
                shortcut: "",
                state_pill: self.collection.open.then_some(("已展开", true)),
                glyph: Glyph::Collection,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenRemoteFiles,
                group: "导航与工具",
                title: "打开远端文件分栏",
                subtitle: "双栏浏览已连接的远端设备、WebDAV 或 SFTP 目录",
                keywords: "remote sftp webdav fmlink nas 远端 远程 设备 服务器 双栏",
                shortcut: "",
                state_pill: self.transfer_ui.remote_drawer.open.then_some(("已展开", true)),
                glyph: Glyph::RemoteDrawer,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenTagManager,
                group: "导航与工具",
                title: "管理文件标签",
                subtitle: "新建、编辑或按颜色分类文件标签（也可输入 #标签名 直达）",
                keywords: "tag label color 标签 管理 颜色 分类",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Tag,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenRecycleBin,
                group: "导航与工具",
                title: "打开回收站",
                subtitle: "浏览并还原或清理系统回收站中的项目",
                keywords: "recycle bin trash delete 回收站 垃圾桶 还原 删除",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Recycle,
                search_only: true,
            },
            PaletteCommand {
                id: CommandId::BatchRenameSelected,
                group: "导航与工具",
                title: "重命名 / 批量重命名所选",
                subtitle: "对当前选中的单个或多个项目发起重命名",
                keywords: "rename batch 批量 重命名 改名",
                shortcut: "F2",
                state_pill: None,
                glyph: Glyph::Rename,
                search_only: self.tabs[self.active].view.as_ref().is_none_or(|v| v.selected <= 1),
            },
            PaletteCommand {
                id: CommandId::OpenSettings,
                group: "导航与工具",
                title: "打开设置",
                subtitle: "常规、外观、文件、索引与对话框助手",
                keywords: "settings preferences dialog companion 设置 偏好 对话框 助手",
                shortcut: "Ctrl+,",
                state_pill: None,
                glyph: Glyph::Settings,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::RelaunchAsAdmin,
                group: "导航与工具",
                title: if elevated {
                    "当前已以管理员身份运行"
                } else {
                    "以管理员身份重启 FilesMate"
                },
                subtitle: if elevated {
                    "当前会话已持有管理员权限，可操作受保护目录"
                } else {
                    "通过 UAC 提权重启，用于浏览或修改受系统权限保护的目录"
                },
                keywords: "admin administrator uac elevate root 管理员 提权 权限 重启",
                shortcut: "",
                state_pill: elevated
                    .then_some(("管理员", true)),
                glyph: Glyph::Info,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::OpenDiagnosticsConsole,
                group: "导航与工具",
                title: "打开诊断与调试台",
                subtitle: "实时查看操作轨迹、目录缓存变化与异常告警",
                keywords: "debug diagnostics log console 诊断 调试 日志 报错 反馈 排查",
                shortcut: "",
                state_pill: debug.then_some(("记录中", true)),
                glyph: Glyph::Diagnostics,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ToggleDebugMode,
                group: "导航与工具",
                title: "详细调试落盘模式",
                subtitle: "开启后实时持久化操作与目录变化日志，便于排查偶发问题",
                keywords: "debug mode log trace 详细 调试 模式 落盘 日志",
                shortcut: "",
                state_pill: Some((
                    if debug {
                        "已开启"
                    } else {
                        "已关闭"
                    },
                    debug,
                )),
                glyph: Glyph::Info,
                search_only: false,
            },
            PaletteCommand {
                id: CommandId::ExportDiagnosticsReport,
                group: "导航与工具",
                title: "一键导出诊断报告",
                subtitle: "导出当前窗口快照与近期时间线报告（SUMMARY.md + JSONL）",
                keywords: "export diagnostics report log debug 导出 诊断 调试 报告 日志 反馈",
                shortcut: "",
                state_pill: None,
                glyph: Glyph::Download,
                search_only: true,
            },
        ]);
        cmds
    }

    fn palette_jump_candidates(&self, query: &str, cx: &App) -> Vec<JumpCandidate> {
        let now = now_secs();
        let mut seen = HashSet::new();
        let mut raw = Vec::new();

        let path_ready = |p: &Path| {
            // Avoid blocking UI render thread on potentially offline UNC network shares.
            p.to_string_lossy().starts_with("\\\\") || p.is_dir()
        };

        // 1. Open FilesMate tabs
        for dir in file_dialog::open_tab_directories(cx) {
            if path_ready(&dir) {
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
                        group: "当前标签",
                        badge: "标签",
                        score: 90.0,
                    });
                }
            }
        }

        // 2. Recorded frecency directories
        if let Some(store) = cx.try_global::<FrecencyStore>() {
            for entry in ranked_folders(&store.entries, now).into_iter().filter(|e| path_ready(&e.path)) {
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
                        group: "常去目录",
                        badge: "常去",
                        score: 60.0 + frecency_score(entry, now).min(40.0),
                    });
                }
            }
        }

        // 3. Pinned bookmarks
        let prefs = &self.preferences.read(cx).prefs;
        for pin in &prefs.navigation.pins {
            if let Some(file) = pin.location().filter(|file| path_ready(&file.path)) {
                let key = file.path.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    raw.push(JumpCandidate {
                        path: file.path.clone(),
                        label: crate::known_folder_labels::pin_caption(pin).to_owned(),
                        group: "已固定",
                        badge: "固定",
                        score: 55.0,
                    });
                }
            }
        }

        // 4. System common folders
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
                            group: "系统位置",
                            badge: "系统",
                            score: 35.0,
                        });
                    }
                }
            }
        }

        let trimmed = query.trim();
        let (bookmark_only, effective_query) = if let Some(rest) = trimmed.strip_prefix('@') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        if bookmark_only {
            raw.retain(|cand| cand.group == "已固定");
        }
        if effective_query.is_empty() {
            // Preserve clean grouped order when query is empty!
            return raw.into_iter().take(36).collect();
        }

        let mut scored: Vec<(f64, JumpCandidate)> = raw
            .into_iter()
            .filter_map(|cand| {
                let hay = format!("{} {}", cand.label, cand.path.display());
                let m = fuzzy_score(effective_query, &hay)?;
                Some((m as f64 + cand.score, cand))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(36).map(|(_, c)| c).collect()
    }

    fn navigate_jump_dir(&mut self, dir: PathBuf, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.close_command_palette(window, cx);
        if new_tab {
            if let Ok(idx) = self.add_tab(dir, cx) {
                self.active = idx;
                self.update_path(cx);
                cx.notify();
            }
        } else {
            self.navigate(dir, cx);
        }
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
            CommandId::SpaceMap => {
                let root = self.tabs[self.active].view.as_ref().and_then(|v| v.primary.as_ref())
                    .filter(|(_, item)| item.is_dir && !item.is_link)
                    .map_or(current_dir, |(_,item)| item.file.path.clone());
                self.analyze_space(root, cx);
            }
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
            CommandId::OpenQuickTransfer => {
                self.open_quick_send_for_selection(cx);
            }
            CommandId::ToggleCollection => {
                self.toggle_collection(cx);
            }
            CommandId::OpenRemoteFiles => {
                self.open_remote_drawer_launcher(cx);
            }
            CommandId::OpenTagManager => {
                self.open_tag_manager(None, cx);
            }
            CommandId::OpenRecycleBin => {
                self.open_recycle_page_local(cx);
            }
            CommandId::BatchRenameSelected => {
                self.request_item_rename(fm_contracts::CommandOrigin::Menu, cx);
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
            CommandId::OpenSettings => {
                self.open_settings(cx);
            }
            CommandId::RelaunchAsAdmin => {
                self.relaunch_as_administrator(cx);
            }
            CommandId::OpenDiagnosticsConsole => {
                self.open_diagnostics_console(cx);
            }
            CommandId::ToggleDebugMode => {
                let on = crate::debug_console::toggle_debug_mode();
                self.operation_notice(
                    if on {
                        tr("已开启详细调试模式（日志实时落盘，可在「诊断与调试台」一键导出）").into()
                    } else {
                        tr("已关闭详细调试落盘模式").into()
                    },
                    cx,
                );
            }
            CommandId::ExportDiagnosticsReport => {
                self.export_diagnostics_report(cx);
            }
            CommandId::SwitchToFrecencyJump => {}
        }
    }

    fn copy_variant_with_notice(
        &mut self,
        path: &Path,
        variant: CopyVariant,
        label: &'static str,
        cx: &mut Context<Self>,
    ) {
        let text = format_copy_variant(path, variant);
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        self.operation_notice(fm_settings::localization::format("{label}：{path}", &[("label", tr(label).into()), ("path", text)]), cx);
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
        self.operation_notice(fm_settings::localization::format("正在后台解压 {name}…", &[("name", name.to_string())]), cx);
        let task = cx
            .background_executor()
            .spawn(async move { archive_extract::extract_zip(&zip_path, mode, &Cancel::default()) });
        cx.spawn(async move |host, cx| {
            let outcome = task.await;
            let _ = host.update(cx, |host, cx| {
                match outcome {
                    Ok(summary) => {
                        host.operation_notice(
                            fm_settings::localization::format("解压完成：共 {count} 个文件 → {destination}", &[
                                ("count", summary.files_extracted.to_string()),
                                ("destination", summary.destination.file_name().unwrap_or(summary.destination.as_os_str())
                                    .to_string_lossy().into_owned()),
                            ]),
                            cx,
                        );
                        host.refresh_active(cx);
                    }
                    Err(err) => {
                        host.operation_error(fm_settings::localization::format("解压失败：{err}", &[("err", err.to_string())]), cx);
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
        let focus = self.command_palette.input.read(cx).focus.clone();
        if !focus.is_focused(window) {
            window.focus(&focus);
        }
        let t = self.theme.read(cx).clone();
        let divider = ui_style::blend(t.border, t.panel, 0.48);
        let hover_bg = ui_style::blend(t.accent, t.panel, 0.08);
        let selected_bg = ui_style::blend(t.accent, t.panel, 0.14);
        let seg_track = ui_style::blend(t.border, t.panel, 0.28);
        let query = self.command_palette.input.read(cx).buffer.text.clone();
        let has_query = !query.trim().is_empty();
        let mode = self.command_palette.mode;

        #[derive(Clone)]
        enum RowAction {
            Command(CommandId),
            Tool(fm_settings::external_tools::Tool, fm_contracts::LocatedFile),
            Jump(PathBuf),
            Tag(i64),
        }

        struct DisplayRow {
            group: &'static str,
            glyph: Glyph,
            title: SharedString,
            subtitle: SharedString,
            badge: SharedString,
            state_pill: Option<(&'static str, bool)>,
            action: RowAction,
        }

        let command_row = |cmd: PaletteCommand| DisplayRow {
            group: if has_query { "" } else { cmd.group },
            glyph: cmd.glyph,
            title: tr(cmd.title).into(),
            subtitle: tr(cmd.subtitle).into(),
            badge: cmd.shortcut.into(),
            state_pill: cmd.state_pill,
            action: RowAction::Command(cmd.id),
        };

        let mut rows: Vec<DisplayRow> = Vec::new();
        let trimmed_query = query.trim();
        if let Some(tag_filter) = trimmed_query.strip_prefix('#') {
            let tag_q = tag_filter.trim();
            let mut matched_tags: Vec<(i32, i64, String)> = self
                .tag_catalog_entries()
                .into_iter()
                .filter_map(|(id, name, _)| {
                    let score = if tag_q.is_empty() { 1 } else { fuzzy_score(tag_q, &name)? };
                    Some((score, id, name))
                })
                .collect();
            matched_tags.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.cmp(&b.2)));
            for (_, id, name) in matched_tags.into_iter().take(36) {
                rows.push(DisplayRow {
                    group: "文件标签",
                    glyph: Glyph::Tag,
                    title: format!("#{name}").into(),
                    subtitle: tr("打开此标签下的所有文件").into(),
                    badge: tr("标签").into(),
                    state_pill: None,
                    action: RowAction::Tag(id),
                });
            }
        } else {
        match mode {
            PaletteMode::Commands => {
                if let Some(file)=self.single_tool_file(){
                    for tool in crate::external_tools::actions(std::slice::from_ref(&file),cx) {
                        let label=tool.label();
                        if has_query && fuzzy_score(trimmed_query,&format!("{label} {} {}",tool.kind.label(),tool.extensions)).is_none(){continue}
                        rows.push(DisplayRow{
                            group:if has_query {""} else {tr("tool.title")},glyph:crate::external_tools::glyph(&tool),title:label.into(),
                            subtitle:tool.kind.label().into(),badge:crate::external_tools::shortcut(&tool).unwrap_or_default().into(),
                            state_pill:None, action:RowAction::Tool(tool,file.clone()),
                        });
                    }
                }
                let all = self.palette_commands(cx);
                if !has_query {
                    for cmd in all.into_iter().filter(|c| !c.search_only) {
                        rows.push(command_row(cmd));
                    }
                } else {
                    let mut matched: Vec<(i32, PaletteCommand)> = all
                        .into_iter()
                        .filter_map(|cmd| {
                            let hay = format!("{} {} {} {} {}", tr(cmd.title), cmd.title, cmd.subtitle, cmd.keywords, tr(cmd.subtitle));
                            let score = fuzzy_score(&query, &hay)?;
                            Some((score, cmd))
                        })
                        .collect();
                    matched.sort_by(|a, b| b.0.cmp(&a.0));
                    for (_, cmd) in matched {
                        rows.push(command_row(cmd));
                    }
                }
            }
            PaletteMode::FrecencyJump => {
                for cand in self.palette_jump_candidates(&query, cx) {
                    rows.push(DisplayRow {
                        group: if has_query { "" } else { cand.group },
                        glyph: Glyph::Folder,
                        title: cand.label.into(),
                        subtitle: compact_path_display(&cand.path).into(),
                        badge: tr(cand.badge).into(),
                        state_pill: None,
                        action: RowAction::Jump(cand.path),
                    });
                }
            }
        }
        }

        let total = rows.len();
        if total > 0 && self.command_palette.selected >= total {
            self.command_palette.selected = total - 1;
        }
        let active_idx = self.command_palette.selected;

        let actions: Vec<_> = rows.iter().map(|row| row.action.clone()).collect();

        let mut list = div()
            .id("command-palette-list")
            .track_scroll(&self.command_palette.scroll)
            .w_full()
            .max_h(px(368.))
            .overflow_y_scroll()
            .px(px(8.))
            .py(px(6.))
            .flex()
            .flex_col()
            .gap(px(2.));

        if rows.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .py(px(36.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .child(ui_style::glyph(Glyph::Search, 20., t.muted))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(t.muted))
                            .child(if mode == PaletteMode::Commands {
                                tr("没有找到匹配的命令")
                            } else {
                                tr("没有找到匹配的文件夹")
                            }),
                    ),
            );
        } else {
            let mut last_group = "";
            for (idx, row) in rows.into_iter().enumerate() {
                if !row.group.is_empty() && row.group != last_group {
                    last_group = row.group;
                    list = list.child(
                        div()
                            .w_full()
                            .px(px(10.))
                            .pt(px(if idx == 0 { 2. } else { 8. }))
                            .pb(px(3.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.muted))
                            .child(tr(row.group)),
                    );
                }
                let selected = idx == active_idx;
                let is_jump = matches!(row.action, RowAction::Jump(_));
                let new_tab_path = match &row.action {
                    RowAction::Jump(p) => Some(p.clone()),
                    RowAction::Command(_) | RowAction::Tag(_) | RowAction::Tool(..) => None,
                };
                let icon_color = if selected { t.accent } else { t.muted };
                let row_hover_bg = hover_bg;
                let keycap_bg = ui_style::blend(t.border, t.panel, 0.25);

                let text_col: AnyElement = if is_jump {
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
                                .text_size(px(13.5))
                                .text_color(rgb(t.text))
                                .child(row.title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.5))
                                .text_color(rgb(t.muted))
                                .child(row.subtitle),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .text_size(px(13.))
                                .text_color(rgb(t.text))
                                .child(row.title),
                        )
                        .child(
                            div()
                                .flex_1().min_w_0().overflow_hidden()
                                .text_color(rgb(t.muted))
                                .child(crate::ui_elided_label::label(row.subtitle, 12., crate::ui_elided_label::Elide::Tail)
                                    .with_clipped_tooltip(Some(&t))),
                        )
                        .into_any_element()
                };

                let tip_theme = t.clone();
                let row_el = div()
                    .id(("palette-item", idx))
                    .relative()
                    .w_full()
                    .pl(px(12.))
                    .pr(px(10.))
                    .py(px(if is_jump { 7. } else { 8. }))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(selected, |d| {
                        d.bg(rgb(selected_bg)).child(
                            div()
                                .absolute()
                                .left(px(3.))
                                .top(px(7.))
                                .bottom(px(7.))
                                .w(px(3.))
                                .rounded_full()
                                .bg(rgb(t.accent)),
                        )
                    })
                    .when(!selected, |d| d.hover(move |s| s.bg(rgb(row_hover_bg))))
                    .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| match &row.action {
                        RowAction::Command(id) => host.execute_palette_command(*id, window, cx),
                        RowAction::Tool(tool,file) => {
                            host.close_command_palette(window,cx);
                            if host.single_tool_file().as_ref()==Some(file){host.run_tool(tool.clone(),vec![file.clone()],cx);}
                        }
                        RowAction::Jump(dir) => {
                            let new_tab = event.modifiers().control;
                            host.navigate_jump_dir(dir.clone(), new_tab, window, cx);
                        }
                        RowAction::Tag(tag_id) => {
                            host.close_command_palette(window, cx);
                            host.open_tag_results(*tag_id, cx);
                        }
                    }))
                    .child(
                        div()
                            .size(px(26.))
                            .flex_none()
                            .rounded(px(7.))
                            .bg(rgba((t.accent << 8) | if selected { 0x24 } else { 0x10 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui_style::glyph(row.glyph, 13.5, icon_color)),
                    )
                    .child(text_col)
                    .when_some(row.state_pill, |d, (label, on)| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(999.))
                                .bg(if on {
                                    rgba((t.accent << 8) | 0x1e)
                                } else {
                                    rgb(keycap_bg).into()
                                })
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(if on { t.accent } else { t.muted }))
                                .child(tr(label)),
                        )
                    })
                    .when_some(new_tab_path.filter(|_| selected), |d, dir| {
                        d.child(
                            div()
                                .id(("palette-newtab", idx))
                                .size(px(24.))
                                .flex_none()
                                .rounded(px(6.))
                                .bg(rgb(keycap_bg))
                                .hover(move |s| s.bg(rgba((t.accent << 8) | 0x26)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(move |_, cx| {
                                    cx.new(|_| ui_style::Hint {
                                        text: tr("在新标签页打开 · Ctrl+Enter").into(),
                                        theme: tip_theme.clone(),
                                    })
                                    .into()
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |host, _, window, cx| {
                                    host.navigate_jump_dir(dir.clone(), true, window, cx);
                                    cx.stop_propagation();
                                }))
                                .child(ui_style::glyph(Glyph::Add, 12., t.accent)),
                        )
                    })
                    .when(!row.badge.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(5.))
                                .bg(rgb(keycap_bg))
                                .text_size(px(11.))
                                .font(ui_style::mono_font(&t))
                                .text_color(rgb(t.muted))
                                .child(row.badge),
                        )
                    });
                list = list.child(row_el);
            }
        }

        let commands = 1;
        let folders = 2;
        let modes = ui_style::ChoiceGroup::new(
            "command-palette-mode",
            Some(if mode == PaletteMode::Commands { commands } else { folders }),
            &t,
        ).segmented_track();
        let seg_btn = |key, target: PaletteMode, label: &'static str| {
            let active = mode == target;
            let button = ui_style::choice_segment_item(&t, ui_style::ChoiceCardState {
                selected: active, enabled: true,
            })
                .id(("palette-mode", key))
                .h(px(24.))
                .min_w(px(46.))
                .px(px(10.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .on_click(cx.listener(move |host, _, window, cx| {
                    if host.command_palette.mode != target {
                        host.open_command_palette(target, window, cx);
                    }
                }))
                .child(tr(label));
            modes.item(key, button)
        };

        let keycap = |k: &'static str| {
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(rgb(seg_track))
                .font(ui_style::mono_font(&t))
                .text_size(px(10.5))
                .text_color(rgb(t.text))
                .child(k)
        };

        let card_radius = ui_style::CornerRadii::new(&t).surface;
        let card = div()
            .id("filesmate-command-palette-card")
            .w(px(600.))
            .max_w_full()
            .rounded(px(card_radius))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.78)))
            .bg(ui_style::role_surface(&t, ui_style::SurfaceRole::Floating))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal))
            .font(ui_style::font(&t))
            .text_size(px(t.font_size))
            .text_color(rgb(t.text))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "enter" || host.command_palette.input.read(cx).buffer.marked.is_some() {
                    return;
                }
                if !event.is_held {
                    match actions.get(host.command_palette.selected) {
                        Some(RowAction::Command(id)) => host.execute_palette_command(*id, window, cx),
                        Some(RowAction::Tool(tool,file)) => {
                            host.close_command_palette(window,cx);
                            if host.single_tool_file().as_ref()==Some(file){host.run_tool(tool.clone(),vec![file.clone()],cx);}
                        }
                        Some(RowAction::Jump(path)) => host.navigate_jump_dir(
                            path.clone(), event.keystroke.modifiers.control, window, cx),
                        Some(RowAction::Tag(tag_id)) => {
                            host.close_command_palette(window, cx);
                            host.open_tag_results(*tag_id, cx);
                        }
                        None => {}
                    }
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        host.close_command_palette(window, cx);
                        cx.stop_propagation();
                    }
                    "down" => {
                        if total > 0 {
                            host.command_palette.selected = (host.command_palette.selected + 1) % total;
                            host.command_palette
                                .scroll
                                .scroll_to_item(host.command_palette.selected);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    "up" => {
                        if total > 0 {
                            host.command_palette.selected =
                                (host.command_palette.selected + total - 1) % total;
                            host.command_palette
                                .scroll
                                .scroll_to_item(host.command_palette.selected);
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }
                    "tab" if !event.is_held => {
                        let next = if mode == PaletteMode::Commands {
                            PaletteMode::FrecencyJump
                        } else {
                            PaletteMode::Commands
                        };
                        host.open_command_palette(next, window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            // Sleek single-row Spotlight search header with integrated segmented mode toggle
            .child(
                div()
                    .w_full()
                    .h(px(50.))
                    .px(px(14.))
                    .border_b_1()
                    .border_color(rgb(divider))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ui_style::glyph(
                        if mode == PaletteMode::Commands {
                            Glyph::Search
                        } else {
                            Glyph::Folder
                        },
                        16.,
                        t.accent,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .child(self.command_palette.input.clone()),
                    )
                    .when(has_query, |d| {
                        d.child(
                            div()
                                .id("palette-clear-query")
                                .size(px(22.))
                                .flex_none()
                                .rounded_full()
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(rgb(seg_track)))
                                .on_click(cx.listener(|host, _, _, cx| {
                                    host.command_palette.input.update(cx, |i, cx| {
                                        i.buffer.text.clear();
                                        i.buffer.selection = 0..0;
                                        i.buffer.anchor = 0;
                                        cx.notify();
                                    });
                                }))
                                .child(ui_style::glyph(Glyph::Close, 11., t.muted)),
                        )
                    })
                    .child(modes.finish(
                        div()
                            .flex_none()
                            .p(px(2.))
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(seg_btn(commands, PaletteMode::Commands, "命令"))
                            .child(seg_btn(folders, PaletteMode::FrecencyJump, "直达")),
                    )),
            )
            .child(list)
            // Sleek footer bar matching Launcher design language
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .px(px(14.))
                    .border_t_1()
                    .border_color(rgb(divider))
                    .rounded_bl(px(card_radius - 1.))
                    .rounded_br(px(card_radius - 1.))
                    .bg(ui_style::surface(&t, t.raised))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(rgb(t.muted))
                    .child(fm_settings::localization::format("共 {total} 项", &[("total", total.to_string())]))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex().items_center().gap(px(4.)).child(keycap("Enter")).child(if mode == PaletteMode::Commands { tr("执行") } else { tr("跳转") }))
                            .when(mode == PaletteMode::FrecencyJump, |d| {
                                d.child(div().flex().items_center().gap(px(4.)).child(keycap("Ctrl+Enter")).child(tr("新标签")))
                            })
                            .child(div().flex().items_center().gap(px(4.)).child(keycap("Tab")).child(tr("切换")))
                            .child(div().flex().items_center().gap(px(4.)).child(keycap("Esc")).child(tr("关闭"))),
                    ),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(64.))
                .px(px(16.))
                .flex()
                .items_start()
                .justify_center()
                .bg(rgba(0x0000002c))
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

#[cfg(all(test, windows))]
#[path = "command_palette_focus_test.rs"]
mod focus_test;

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
    fn home_excludes_pins_and_aliases_before_applying_the_limit() {
        let now = 1_700_000_000;
        let visit = |path: &str, visits, age| FrecencyEntry {
            path: PathBuf::from(path), visits, last_ts: now - age,
        };
        let entries = [
            visit(r"C:\Pinned", 100., 30), visit(r"C:\Older", 8., 86400 * 12),
            visit(r"C:\Work", 3., 120), visit(r"C:\WORK\", 2., 40),
            visit(r"D:\Work", 3., 90), visit("relative", 200., 10),
        ];
        let pins = HashSet::from([fm_contracts::path_key(Path::new(r"\\?\C:\PINNED\"))]);
        assert_eq!(home_folders(&entries, now, pins.clone(), 3), vec![
            (PathBuf::from(r"D:\Work"), (now - 90) * 1000),
            (PathBuf::from(r"C:\Work"), (now - 120) * 1000),
            (PathBuf::from(r"C:\Older"), (now - 86400 * 12) * 1000),
        ]);
        assert!(home_folders(&entries[..1], now, pins, 20).is_empty());
        assert!(home_folders(&[], now, HashSet::new(), 20).is_empty());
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
