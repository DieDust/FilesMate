//! Settings-local search with typed destinations and an anchored results list.
use super::{appearance::{SettingsActionState, SettingsUi}, category::Category};
use crate::{Browser, semantic, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::localization::tr;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Destination {
    category: Category,
    card: Option<&'static str>,
    control: Option<u64>,
}

#[derive(Clone)]
struct Reveal {
    destination: Destination,
    focus: FocusHandle,
    phase: RevealPhase,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RevealPhase {
    Position,
    Focus,
    Active,
}

impl State {
    // Use the same post-layout scroll and focus pass when a card changes height.
    pub(super) fn reveal_card(&mut self, category: Category, card: &'static str, control: Option<u64>, focus: FocusHandle) {
        self.reveal = Some(Reveal {
            destination: Destination { category, card: Some(card), control },
            focus, phase: RevealPhase::Position,
        });
    }
}

#[derive(Default)]
pub(crate) struct State {
    selection: Option<(String, usize)>,
    dismissed: Option<String>,
    reveal: Option<Reveal>,
    scroll: ScrollHandle,
}

impl State {
    pub(crate) fn cancel_reveal(&mut self) {
        self.reveal = None;
    }
}

#[derive(Clone)]
struct Item {
    id: u64,
    title: String,
    words: &'static str,
    destination: Destination,
}

pub(super) const STARTUP_OPENING_REVEAL: &str = "settings-startup-opening";
pub(super) const HOME_SWITCHES_REVEAL: &str = "settings-home-switches";
pub(crate) const PAGE_HEADING: &str = "settings-page-title";
pub(super) const SEARCH_SCOPE: &str = "settings-search-scope";
pub(super) const BODY_SNIPPETS: &str = "settings-body-snippets";
pub(super) const SEARCH_RESULT_ORDER: &str = "search-result-order";
pub(super) const REDUCE_MOTION: &str = "settings-reduce-motion";
pub(super) const FOLDER_TRANSITION: &str = "settings-folder-transition";
pub(super) const APPLICATION_SCALE: &str = "settings-application-scale";
pub(super) const ALPHABET: &str = "settings-alphabet";
pub(super) const RECURSIVE_DEPTH: &str = "settings-recursive-depth";
pub(crate) const NATIVE_CONTEXT_MENU: &str = "settings-native-context-menu";
pub(crate) const NATIVE_CONTEXT_MENU_LABEL: &str = "使用 Windows 原版右键菜单";
pub(crate) const NATIVE_CONTEXT_MENU_CONTROL: u64 = 75104;

const SETTINGS: &[(&str, &str, Category, &str, Option<u64>)] = &[
    ("恢复上次会话", "恢复 启动 标签页 会话 startup restore tabs session", Category::General, STARTUP_OPENING_REVEAL, Some(53401)),
    ("软件更新", "版本 检查更新 立即更新 新版详情 更新日志 自动更新 自动检查 重试下载 代理 镜像 檢查更新 新版詳情 更新日誌 重試下載 GitHub proxy mirror updates check for updates update now update details retry download release notes 今すぐ更新 更新を確認 更新の詳細 再ダウンロード 更新履歴", Category::General, "settings-software-update", Some(897641)),
    ("主题与皮肤", "浅色 深色 森林 theme dark light skin", Category::Appearance, "settings-appearance", None),
    ("字体与字号", "字体 字号 文字 名称 详情 font size", Category::Appearance, "settings-font", None),
    ("减少动态效果", "动效 动画 减少动态 motion animation reduce", Category::Appearance, REDUCE_MOTION, Some(52363)),
    ("ui.folder_transition.title", "目录切换 文件夹过渡 动效 folder directory transition animation 資料夾切換 フォルダー 切り替え", Category::Appearance, FOLDER_TRANSITION, Some(52364)),
    ("窗口材质", "背景 透明度 opacity material", Category::Appearance, "settings-material", None),
    ("排序", "升序 降序 名称 大小 修改 类型 sort order", Category::Files, "settings-file-order", None),
    ("悬停时显示文件完整路径", "文件 文件夹 悬浮 提示 全路径 hover tooltip full path", Category::Files, "settings-full-path-hover", Some(52155)),
    ("配置备份", "备份 保存 backup config save", Category::Files, "settings-config-backup", None),
    ("profile.backup.export", "导出配置 导出设置 导出备份 备份与恢复 配置 备份 匯出 匯出設定 設定 バックアップ エクスポート migration export settings backup", Category::Diagnostics, "diagnostics-backup", Some(913_220)),
    ("profile.backup.import", "恢复 还原 匯入 設定 復元 インポート restore import migration", Category::Files, "settings-config-backup", Some(913_221)),
    ("搜索默认范围", "搜索 默认 范围 当前 子树 全局 search scope", Category::SearchIndex, SEARCH_SCOPE, None),
    ("正文命中行数", "正文 内容 索引 摘要 文本 snippets content body", Category::SearchIndex, BODY_SNIPPETS, Some(56871)),
    ("递归默认层数", "深度 层数 展开 recursive depth", Category::ViewPreview, RECURSIVE_DEPTH, Some(533)),
    ("字母定位", "A-Z 字母索引 字母表 拼音 首字母 悬停展开 始终展开 自动隐藏 關閉字母定位 懸停展開 一直展開 マウスを乗せて展開 常に展開 alphabet letter index expand on hover always expanded", Category::ViewPreview, ALPHABET, Some(717_119)),
    ("alphabet.hide_in_split", "字母定位 字母索引 字母表 分窗 分栏 alphabet split panes", Category::ViewPreview, super::view_page::ALPHABET_SPLIT, Some(717_124)),
    ("tool.title", "自定义命令 第三方应用集成 快捷编辑 右键菜单 外部预览 自訂命令 外部預覽 快速編輯 カスタムコマンド 外部アプリ プレビュー custom command app integration external preview editor actions context menu shortcut CitePix OCR QuickLook PotPlayer", Category::ViewPreview, "settings-external-tools", Some(5_910_001)),
    ("快速预览", "空格 space preview quicklook", Category::ViewPreview, "settings-quick-preview", Some(53989)),
    ("详情与搜索结果列", "列 详情 结果 位置 创建 扩展 属性 路径 columns", Category::ViewPreview, "settings-column-order", None),
    ("高级标签页", "固定标签页 锁定标签页 非活动标签页 二级标签页 分栏标签页 advanced tabs pin inactive panes", Category::General, "settings-advanced-tabs", Some(53414)),
    ("workspace.pane_title.limit", "二级标签页 分栏标签标题 高級分頁 字符上限 标签宽度 タブ幅 advanced pane tab title length", Category::General, "settings-pane-tab-title-limit", Some(53416)),
    ("workspace.tab_title.limit", "顶栏 顶部 标题长度 分頁標題 字符上限 标签宽度 タブ幅 top tab title length", Category::General, "settings-tab-title-limit", Some(53419)),
    ("启动时打开", "启动 啟動 起動 打开指定文件夹 恢复上次会话 startup launch open at startup", Category::General, STARTUP_OPENING_REVEAL, None),
    ("启动与主页", "启动 啟動 起動 主页 首页 startup launch home", Category::General, "settings-startup", None),
    ("指定文件夹", "启动目录 启动文件夹 啟動資料夾 startup directory specific folder", Category::General, STARTUP_OPENING_REVEAL, Some(53402)),
    ("ui.scale.title", "缩放 应用缩放 显示比例 scale display zoom", Category::Appearance, APPLICATION_SCALE, Some(58760)),
    ("workspace.tabs.show_icons", "标签页图标 标签页logo 隐藏图标 文件夹图标 分頁圖示 タブのアイコン show tab icons hide tab icons tab logo", Category::General, "settings-tab-icons", Some(53422)),
    ("workspace.sidebar.pinned_grid", "侧栏 已固定 横排 横向排列 网格 平铺 纵向列表 横向网格 側欄 釘選 橫向排列 直向清單 橫向網格 ピン留め グリッド 横に並べる 縦リスト 横並びグリッド pinned grid vertical list horizontal grid pins sidebar arc", Category::General, "settings-pinned-grid", Some(53421)),
    ("workspace.tabs.wheel_switch", "滚轮 捲動 切换 标签页 タブ ホイール scroll mouse wheel switch tabs", Category::General, "settings-tab-wheel", Some(53418)),
    ("opening.blank_parent", "空白 双击 上一级 上層 上の階層 余白 double click blank parent folder", Category::Files, "settings-blank-parent", Some(53438)),
    ("搜索结果排序", "类型 优先级 扩展名 副檔名 拡張子 sort type priority extension", Category::SearchIndex, SEARCH_RESULT_ORDER, Some(87628)),
    (NATIVE_CONTEXT_MENU_LABEL, "菜单 原版 原生 系统菜单 默认右键菜单 Windows 资源管理器 右鍵選單 右クリック コンテキスト メニュー native classic default context menu", Category::Toolbar, NATIVE_CONTEXT_MENU, Some(NATIVE_CONTEXT_MENU_CONTROL)),
    (crate::quick_hotkey::LAUNCHER_LABEL, "关闭启动器 禁用启动器 独立搜索 托盘 全局快捷键 Alt Space search launcher disable launch", Category::General, crate::quick_hotkey::LAUNCHER_SETTING, Some(crate::quick_hotkey::LAUNCHER_CONTROL)),
    ("窗口与标签页", "打开文件夹的位置 当前标签页 后台标签 新标签 新窗口 关闭标签页后 最近关闭记录 标签页长度 窗口 缩略 window open folder tab length recently closed", Category::General, "settings-window", None),
    ("托盘与后台", "托盘与后台 关闭窗口后继续后台运行 合成运行 合并运行 关闭到托盘 关闭时隐藏到托盘 关闭文件夹窗口后保留搜索启动器 保留搜索窗口 后台搜索 点击托盘图标时 恢复窗口 打开主程序 打开启动器 tray background close restore keep search available after closing the file manager open search launcher", Category::General, "settings-tray", Some(53405)),
    ("显示托盘图标", "隐藏托盘图标 通知区域 系統匣 トレイアイコン 通知領域 hide tray icon notification area", Category::General, "settings-tray", Some(super::general::SHOW_TRAY_ICON_CONTROL)),
    ("侧栏固定文件夹", "桌面 下载 文档 图片 音乐 视频 侧栏 已固定 sidebar pinned folders desktop downloads documents", Category::General, "settings-startup", None),
    ("系统", "开机启动 随系统启动 登录时启动 默认文件管理器 接管资源管理器 默认资源管理器 桌面回收站 預設檔案總管 桌面資源回收筒 既定のファイルマネージャー デスクトップのごみ箱 硬件渲染 GPU 系统文件对话框助手 system start at sign-in explorer default file manager desktop recycle bin hardware rendering dialog companion", Category::General, "settings-system-toggles", None),
    ("git.enabled", "Git 版本控制 版本管理 分支 仓库 儲存庫 變更 暂存 提交 バージョン管理 ブランチ リポジトリ コミット version control branch repository commit", Category::General, crate::git_integration::SETTING, Some(crate::git_integration::TOGGLE)),
    ("mcp.client.title", "MCP 权限 只读 可读写 自动新建文件夹 自动复制 自动移动 自动重命名 自动操作范围 所有本地磁盘 限定文件夹 取消限制 唯讀 可讀寫 自動新增資料夾 自動複製 自動移動 自動重新命名 限定資料夾 本機磁碟 Read and write limit to folder remove limit all local drives auto-copy auto-move auto-rename auto-create folders 読み書き 自動操作 ローカルドライブ フォルダー 制限を解除 コピー 移動 名前の変更 安全操作 自动操作 允许移入回收站 删除 确认 權限 安全操作 自動操作 資源回收筒 刪除 permissions safety recycle delete confirmation automatic アクセス権 安全操作 自動操作 削除 ごみ箱 Skill Skills Codex Claude Code Cursor OpenCode WorkBuddy Antigravity Gemini Copilot VS Code connect disconnect install detect read only 一键接入 自动检测 客户端 只读 解除连接 技能 一鍵連接 自動偵測 用戶端 唯讀 解除連線 クライアント 自動検出 接続 解除 読み取り専用 スキル", Category::Mcp, "settings-mcp-clients", Some(897690)),
    ("mcp.section_title", "MCP 外部 AI 客户端 接入 工具 协议 自动化 窗口连接 配置 复制 只读 Claude Cursor Codex Antigravity external AI client model context protocol bridge automation copy config read-only 人工智慧 智慧 ツール 設定", Category::Mcp, crate::mcp::ui::SETTINGS_CARD_ID, Some(crate::mcp::ui::BRIDGE_TOGGLE_ID)),
    (crate::dialog_companion::SETTING_LABEL, "对话框 助手 接管 打开 保存 另存为 选择文件夹 文件选择器 dialog companion open save file picker folder picker select folder choose directory 資料夾 選擇資料夾 フォルダー選択 ファイル選択 ダイアログ", Category::General, crate::dialog_companion::SETTING_ID, Some(crate::dialog_companion::SETTING_CONTROL)),
    (crate::dialog_companion::AUTO_HANDOFF_LABEL, "自动 切换 接管 浏览器 替换 文件对话框 停靠栏 auto handoff replace dialog automatic file picker folder picker system dialog 自動切換 系統對話方塊 ダイアログ 自動切り替え", Category::General, crate::dialog_companion::AUTO_HANDOFF_SETTING_ID, Some(crate::dialog_companion::AUTO_HANDOFF_SETTING_CONTROL)),
    ("提醒与语言", "界面语言 简体中文 繁体中文 日语 英语 任务完成提醒 操作完成提示 快速设置 新版功能介绍 language notifications task completed", Category::General, "settings-language", None),
    ("快速设置", "开始设置 首次设置 首次启动 第一次使用 新手引导 quick setup getting started onboarding welcome", Category::General, "settings-language", Some(53514)),
    ("界面", "文件图标 系统图标 统一图标 檔案圖示 系統圖示 ファイルアイコン システムアイコン 布局 密度 去除动画 行高 导航 sidebar interface file icons system icons density", Category::Appearance, "settings-interface", None),
    ("皮肤", "颜色 色彩 强调色 自定义主题 皮肤库 兼容主题 外觀主題 スキン Windows 11 skin palette accent customize", Category::Appearance, "settings-appearance", None),
    ("打开与重命名", "文件打开方式 文件夹打开方式 双击 单击 再次单击名称重命名 保留文件扩展名 名称主体 open rename single double click preserve extension", Category::Files, "settings-opening", None),
    ("文件操作", "同名项目处理 文件冲突 每次询问 跳过 保留两者 自动替换 显示操作进度 删除 回收站 确认 直接永久删除 永久删除前确认 操作完成提示 右下角操作卡片 通知 显示操作通知 file operations conflicts copy move delete overwrite progress notification cards", Category::Files, "settings-file-operations", None),
    ("新建类型", "新建 文件类型 文件模板 扩展名 默认文件名 new file types templates", Category::Files, "settings-new-types", None),
    ("备份与安全", "替换副本 本地替换副本 自动备份配置 配置备份 导入 恢复 backup safety configuration restore import", Category::Files, "settings-config-backup", None),
    ("默认视图", "默认布局 详细信息 列表 图标 平铺 默认排序 显示隐藏文件 文件夹视图记忆 排序 列宽 视图模式 default view layout remember folder view", Category::ViewPreview, "settings-default-view", None),
    ("文件列表", "文件名 显示列 修改日期 创建日期 大小 类型 状态 自动名称列宽 行高 列宽 扩展名 file list rows columns name width", Category::ViewPreview, "settings-view-options", None),
    ("显示列", "文件列 大小 名称 类型 标签 修改日期 创建日期 隐藏列 自动名称列宽 visible columns modified created auto width", Category::ViewPreview, "settings-column-visibility", None),
    ("其他显示方式", "交替行 斑马线 隔行 树形引导线 字母导航 alternating stripes tree guides", Category::ViewPreview, "settings-other-view", None),
    ("缩略图", "封面 缩略图大小 图标网格 裁剪 适应 图片 视频 folder cover thumbnails crop fit CAD SOLIDWORKS SLDPRT SLDASM SLDDRW DWG DXF STEP STL PDF EPUB Office PSD RAW SVG font audio cover thumbnail 文档 音频 字体 图纸 音訊 文件 字型 圖紙 縮圖 封面 アルバム サムネイル 文書 図面 音声 フォント", Category::ViewPreview, "settings-thumbnails", None),
    ("递归视图", "子文件夹 递归层数 展开 子目录 文件树 recursive tree subfolders", Category::ViewPreview, "settings-recursive", None),
    ("preview.media.autoplay", "媒体 音频 视频 空格预览 自动播放 quick preview media autoplay", Category::ViewPreview, "settings-quick-preview", Some(53989)),
    ("搜索快捷键", "搜索窗口 启动器 全局快捷键 热键 Alt Space launcher search hotkey", Category::SearchIndex, "settings-search-launcher", None),
    ("settings.search.hotkey.game_mode", "游戏模式 全屏游戏 全屏应用 启动器 免打扰 快捷键 热键 遊戲模式 全螢幕 快速鍵 熱鍵 勿擾 啟動器 ゲームモード 全画面 フルスクリーン ホットキー ランチャー game mode gaming fullscreen full screen launcher hotkey shortcut do not disturb", Category::SearchIndex, "settings-search-launcher", Some(53650)),
    ("关闭启动器时清空搜索框", "清除输入 保留搜索文字 关闭启动器 clear search text keep query on close", Category::SearchIndex, "settings-search-launcher", Some(53649)),
    ("搜索行为", "搜索建议 搜索历史 包含可执行文件 高级查询 区分大小写 匹配完整路径 正则表达式 增强语法 search suggestions history executables case sensitive paths regex", Category::SearchIndex, "settings-query", None),
    ("磁盘索引", "索引位置 索引范围 索引目录 索引文件夹 NTFS 索引服务 修复服务 授权 索引服務 修復服務 授權 service permission repair インデックスサービス 修復 権限 内容索引 排除目录 白名单 追踪白名单 自动降噪 自动排除 高频降噪 重建 索引刷新 NAS SMB UNC 网络盘 网络共享 映射盘 离线索引 disk index locations indexing folders exclusions whitelist allowlist auto mute churn auto pause tracking network share mapped drive 排除資料夾 追蹤白名單 暫停追蹤 フォルダー 除外 許可リスト 一時停止 ネットワーク共有", Category::SearchIndex, "settings-index-locations", None),
    ("构建状态与位置管理", "索引状态 索引进度 故障恢复 重启索引服务 rebuild index status index service recovery", Category::SearchIndex, "settings-index-status", None),
    ("右键菜单", "菜单编辑 Windows扩展 更多操作 第三方 集成 显示完整 Windows 菜单 context menu edit context commands extensions", Category::Toolbar, "toolbar-context-menu", None),
    ("compat.title", "应用兼容性 兼容模式 应用规则 暂停启动器快捷键 插件 另存为 系统对话框 应用例外 應用程式相容性 應用程式規則 暫停啟動器快速鍵 外掛 另存新檔 系統對話方塊 app compatibility per-app override plugins native file dialogs pause launcher shortcut save as exceptions SOLIDWORKS sldworks.exe CAD アプリの互換性 プラグイン 例外 ファイルダイアログ ランチャーのショートカット 名前を付けて保存", Category::General, "settings-app-compat", Some(5_870_000)),
    ("新版功能介绍", "新版功能介绍 新版功能介紹 What's new release notes 新機能", Category::General, "settings-language", Some(53512)),
];

fn normalized_query(text: &str) -> String {
    text.trim().to_lowercase()
}

fn results(query: &str) -> Vec<Item> {
    if query.is_empty() || query.chars().count() > 256 { return Vec::new(); }
    let pages = Category::NAVIGATION.into_iter().map(|category| Item {
        id: 61100 + category.index() as u64,
        title: category.title().into(),
        words: match category {
            Category::Bookmarks => "bookmarks favorites 收藏夹 收藏 書籤 书签栏 管理书签 固定文件夹 新建书签文件夹 快速访问",
            Category::Tags => "管理标签 分类 标签颜色 标签分组 新建标签 新建类别 标签图标 新增標籤 新增類別 標籤圖示 タグを作成 カテゴリを作成 アイコン new tags labels category icon color",
            Category::History => "操作记录 记录打开历史 访问记录 最近使用 历史记录搜索范围 删除记录 history",
            Category::Shortcuts => "快捷键 键盘 快捷鍵 按鍵 ショートカット keyboard shortcuts hotkeys F1 F2 F3 F4 按键冲突 重置快捷键",
            Category::Devices => "设备 传输 快传 局域网 LocalSend QUIC 远端 黑名单 白名单 WebDAV SFTP 二维码 共享 devices transfers share lan quick transfer remote server qr code 设备与传输 裝置與傳輸 デバイスと転送 共有",
            Category::Mcp => "MCP 外部 AI 客户端 接入 工具 协议 自动化 窗口连接 配置 复制 只读 Claude Cursor Codex Antigravity model context protocol bridge automation 人工智慧 ツール 連携",
            Category::Toolbar => "工具栏自定义 显示 隐藏 顺序 toolbar customize commands",
            Category::Diagnostics => "诊断 恢复 崩溃 日志 重置 默认设置 修复 兼容 配置诊断 diagnostics recovery logs debug console crash report restore 診斷 偵錯 診断 デバッグ ログ",
            _ => "",
        },
        destination: Destination { category, card: None, control: None },
    }).chain(std::iter::once(Item {
        id: 61119,
        title: Category::FilterSort.title().into(),
        words: "筛选与排序 过滤 类别 扩展名 filter category extension sort",
        destination: Destination { category: Category::FilterSort, card: None, control: None },
    }));
    let settings = SETTINGS.iter().copied().enumerate().map(|(i, (title, words, category, card, control))| Item {
        id: 61200 + i as u64,
        title: tr(title).into(),
        words,
        destination: Destination { category, card: Some(card), control },
    });
    let home = crate::workspace_policy::home::home_components().map(|(i, component)| Item {
        id: 61170 + i as u64,
        title: format!("{} / {}", tr("主页"), tr(component.label())),
        words: match component {
            fm_settings::workspace_policy::home::Component::QuickAccess =>
                "首页 主页 主頁 显示 快速访问 快速存取 快速訪問 home component quick access クイックアクセス",
            fm_settings::workspace_policy::home::Component::FrequentFolders =>
                "首页 主页 主頁 显示 常用文件夹 常用資料夾 常用文件夾 常去目录 home component frequent folders よく使うフォルダー",
            fm_settings::workspace_policy::home::Component::Bookmarks =>
                "首页 主页 显示 书签 書籤 home component bookmarks favourites favorites",
            _ => "首页 主页 显示 home component",
        },
        destination: Destination {
            category: Category::General, card: Some(HOME_SWITCHES_REVEAL),
            control: Some((1u64 << 43) + 62700 + i as u64),
        },
    });
    let mut found: Vec<_> = pages.chain(settings).chain(home).filter_map(|item| {
        let title = item.title.to_lowercase();
        let words = item.words.to_lowercase();
        if !query.split_whitespace().all(|word| title.contains(word) || words.contains(word)) {
            return None;
        }
        let rank = if title == query { 0 } else if title.starts_with(query) { 1 }
            else if title.contains(query) { 2 } else { 3 };
        Some((rank, item))
    }).collect();
    found.sort_by_key(|(rank, item)| (*rank, item.id));
    found.into_iter().map(|(_, item)| item).collect()
}

impl Browser {
    pub(crate) fn focus_settings_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_font_picker(cx);
        if let Some(page) = self.active_settings_presentation() {
            page.update(cx, |ui, _| ui.settings_search.dismissed = None);
        }
        window.focus(&self.settings_query.read(cx).focus);
        cx.notify();
    }

    fn clear_settings_search(&mut self, cx: &mut Context<Self>) {
        self.settings_query.update(cx, |input, cx| {
            input.buffer = Default::default();
            cx.notify();
        });
        if let Some(page) = self.active_settings_presentation() {
            page.update(cx, |ui, _| {
                ui.settings_search.dismissed = None;
                ui.settings_search.selection = None;
                ui.settings_search.scroll = ScrollHandle::new();
            });
        }
    }

    fn open_settings_result(&mut self, destination: Destination, query: &str, cx: &mut Context<Self>) {
        let input = self.settings_query.read(cx);
        if input.buffer.marked.is_some() || input.buffer.text.trim().to_lowercase() != query { return; }
        self.jump_to_settings(destination, cx);
    }

    pub(crate) fn settings_jump(&mut self, category: usize, cx: &mut Context<Self>) {
        self.jump_to_settings(Destination { category: Category::from_index(category), card: None, control: None }, cx);
    }

    fn jump_to_settings(&mut self, destination: Destination, cx: &mut Context<Self>) {
        self.close_settings_skin_editors(cx);
        self.clear_settings_search(cx);
        let destination = Destination { category: destination.category.destination(), ..destination };
        let category = destination.category.index();
        self.set_settings_category(category, cx);
        if destination.card.is_none() {
            self.settings_scroll(category, cx).set_offset(point(px(0.), px(0.)));
        }
        if let Some(page) = self.active_settings_presentation() {
            let focus = cx.focus_handle().tab_stop(false);
            page.update(cx, |ui, cx| {
                ui.dismiss_picker(false);
                ui.pending_reveal = None;
                ui.settings_search.reveal = Some(Reveal { destination, focus, phase: RevealPhase::Position });
                ui.input = super::appearance::SettingsInput::Keyboard;
                cx.notify();
            });
        }
        self.restore_list_focus = false;
        crate::record(serde_json::json!({"event":"settings_search_jump","category":category,"card":destination.card}));
        cx.notify();
    }

    pub(crate) fn settings_search_reveal(&self, card: &'static str, panel: Stateful<Div>, cx: &App) -> Stateful<Div> {
        let Some(page) = self.active_settings_presentation() else { return panel; };
        let Some(reveal) = page.read(cx).settings_search.reveal.as_ref().filter(|reveal|
            reveal.destination.card.unwrap_or(PAGE_HEADING) == card
                && self.settings_category(cx) == reveal.destination.category.index()).cloned()
        else { return panel; };
        let target = reveal.destination;
        let scroll = self.settings_scroll(target.category.index(), cx);
        let frame = self.accessibility_frame.clone();
        let focus = reveal.focus.clone();
        let outline = focus.clone();
        let theme = self.theme.read(cx);
        let accent = theme.focus;
        let radius = ui_style::CornerRadii::new(theme).surface;
        panel.track_focus(&focus).tab_stop(false).relative().child(canvas(move |bounds, window, cx| {
            if reveal.phase == RevealPhase::Active { return; }
            let old = scroll.offset();
            let viewport = scroll.bounds();
            let offset = super::layout::search_reveal_offset(
                f32::from(old.y), f32::from(scroll.max_offset().height),
                f32::from(viewport.top()), f32::from(viewport.bottom()),
                f32::from(bounds.top()), f32::from(bounds.bottom()));
            let page = page.clone();
            let scroll = scroll.clone();
            let frame = frame.clone();
            let group_focus = reveal.focus.clone();
            let phase = reveal.phase;
            window.defer(cx, move |window, cx| {
                // Offscreen controls publish their focus handles after the
                // scrolled frame. Keep the target pending until that frame.
                let reposition = phase == RevealPhase::Position && target.card.is_some()
                    && scroll.offset() == old && (old.y - px(offset)).abs() > px(0.5);
                let active = page.update(cx, |ui, cx| {
                    if ui.page_category != Some(target.category.index()) { return false; }
                    let Some(reveal) = ui.settings_search.reveal.as_mut()
                        .filter(|active| active.phase == phase && active.focus == group_focus)
                    else { return false; };
                    reveal.phase = if reposition { RevealPhase::Focus } else { RevealPhase::Active };
                    cx.notify();
                    true
                });
                if !active { return; }
                if reposition {
                    scroll.set_offset(point(old.x, px(offset)));
                    return;
                }
                let control_focus = target.control.and_then(|id| {
                    let frame = frame.as_ref()?.borrow();
                    let id = fm_platform_windows::accessibility::NodeId(id);
                    frame.routes.contains_key(&id).then(|| frame.focus_handles.get(&id).cloned()).flatten()
                });
                let focused_control = control_focus.is_some();
                window.focus(&control_focus.unwrap_or(group_focus));
                crate::record(serde_json::json!({"event":"settings_search_focus","category":target.category.index(),
                    "anchor":card,"control":target.control.filter(|_| focused_control),"scroll_y":f32::from(scroll.offset().y)}));
            });
        }, move |bounds, (), window, cx| {
            if outline.contains_focused(window, cx) {
                let inset = px(0.5);
                let rect = Bounds::from_corners(
                    point(bounds.left() + inset, bounds.top() + inset),
                    point(bounds.right() - inset, bounds.bottom() - inset),
                );
                window.paint_quad(quad(rect, px(radius), rgba((accent << 8) | 0x08),
                    px(1.5), rgb(accent), BorderStyle::Solid));
            }
        }).absolute().top_0().left_0().size_full())
    }

    pub(crate) fn render_settings_search(&self, width: f32, page: Entity<SettingsUi>, frame: &semantic::Frame,
        window: &Window, cx: &mut Context<Self>) -> AnyElement
    {
        let theme = self.theme.read(cx).clone();
        let layout = self.settings_design(cx);
        let input = self.settings_query.read(cx);
        let query = normalized_query(&input.buffer.text);
        let composing = input.buffer.marked.is_some();
        let focus = input.focus.clone();
        let focused = focus.is_focused(window);
        let active = &page.read(cx).settings_search;
        let scroll = active.scroll.clone();
        let open = !composing && !query.is_empty() && active.dismissed.as_deref() != Some(query.as_str());
        let hits = if open { results(&query) } else { Vec::new() };
        let selected = active.selection.as_ref().filter(|(q, _)| *q == query).map_or(0, |(_, i)| *i)
            .min(hits.len().saturating_sub(1));
        let height = layout.control_height + 2.;
        let field = semantic::element(self.settings_query.clone(), 920, 1, Role::TextInput, tr("搜索设置"),
            Some(semantic::Route::InputEntity(self.settings_query.clone())), Some(focus.clone()), frame)
            .value(input.buffer.text.clone()).focus_outline(false);
        let pointer = focus.clone();
        let reveal = page.clone();
        let mut bar = div().id("settings-search-field").w_full().min_w_0().h(px(height))
            .rounded(px(ui_style::CornerRadii::new(&theme).control))
            .border_1().border_color(rgb(if focused { theme.focus } else { theme.border }))
            .bg(ui_style::surface(&theme, theme.panel)).flex().items_center().gap(px(6.)).px(px(8.))
            .child(ui_style::glyph(Glyph::Search, ui_style::Typography::ICON, theme.muted))
            .child(div().min_w_0().flex_1().child(field))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !pointer.is_focused(window) { window.focus(&pointer); }
                reveal.update(cx, |ui, cx| { ui.settings_search.dismissed = None; cx.notify(); });
            });
        if !query.is_empty() {
            bar = bar.child(self.settings_visual_action(61160, tr("清除搜索"), Role::Button,
                SettingsActionState::Checked(false), !composing,
                div().size(px(20.)).flex().items_center().justify_center()
                    .child(ui_style::glyph(Glyph::Close, 12., theme.muted)),
                |host, cx| host.clear_settings_search(cx), cx));
        }

        let panel_padding = 5.;
        let row_padding = 8.;
        let arrow_size = 12.;
        let arrow_gap = 8.;
        let row_width = (width - 2. * (panel_padding + 1.)).max(0.);
        let row_content = (row_width - 2. * row_padding).max(0.);
        let show_arrow = row_content >= arrow_size + arrow_gap + 4. * layout.field;
        let available = if show_arrow { row_content - arrow_size - arrow_gap } else { row_content };
        let icon_size = ui_style::Typography::ICON;
        let show_icon = available >= icon_size + arrow_gap + 7. * layout.field;
        let text_width = if show_icon { available - icon_size - arrow_gap } else { available };
        let mut matches = div().id("settings-search-results").w(px(width)).min_w_0()
            .max_h(px(278.)).overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(2.)).p(px(panel_padding))
            .rounded(px(ui_style::CornerRadii::new(&theme).surface)).border_1().border_color(rgb(theme.border))
            .bg(ui_style::floating_material(&theme))
            .shadow(ui_style::elevation::shadows(&theme, ui_style::elevation::Elevation::Popover)).occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        if hits.is_empty() {
            matches = matches.child(div().px(px(8.)).py(px(6.)).text_size(px(layout.description)).text_color(rgb(theme.muted))
                .child(if query.chars().count() > 256 { tr("设置关键词最多256字") } else { tr("没有匹配的设置") }));
        }
        for (index, item) in hits.iter().enumerate() {
            let item_query = query.clone();
            let destination = item.destination;
            let page = destination.category.navigation_destination();
            let category = page.title();
            let show_category = item.title != category;
            // Wrapped text needs a definite width before GPUI measures the scroll contents.
            let text = div().w(px(text_width)).min_w_0().flex_none().flex().flex_col()
                .whitespace_normal().overflow_hidden().line_height(relative(1.25)).gap(px(1.))
                .child(div().w(px(text_width)).min_w_0().text_size(px(layout.field))
                    .text_color(rgb(theme.text)).child(item.title.clone()))
                .when(show_category, |text| text.child(div().w(px(text_width)).min_w_0()
                    .text_size(px(layout.description)).text_color(rgb(theme.muted)).child(category)));
            let row = div().w(px(row_width)).min_w_0().min_h(px(layout.control_height))
                .px(px(row_padding)).py(px(4.)).rounded(px(ui_style::CornerRadii::new(&theme).row))
                .when(index == selected, |d| d.bg(ui_style::surface(&theme, theme.selected)))
                .flex().items_center().gap(px(arrow_gap))
                .when(show_icon, |row| row.child(div().size(px(icon_size)).flex_none()
                    .child(ui_style::glyph(page.icon(), icon_size,
                        if index == selected { theme.text } else { theme.muted }))))
                .child(text)
                .when(show_arrow, |row| row.child(div().w(px(arrow_size)).flex_none()
                    .child(ui_style::glyph(Glyph::ChevronRight, arrow_size, theme.muted))));
            let action = self.settings_visual_action(item.id, &item.title, Role::Button,
                SettingsActionState::Checked(false), true, row,
                move |host, cx| host.open_settings_result(destination, &item_query, cx), cx);
            let tooltip_theme = theme.clone();
            let tooltip = (text_width < 6. * layout.field).then(|| {
                if show_category { format!("{}\n{category}", item.title) } else { item.title.clone() }
            });
            matches = matches.child(div().id(("settings-search-result", item.id))
                .w(px(row_width)).flex_none().child(action)
                .when_some(tooltip, |row, text| row.tooltip(move |_, cx| {
                    cx.new(|_| ui_style::Hint { text: text.clone(), theme: tooltip_theme.clone() }).into()
                })));
        }

        let targets = hits.into_iter().map(|item| item.destination).collect::<Vec<_>>();
        let key_page = page.clone();
        let outside = page.clone();
        let hide_query = query.clone();
        let search = div().id("settings-search").relative().w(px(width)).min_w_0().child(bar)
            .capture_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if !focus.is_focused(window) || composing || event.keystroke.modifiers.modified() || !open { return; }
                match event.keystroke.key.as_str() {
                    "up" | "down" if !targets.is_empty() => {
                        let next = if event.keystroke.key == "down" { (selected + 1).min(targets.len() - 1) }
                            else { selected.saturating_sub(1) };
                        key_page.update(cx, |ui, cx| { ui.settings_search.selection = Some((query.clone(), next)); cx.notify(); });
                        scroll.scroll_to_item(next);
                    }
                    "enter" if !event.is_held => {
                        if let Some(&target) = targets.get(selected) { host.open_settings_result(target, &query, cx); }
                    }
                    "escape" => {
                        key_page.update(cx, |ui, cx| { ui.settings_search.dismissed = Some(query.clone()); cx.notify(); });
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }));
        if !open { return search.into_any_element(); }
        let anchor = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
        let input_bounds = anchor.clone();
        let matches = matches.on_mouse_down_out(move |event: &MouseDownEvent, _, cx| {
            if !anchor.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                outside.update(cx, |ui, cx| {
                    ui.settings_search.dismissed = Some(hide_query.clone());
                    cx.notify();
                });
            }
        });
        search.child(canvas(move |bounds, _, _| input_bounds.set(Some(bounds)), |_, _, _, _| {})
            .absolute().top_0().left_0().size_full())
            .child(div().absolute().top_0().left_0().child(deferred(anchored()
                .snap_to_window_with_margin(px(8.)).anchor(Corner::TopLeft)
                .offset(point(px(0.), px(height + 5.))).child(matches)).with_priority(94)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    #[test]
    fn whats_new_label_finds_the_release_notes_button_in_every_language() {
        use fm_settings::localization::{Language, text};
        for language in Language::ALL {
            let label = text(language, "新版功能介绍");
            assert!(results(&label.to_lowercase()).iter().any(|item|
                item.destination.control == Some(53512)), "{label}");
        }
    }

    #[test]
    fn setup_layout_names_find_the_pinned_grid_setting_in_all_languages() {
        use fm_settings::localization::{Language, text};
        for language in Language::ALL {
            for key in ["setup.pins_list", "setup.pins_grid"] {
                let label = text(language, key);
                assert_ne!(label, key);
                assert!(results(&label.to_lowercase()).iter().any(|item|
                    item.destination.control == Some(53421)), "{label}");
            }
        }
    }

    #[test]
    fn localized_tag_commands_and_transfer_title_find_their_settings_pages() {
        use fm_settings::localization::{Language, text};
        for language in Language::ALL {
            assert_ne!(text(language, "新建标签"), text(language, "新建标签页"));
            for (key, category) in [("新建标签", Category::Tags), ("新建类别", Category::Tags),
                                    ("settings.nav.devices", Category::Devices)] {
                let query = text(language, key).to_lowercase();
                assert!(results(&query).iter().any(|item| item.destination.category == category), "{query}");
            }
        }
    }

    #[test]
    fn system_aliases_include_the_visible_labels_in_all_languages() {
        use fm_settings::localization::{Language, text};
        for language in Language::ALL {
            for key in ["默认资源管理器", "integration.desktop_recycle_bin"] {
                let label = text(language, key);
                assert!(results(&label.to_lowercase()).iter().any(|item| item.destination.card == Some("settings-system-toggles")), "{label}");
            }
        }
    }

    #[test]
    fn folder_picker_aliases_find_the_real_settings_controls() {
        for query in ["folder picker", "选择文件夹", "選擇資料夾", "フォルダー選択"] {
            assert!(results(query).iter().any(|item| item.destination.control == Some(crate::dialog_companion::SETTING_CONTROL)), "{query}");
        }
    }

    #[test]
    fn result_buttons_have_distinct_ids_from_the_search_input_and_clear_button() {
        for query in ["home", "folder", "sort", "animation", "bookmarks", "font", "search"] {
            let mut ids = std::collections::BTreeSet::from([920, 61160]);
            for item in results(query) {
                assert!(ids.insert(item.id), "duplicate search action for {query}");
            }
        }
    }

    #[test]
    fn home_search_keeps_quick_access_and_frequent_folders_independent() {
        let mut ids = results("home component").into_iter()
            .filter(|hit| hit.destination.card == Some(HOME_SWITCHES_REVEAL))
            .filter_map(|hit| hit.destination.control)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        assert_eq!(ids, (62700..=62705).map(|id| (1u64 << 43) + id).collect::<Vec<_>>());
        for (id, words) in [(62700, ["快速访问", "快速存取", "quick access", "クイックアクセス"]),
                            (62705, ["常用文件夹", "常用資料夾", "frequent folders", "よく使うフォルダー"])] {
            for query in words {
                assert!(results(query).iter().any(|hit| hit.destination.control == Some((1u64 << 43) + id)), "{query}");
            }
        }
    }

    #[test]
    fn bookmark_management_ranks_ahead_of_the_home_visibility_switch() {
        let hits = results("bookmarks");
        assert_eq!(hits.first().unwrap().destination.category, Category::Bookmarks);
        assert!(hits.first().unwrap().destination.card.is_none());
        let home = hits.iter().find(|item| item.destination.category == Category::General).unwrap();
        assert_eq!(home.destination.card, Some(HOME_SWITCHES_REVEAL));
    }

    #[test]
    fn control_hits_keep_the_page_and_real_card_destination() {
        let hits = results("animation");
        assert_eq!(hits[0].destination, Destination {
            category: Category::Appearance, card: Some(REDUCE_MOTION), control: Some(52363),
        });
        assert!(results("paperclipintherain").is_empty());
    }

    #[test]
    fn startup_search_lists_the_visible_group_and_actual_control() {
        let general = results("启动").into_iter()
            .filter(|item| item.destination.category == Category::General)
            .map(|item| item.destination.card)
            .collect::<Vec<_>>();
        assert!(general.contains(&Some("settings-startup")));
        assert!(general.contains(&Some(STARTUP_OPENING_REVEAL)));
        let open = results("open at startup");
        assert_eq!(open[0].destination.card, Some(STARTUP_OPENING_REVEAL));
    }

    #[test]
    fn update_actions_find_the_software_update_card() {
        for query in ["立即更新", "重试下载", "檢查更新", "新版詳情", "update now",
                      "retry download", "今すぐ更新", "更新の詳細"] {
            assert!(results(query).iter().any(|item| item.destination.card == Some("settings-software-update")), "{query}");
        }
    }

    #[test]
    fn app_rules_are_searchable_by_name_and_localized_aliases() {
        for query in ["应用兼容性", "另存新檔", "app compatibility", "アプリの互換性", "sldworks.exe", " SOLIDWORKS "] {
            assert!(results(&normalized_query(query)).iter().any(|item| item.destination == Destination {
                category: Category::General, card: Some("settings-app-compat"), control: Some(5_870_000),
            }), "{query}");
        }
    }

    #[test]
    fn launcher_game_mode_points_to_the_actual_toggle_in_every_language() {
        for query in ["游戏模式", "全螢幕", "遊戲模式", "game mode", "fullscreen", "ゲームモード", "フルスクリーン"] {
            assert!(results(query).iter().any(|item| item.destination == Destination {
                category: Category::SearchIndex, card: Some("settings-search-launcher"), control: Some(53650),
            }), "{query}");
        }
    }

    #[test]
    fn settings_export_targets_diagnostics_in_every_locale() {
        for query in ["导出设置", "导出备份", "匯出設定", "export settings", "エクスポート"] {
            assert_eq!(results(query)[0].destination, Destination {
                category: Category::Diagnostics, card: Some("diagnostics-backup"), control: Some(913_220),
            }, "{query}");
        }
    }

    #[test]
    fn file_icon_and_windows_skin_search_find_appearance() {
        for query in ["文件图标", "檔案圖示", "file icons", "ファイルアイコン"] {
            assert!(results(query).iter().any(|item| item.destination.card == Some("settings-interface")), "{query}");
        }
        assert!(results("windows 11").iter().any(|item| item.destination.card == Some("settings-appearance")));
    }

    #[test]
    fn tab_icon_and_pin_layout_queries_target_their_own_controls() {
        for (queries, card, control) in [
            (["标签页图标", "分頁圖示", "tab icons", "タブのアイコン"], "settings-tab-icons", 53422),
            (["横排", "橫向排列", "pinned grid", "横に並べる"], "settings-pinned-grid", 53421),
        ] {
            for query in queries {
                assert_eq!(results(query)[0].destination, Destination {
                    category: Category::General, card: Some(card), control: Some(control),
                }, "{query}");
            }
        }
    }

    #[test]
    fn advanced_tabs_search_reveals_the_exact_toggle() {
        for query in ["pin tabs", "二级标签页"] {
            assert_eq!(results(query)[0].destination, Destination {
                category: Category::General, card: Some("settings-advanced-tabs"), control: Some(53414),
            });
        }
    }

    #[test]
    fn native_windows_menu_is_found_by_name_and_aliases() {
        for query in ["菜单", "原版", "系统菜单", "默认右键菜单", "windows", "native context menu"] {
            assert_eq!(results(query)[0].destination, Destination {
                category: Category::Toolbar,
                card: Some(NATIVE_CONTEXT_MENU),
                control: Some(NATIVE_CONTEXT_MENU_CONTROL),
            }, "{query}");
        }
    }

    #[test]
    fn top_level_search_covers_settings_outside_general_and_appearance() {
        for (query, category) in [
            ("同名项目处理", Category::Files),
            ("文件夹视图记忆", Category::ViewPreview),
            ("记录打开历史", Category::History),
            ("重置快捷键", Category::Shortcuts),
            ("正则表达式", Category::SearchIndex),
            ("更多操作", Category::Toolbar),
            ("崩溃", Category::Diagnostics),
        ] {
            assert!(results(query).iter().any(|item| item.destination.category == category), "{query}");
        }
    }
}
