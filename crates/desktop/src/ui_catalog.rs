//! Shared presentation identities. No filesystem access, query execution or IPC here.
//! Fluent glyph evidence: legacy CommandCatalog, QuickPreview and native transport controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Keyboard,
    Check,
    ChevronRight,
    ChevronDown,
    Refresh,
    Up,
    Down,
    PageJump,
    Rotate,
    Back,
    Forward,
    Copy,
    Sort,
    SortAscending,
    SortDescending,
    Move,
    Cut,
    Paste,
    NewFolder,
    Rename,
    Recycle,
    Undo,
    Redo,
    Open,
    OpenWith,
    Files,
    Document,
    Picture,
    Media,
    Applications,
    Application,
    Folder,
    Info,
    Link,
    Preview,
    Filter,
    Search,
    Settings,
    Theme,
    View,
    More,
    Pin,
    Close,
    Unlock,
    Play,
    Pause,
    Stop,
    Mute,
    Volume,
    History,
    Add,
    Minimize,
    Maximize,
    RestoreWindow,
    PreviousFile,
    NextFile,
    PreviewClose,
    Calendar,
    Tag,
    Hidden,
    OpenPane,
    ClosePane,
    Share,
    Devices,
    Phone,
    DesktopPc,
    Globe,
    QrCode,
    Download,
    Upload,
    Shield,
}
impl Glyph {
    pub fn text(self) -> &'static str {
        match self {
            Self::Keyboard => "\u{e765}",
            Self::Tag => "\u{e8ec}",
            Self::Hidden => "\u{ed1a}",
            Self::Calendar => "\u{e787}",
            Self::Check => "\u{e73e}",
            Self::ChevronRight => "\u{e974}",
            Self::ChevronDown => "\u{e972}",
            Self::Refresh => "\u{e72c}",
            Self::Up => "\u{e74a}",
            Self::Down => "\u{e74b}",
            Self::PageJump => "\u{e751}",
            Self::Rotate => "\u{e7ad}",
            Self::Back => "\u{e72b}",
            Self::Forward => "\u{e72a}",
            Self::Copy => "\u{e8c8}",
            Self::Sort => "\u{e8cb}",
            Self::SortAscending => "\u{e70e}",
            Self::SortDescending => "\u{e70d}",
            Self::Move => "\u{e8de}",
            Self::Cut => "\u{e8c6}",
            Self::Paste => "\u{e77f}",
            Self::NewFolder => "\u{e8f4}",
            Self::Rename => "\u{e8ac}",
            Self::Recycle => "\u{e74d}",
            Self::Undo => "\u{e7a7}",
            Self::Redo => "\u{e7a6}",
            Self::Open => "\u{e8e5}",
            Self::OpenWith => "\u{e7ac}",
            Self::Files => "\u{e89a}",
            Self::Document => "\u{e8a5}",
            Self::Picture => "\u{e91b}",
            Self::Media => "\u{e8b2}",
            Self::Applications => "\u{e71d}",
            Self::Application => "\u{ecaa}",
            Self::Folder => "\u{e8b7}",
            Self::Info => "\u{e946}",
            Self::Link => "\u{e71b}",
            Self::Preview => "\u{e8a7}",
            Self::Filter => "\u{e71c}",
            Self::Search => "\u{e721}",
            Self::Settings => "\u{e713}",
            Self::Theme => "\u{e790}",
            Self::View => "\u{f0e2}",
            Self::More => "\u{e712}",
            Self::Pin => "\u{e718}",
            Self::Close => "\u{e711}",
            Self::Unlock => "\u{e785}",
            Self::Play => "\u{e768}",
            Self::Pause => "\u{e769}",
            Self::Stop => "\u{e71a}",
            Self::Mute => "\u{e74f}",
            Self::Volume => "\u{e767}",
            Self::History => "\u{e81c}",
            Self::Add => "\u{e710}",
            Self::Minimize => "\u{e921}",
            Self::Maximize => "\u{e922}",
            Self::RestoreWindow => "\u{e923}",
            Self::PreviousFile => "\u{e76b}",
            Self::NextFile => "\u{e76c}",
            Self::PreviewClose => Self::Close.text(),
            Self::OpenPane => "\u{e8a0}",
            Self::ClosePane => "\u{e89f}",
            Self::Share => "\u{e72d}",
            Self::Devices => "\u{e772}",
            Self::Phone => "\u{e8ea}",
            Self::DesktopPc => "\u{e7f4}",
            Self::Globe => "\u{e774}",
            Self::QrCode => "\u{ed14}",
            Self::Download => "\u{e896}",
            Self::Upload => "\u{e898}",
            Self::Shield => "\u{ea18}",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    IndexInspect,
    IndexRegister,
    IndexPrevious,
    IndexNext,
    IndexRebuild,
    IndexCancel,
    IndexRemove,
    IndexReset,
    Refresh,
    Parent,
    Back,
    Forward,
    CopyTarget,
    MoveTarget,
    CopyFiles,
    CutFiles,
    PasteFiles,
    NewFolder,
    NewFile,
    Rename,
    BatchRename,
    Recycle,
    Undo,
    Redo,
    Open,
    OpenWith,
    Reveal,
    Properties,
    CopyPath,
    Explorer,
    Terminal,
    QuickPreview,
    PreviewPane,
    SearchWindow,
    Settings,
    OpenRecycleBin,
    EmptyRecycleBin,
    RestoreRecycleItems,
    RefreshRecycleBin,
    CancelRecycleTask,
    Collection,
    Theme,
    ViewMenu,
    ShowHiddenFiles,
    Menu,
    PinDirectory,
    ScopeMenu,
    SearchMatching,
    ClearQuery,
    MoreResults,
    SearchSubmit,
    AdvancedSearch,
    SearchCancel,
    SearchReset,
    SearchApply,
    SearchClearCurrent,
    SearchClearAll,
    SearchHistory,
    SearchClearHistory,
    SearchSuggestions,
    SearchCase,
    SearchPath,
    SearchRegex,
    SearchGrammar,
    SearchCategory,
    SearchExtension,
    SearchSize,
    SearchDate,
    CalendarOpen,
    CalendarPrevious,
    CalendarNext,
    ScopeDirectory,
    ScopeSubtree,
    ScopeGlobal,
    SortMenu,
    AlphabetLocator,
    SortAscending,
    SortDescending,
    PreviousFile,
    NextFile,
    PreviousPage,
    NextPage,
    ResultsPrevious,
    ResultsNext,
    PinPreview,
    RefreshPreview,
    ClosePreview,
    Play,
    Pause,
    Stop,
    SeekBackward,
    SeekForward,
    Mute,
    Unmute,
    Volume,
    VolumeDown,
    VolumeUp,
    PreviewContent,
    PreviewInformation,
    MarkdownRendered,
    MarkdownSource,
    OperationHistory,
    CancelOperation,
    NewTab,
    CloseTab,
    Minimize,
    Maximize,
    CloseWindow,
    SearchPageOpen,
    ToolbarFilter,
    FolderSizeMenu,
    NewFileWindow,
    SplitWorkspace,
}
#[derive(Clone, Copy, Debug)]
pub struct CommandSpec {
    pub id: CommandId,
    pub key: &'static str,
    pub label: &'static str,
    pub icon: Option<Glyph>,
    pub shortcut: &'static str,
}
impl CommandId {
    pub fn spec(self) -> CommandSpec {
        let (key, label, icon, shortcut) = match self {
            Self::ToolbarFilter => ("filter-menu",fm_settings::localization::tr("筛选"),Some(Glyph::Filter),""),
            Self::FolderSizeMenu => ("folder-size-menu",fm_settings::localization::tr("文件夹大小"),Some(Glyph::Folder),""),
            Self::NewFileWindow => ("new-file-window",fm_settings::localization::tr("新窗口"),Some(Glyph::Maximize),""),
            Self::SplitWorkspace => ("split-workspace",fm_settings::localization::tr("分栏"),Some(Glyph::View),""),
            Self::SearchPageOpen => ("search-page-open", fm_settings::localization::tr("全局搜索"), Some(Glyph::Search), ""),
            Self::AdvancedSearch => ("advanced-search", fm_settings::localization::tr("高级条件"), Some(Glyph::Filter), ""),
            Self::CalendarOpen => ("calendar-open", fm_settings::localization::tr("选择日期"), Some(Glyph::Calendar), ""),
            Self::CalendarPrevious => ("calendar-previous", fm_settings::localization::tr("上个月"), Some(Glyph::Back), ""),
            Self::CalendarNext => ("calendar-next", fm_settings::localization::tr("下个月"), Some(Glyph::Forward), ""),
            Self::IndexInspect => (
                "index-refresh",
                fm_settings::localization::tr("\u{8bfb}\u{53d6}\u{7d22}\u{5f15}\u{72b6}\u{6001}"),
                Some(Glyph::Refresh),
                "",
            ),
            Self::IndexRegister => (
                "index-register",
                fm_settings::localization::tr("\u{767b}\u{8bb0}\u{5f53}\u{524d}\u{76ee}\u{5f55}"),
                Some(Glyph::Add),
                "",
            ),
            Self::IndexPrevious => (
                "index-previous",
                fm_settings::localization::tr("\u{4e0a}\u{4e00}\u{767b}\u{8bb0}\u{4f4d}\u{7f6e}"),
                Some(Glyph::Back),
                "",
            ),
            Self::IndexNext => (
                "index-next",
                fm_settings::localization::tr("\u{4e0b}\u{4e00}\u{767b}\u{8bb0}\u{4f4d}\u{7f6e}"),
                Some(Glyph::Forward),
                "",
            ),
            Self::IndexRebuild => (
                "index-rebuild",
                fm_settings::localization::tr("\u{91cd}\u{5efa}\u{8be5}\u{7d22}\u{5f15}"),
                Some(Glyph::Refresh),
                "",
            ),
            Self::IndexCancel => (
                "index-cancel",
                fm_settings::localization::tr("\u{53d6}\u{6d88}\u{7d22}\u{5f15}\u{6784}\u{5efa}"),
                None,
                "",
            ),
            Self::IndexRemove => (
                "index-remove",
                fm_settings::localization::tr("\u{79fb}\u{9664}\u{7d22}\u{5f15}\u{767b}\u{8bb0}"),
                None,
                "",
            ),
            Self::IndexReset => (
                "index-reset",
                fm_settings::localization::tr("\u{91cd}\u{7f6e}\u{7d22}\u{5f15}\u{670d}\u{52a1}"),
                None,
                "",
            ),
            Self::VolumeDown => (
                "media-volume-down",
                fm_settings::localization::tr("\u{964d}\u{4f4e}\u{97f3}\u{91cf}"),
                Some(Glyph::Volume),
                "",
            ),
            Self::VolumeUp => (
                "media-volume-up",
                fm_settings::localization::tr("\u{63d0}\u{9ad8}\u{97f3}\u{91cf}"),
                Some(Glyph::Volume),
                "",
            ),
            Self::MarkdownRendered => ("markdown-rendered", fm_settings::localization::tr("渲染"), None, ""),
            Self::MarkdownSource => ("markdown-source", fm_settings::localization::tr("源码"), None, ""),
            Self::PreviewContent => ("preview-content", fm_settings::localization::tr("\u{9884}\u{89c8}"), None, ""),
            Self::PreviewInformation => ("preview-information", fm_settings::localization::tr("\u{4fe1}\u{606f}"), None, ""),
            Self::Refresh => ("refresh", fm_settings::localization::tr("\u{5237}\u{65b0}"), Some(Glyph::Refresh), "F5"),
            Self::Parent => (
                "parent",
                fm_settings::localization::tr("\u{4e0a}\u{4e00}\u{7ea7}"),
                Some(Glyph::Up),
                "Alt+Up",
            ),
            Self::Back => ("back", fm_settings::localization::tr("\u{540e}\u{9000}"), Some(Glyph::Back), "Alt+Left"),
            Self::Forward => (
                "forward",
                fm_settings::localization::tr("\u{524d}\u{8fdb}"),
                Some(Glyph::Forward),
                "Alt+Right",
            ),
            Self::CopyTarget => (
                "copy-target",
                fm_settings::localization::tr("\u{590d}\u{5236}\u{5230}\u{76ee}\u{6807}"),
                Some(Glyph::Copy),
                "Ctrl+Shift+C",
            ),
            Self::MoveTarget => (
                "move-target",
                fm_settings::localization::tr("\u{79fb}\u{52a8}\u{5230}\u{76ee}\u{6807}"),
                Some(Glyph::Move),
                "Ctrl+Shift+M",
            ),
            Self::CopyFiles => (
                "copy-files",
                fm_settings::localization::tr("\u{590d}\u{5236}"),
                Some(Glyph::Copy),
                "Ctrl+C",
            ),
            Self::CutFiles => ("cut-files", fm_settings::localization::tr("\u{526a}\u{5207}"), Some(Glyph::Cut), "Ctrl+X"),
            Self::PasteFiles => (
                "paste-files",
                fm_settings::localization::tr("\u{7c98}\u{8d34}"),
                Some(Glyph::Paste),
                "Ctrl+V",
            ),
            Self::NewFolder => (
                "new-folder",
                fm_settings::localization::tr("\u{65b0}\u{5efa}\u{6587}\u{4ef6}\u{5939}"),
                Some(Glyph::NewFolder),
                "Ctrl+Shift+N",
            ),
            Self::NewFile => ("new-file", fm_settings::localization::tr("\u{65b0}\u{5efa}\u{6587}\u{4ef6}"), None, ""),
            Self::Rename => (
                "rename",
                fm_settings::localization::tr("\u{91cd}\u{547d}\u{540d}"),
                Some(Glyph::Rename),
                "F2",
            ),
            Self::BatchRename => (
                "batch-rename",
                fm_settings::localization::tr("\u{6279}\u{91cf}\u{91cd}\u{547d}\u{540d}"),
                Some(Glyph::Rename),
                "",
            ),
            Self::Recycle => (
                "recycle",
                fm_settings::localization::tr("\u{79fb}\u{5230}\u{56de}\u{6536}\u{7ad9}"),
                Some(Glyph::Recycle),
                "Delete",
            ),
            Self::Undo => ("undo", fm_settings::localization::tr("\u{64a4}\u{9500}"), Some(Glyph::Undo), "Ctrl+Z"),
            Self::Redo => ("redo", fm_settings::localization::tr("\u{91cd}\u{505a}"), Some(Glyph::Redo), "Ctrl+Y"),
            Self::Open => ("open", fm_settings::localization::tr("\u{6253}\u{5f00}"), Some(Glyph::Preview), "Enter"),
            Self::OpenWith => (
                "open-with",
                fm_settings::localization::tr("\u{6253}\u{5f00}\u{65b9}\u{5f0f}"),
                Some(Glyph::OpenWith),
                "Ctrl+Alt+O",
            ),
            Self::Reveal => (
                "reveal",
                fm_settings::localization::tr("\u{5728}\u{6587}\u{4ef6}\u{5939}\u{4e2d}\u{5b9a}\u{4f4d}"),
                Some(Glyph::Folder),
                "Ctrl+Alt+E",
            ),
            Self::Properties => (
                "properties",
                fm_settings::localization::tr("\u{5c5e}\u{6027}"),
                Some(Glyph::Info),
                "Alt+Enter",
            ),
            Self::CopyPath => (
                "copy-path",
                fm_settings::localization::tr("\u{590d}\u{5236}\u{8def}\u{5f84}"),
                Some(Glyph::Copy),
                "Ctrl+Alt+C",
            ),
            Self::Explorer => ("explorer", fm_settings::localization::tr("在 Windows Explorer 打开"), Some(Glyph::Folder), ""),
            Self::Terminal => ("terminal", fm_settings::localization::tr("在此处打开终端"), Some(Glyph::Open), ""),
            Self::QuickPreview => (
                "quick-preview",
                fm_settings::localization::tr("\u{5feb}\u{901f}\u{9884}\u{89c8}"),
                Some(Glyph::Preview),
                "Space / Alt+P",
            ),
            Self::PreviewPane => (
                "preview-pane",
                fm_settings::localization::tr("\u{9884}\u{89c8}\u{4fa7}\u{680f}"),
                Some(Glyph::Info),
                "",
            ),
            Self::SearchWindow => (
                "search-window",
                fm_settings::localization::tr("\u{641c}\u{7d22}\u{7a97}\u{53e3}"),
                Some(Glyph::Search),
                "",
            ),
            Self::OpenRecycleBin => ("open-recycle-bin", fm_settings::localization::tr("回收站"), Some(Glyph::Recycle), ""),
            Self::EmptyRecycleBin => ("recycle-empty", fm_settings::localization::tr("清空回收站"), Some(Glyph::Recycle), ""),
            Self::RestoreRecycleItems => ("recycle-restore", fm_settings::localization::tr("恢复所选"), Some(Glyph::Undo), ""),
            Self::RefreshRecycleBin => ("recycle-refresh", fm_settings::localization::tr("刷新"), Some(Glyph::Refresh), ""),
            Self::CancelRecycleTask => ("recycle-cancel", fm_settings::localization::tr("取消"), Some(Glyph::Close), ""),
            Self::Settings => (
                "settings",
                fm_settings::localization::tr("\u{8bbe}\u{7f6e}"),
                Some(Glyph::Settings),
                "Ctrl+,",
            ),
            Self::Theme => (
                "theme",
                fm_settings::localization::tr("切换深浅模式"),
                Some(Glyph::Theme),
                "",
            ),
            Self::ViewMenu => ("view-menu", fm_settings::localization::tr("\u{89c6}\u{56fe}"), Some(Glyph::View), ""),
            Self::ShowHiddenFiles => ("show-hidden-files", fm_settings::localization::tr("\u{663e}\u{793a}\u{9690}\u{85cf}\u{6587}\u{4ef6}"), Some(Glyph::Hidden), ""),
            Self::Collection => ("collection", fm_settings::localization::tr("\u{6536}\u{7eb3}"), Some(Glyph::Pin), ""),
            Self::Menu => ("menu", fm_settings::localization::tr("\u{66f4}\u{591a}"), Some(Glyph::More), ""),
            Self::PinDirectory => (
                "pin-directory",
                fm_settings::localization::tr("\u{56fa}\u{5b9a}\u{5f53}\u{524d}\u{76ee}\u{5f55}"),
                Some(Glyph::Pin),
                "Ctrl+D",
            ),
            Self::ScopeMenu => ("search-scope-menu", fm_settings::localization::tr("搜索范围"), Some(Glyph::Folder), ""),
            Self::SearchMatching => ("search-matching", fm_settings::localization::tr("匹配筛选"), Some(Glyph::Filter), ""),
            Self::ClearQuery => ("search-clear-query", fm_settings::localization::tr("清空查询"), Some(Glyph::Close), ""),
            Self::MoreResults => ("search-more", fm_settings::localization::tr("查看更多结果"), Some(Glyph::Search), ""),
            Self::SearchSubmit => (
                "search-submit",
                fm_settings::localization::tr("\u{641c}\u{7d22}"),
                Some(Glyph::Search),
                "Enter",
            ),
            Self::SearchCancel => (
                "search-cancel",
                fm_settings::localization::tr("\u{505c}\u{6b62}\u{67e5}\u{8be2}"),
                Some(Glyph::Stop),
                "Esc",
            ),
            Self::SearchApply => ("search-apply", fm_settings::localization::tr("\u{5e94}\u{7528}"), None, "Enter"),
            Self::SearchClearCurrent => ("search-clear-current", fm_settings::localization::tr("\u{6e05}\u{9664}\u{6b64}\u{9879}"), None, ""),
            Self::SearchClearAll => ("search-clear-all", fm_settings::localization::tr("\u{6e05}\u{9664}\u{5168}\u{90e8}\u{7b5b}\u{9009}"), None, ""),
            Self::SearchReset => ("search-reset", fm_settings::localization::tr("\u{91cd}\u{7f6e}\u{7b5b}\u{9009}"), None, ""),
            Self::SearchHistory => (
                "search-history",
                fm_settings::localization::tr("\u{67e5}\u{8be2}\u{5386}\u{53f2}"),
                None,
                "",
            ),
            Self::SearchClearHistory => (
                "search-history-clear",
                fm_settings::localization::tr("\u{6e05}\u{7a7a}\u{67e5}\u{8be2}\u{5386}\u{53f2}"),
                None,
                "",
            ),
            Self::SearchSuggestions => (
                "search-suggestions",
                fm_settings::localization::tr("\u{67e5}\u{8be2}\u{5efa}\u{8bae}"),
                None,
                "",
            ),
            Self::SearchCase => (
                "search-case",
                fm_settings::localization::tr("\u{533a}\u{5206}\u{5927}\u{5c0f}\u{5199}"),
                None,
                "",
            ),
            Self::SearchPath => ("search-path", fm_settings::localization::tr("\u{5339}\u{914d}\u{8def}\u{5f84}"), None, ""),
            Self::SearchRegex => ("search-regex", fm_settings::localization::tr("\u{6b63}\u{5219}"), None, ""),
            Self::SearchGrammar => (
                "search-grammar",
                fm_settings::localization::tr("\u{589e}\u{5f3a}\u{8bed}\u{6cd5}"),
                None,
                "",
            ),
            Self::SearchCategory => (
                "search-category",
                fm_settings::localization::tr("\u{6587}\u{4ef6}\u{7c7b}\u{578b}"),
                None,
                "",
            ),
            Self::SearchExtension => ("search-extension", fm_settings::localization::tr("\u{6269}\u{5c55}\u{540d}"), None, ""),
            Self::SearchSize => ("search-size", fm_settings::localization::tr("\u{6587}\u{4ef6}\u{5927}\u{5c0f}"), None, ""),
            Self::SearchDate => ("search-date", fm_settings::localization::tr("\u{4fee}\u{6539}\u{65e5}\u{671f}"), None, ""),
            Self::ScopeDirectory => (
                "scope-directory",
                fm_settings::localization::tr("\u{5f53}\u{524d}\u{76ee}\u{5f55}"),
                Some(Glyph::Folder),
                "",
            ),
            Self::ScopeSubtree => (
                "scope-subtree",
                fm_settings::localization::tr("\u{5305}\u{542b}\u{5b50}\u{76ee}\u{5f55}"),
                None,
                "",
            ),
            Self::ScopeGlobal => (
                "scope-global",
                fm_settings::localization::tr("\u{5168}\u{5c40}\u{ff08}\u{5df2}\u{767b}\u{8bb0}\u{4f4d}\u{7f6e}\u{ff09}"),
                None,
                "",
            ),
            Self::SortMenu => ("sort-menu", fm_settings::localization::tr("\u{6392}\u{5e8f}"), Some(Glyph::Sort), ""),
            Self::AlphabetLocator => ("alphabet-locator", fm_settings::localization::tr("字母定位"), Some(Glyph::Sort), ""),
            Self::SortAscending => ("sort-ascending", fm_settings::localization::tr("\u{5347}\u{5e8f}"), None, ""),
            Self::SortDescending => ("sort-descending", fm_settings::localization::tr("\u{964d}\u{5e8f}"), None, ""),
            Self::PreviousFile => (
                "previous-file",
                fm_settings::localization::tr("\u{4e0a}\u{4e00}\u{4e2a}\u{6587}\u{4ef6}"),
                Some(Glyph::PreviousFile),
                "",
            ),
            Self::NextFile => (
                "next-file",
                fm_settings::localization::tr("\u{4e0b}\u{4e00}\u{4e2a}\u{6587}\u{4ef6}"),
                Some(Glyph::NextFile),
                "",
            ),
            Self::PreviousPage => (
                "document-previous-page",
                fm_settings::localization::tr("\u{4e0a}\u{4e00}\u{9875}"),
                Some(Glyph::Back),
                "",
            ),
            Self::NextPage => (
                "document-next-page",
                fm_settings::localization::tr("\u{4e0b}\u{4e00}\u{9875}"),
                Some(Glyph::Forward),
                "",
            ),
            Self::ResultsPrevious => (
                "results-previous",
                fm_settings::localization::tr("\u{4e0a}\u{4e00}\u{9875}\u{7ed3}\u{679c}"),
                Some(Glyph::Back),
                "",
            ),
            Self::ResultsNext => (
                "results-next",
                fm_settings::localization::tr("\u{4e0b}\u{4e00}\u{9875}\u{7ed3}\u{679c}"),
                Some(Glyph::Forward),
                "",
            ),
            Self::PinPreview => (
                "preview-pin",
                fm_settings::localization::tr("preview.window.topmost"),
                Some(Glyph::Pin),
                "",
            ),
            Self::RefreshPreview => (
                "preview-refresh",
                fm_settings::localization::tr("\u{5237}\u{65b0}\u{9884}\u{89c8}"),
                Some(Glyph::Refresh),
                "",
            ),
            Self::ClosePreview => (
                "preview-close",
                fm_settings::localization::tr("\u{5173}\u{95ed}\u{9884}\u{89c8}"),
                Some(Glyph::PreviewClose),
                "Esc",
            ),
            Self::Play => ("media-play", fm_settings::localization::tr("\u{64ad}\u{653e}"), Some(Glyph::Play), ""),
            Self::Pause => ("media-pause", fm_settings::localization::tr("\u{6682}\u{505c}"), Some(Glyph::Pause), ""),
            Self::Stop => (
                "media-stop",
                fm_settings::localization::tr("\u{505c}\u{6b62}\u{64ad}\u{653e}"),
                Some(Glyph::Stop),
                "",
            ),
            Self::SeekBackward => (
                "media-seek-backward",
                fm_settings::localization::tr("\u{540e}\u{9000} 5 \u{79d2}"),
                None,
                "",
            ),
            Self::SeekForward => (
                "media-seek-forward",
                fm_settings::localization::tr("\u{524d}\u{8fdb} 5 \u{79d2}"),
                None,
                "",
            ),
            Self::Mute => ("media-mute", fm_settings::localization::tr("\u{9759}\u{97f3}"), Some(Glyph::Mute), ""),
            Self::Unmute => (
                "media-unmute",
                fm_settings::localization::tr("\u{53d6}\u{6d88}\u{9759}\u{97f3}"),
                Some(Glyph::Volume),
                "",
            ),
            Self::Volume => ("media-volume", fm_settings::localization::tr("\u{97f3}\u{91cf}"), Some(Glyph::Volume), ""),
            Self::OperationHistory => (
                "operation-history",
                fm_settings::localization::tr("\u{64cd}\u{4f5c}\u{8bb0}\u{5f55}"),
                Some(Glyph::History),
                "",
            ),
            Self::CancelOperation => (
                "operation-cancel",
                fm_settings::localization::tr("\u{53d6}\u{6d88}\u{6587}\u{4ef6}\u{64cd}\u{4f5c}"),
                None,
                "Esc",
            ),
            Self::NewTab => (
                "new-tab",
                fm_settings::localization::tr("\u{65b0}\u{5efa}\u{6807}\u{7b7e}"),
                Some(Glyph::Add),
                "Ctrl+T",
            ),
            Self::CloseTab => (
                "close-tab",
                fm_settings::localization::tr("\u{5173}\u{95ed}\u{6807}\u{7b7e}"),
                Some(Glyph::Close),
                "Ctrl+W",
            ),
            Self::Minimize => (
                "window-minimize",
                fm_settings::localization::tr("\u{6700}\u{5c0f}\u{5316}"),
                Some(Glyph::Minimize),
                "",
            ),
            Self::Maximize => (
                "window-maximize",
                fm_settings::localization::tr("\u{6700}\u{5927}\u{5316}\u{6216}\u{8fd8}\u{539f}"),
                Some(Glyph::Maximize),
                "",
            ),
            Self::CloseWindow => (
                "window-close",
                fm_settings::localization::tr("\u{5173}\u{95ed}\u{7a97}\u{53e3}"),
                Some(Glyph::Close),
                "",
            ),
        };
        CommandSpec {
            id: self,
            key,
            label,
            icon,
            shortcut,
        }
    }
}
pub fn from_action_key(key: &str) -> Option<CommandId> {
    Some(match key {
        "filter-menu" => CommandId::ToolbarFilter,
        "folder-size-menu" => CommandId::FolderSizeMenu,
        "new-file-window" => CommandId::NewFileWindow,
        "split-workspace" => CommandId::SplitWorkspace,
        "search-page-open" => CommandId::SearchPageOpen,
        "index-refresh" => CommandId::IndexInspect,
        "index-register" => CommandId::IndexRegister,
        "index-previous" => CommandId::IndexPrevious,
        "index-next" => CommandId::IndexNext,
        "index-rebuild" => CommandId::IndexRebuild,
        "index-cancel" => CommandId::IndexCancel,
        "index-remove" => CommandId::IndexRemove,
        "index-reset" => CommandId::IndexReset,
        "refresh" | "overflow-refresh" => CommandId::Refresh,
        "up" | "overflow-up" => CommandId::Parent,
        "back" => CommandId::Back,
        "forward" => CommandId::Forward,
        "copy" | "copy-target" | "menu-copy" | "overflow-copy" => CommandId::CopyTarget,
        "move" | "move-target" | "menu-move" | "overflow-move" => CommandId::MoveTarget,
        "advanced-search" => CommandId::AdvancedSearch,
        "clipboard-copy" | "copy-files" | "toolbar-copy" => CommandId::CopyFiles,
        "clipboard-cut" | "cut-files" | "toolbar-cut" => CommandId::CutFiles,
        "clipboard-paste" | "paste-files" | "toolbar-paste" => CommandId::PasteFiles,
        "new-folder" | "toolbar-new-folder" => CommandId::NewFolder,
        "new-file" => CommandId::NewFile,
        "rename" | "toolbar-rename" => CommandId::Rename,
        "batch-rename" => CommandId::BatchRename,
        "recycle" | "toolbar-recycle" => CommandId::Recycle,
        "undo" => CommandId::Undo,
        "redo" => CommandId::Redo,
        "system-open" => CommandId::Open,
        "system-open-with" => CommandId::OpenWith,
        "system-reveal" => CommandId::Reveal,
        "system-properties" => CommandId::Properties,
        "system-copy-path" => CommandId::CopyPath,
        "system-explorer" => CommandId::Explorer,
        "system-terminal" => CommandId::Terminal,
        "preview" => CommandId::QuickPreview,
        "preview-pane" => CommandId::PreviewPane,
        "search-window" | "overflow-search" => CommandId::SearchWindow,
        "open-recycle-bin" => CommandId::OpenRecycleBin,
        "recycle-empty" => CommandId::EmptyRecycleBin,
        "recycle-restore" => CommandId::RestoreRecycleItems,
        "recycle-refresh" => CommandId::RefreshRecycleBin,
        "recycle-cancel" => CommandId::CancelRecycleTask,
        "settings" | "overflow-settings" => CommandId::Settings,
        "theme" | "overflow-theme" => CommandId::Theme,
        "view-menu" => CommandId::ViewMenu,
        "show-hidden-files" => CommandId::ShowHiddenFiles,
        "tree-tools" => CommandId::SortMenu,
        "collection" => CommandId::Collection,
        "menu" => CommandId::Menu,
        "pin-current" => CommandId::PinDirectory,
        "search" => CommandId::SearchSubmit,
        "query-case" => CommandId::SearchCase,
        "query-path" => CommandId::SearchPath,
        "query-regex" => CommandId::SearchRegex,
        "query-grammar" => CommandId::SearchGrammar,
        "scope-dir" => CommandId::ScopeDirectory,
        "scope-tree" => CommandId::ScopeSubtree,
        "scope-global" => CommandId::ScopeGlobal,
        "sort-menu" => CommandId::SortMenu,
        "alphabet-locator" => CommandId::AlphabetLocator,
        "descending" => CommandId::SortDescending,
        "previous" => CommandId::ResultsPrevious,
        "next" => CommandId::ResultsNext,
        "operation-history" => CommandId::OperationHistory,
        "cancel" => CommandId::CancelOperation,
        "new-tab" => CommandId::NewTab,
        "close-tab" => CommandId::CloseTab,
        "window-minimize" => CommandId::Minimize,
        "window-maximize" => CommandId::Maximize,
        "window-close" => CommandId::CloseWindow,
        _ => return None,
    })
}
#[derive(Clone, Debug)]
pub struct CommandState {
    pub visible: bool,
    pub enabled: bool,
    pub checked: bool,
    pub disabled_reason: Option<String>,
}
impl CommandState {
    pub fn enabled(enabled: bool) -> Self {
        Self {
            visible: true,
            enabled,
            checked: false,
            disabled_reason: None,
        }
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn disabled(reason: impl Into<String>) -> Self {
        Self {
            visible: true,
            enabled: false,
            checked: false,
            disabled_reason: Some(reason.into()),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Presentation {
    pub spec: CommandSpec,
    pub state: CommandState,
}
pub fn resolve(id: CommandId, state: CommandState) -> Presentation {
    Presentation {
        spec: id.spec(),
        state,
    }
}
impl Presentation {
    pub fn tooltip(&self, cx: &gpui::App) -> String {
        use crate::shortcuts::{Command, current_label};
        let mut text = self.spec.label.to_owned();
        let action = match self.spec.id {
            CommandId::Back => Some(Command::Back),
            CommandId::Forward => Some(Command::Forward),
            CommandId::Parent => Some(Command::Parent),
            CommandId::Refresh | CommandId::RefreshPreview => Some(Command::Refresh),
            CommandId::CopyFiles => Some(Command::Copy),
            CommandId::CutFiles => Some(Command::Cut),
            CommandId::PasteFiles => Some(Command::Paste),
            CommandId::Rename => Some(Command::Rename),
            CommandId::Properties => Some(Command::Properties),
            CommandId::NewFolder => Some(Command::NewFolder),
            CommandId::Undo => Some(Command::Undo),
            CommandId::Redo => Some(Command::Redo),
            CommandId::NewTab => Some(Command::NewTab),
            CommandId::CloseTab => Some(Command::CloseTab),
            CommandId::QuickPreview => Some(Command::QuickPreview),
            CommandId::PreviewPane => Some(Command::Inspector),
            _ => None,
        };
        let shortcut = if let Some(action) = action {
            current_label(action, cx).unwrap_or_default()
        } else if self.spec.id == CommandId::SearchWindow {
            crate::quick_hotkey::snapshot().filter(|s| s.registered).map_or_else(String::new, |s| s.binding)
        } else {
            self.spec.shortcut.to_owned()
        };
        if !shortcut.is_empty() {
            text.push_str(" · ");
            text.push_str(&shortcut);
        }
        if !self.state.enabled {
            if let Some(reason) = &self.state.disabled_reason {
                text.push_str(" · ");
                text.push_str(reason);
            }
        }
        text
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct HostCapabilities {
    pub selection_count: u64,
    pub has_root: bool,
    pub busy: bool,
    pub mutation_blocked: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub can_previous_result: bool,
    pub can_next_result: bool,
}
pub fn host_state(id: CommandId, c: HostCapabilities) -> CommandState {
    use CommandId::*;
    let selected = c.selection_count > 0;
    let reason = match id {
        CopyTarget | MoveTarget | Rename | BatchRename | Recycle if !selected => {
            Some(fm_settings::localization::tr("\u{8bf7}\u{5148}\u{9009}\u{62e9}\u{6587}\u{4ef6}"))
        }
        CopyTarget | MoveTarget | Rename | BatchRename | Recycle | PasteFiles | NewFolder
        | NewFile
            if c.busy =>
        {
            Some(
                fm_settings::localization::tr("\u{8bf7}\u{7b49}\u{5f85}\u{5f53}\u{524d}\u{6587}\u{4ef6}\u{64cd}\u{4f5c}\u{7ed3}\u{675f}"),
            )
        }
        CopyTarget | MoveTarget | Rename | BatchRename | Recycle | PasteFiles | NewFolder
        | NewFile
            if c.mutation_blocked =>
        {
            Some(
                fm_settings::localization::tr("\u{5f53}\u{524d}\u{64cd}\u{4f5c}\u{72b6}\u{6001}\u{4e0d}\u{5141}\u{8bb8}\u{4fee}\u{6539}\u{6587}\u{4ef6}"),
            )
        }
        PasteFiles | NewFolder | NewFile if !c.has_root => {
            Some(fm_settings::localization::tr("\u{76ee}\u{5f55}\u{5c1a}\u{672a}\u{5c31}\u{7eea}"))
        }
        CopyFiles | CutFiles if !selected => {
            Some(fm_settings::localization::tr("\u{8bf7}\u{5148}\u{9009}\u{62e9}\u{6587}\u{4ef6}"))
        }
        CopyFiles | CutFiles if c.busy => Some(
            fm_settings::localization::tr("\u{8bf7}\u{7b49}\u{5f85}\u{5f53}\u{524d}\u{6587}\u{4ef6}\u{64cd}\u{4f5c}\u{7ed3}\u{675f}"),
        ),
        Open | OpenWith | Reveal | Properties | CopyPath | Explorer | Terminal | QuickPreview if !selected => {
            Some(fm_settings::localization::tr("\u{8bf7}\u{5148}\u{9009}\u{62e9}\u{6587}\u{4ef6}"))
        }
        Undo if c.busy || !c.can_undo => {
            Some(fm_settings::localization::tr("\u{5f53}\u{524d}\u{6ca1}\u{6709}\u{53ef}\u{64a4}\u{9500}\u{7684}\u{64cd}\u{4f5c}"))
        }
        Redo if c.busy || !c.can_redo => {
            Some(fm_settings::localization::tr("\u{5f53}\u{524d}\u{6ca1}\u{6709}\u{53ef}\u{91cd}\u{505a}\u{7684}\u{64cd}\u{4f5c}"))
        }
        Back if !c.can_back => Some(fm_settings::localization::tr("\u{6ca1}\u{6709}\u{4e0a}\u{4e00}\u{4f4d}\u{7f6e}")),
        Forward if !c.can_forward => Some(fm_settings::localization::tr("\u{6ca1}\u{6709}\u{4e0b}\u{4e00}\u{4f4d}\u{7f6e}")),
        Parent if !c.has_root => Some(fm_settings::localization::tr("\u{76ee}\u{5f55}\u{5c1a}\u{672a}\u{5c31}\u{7eea}")),
        ResultsPrevious if !c.can_previous_result => {
            Some(fm_settings::localization::tr("\u{5df2}\u{7ecf}\u{662f}\u{7b2c}\u{4e00}\u{9875}\u{7ed3}\u{679c}"))
        }
        ResultsNext if !c.can_next_result => {
            Some(fm_settings::localization::tr("\u{5df2}\u{7ecf}\u{662f}\u{6700}\u{540e}\u{4e00}\u{9875}\u{7ed3}\u{679c}"))
        }
        _ => None,
    };
    match reason {
        Some(reason) => CommandState::disabled(reason),
        None => CommandState::enabled(true),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn more_menu_system_commands_have_presentation_and_selection_gates() {
        for key in ["system-open", "system-open-with", "system-reveal", "system-properties",
            "system-copy-path", "system-explorer", "system-terminal"] {
            let id = from_action_key(key).expect("every system menu item needs a catalog entry");
            assert!(!id.spec().label.is_empty());
            assert!(id.spec().icon.is_some());
            assert!(!host_state(id, HostCapabilities::default()).enabled);
            assert!(host_state(id, HostCapabilities { selection_count: 1, ..Default::default() }).enabled);
        }
    }
    #[test]
    fn real_toolbar_and_menu_aliases_share_the_admission_gate() {
        for key in [
            "copy",
            "menu-copy",
            "overflow-copy",
            "copy-target",
            "move",
            "menu-move",
            "overflow-move",
            "clipboard-copy",
            "clipboard-cut",
            "rename",
            "system-open",
        ] {
            let id = from_action_key(key).unwrap();
            assert!(
                !host_state(id, HostCapabilities::default()).enabled,
                "{key}"
            );
            let admitted = HostCapabilities {
                selection_count: 1,
                has_root: true,
                ..Default::default()
            };
            assert!(host_state(id, admitted).enabled, "{key}");
            if matches!(
                id,
                CommandId::CopyTarget
                    | CommandId::MoveTarget
                    | CommandId::CopyFiles
                    | CommandId::CutFiles
                    | CommandId::Rename
            ) {
                assert!(
                    !host_state(
                        id,
                        HostCapabilities {
                            busy: true,
                            ..admitted
                        }
                    )
                    .enabled,
                    "{key}"
                );
            }
        }
    }
    #[test]
    fn uncertain_history_blocks_mutation_without_disabling_read_only_actions() {
        let c = HostCapabilities {
            selection_count: 1,
            has_root: true,
            mutation_blocked: true,
            ..Default::default()
        };
        for id in [
            CommandId::CopyTarget,
            CommandId::MoveTarget,
            CommandId::Rename,
            CommandId::Recycle,
            CommandId::PasteFiles,
            CommandId::NewFolder,
        ] {
            assert!(!host_state(id, c).enabled);
        }
        assert!(host_state(CommandId::Open, c).enabled);
        assert!(host_state(CommandId::CopyFiles, c).enabled);
        assert_ne!(from_action_key("copy"), from_action_key("clipboard-copy"));
        assert_ne!(CommandId::PreviousFile, CommandId::PreviousPage);
        assert_ne!(CommandId::SearchCancel, CommandId::CancelOperation);
    }
}
