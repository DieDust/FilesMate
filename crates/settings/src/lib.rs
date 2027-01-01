pub mod compact_registry;
pub mod localization;
pub mod context_menu;
pub mod profile_paths;
#[cfg(windows)]
pub mod single_instance;
pub mod upgrade_checks;
pub mod runtime_preferences;
pub mod workspace_policy;
pub mod opening_preferences;
pub mod new_file_types;
pub mod skin;
pub mod search_preferences;
pub mod filter_sort_settings;
pub mod global_hotkey;
pub mod bookmarks;
pub mod collection;
pub mod sidebar;
pub mod transfer;
mod toolbar;
pub mod toolbar_layout;
pub mod view_preferences;
pub mod markdown_preview_preferences;
pub mod external_tools;
pub mod directory_sort_memory;
pub use toolbar::{Toolbar, ToolbarAction};
mod navigation;
pub use navigation::*;
pub const SCHEMA: u16 = 18;
pub mod schema17_transfer;
#[cfg(test)]
mod logical_tabs_tests;
mod sessions;
pub use sessions::{SessionRepository, ViewReference};
// Isolated preferences: bounded reads, retained legacy sources, atomic owned writes.
use fm_contracts::{Skin, SortKey, ThemeSnapshot};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
};
pub mod recursive_preferences;
pub const LIMIT: u64 = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchScope {
    Directory,
    Subtree,
    Global,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Column {
    Name,
    Location,
    Type,
    Size,
    Modified,
    Created,
    Extension,
    Attributes,
    Accessed,
    FullPath,
    Tags,
    NameLength,
    ReadOnly,
    Compressed,
    FolderName,
    PathLength,
    Hidden,
    System,
    ArchiveFlag,
    Encrypted,
}
impl Column {
    pub const ALL: [Self; 20] = [
        Self::Name,
        Self::Location,
        Self::Type,
        Self::Size,
        Self::Modified,
        Self::Created,
        Self::Extension,
        Self::Attributes,
        Self::Accessed,
        Self::FullPath,
        Self::Tags,
        Self::NameLength,
        Self::ReadOnly,
        Self::Compressed,
        Self::FolderName,
        Self::PathLength,
        Self::Hidden,
        Self::System,
        Self::ArchiveFlag,
        Self::Encrypted,
    ];
    pub fn sort_key(self) -> fm_contracts::SortKey {
        use fm_contracts::SortKey;
        match self {
            Self::Name => SortKey::Name,
            Self::Location => SortKey::Location,
            Self::Type => SortKey::Type,
            Self::Size => SortKey::Size,
            Self::Modified => SortKey::Modified,
            Self::Created => SortKey::Created,
            Self::Extension => SortKey::Extension,
            Self::Attributes => SortKey::Attributes,
            Self::Accessed => SortKey::Accessed,
            Self::FullPath => SortKey::FullPath,
            Self::Tags => SortKey::Tags,
            Self::NameLength => SortKey::NameLength,
            Self::ReadOnly => SortKey::ReadOnly,
            Self::Compressed => SortKey::Compressed,
            Self::FolderName => SortKey::FolderName,
            Self::PathLength => SortKey::PathLength,
            Self::Hidden => SortKey::Hidden,
            Self::System => SortKey::System,
            Self::ArchiveFlag => SortKey::ArchiveFlag,
            Self::Encrypted => SortKey::Encrypted,
        }
    }
    pub fn id(self) -> &'static str {
        self.sort_key().id()
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|column| column.id() == id)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => crate::localization::tr("名称"),
            Self::Location => crate::localization::tr("位置"),
            Self::Type => crate::localization::tr("类型"),
            Self::Size => crate::localization::tr("大小"),
            Self::Modified => crate::localization::tr("修改"),
            Self::Created => crate::localization::tr("创建"),
            Self::Extension => crate::localization::tr("扩展"),
            Self::Attributes => crate::localization::tr("属性"),
            Self::Accessed => crate::localization::tr("访问"),
            Self::FullPath => crate::localization::tr("完整路径"),
            Self::Tags => crate::localization::tr("标签"),
            Self::NameLength => crate::localization::tr("名称长度"),
            Self::ReadOnly => crate::localization::tr("只读状态"),
            Self::Compressed => crate::localization::tr("NTFS 压缩"),
            Self::FolderName => crate::localization::tr("column.folder_name"),
            Self::PathLength => crate::localization::tr("column.path_length"),
            Self::Hidden => crate::localization::tr("column.hidden"),
            Self::System => crate::localization::tr("column.system"),
            Self::ArchiveFlag => crate::localization::tr("column.archive_flag"),
            Self::Encrypted => crate::localization::tr("column.encrypted"),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Application content scale; OS monitor DPI is applied separately.
    pub ui_scale_percent: u16,
    /// An absent choice follows the Windows display language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<localization::Language>,
    pub skin: Skin,
    /// Absent in older profiles: retain Fixed(skin), including Forest.
    /// Explicit null/unknown policy values are invalid, never a silent fallback.
    #[serde(default, deserialize_with = "skin::theme_policy::deserialize_policy", skip_serializing_if = "Option::is_none")]
    pub theme_policy: Option<skin::theme_policy::ThemePolicy>,
    pub custom_skin: Option<skin::SkinDocument>,
    pub skin_library: skin::SkinLibrary,
    #[serde(flatten)]
    pub extensions: std::collections::BTreeMap<String, serde_json::Value>,
    pub font: String,
    pub name_size: f32,
    pub details_size: f32,
    pub reduce_motion: bool,
    pub folder_transition_animation: bool,
    /// Missing in older profiles: retain the existing FilesMate icon presentation.
    pub use_system_file_icons: bool,
    /// The Windows 11 preset has its own choice, defaulting to Shell artwork.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explorer_system_file_icons: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub show_file_path_tooltip: bool,
    pub background_opacity: u8,
    pub sort: SortKey,
    pub descending: bool,
    pub search_scope: SearchScope,
    pub recursive_depth: u16,
    pub recursive_click: recursive_preferences::RecursiveClick,
    /// Start audio and video when they open in the standalone Quick Preview.
    pub preview_media_autoplay: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_tools: Vec<external_tools::Tool>,
    pub markdown_preview: markdown_preview_preferences::MarkdownPreviewPreferences,
    pub columns: Vec<Column>,
    pub view: view_preferences::ViewPreferences,
    #[serde(default, deserialize_with = "search_preferences::read")]
    pub search: search_preferences::SearchPreferences,
    pub backup: bool,
    pub operations: fm_contracts::operation_preferences::OperationPreferences,
    pub file_backup: fm_contracts::operation_preferences::FileBackupPreferences,
    pub navigation: Navigation,
    pub search_navigation: Navigation,
    pub toolbar: Toolbar,
    pub new_file_types: new_file_types::NewFileCatalog,
    pub opening: opening_preferences::OpeningPreferences,
    pub context_menu: context_menu::ContextMenuPreferences,
    pub workspace: workspace_policy::WorkspacePreferences,
    pub runtime: runtime_preferences::RuntimePreferences,
    #[serde(default, skip_serializing_if = "fm_contracts::app_compatibility::AppRules::is_default")]
    pub app_compatibility: fm_contracts::app_compatibility::AppRules,
    pub bookmark_bar_visible: bool,
    pub bookmark_next_id: u64,
    pub collection: collection::Collection,
    pub sidebar: sidebar::Sidebar,
    #[serde(default)]
    pub transfer: transfer::TransferPreferences,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            ui_scale_percent: 100,
            language: None,
            skin: Skin::Light,
            theme_policy: None,
            custom_skin: None,
            skin_library: Default::default(),
            extensions: Default::default(),
            app_compatibility: Default::default(),
            font: "Segoe UI".into(),
            name_size: 13.,
            details_size: 12.,
            reduce_motion: false,
            folder_transition_animation: true,
            use_system_file_icons: false,
            explorer_system_file_icons: None,
            show_file_path_tooltip: false,
            background_opacity: 100,
            sort: SortKey::Name,
            descending: false,
            search_scope: SearchScope::Subtree,
            recursive_depth: 1,
            recursive_click: Default::default(),
            preview_media_autoplay: true,
            external_tools: Vec::new(),
            markdown_preview: Default::default(),
            columns: vec![
                Column::Name,
                Column::Location,
                Column::Type,
                Column::Size,
                Column::Modified,
                Column::Tags,
            ],
            view: Default::default(),
            search: Default::default(),
            backup: true,
            operations: Default::default(),
            file_backup: Default::default(),
            navigation: Navigation::default(),
            search_navigation: Navigation::default(),
            toolbar: Toolbar::default(),
            new_file_types: Default::default(),
            opening: Default::default(),
            context_menu: Default::default(),
            workspace: Default::default(),
            runtime: Default::default(),
            bookmark_bar_visible: true,
            bookmark_next_id: 1,
            collection: Default::default(),
            sidebar: Default::default(),
            transfer: Default::default(),
        }
    }
}
impl Preferences {
    pub fn validate(&self) -> Result<(), String> {
        if ![100, 125, 150, 200].contains(&self.ui_scale_percent) {
            return Err("Application scale must be 100, 125, 150 or 200".into());
        }
        if let Some(skin::theme_policy::ThemePolicy::Fixed(mode)) = self.theme_policy {
            if mode != self.skin { return Err("Fixed theme policy differs from retained skin".into()); }
        }
        if let Some(skin) = &self.custom_skin { skin.validate()?; }
        self.skin_library.validate()?;
        self.operations.validate()?;
        self.file_backup.validate()?;
        self.view.validate()?;
        external_tools::validate(&self.external_tools).map_err(|key| localization::tr(key).to_owned())?;
        self.search.validate()?;
        self.workspace.validate()?;
        self.navigation.validate()?;
        self.search_navigation.validate()?;
        self.toolbar.validate()?;
        self.context_menu.validate()?;
        self.new_file_types.validate()?;
        self.collection.validate()?;
        self.sidebar.validate()?;
        self.transfer.validate()?;
        if self.bookmark_next_id == 0 || self.bookmark_next_id > 1_000_001 {
            return Err("Bookmark identity budget is invalid".into());
        }
        if self.font.trim().is_empty()
            || self.font.chars().count() > 100
            || self
                .font
                .chars()
                .any(|c| c.is_control() || "/\\#:".contains(c))
        {
            return Err(crate::localization::tr("字体名称无效").into());
        }
        if !self.name_size.is_finite()
            || !(10. ..=24.).contains(&self.name_size)
            || !self.details_size.is_finite()
            || !(10. ..=20.).contains(&self.details_size)
        {
            return Err(crate::localization::tr("名称字号 10–24，详情字号 10–20").into());
        }
        if !(runtime_preferences::MIN_BACKGROUND_OPACITY..=runtime_preferences::MAX_BACKGROUND_OPACITY).contains(&self.background_opacity) {
            return Err(format!("{} ({}–{}%)", crate::localization::tr("不透明度"), runtime_preferences::MIN_BACKGROUND_OPACITY, runtime_preferences::MAX_BACKGROUND_OPACITY));
        }
        if self.recursive_depth == 0 {
            return Err(crate::localization::tr("递归层数为 1–65535").into());
        }
        if self.columns.len() > Column::ALL.len()
            || !self.columns.contains(&Column::Name)
            || self
                .columns
                .iter()
                .enumerate()
                .any(|(i, c)| self.columns[..i].contains(c))
        {
            return Err(crate::localization::tr("列配置须含名称且不能重复").into());
        }
        Ok(())
    }
    pub fn theme(&self, revision: u64) -> ThemeSnapshot {
        self.theme_for_mode(self.skin, revision)
    }

    /// Preview a palette without changing or cloning the user's preferences.
    pub fn theme_for_mode(&self, mode: Skin, revision: u64) -> ThemeSnapshot {
        let mut t = ThemeSnapshot::new(mode, revision);
        if let Some((skin, explorer)) = skin::builtin_skins::resolved_document(self) {
            skin.palette(mode).apply(&mut t);
            t.explorer = explorer;
        }
        t.font = self.font.clone();
        t.font_size = self.name_size;
        t.details_font_size = self.details_size;
        t.row_height = (self.name_size.max(self.details_size) * 1.6)
            .ceil()
            .max(22.)
            + 6.;
        let base_alpha = (self.background_opacity as f32 / 100.).clamp(0.15, 1.0);
        let material = self.window_material();
        t.background_alpha = if material.has_background_image() && material.image_opacity > 0 {
            let img_strength = material.image_opacity as f32 / 100.0;
            (base_alpha * (1.0 - img_strength * 0.72)).clamp(0.14, 0.96)
        } else {
            base_alpha
        };
        t.reduce_motion = self.reduce_motion;
        if t.reduce_motion {
            t.animation_ms = 0;
        }
        t
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema: u16,
    pub revision: u64,
    pub preferences: Preferences,
}
#[derive(Debug)]
pub struct Loaded {
    pub snapshot: Snapshot,
    pub notice: String,
    pub writable: bool,
}
pub struct Store {
    // Process-local provenance, never inferred from revision or persisted markers.
    fresh_initialization: bool,
    directory: PathBuf,
    _owner: File,
    blocked: bool,
    // Compact registry I/O uncertainty latches for this settings owner only.
    // It neither blocks unrelated preferences nor resets the SQLite write gate.
    compact_registry_poisoned: bool,
    compact_registry_session: std::sync::Arc<()>,
    sessions: SessionRepository,
    gc_notice: Option<String>,
}
fn retained_original_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() { return Err("Migration original is not a regular file".into()); }
            #[cfg(windows)] {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 { return Err("Migration original is a reparse point".into()); }
            }
            read(path).map(Some)
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}
fn read(path: &Path) -> Result<Vec<u8>, String> {
    let file = fm_platform_windows::source_lease(path, false).map_err(|e| e.to_string())?;
    read_checked(file)
}

fn read_checked(mut f: File) -> Result<Vec<u8>, String> {
    let meta = f.metadata().map_err(|e|e.to_string())?;
    if !meta.is_file() { return Err("Settings source is not a regular file".into()); }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err("Settings source is a reparse point".into()); }
    }
    if meta.len() > LIMIT {
        return Err(crate::localization::tr("配置超过 1 MiB").into());
    }
    // The checked length is a hint only. Keep the bounded read in case the
    // file grows while it is open.
    let mut bytes = Vec::with_capacity(meta.len() as usize + 1);
    Read::by_ref(&mut f)
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err(crate::localization::tr("配置超过 1 MiB").into());
    }
    Ok(bytes)
}

fn open_preference_snapshot(path: &Path) -> std::io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::Duration;

        // The owner replaces settings.json atomically. A reader pins one
        // complete file without blocking that replacement or sharing writes.
        let mut options = OpenOptions::new();
        options.read(true).share_mode(0x01 | 0x04).custom_flags(0x00200000);
        for delay in [10, 25, 50, 100, 200, 400, 800] {
            match options.open(path) {
                Err(error) if matches!(error.raw_os_error(), Some(32 | 33)) => {
                    std::thread::sleep(Duration::from_millis(delay));
                }
                result => return result,
            }
        }
        options.open(path)
    }
    #[cfg(not(windows))]
    {
        fm_platform_windows::source_lease(path, false)
    }
}

fn json(bytes: &[u8]) -> Result<serde_json::Value, String> {
    serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
        .map_err(|e| e.to_string())
}
// Conservatively distinguish a brand-new profile from retained settings/session evidence.
// owner.lock is the only entry Store::open itself has created at this point.
fn profile_has_only_owner_lock(directory: &Path) -> Result<bool, String> {
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        if entry.map_err(|e| e.to_string())?.file_name() != "owner.lock" {
            return Ok(false);
        }
    }
    Ok(true)
}
impl Store {
    /// Secondary processes can consume current settings without opening an
    /// owner lock, migrating settings or recovering another process's writes.
    pub fn read_snapshot(directory: &Path) -> Result<Snapshot, String> {
        let file = open_preference_snapshot(&directory.join("settings.json")).map_err(|error| error.to_string())?;
        let value = json(&read_checked(file)?)?;
        let snapshot: Snapshot = serde_json::from_value(value).map_err(|error| error.to_string())?;
        if snapshot.schema != SCHEMA {
            return Err("File manager needs to finish settings migration".into());
        }
        validate_snapshot_structure(&snapshot)?;
        Ok(snapshot)
    }

    pub fn read_only_sessions(directory: &Path) -> SessionRepository {
        SessionRepository::new(directory, false)
    }

    /// True only for this lock-owning open after its fresh initial save succeeded.
    /// Existing/backup/legacy input and failed initialization never grant this evidence.
    pub fn fresh_initialization(&self) -> bool { self.fresh_initialization }
    pub fn open(directory: PathBuf, legacy: Option<&Path>) -> Result<(Self, Loaded), String> {
        Self::open_with_initial_preferences(directory, legacy, |_| {})
    }

    /// Apply product defaults only as part of this Store's first durable save.
    pub fn open_with_initial_preferences(
        directory: PathBuf,
        legacy: Option<&Path>,
        initialize: impl FnOnce(&mut Preferences),
    ) -> Result<(Self, Loaded), String> {
        Self::open_with_admission(directory, legacy, initialize, |_| Ok(()))
    }

    /// Inspect the same size-checked document that will be loaded, under the owner
    /// lock. Admission failures are fatal, before migration or recovery writes.
    pub fn open_with_admission(
        directory: PathBuf,
        legacy: Option<&Path>,
        initialize: impl FnOnce(&mut Preferences),
        admit: impl FnOnce(&serde_json::Value) -> Result<(), String>,
    ) -> Result<(Self, Loaded), String> {
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        if fs::symlink_metadata(&directory)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err(crate::localization::tr("配置目录不允许链接").into());
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let owner = options
            .open(directory.join("owner.lock"))
            .map_err(|e| e.to_string())?;
        let sessions = SessionRepository::new(&directory, true);
        let mut store = Self {
            fresh_initialization: false,
            directory,
            _owner: owner,
            blocked: false,
            compact_registry_poisoned: false,
            compact_registry_session: std::sync::Arc::new(()),
            sessions,
            gc_notice: None,
        };
        let file = store.directory.join("settings.json");
        if file.exists() {
            let document = read(&file).and_then(|bytes| Ok((json(&bytes)?, bytes)));
            if let Ok((original, _)) = &document {
                admit(original)?;
            }
            let parsed = document
                .and_then(|(v, bytes)| {
                    let missing_search = v["preferences"].get("search").is_none();
                    let mut snapshot = Snapshot::deserialize(&v).map_err(|e| e.to_string())?;
                    if missing_search {
                        snapshot.preferences.search.sort = snapshot.preferences.sort.id().into();
                        snapshot.preferences.search.descending = snapshot.preferences.descending;
                    }
                    Ok((snapshot, bytes, v))
                })
                .and_then(|(s, bytes, original)| {
                    if !(1..=SCHEMA).contains(&s.schema) {
                        return Err(crate::localization::format("不支持设置版本 {}", &[("0", format!("{}", s.schema))]));
                    }
                    validate_snapshot_structure(&s)?;
                    Ok((s, bytes, original))
                });
            return match parsed {
                Ok((mut snapshot, bytes, original)) => {
                    let legacy_envelope = snapshot.schema < 7;
                    let migrating = snapshot.schema != SCHEMA;
                    if migrating {
                        let base = store
                            .directory
                            .join(format!("schema{}-original.json", snapshot.schema));
                        let original = if retained_original_bytes(&base)?.is_some_and(|old|old != bytes) {
                            store.directory.join(format!(
                                "schema{}-original-{}.json",
                                snapshot.schema,
                                sessions::digest(&bytes)
                            ))
                        } else {
                            base
                        };
                        if let Some(existing) = retained_original_bytes(&original)? {
                            if existing != bytes { return Err("Retained migration original differs; refusing overwrite".into()); }
                        } else {
                            let mut retained = OpenOptions::new()
                                .write(true)
                                .create_new(true)
                                .open(&original)
                                .map_err(|e| e.to_string())?;
                            retained
                                .write_all(&bytes)
                                .and_then(|_| retained.sync_all())
                                .map_err(|e| e.to_string())?;
                        }
                        snapshot.schema = SCHEMA;
                    }
                    drop(bytes);
                    let normalized = serde_json::to_value(&snapshot).map_err(|e| e.to_string())?;
                    // Schemas 1–6 can carry opaque metadata in the archived outer document.
                    // Preferences are checked for every schema before enabling writes.
                    let field_error = if legacy_envelope {
                        preserved_json_fields(&original["preferences"], &normalized["preferences"])
                    } else {
                        preserved_json_fields(&original, &normalized)
                    }.err();
                    drop(original);
                    drop(normalized);
                    // An existing document may be saved compactly. Migration
                    // still requires the new schema and readable JSON to fit.
                    let budget_error = field_error.or_else(|| {
                        check_profile_budget(&snapshot, migrating).err()
                    });
                    if budget_error.is_some() { store.blocked = true; store.sessions.disable(); }
                    let writable = budget_error.is_none();
                    Ok((
                        store,
                        Loaded {
                            snapshot,
                            notice: budget_error.map(|e|crate::localization::format("设置已只读加载；为保留原始数据，已阻止不受支持的迁移写入：{e}", &[("e", e)]))
                                .unwrap_or_default(),
                            writable,
                        },
                    ))
                }
                Err(e) => {
                    store.blocked = true;
                    store.sessions.disable();
                    Ok((
                        store,
                        Loaded {
                            snapshot: Snapshot {
                                schema: SCHEMA,
                                revision: 0,
                                preferences: Preferences::default(),
                            },
                            notice: crate::localization::format("配置保留原件，写入已阻止：{e}", &[("e", format!("{}", e))]),
                            writable: false,
                        },
                    ))
                }
            };
        }
        let mut fresh_profile = profile_has_only_owner_lock(&store.directory)?;
        let mut prefs = Preferences::default();
        let mut notices = Vec::new();
        if let Some(legacy) = legacy {
            for name in ["appearance.json", "explorer.json", "search-index.json"] {
                let source = legacy.join(name);
                if !source.exists() {
                    continue;
                }
                // Even unreadable/invalid legacy input is not a new user.
                fresh_profile = false;
                let bytes = match read(&source) {
                    Ok(b) => b,
                    Err(e) => {
                        notices.push(crate::localization::format("{name} 迁移失败：{e}", &[("name", format!("{}", name)), ("e", format!("{}", e))]));
                        store.blocked = true;
                        store.sessions.disable();
                        continue;
                    }
                };
                // Exact bounded copies retain all unsupported fields. Never write the source.
                let backup = store.directory.join(format!("legacy-{name}"));
                if !backup.exists() {
                    let mut f = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&backup)
                        .map_err(|e| e.to_string())?;
                    f.write_all(&bytes)
                        .and_then(|_| f.sync_all())
                        .map_err(|e| e.to_string())?;
                }
                match json(&bytes).and_then(|v| migrate(name, &v, &mut prefs)) {
                    Ok(()) => notices.push(crate::localization::format("已只读迁移 {name} 的受支持字段；其余保留副本", &[("name", format!("{}", name))])),
                    Err(e) => {
                        notices.push(crate::localization::format("{name} 迁移失败：{e}", &[("name", format!("{}", name)), ("e", format!("{}", e))]));
                        store.blocked = true;
                        store.sessions.disable();
                    }
                }
            }
        }
        if fresh_profile {
            prefs.custom_skin = Some(skin::builtin_skins::document(
                skin::builtin_skins::BuiltinSkinId::Windows11,
            ));
            prefs.set_theme_policy(skin::theme_policy::ThemePolicy::System);
            initialize(&mut prefs);
            // Preferences::default supplies 100% when there is no explicit preference.
        }
        let snapshot = Snapshot {
            schema: SCHEMA,
            revision: 1,
            preferences: prefs,
        };
        snapshot.preferences.validate()?;
        if !store.blocked {
            store.save(&snapshot)?;
            store.fresh_initialization = fresh_profile;
        }
        let writable = !store.blocked;
        let notice = if notices.is_empty() {
            crate::localization::tr("独立设置已初始化").into()
        } else {
            notices.join("；")
        };
        Ok((
            store,
            Loaded {
                snapshot,
                notice,
                writable,
            },
        ))
    }
    pub fn sessions(&self) -> SessionRepository {
        self.sessions.clone()
    }
    pub fn save(&mut self, snapshot: &Snapshot) -> Result<(), String> {
        if self.blocked {
            return Err(crate::localization::tr("源配置损坏或版本未知，原件保持；本次偏好尚未保存").into());
        }
        if snapshot.schema != SCHEMA {
            return Err(crate::localization::tr("设置版本不匹配").into());
        }
        let bytes = encode_snapshot(snapshot)?;
        let _lease =
            fm_platform_windows::directory_lease(&self.directory).map_err(|e| e.to_string())?;
        let target = self.directory.join("settings.json");
        let temp = self
            .directory
            .join(format!("write-{}.json", std::process::id()));
        // Temp belongs to this exclusively locked store; recover a bounded abandoned write.
        if temp.exists() {
            fs::remove_file(&temp).map_err(|e| e.to_string())?;
        }
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        drop(f);
        if target.exists() && snapshot.preferences.backup {
            let previous = read(&target)?;
            let backup = self.directory.join("settings.bak");
            fs::write(&backup, previous).map_err(|e| e.to_string())?;
        }
        fm_platform_windows::replace_owned_file(&temp, &target).map_err(|e| e.to_string())?;
        self.gc_notice = self.collect_sessions(snapshot).err();
        Ok(())
    }
    fn collect_sessions(&self, snapshot: &Snapshot) -> Result<(), String> {
        let mut live = snapshot.preferences.navigation.referenced_views();
        live.extend(snapshot.preferences.search_navigation.referenced_views());
        // Every retained migration source protects its rollback snapshots, including
        // digest-suffixed originals created when a different source already exists.
        for entry in fs::read_dir(&self.directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "settings.bak"
                || (name.starts_with("schema")
                    && name.contains("-original")
                    && name.ends_with(".json"))
            {
                let file = entry.path();
                let old: Snapshot =
                    serde_json::from_value(json(&read(&file)?)?).map_err(|e| e.to_string())?;
                if !(1..=SCHEMA).contains(&old.schema) {
                    return Err(crate::localization::tr("备份版本未知，会话快照回收暂停").into());
                }
                validate_snapshot_structure(&old)?;
                live.extend(old.preferences.navigation.referenced_views());
                live.extend(old.preferences.search_navigation.referenced_views());
            }
        }
        self.sessions.collect(live)
    }
    pub fn writer(
        mut self,
    ) -> (
        SyncSender<Snapshot>,
        Receiver<(u64, Result<Option<String>, String>)>,
    ) {
        let (tx, rx) = mpsc::sync_channel::<Snapshot>(8);
        let (ack, events) = mpsc::sync_channel(8);
        std::thread::Builder::new()
            .name("fm-settings".into())
            .spawn(move || {
                while let Ok(mut s) = rx.recv() {
                    while let Ok(new) = rx.try_recv() {
                        if new.revision > s.revision {
                            s = new;
                        }
                    }
                    let r = self.save(&s).map(|_| self.gc_notice.take());
                    if ack.send((s.revision, r)).is_err() {
                        break;
                    }
                }
            })
            .expect("settings writer");
        (tx, events)
    }
    /// Shared experimental owner uses the same save/notice operation; no second owner.
    pub fn save_snapshot_receipt(&mut self, snapshot: &Snapshot) -> Result<Option<String>, String> {
        self.save(snapshot).map(|_| self.gc_notice.take())
    }
    pub fn writer_with_receipts(
        mut self,
    ) -> (
        SyncSender<Snapshot>,
        Receiver<(Snapshot, Result<Option<String>, String>)>,
    ) {
        let (tx, rx) = mpsc::sync_channel::<Snapshot>(8);
        let (ack, events) = mpsc::sync_channel(8);
        std::thread::Builder::new()
            .name("fm-settings".into())
            .spawn(move || {
                while let Ok(mut s) = rx.recv() {
                    while let Ok(new) = rx.try_recv() {
                        if new.revision > s.revision {
                            s = new;
                        }
                    }
                    let timing=fm_contracts::directory_timing::Span::new("settings_background_save",std::path::Path::new(""));
                    let r = self.save(&s).map(|_| self.gc_notice.take());
                    drop(timing);
                    if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("settings_background_saved",std::path::Path::new(""),serde_json::json!({"revision":s.revision,"ok":r.is_ok()}));}
                    if ack.send((s, r)).is_err() {
                        break;
                    }
                }
            })
            .expect("settings writer");
        (tx, events)
    }
}
/// Validate the complete snapshot against its actual on-disk byte budget.
/// Logical tab admission must use this, not the legacy eight-tab constant.
pub fn validate_snapshot_bytes(snapshot: &Snapshot) -> Result<usize, String> {
    encode_snapshot(snapshot).map(|bytes| bytes.len())
}
fn validate_snapshot_structure(snapshot: &Snapshot) -> Result<(), String> {
    if !(1..=SCHEMA).contains(&snapshot.schema) {
        return Err("Unsupported settings schema".into());
    }
    // Preferences already checks both navigation histories against SCHEMA.
    // Older files must additionally pass their original, stricter limits.
    snapshot.preferences.validate()?;
    if snapshot.schema != SCHEMA {
        snapshot.preferences.navigation.validate_for_schema(snapshot.schema)?;
        snapshot.preferences.search_navigation.validate_for_schema(snapshot.schema)?;
    }
    Ok(())
}
fn encode_snapshot(snapshot: &Snapshot) -> Result<Vec<u8>, String> {
    encode_profile(snapshot, true)
}

fn encode_profile(snapshot: &Snapshot, allow_compact: bool) -> Result<Vec<u8>, String> {
    validate_snapshot_structure(snapshot)?;
    encode_validated_profile(snapshot, allow_compact)
}

fn encode_validated_profile(snapshot: &Snapshot, allow_compact: bool) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    if bounded_json(snapshot, true, Some(&mut bytes))?.is_some() { return Ok(bytes); }
    bytes.clear();
    if allow_compact && bounded_json(snapshot, false, Some(&mut bytes))?.is_some() { return Ok(bytes); }
    Err("Settings exceed 1 MiB".into())
}

fn check_profile_budget(snapshot: &Snapshot, migrating: bool) -> Result<(), String> {
    if migrating { validate_snapshot_structure(snapshot)?; }
    bounded_json(snapshot, migrating, None)?.map(|_| ()).ok_or_else(|| "Settings exceed 1 MiB".into())
}

/// Count the same escaped UTF-8 bytes for preflight and persistence. Only the
/// writer needs a copy. Stop at the budget even for very large histories.
fn bounded_json(value: &impl serde::Serialize, pretty: bool, output: Option<&mut Vec<u8>>)
    -> Result<Option<usize>, String>
{
    struct Buffer<'a> { output: Option<&'a mut Vec<u8>>, size: usize, exceeded: bool }
    impl Write for Buffer<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > LIMIT as usize - self.size {
                self.exceeded = true;
                return Err(std::io::Error::other("Settings exceed 1 MiB"));
            }
            if let Some(buffer) = &mut self.output {
                buffer.try_reserve(bytes.len()).map_err(std::io::Error::other)?;
                buffer.extend_from_slice(bytes);
            }
            self.size += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut buffer = Buffer { output, size: 0, exceeded: false };
    let result = if pretty { serde_json::to_writer_pretty(&mut buffer, value) }
                 else { serde_json::to_writer(&mut buffer, value) };
    if buffer.exceeded { Ok(None) } else { result.map(|()| Some(buffer.size)).map_err(|e| e.to_string()) }
}

/// Open tabs take priority over the oldest entries in the window's reopen history.
/// Preflight and persistence use the same records. Other preferences and live tabs are preserved.
pub fn fit_navigation_history(snapshot: &mut Snapshot, primary: bool) -> Result<(), String> {
    validate_snapshot_structure(snapshot)?;
    if bounded_json(snapshot, false, None)?.is_some() { return Ok(()); }
    let nav = if primary { &mut snapshot.preferences.navigation } else { &mut snapshot.preferences.search_navigation };
    if nav.closed.is_empty() { return Err("Settings exceed 1 MiB".into()); }
    let closed = std::mem::take(&mut nav.closed);
    let size_without_closed = bounded_json(snapshot, false, None);
    let nav = if primary { &mut snapshot.preferences.navigation } else { &mut snapshot.preferences.search_navigation };
    nav.closed = closed;
    let bytes = size_without_closed?.ok_or("Settings exceed 1 MiB")?;
    let mut remaining = LIMIT as usize - bytes;
    let mut keep = 0;
    for tab in nav.closed.iter().rev() {
        let Some(size) = bounded_json(tab, false, None)? else { break; };
        let bytes = size + usize::from(keep > 0);
        if bytes > remaining { break; }
        remaining -= bytes;
        keep += 1;
    }
    nav.closed.drain(..nav.closed.len() - keep);
    Ok(())
}

fn migrate(name: &str, v: &serde_json::Value, p: &mut Preferences) -> Result<(), String> {
    if !v.is_object() {
        return Err(crate::localization::tr("旧配置必须为对象").into());
    }
    if name == "appearance.json" {
        if let Some(theme) = v.get("theme") {
            use skin::theme_policy::ThemePolicy;
            let policy = match theme.as_str() {
                Some("Dark") => ThemePolicy::Fixed(Skin::Dark),
                Some("Light") => ThemePolicy::Fixed(Skin::Light),
                Some("System") => ThemePolicy::System,
                _ => return Err(crate::localization::tr("未知或损坏的旧主题；保留原值").into()),
            };
            p.set_theme_policy(policy);
        }
        if let Some(font) = v["fileFontFamily"].as_str() {
            if !font.trim().is_empty() {
                p.font = font.trim().into();
            }
        }
        if let Some(n) = v["fileNameFontSize"].as_f64() {
            p.name_size = n as f32;
        }
        if let Some(n) = v["fileDetailsFontSize"].as_f64() {
            p.details_size = n as f32;
        }
        if let Some(m) = v["reduceMotion"].as_str() {
            p.reduce_motion = m == "On";
        }
    } else if name == "explorer.json" {
        p.opening.migrate_explorer(v)?;
        p.workspace.migrate_explorer(v)?;
        if let Some(restore) = v.get("restoreLastSession").and_then(|v| v.as_bool()) { p.navigation.restore = restore; }
        if let Some(a) = v["defaultSortAscending"].as_bool() {
            p.descending = !a;
        }
    } else if let Some(s) = v["resultSort"].as_str() {
        match s {
            "Name" => {
                p.sort = SortKey::Name;
                p.descending = false;
            }
            "NameDescending" => {
                p.sort = SortKey::Name;
                p.descending = true;
            }
            "ModifiedDescending" => {
                p.sort = SortKey::Modified;
                p.descending = true;
            }
            "SizeDescending" => {
                p.sort = SortKey::Size;
                p.descending = true;
            }
            "Priority" | "Path" => return Err(crate::localization::format("旧搜索排序 {s} 尚未实现，保留原值", &[("s", format!("{}", s))])),
            _ => return Err(crate::localization::tr("未知搜索排序").into()),
        }
    }
    p.validate()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_profiles_follow_the_global_mode_and_only_store_overrides() {
        use fm_contracts::app_compatibility::{Rule, SOLIDWORKS};
        let old = serde_json::to_value(Preferences::default()).unwrap();
        assert!(old.get("app_compatibility").is_none());
        let mut prefs: Preferences = serde_json::from_value(old).unwrap();
        assert_eq!(prefs.app_compatibility.get(SOLIDWORKS), Some(Rule::default()));
        assert!(prefs.app_compatibility.set(SOLIDWORKS, Rule::NATIVE));
        let edited = serde_json::to_value(prefs).unwrap();
        assert_eq!(edited["app_compatibility"][SOLIDWORKS]["dialogs"], "system");
        let mut restored: Preferences = serde_json::from_value(edited).unwrap();
        assert_eq!(restored.app_compatibility.get(SOLIDWORKS), Some(Rule::NATIVE));
        restored.app_compatibility.reset(SOLIDWORKS);
        assert!(serde_json::to_value(restored).unwrap().get("app_compatibility").is_none());
    }

    #[test]
    fn preflight_counts_escaped_utf8_exactly_and_respects_the_inclusive_limit() {
        let value = serde_json::json!({"folder": "日本語 资料 🌱", "path": "C:\\新建\\a\t\"b\n", "n": [1, 2]});
        for pretty in [false, true] {
            let expected = if pretty { serde_json::to_vec_pretty(&value) } else { serde_json::to_vec(&value) }.unwrap();
            assert_eq!(bounded_json(&value, pretty, None).unwrap(), Some(expected.len()));
            let mut output = Vec::new();
            assert_eq!(bounded_json(&value, pretty, Some(&mut output)).unwrap(), Some(expected.len()));
            assert_eq!(output, expected);
        }
        let mut text = "a".repeat(LIMIT as usize - 2);
        assert_eq!(bounded_json(&text, false, None).unwrap(), Some(LIMIT as usize));
        text.push('a');
        assert_eq!(bounded_json(&text, false, None).unwrap(), None);
    }

    #[test]
    fn compact_only_profile_can_reopen_but_cannot_skip_the_migration_budget() {
        let mut snapshot = Snapshot { schema: SCHEMA, revision: 2, preferences: Preferences::default() };
        snapshot.preferences.extensions.insert("extra".to_string(), serde_json::json!(""));
        let available = LIMIT as usize - serde_json::to_vec(&snapshot).unwrap().len();
        snapshot.preferences.extensions.insert("extra".to_string(), serde_json::json!("x".repeat(available)));
        assert!(check_profile_budget(&snapshot, false).is_ok());
        assert!(check_profile_budget(&snapshot, true).is_err());
        let bytes = encode_validated_profile(&snapshot, true).unwrap();
        assert_eq!(bytes.len(), LIMIT as usize);
        assert_eq!(bytes, serde_json::to_vec(&snapshot).unwrap());
        assert!(encode_validated_profile(&snapshot, false).is_err());
    }

    #[test]
    fn schema1_original_is_retained_before_navigation_schema2_restart() {
        let p = fixture("navigation-v2");
        let directory = p.join("private-directory");
        fs::create_dir_all(&directory).unwrap();
        let old=br#"{"schema":1,"revision":7,"preferences":{"skin":"Forest","backup":true},"retained_unknown":{"original":true}}"#;
        fs::write(p.join("settings.json"), old).unwrap();
        let (mut store, loaded) = Store::open(p.clone(), None).unwrap();
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(fs::read(p.join("schema1-original.json")).unwrap(), old);
        let file = fm_platform_windows::locate(&directory).unwrap();
        let mut snapshot = loaded.snapshot;
        snapshot.revision += 1;
        snapshot.preferences.navigation.initialized = true;
        snapshot.preferences.navigation.pins = vec![Pin {
            id: 9,
            label: "Private directory".into(),
            target: BookmarkTarget::Local { directory: file.clone() },
            unavailable: None,
            default_folder: None,
            custom_label: false,
        }];
        snapshot.preferences.navigation.tabs = vec![SavedTab {
            page_kind: SavedPageKind::Directory,
            pinned: false,
            custom_title: None,
            panes: None,
            directory: file.into(),
            options: fm_contracts::ViewOptions {
                query: Some("name:sample*".into()),
                ..Default::default()
            },
            scope: SearchScope::Subtree,
            depth: 3,
            recursive: Some(false),
            sleeping: false,
            view: None,
            unavailable: None,
            back: vec![],
            forward: vec![],
        }];
        store.save(&snapshot).unwrap();
        drop(store);
        let (_store, restarted) = Store::open(p.clone(), None).unwrap();
        assert_eq!(restarted.snapshot.schema, SCHEMA);
        assert_eq!(
            restarted.snapshot.preferences.navigation,
            snapshot.preferences.navigation
        );
        assert_eq!(restarted.snapshot.preferences.skin, Skin::Forest);
        assert_eq!(fs::read(p.join("schema1-original.json")).unwrap(), old);
        assert_eq!(fs::read(p.join("settings.bak")).unwrap(), old);
        // Tiny retained private fixture records the exact migration; no recursive cleanup.
    }
    #[test]
    fn schema4_migration_retains_exact_original_and_restarts_view_preferences() {
        let p = fixture("schema4-view");
        let old = br#"{"schema":4,"revision":9,"preferences":{"skin":"Forest"},"unknown_preserved_in_original":true}"#;
        fs::write(p.join("settings.json"), old).unwrap();
        let (mut store, loaded) = Store::open(p.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(loaded.snapshot.preferences.view, Default::default());
        assert_eq!(fs::read(p.join("schema4-original.json")).unwrap(), old);
        let mut snapshot = loaded.snapshot;
        snapshot.revision += 1;
        snapshot.preferences.view.mode = view_preferences::ViewMode::Icons;
        snapshot.preferences.view.grouping = fm_contracts::EntryGrouping::FilesFirst;
        store.save(&snapshot).unwrap();
        drop(store);
        let (store, restarted) = Store::open(p.clone(), None).unwrap();
        assert_eq!(
            restarted.snapshot.preferences.view,
            snapshot.preferences.view
        );
        assert_eq!(fs::read(p.join("schema4-original.json")).unwrap(), old);
        drop(store);
        let canonical = p.canonicalize().unwrap();
        assert!(canonical.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        fs::remove_dir_all(canonical).unwrap();
    }
    #[test]
    fn prior_preferences_keep_opaque_background_and_new_values_round_trip() {
        let mut prefs: Preferences = serde_json::from_str(r#"{"font":"Segoe UI","name_size":13}"#).unwrap();
        assert_eq!(prefs.background_opacity, 100);
        prefs.background_opacity = 80;
        let loaded: Preferences = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.background_opacity, 80);
        assert_eq!(loaded.theme(5).background_alpha, 0.8);
        assert!(loaded.validate().is_ok());
        prefs.background_opacity = 25;
        assert!(prefs.validate().is_ok());
        prefs.background_opacity = 14;
        assert!(prefs.validate().is_err());
    }
    fn fixture(n: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("fm-settings-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        p
    }
    #[test]
    fn admission_sees_bom_document_before_any_migration_and_can_veto() {
        let dir = fixture("admission");
        let path = dir.join("settings.json");
        let original = b"\xef\xbb\xbf{\"schema\":4,\"revision\":9,\"preferences\":{\"skin\":\"Forest\"}}";
        fs::write(&path, original).unwrap();
        let result = Store::open_with_admission(dir.clone(), None, |_| panic!(), |document| {
            assert_eq!(document["preferences"]["skin"], "Forest");
            Err("incompatible profile".into())
        });
        assert_eq!(result.err().as_deref(), Some("incompatible profile"));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(!dir.join("schema4-original.json").exists());
        let (_store, loaded) = Store::open(dir.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.preferences.skin, Skin::Forest);
        assert_eq!(fs::read(dir.join("schema4-original.json")).unwrap(), original);
    }

    #[test]
    fn unknown_outer_field_blocks_overwriting_the_admitted_document() {
        let dir = fixture("admission-unknown");
        let path = dir.join("settings.json");
        let original = serde_json::to_vec(&serde_json::json!({
            "schema": SCHEMA, "revision": 9, "preferences": {}, "future_outer": [42]
        })).unwrap();
        fs::write(&path, &original).unwrap();
        let (mut store, loaded) = Store::open_with_admission(dir, None, |_| panic!(), |document| {
            assert_eq!(document["future_outer"][0], 42);
            Ok(())
        }).unwrap();
        assert!(!loaded.writable);
        assert!(store.save(&loaded.snapshot).is_err());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[test]
    fn atomic_restart_and_backup() {
        let p = fixture("restart");
        let (mut store, loaded) = Store::open(p.clone(), None).unwrap();
        let mut s = loaded.snapshot;
        s.revision += 1;
        s.preferences.skin = Skin::Forest;
        s.preferences.recursive_depth = 7;
        s.preferences.backup = true;
        store.save(&s).unwrap();
        assert!(p.join("settings.bak").exists());
        drop(store);
        let (store, l) = Store::open(p.clone(), None).unwrap();
        assert_eq!(l.snapshot.preferences.skin, Skin::Forest);
        assert_eq!(l.snapshot.preferences.recursive_depth, 7);
        drop(store);
        fs::remove_dir_all(p).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn snapshot_reader_retries_transient_lock_without_opening_settings_owner() {
        use std::os::windows::fs::OpenOptionsExt;
        let directory = fixture("shared-snapshot");
        let (store, loaded) = Store::open(directory.clone(), None).unwrap();
        let blocker = OpenOptions::new().read(true).share_mode(0)
            .open(directory.join("settings.json")).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(65));
            drop(blocker);
        });
        let snapshot = Store::read_snapshot(&directory).unwrap();
        release.join().unwrap();
        assert_eq!(snapshot.revision, loaded.snapshot.revision);
        drop(store);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn migration_retains_source_and_blocks_bad_versions() {
        let p = fixture("migration");
        let old = p.join("old");
        fs::create_dir_all(&old).unwrap();
        let bytes = br#"{"theme":"Dark","fileNameFontSize":16,"unknown":42}"#;
        fs::write(old.join("appearance.json"), bytes).unwrap();
        let dir = p.join("new");
        let (store, l) = Store::open(dir.clone(), Some(&old)).unwrap();
        assert!(l.writable);
        assert_eq!(l.snapshot.preferences.skin, Skin::Dark);
        assert_eq!(fs::read(old.join("appearance.json")).unwrap(), bytes);
        assert_eq!(fs::read(dir.join("legacy-appearance.json")).unwrap(), bytes);
        drop(store);
        fs::write(
            dir.join("settings.json"),
            br#"{"schema":99,"revision":2,"preferences":{}}"#,
        )
        .unwrap();
        let (mut store, l) = Store::open(dir.clone(), None).unwrap();
        assert!(!l.writable);
        assert!(store.save(&l.snapshot).is_err());
        assert!(
            fs::read_to_string(dir.join("settings.json"))
                .unwrap()
                .contains("99")
        );
        drop(store);
        fs::remove_dir_all(p).unwrap();
    }
}

#[cfg(test)]
mod session_acceptance;

#[cfg(test)]
mod search_page_schema_tests {
    use super::*;
    #[test]
    fn schema14_upgrade_preserves_exact_original_and_unknown_preferences(){
        let dir=std::env::temp_dir().join(format!("fm-search-schema15-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let bytes=br#"{"schema":14,"revision":7,"preferences":{"future_search_fixture":{"keep":true}}}"#;
        std::fs::write(dir.join("settings.json"),bytes).unwrap();let (_store,loaded)=Store::open(dir.clone(),None).unwrap();
        assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);assert_eq!(loaded.snapshot.preferences.extensions["future_search_fixture"]["keep"],true);
        assert_eq!(std::fs::read(dir.join("schema14-original.json")).unwrap(),bytes);
    }
}

#[cfg(test)]
mod application_scale_tests {
    use super::*;
    #[test] fn old_profile_defaults_to_unscaled_content() {
        let p: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(p.ui_scale_percent, 100);
        assert_eq!(p.view.list_zoom, 100);
    }
    #[test] fn scale_presets_roundtrip_without_changing_list_or_fonts() {
        for scale in [100, 125, 150, 200] {
            let mut p = Preferences::default(); p.ui_scale_percent = scale;
            p.validate().unwrap();
            let q: Preferences = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
            assert_eq!(q.ui_scale_percent, scale);
            assert_eq!(q.view.list_zoom, 100);
            assert_eq!(q.name_size, 13.);
        }
    }
    #[test] fn invalid_application_scale_is_rejected() {
        for scale in [0, 99, 101, 124, 201, u16::MAX] {
            let mut p = Preferences::default(); p.ui_scale_percent = scale;
            assert!(p.validate().is_err());
        }
    }
}

/// Conservative structural-loss check. Added defaults are allowed, removed input
/// keys are not. Even an unknown null key blocks writing rather than guessing.
fn preserved_json_fields(original:&serde_json::Value,normalized:&serde_json::Value)->Result<(),String>{
 preserved_json_fields_at("", original, normalized)
}

fn preserved_json_fields_at(path:&str,original:&serde_json::Value,normalized:&serde_json::Value)->Result<(),String>{
 match (original,normalized) {
  (serde_json::Value::Object(a),serde_json::Value::Object(b))=>for (key,value) in a {
   // An empty command list is omitted when saving, including after removing the last action.
   if matches!(path,""|"preferences") && key=="external_tools" && !b.contains_key(key)
       && value.as_array().is_some_and(Vec::is_empty) { continue; }
   let target=b.get(key).ok_or_else(||format!("Unrecognized settings field {key}; original retained read-only"))?;
   // Only this migration needs an exact path. Do not allocate every prefix
   // of every field in a tab's navigation history.
   let child = match (path, key.as_str()) {
    ("", "preferences") => "preferences",
    ("" | "preferences", "sidebar") => "sidebar",
    ("sidebar", "order") => "sidebar.order",
    _ => "*",
   };
   preserved_json_fields_at(child,value,target)?;
  },
  (serde_json::Value::Array(a),serde_json::Value::Array(b))=>{
   // Additive built-in sidebar group upgrades (e.g. 5 -> 6 groups adding "devices")
   // preserve every existing group without losing user order.
   if path == "sidebar.order"
    && a.len() <= b.len()
    && a.iter().all(|item| b.contains(item))
   {
    return Ok(());
   }
   if a.len()!=b.len(){return Err("Settings sequence changed during migration; original retained read-only".into());}
   for (x,y) in a.iter().zip(b){preserved_json_fields_at(path,x,y)?;}
  },
  _=>{},
 }
 Ok(())
}

#[cfg(test)]
mod sidebar_order_migration_tests {
    use super::*;
    #[test]
    fn legacy_five_group_sidebar_order_upgrades_writable_without_readonly_block() {
        let dir = std::env::temp_dir().join(format!(
            "fm-sidebar-upgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = br#"{"schema":17,"revision":5,"preferences":{"sidebar":{"order":["pins","drives","tags","cloud","tools"],"collapsed":[]}}}"#;
        std::fs::write(dir.join("settings.json"), legacy).unwrap();
        let (mut store, mut loaded) = Store::open(dir.clone(), None).unwrap();
        assert!(loaded.writable, "expected writable upgrade, got notice: {}", loaded.notice);
        assert!(loaded.notice.is_empty(), "unexpected notice: {}", loaded.notice);
        assert!(loaded.snapshot.preferences.sidebar.order.contains(&sidebar::Group::Devices));
        loaded.snapshot.preferences.sidebar.collapsed.insert(sidebar::Group::Drives);
        loaded.snapshot.preferences.transfer.require_pin = true;
        loaded.snapshot.preferences.transfer.pin = "1234".into();
        loaded.snapshot.revision += 1;
        store.save(&loaded.snapshot).unwrap();
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
#[cfg(test)]
#[path="fresh_initialization_tests.rs"]
mod fresh_initialization_tests;
