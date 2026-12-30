//! Independent read-only discovery for the ordinary external-index launcher.
//! Not a DirectoryRow producer; file actor IDs and capture do not enter here.
use fm_contracts::{Cancel, LocatedFile};
use fm_platform_windows::program_catalog::{self, Candidate, MergePolicy, Report, Source};
use fm_platform_windows::program_catalog::packaged::App as PackagedApp;
use fm_platform_windows::program_catalog::packaged::OpenError;
use fm_query::{ranking::literal_query, suggestions::SavedSearch};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, TryRecvError}},
    time::{Duration, Instant},
};

const REFRESH_AFTER: Duration = Duration::from_secs(60);
const MAX_VISIBLE: usize = 8;
const MAX_PINYIN_KEYS: usize = 8192;
#[path = "launcher_app_pinyin.rs"] mod pinyin;

pub(super) fn start_packaged(app: PackagedApp, cancel: Cancel)
    -> async_channel::Receiver<Result<(), OpenError>>
{
    let (send, receive) = async_channel::bounded(1);
    // COM requires an STA. The UI and executor pool must not block on activation.
    let _ = std::thread::Builder::new().name("filesmate-launcher-activate".into()).spawn(move || {
        let _ = send.try_send(program_catalog::packaged::activate(&app, &cancel));
    });
    receive
}

pub(super) fn activation_result(result: Option<Result<(), OpenError>>, request: u64) -> Result<(), String> {
    let (message, detail) = match result {
        Some(Ok(())) => return Ok(()),
        Some(Err(OpenError::Changed)) => ("launcher.app_changed", None),
        Some(Err(OpenError::Failed(reason))) => ("launcher.app_failed", Some(reason)),
        None => ("launcher.app_failed", None),
    };
    crate::record(serde_json::json!({
        "event": "quick_packaged_app_open_failed", "request": request, "error": message, "detail": detail,
    }));
    Err(fm_settings::localization::tr(message).to_owned())
}

// Index phonetic names once with each catalog snapshot, on the existing
// discovery workers rather than on the editor/render thread.
struct PreparedCatalog {
    report: Report,
    pronunciations: Vec<Option<pinyin::Keys>>,
}
impl PreparedCatalog {
    fn new(report: Report, cancel: &Cancel) -> Option<Self> {
        let mut pronunciations = Vec::with_capacity(report.entries.len().min(MAX_PINYIN_KEYS));
        for entry in report.entries.iter().take(MAX_PINYIN_KEYS) {
            if cancel.is_cancelled() { return None; }
            pronunciations.push(if entry.source.registered() && !entry.entry.is_dir
                && !entry.entry.is_link && (is_start_shortcut(entry) && entry.launch.is_some()
                    || entry.launch.as_ref().is_some_and(|x| x.merge_policy == MergePolicy::Verified)) {
                pinyin::Keys::for_label(display_name(&entry.entry.name))
            } else { None });
        }
        for app in report.packaged.iter().take(MAX_PINYIN_KEYS - pronunciations.len()) {
            if cancel.is_cancelled() { return None; }
            pronunciations.push(pinyin::Keys::for_label(&app.label));
        }
        (!cancel.is_cancelled()).then_some(Self { report, pronunciations })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct AppBinding {
    pub query_epoch: u64,
    pub catalog_epoch: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AppToken {
    binding: AppBinding,
    identity: AppIdentity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum AppIdentity {
    File(Source, LocatedFile),
    Packaged(PackagedApp),
}
/// Typed locator only; there is no Open adapter from this token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ShortcutRevealToken {
    binding: AppBinding,
    source: Source,
    file: LocatedFile,
}

fn is_start_shortcut(candidate: &Candidate) -> bool {
    matches!(candidate.source, Source::UserPrograms | Source::CommonPrograms)
        && !candidate.entry.is_dir && !candidate.entry.is_link
        && candidate.entry.file.path.extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}
fn activatable_shortcut(candidate: &Candidate) -> bool {
    is_start_shortcut(candidate)
        && !uninstall_label(display_name(&candidate.entry.name))
        && candidate.launch.is_some()
}

fn exact_shortcut_version(expected: &Candidate, observed: &Candidate) -> bool {
    activatable_shortcut(observed) && expected.source==observed.source
        && expected.entry.file==observed.entry.file && expected.entry.size==observed.entry.size
        && expected.entry.modified_ms==observed.entry.modified_ms && expected.launch==observed.launch
        && expected.hidden_parent==observed.hidden_parent
        && expected.entry.details.attributes==observed.entry.details.attributes
}

pub(super) fn revalidate_open(candidate: &Candidate, cancel: &Cancel) -> Result<LocatedFile,String> {
    if program_catalog::is_direct_launcher_entry(candidate) {
        return program_catalog::revalidate_direct_launcher_entry(candidate,cancel);
    }
    if !activatable_shortcut(candidate) || cancel.is_cancelled() {
        return Err("无法验证此应用快捷方式".into());
    }
    // The system-command worker starts with no COM apartment. The catalog
    // opens the STA needed for ShellLink inspection on this same worker.
    let observed = program_catalog::recheck_start_menu_entry(
        &candidate.entry.file.path, candidate.source, cancel,
    );
    if cancel.is_cancelled() || !observed.is_ok_and(|observed| exact_shortcut_version(candidate, &observed)) {
        return Err("应用快捷方式已变化或无法重新验证，请刷新搜索结果后重试".into());
    }
    // Preserve the original shortcut, including its verified arguments and working directory.
    Ok(candidate.entry.file.clone())
}

#[derive(Clone, Debug)]
pub(super) struct AppRow {
    pub label: String,
    pub target: AppTarget,
    relevance: AppMatch,
}

#[derive(Clone, Debug)]
pub(super) enum AppTarget {
    File(Candidate),
    Packaged(PackagedApp),
}

impl AppTarget {
    pub fn file(&self) -> Option<&Candidate> {
        match self {
            Self::File(candidate) => Some(candidate),
            Self::Packaged(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AppMatch {
    Exact,
    Prefix,
    PinyinExact,
    PinyinPrefix,
    Contains,
    Alias(u8),
}

impl AppRow {
    pub fn row_key(&self) -> String {
        match &self.target {
            AppTarget::Packaged(app) => format!("packaged-app-{}", app.id),
            AppTarget::File(c) => format!("registered-app-{}-{}", c.entry.file.id.volume, c.entry.file.id.object),
        }
    }

    pub fn mirrors(&self, file: &LocatedFile) -> bool {
        let Some(candidate) = self.target.file() else { return false; };
        let entry = &candidate.entry.file;
        entry.id == file.id && fm_contracts::path_key(&entry.path) == fm_contracts::path_key(&file.path)
    }

    pub fn represents_squirrel_file(&self, file: &LocatedFile) -> bool {
        let Some(candidate) = self.target.file().filter(|c| activatable_shortcut(c)) else { return false; };
        let Some(launch) = &candidate.launch else { return false; };
        if launch.target != file.id && launch.target_path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("Update.exe")) {
            let mut args = launch.arguments.split_whitespace();
            let Some(flag) = args.next() else { return false; };
            let Some(exe) = args.next() else { return false; };
            let exe = exe.strip_prefix('"').and_then(|name| name.strip_suffix('"')).unwrap_or(exe);
            if !matches!(flag, "--processStart" | "--process-start")
                || !exe.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
                || !exe.to_ascii_lowercase().ends_with(".exe")
                || !file.path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(exe))
            {
                return false;
            }
            let Some(root) = launch.target_path.parent() else { return false; };
            let fm_platform_windows::program_catalog::WorkingDirectory::Verified { path, .. } =
                &launch.working_directory else { return false; };
            let rooted_version = path.parent().is_some_and(|parent| fm_contracts::path_key(parent) == fm_contracts::path_key(root))
                && path.file_name().and_then(|name| name.to_str()).is_some_and(squirrel_version);
            if !rooted_version { return false; }
            return file.path.parent().is_some_and(|parent| {
                fm_contracts::path_key(parent) == fm_contracts::path_key(root)
                    || fm_contracts::path_key(parent) == fm_contracts::path_key(path)
            });
        }
        false
    }
}
fn squirrel_version(name: &str) -> bool {
    name.strip_prefix("app-").is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit())
        && version.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+')))
}

#[derive(Debug)]
pub(super) struct AppSection {
    pub binding: AppBinding,
    pub rows: Vec<AppRow>,
    pub partial: bool,
}
impl AppSection {
    pub(super) fn exclude_hidden(&mut self, hidden: &[fm_contracts::FileId]) {
        self.rows.retain(|r| r.target.file().is_none_or(|c| !hidden.contains(&c.entry.file.id)
            && c.launch.as_ref().is_none_or(|l| !hidden.contains(&l.target))));
    }

    /// No file actor row or token; pair only the currently offered app context and identity.
    pub fn direct_token(&self, row: usize) -> Option<AppToken> {
        let candidate = self.rows.get(row)?.target.file()?;
        program_catalog::is_direct_launcher_entry(candidate).then(|| AppToken {
            binding: self.binding, identity: AppIdentity::File(candidate.source, candidate.entry.file.clone()),
        })
    }

    pub fn open_token(&self, row: usize) -> Option<AppToken> {
        let entry = self.rows.get(row)?;
        if uninstall_label(&entry.label) { return None; }
        let identity = match &entry.target {
            AppTarget::Packaged(app) => AppIdentity::Packaged(app.clone()),
            AppTarget::File(c) if activatable_shortcut(c) => AppIdentity::File(c.source, c.entry.file.clone()),
            AppTarget::File(_) => return self.direct_token(row),
        };
        Some(AppToken { binding: self.binding, identity })
    }
    pub fn open_candidate(&self, token: &AppToken) -> Option<&AppTarget> {
        if token.binding != self.binding { return None; }
        self.rows.iter().enumerate().find_map(|(i, row)|
            (self.open_token(i).as_ref() == Some(token)).then_some(&row.target))
    }

    /// Separate from row activation: the caller must render an explicit
    /// "定位快捷方式" control, not a default action on the app name.
    pub fn shortcut_reveal_token(&self, row: usize) -> Option<ShortcutRevealToken> {
        let candidate = self.rows.get(row)?.target.file()?;
        is_start_shortcut(candidate).then(|| ShortcutRevealToken {
            binding: self.binding, source: candidate.source, file: candidate.entry.file.clone(),
        })
    }

    /// The host consumes only on a current explicit control activation. Native
    /// Reveal revalidates scope and FileId before showing the original .lnk.
    pub fn shortcut_reveal_request(&self, token: &ShortcutRevealToken, id: u64,
        session: u64, origin: fm_contracts::CommandOrigin) -> Option<fm_contracts::SystemRequest> {
        if token.binding != self.binding { return None; }
        let candidate = self.rows.iter().filter_map(|row| row.target.file()).find(|candidate|
            token.source == candidate.source && token.file == candidate.entry.file
                && is_start_shortcut(candidate))?;
        Some(fm_contracts::SystemRequest {
            schema: fm_contracts::SYSTEM_COMMAND_SCHEMA, id, session, origin,
            command: fm_contracts::SystemCommand::Reveal,
            files: vec![candidate.entry.file.clone()],
        })
    }

    #[cfg(test)]
    fn direct_candidate(&self, token: &AppToken) -> Option<&Candidate> {
        self.open_candidate(token)?.file().filter(|c| program_catalog::is_direct_launcher_entry(c))
    }
}
#[derive(Default)]
pub(super) struct Worker {
    job: Option<(Receiver<(PreparedCatalog, Option<RecommendedWatcher>)>, Cancel)>,
    snapshot: Option<PreparedCatalog>,
    package_job: Option<(Receiver<PreparedCatalog>, Cancel)>,
    packages: Option<PreparedCatalog>,
    attempted: Option<Instant>,
    start_watcher: Option<RecommendedWatcher>,
    start_changed: Arc<AtomicBool>,
    epoch: u64,
    display: Option<DisplaySection>,
}

// Only the current launcher projection survives redraws. Actions still
// validate their token against the current query, catalog and privacy rules.
struct DisplaySection {
    section: std::rc::Rc<AppSection>,
    usage: Vec<fm_contracts::SearchUsageScore>,
}

fn watch_start_menu(changed: Arc<AtomicBool>) -> Option<RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if !event.is_ok_and(|event| matches!(event.kind, EventKind::Access(_))) {
            changed.store(true, Ordering::Release);
        }
    }).ok()?;
    let mut watching = false;
    for path in program_catalog::launcher_start_menu_paths() {
        watching |= watcher.watch(&path, RecursiveMode::Recursive).is_ok();
    }
    watching.then_some(watcher)
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.job {
            cancel.cancel();
        }
        if let Some((_, cancel)) = &self.package_job { cancel.cancel(); }
    }
}
impl Worker {
    pub fn pending(&self) -> bool { self.job.is_some() || self.package_job.is_some() }

    // The AppsFolder namespace and file shortcuts have different latency and
    // failure modes. Do not block either snapshot on the other one's scan.
    pub fn refresh_packages(&mut self) {
        if self.package_job.is_some() { return; }
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Cancel::default();
        let task = cancel.clone();
        self.package_job = Some((rx, cancel));
        let _ = std::thread::Builder::new().name("filesmate-launcher-packages".into()).spawn(move || {
            let report = program_catalog::packaged::discover(&task);
            if let Some(catalog) = PreparedCatalog::new(report, &task) {
                let _ = tx.try_send(catalog);
            }
        });
    }
    /// Call for a launcher activation/accepted eligible request, never from render.
    /// At most one outstanding scan per source.
    pub fn refresh_if_due(&mut self, now: Instant, saved: &SavedSearch, include_executables: bool) {
        if search_text(saved, include_executables).is_some() { self.warm_if_due(now); }
    }

    pub(super) fn warm_if_due(&mut self, now: Instant) {
        if self.job.is_some()
            || self.attempted.is_some_and(|at| now.saturating_duration_since(at) < REFRESH_AFTER)
                && !self.start_changed.load(Ordering::Acquire)
        {
            return;
        }
        self.attempted = Some(now);
        self.refresh_packages();
        let (tx, rx) = mpsc::sync_channel(1);
        let cancel = Cancel::default();
        let task = cancel.clone();
        self.start_changed.store(false, Ordering::Release);
        let changed = self.start_watcher.is_none().then(|| self.start_changed.clone());
        if std::thread::Builder::new().name("filesmate-launcher-apps".into())
            .spawn(move || {
                if !task.is_cancelled() {
                    let watcher = changed.and_then(watch_start_menu);
                    let result = program_catalog::discover_launcher(&task);
                    if let Some(prepared) = PreparedCatalog::new(result, &task) {
                        if !task.is_cancelled() { let _ = tx.try_send((prepared, watcher)); }
                    }
                }
            }).is_ok() {
            self.job = Some((rx, cancel));
        } else {
            self.publish_incomplete();
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some((rx, _)) = &self.package_job {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.package_job = None;
                    self.packages = Some(result.unwrap_or_else(|_| {
                        let mut report = Report::default();
                        report.scan_issue("AppsFolder discovery did not complete");
                        PreparedCatalog { report, pronunciations: Vec::new() }
                    }));
                    self.epoch = self.epoch.wrapping_add(1);
                    changed = true;
                }
            }
        }
        let Some((rx, _)) = &self.job else { return changed; };
        let report = match rx.try_recv() {
            Ok(report) => Some(report),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => return changed,
        };
        self.job = None;
        if let Some((report, watcher)) = report {
            if watcher.is_some() { self.start_watcher = watcher; }
            self.epoch = self.epoch.wrapping_add(1);
            self.snapshot = Some(report);
        } else {
            self.publish_incomplete();
        }
        true
    }

    fn publish_incomplete(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        let mut report = Report::default();
        report.scan_issue("Launcher application discovery did not complete");
        self.snapshot = Some(PreparedCatalog { report, pronunciations: Vec::new() });
    }

    pub(super) fn clear_display(&mut self) {
        self.display = None;
    }

    pub(super) fn display_section(&mut self, query_epoch: u64, saved: &SavedSearch,
        usage: Vec<fm_contracts::SearchUsageScore>, hidden: &[fm_contracts::FileId],
    ) -> Option<std::rc::Rc<AppSection>> {
        // The panel advances query_epoch on every accepted query or order
        // change and clears this single slot on privacy edits and dismissal.
        let binding = AppBinding { query_epoch, catalog_epoch: self.epoch };
        if let Some(display) = &self.display
            && display.section.binding == binding && display.usage == usage
        {
            return Some(display.section.clone());
        }
        let mut apps = self.section(query_epoch, saved, true, false, &usage)?;
        apps.exclude_hidden(hidden);
        let section = std::rc::Rc::new(apps);
        self.display = Some(DisplaySection { section: section.clone(), usage });
        Some(section)
    }

    /// Project current accepted request onto the snapshot; stale file panel
    /// callbacks do not mutate this state. A new app epoch clears prior bindings.
    pub fn section(&self, query_epoch: u64, saved: &SavedSearch,
        include_executables: bool, show_hidden: bool, usage: &[fm_contracts::SearchUsageScore]) -> Option<AppSection> {
        let q = search_text(saved, include_executables)?;
        if self.snapshot.is_none() && self.packages.is_none() { return None; }
        let phonetic = q.strip_prefix('F').and_then(pinyin::Query::new);
        let mut rows = Vec::new();
        let mut partial = false;
        for catalog in self.snapshot.iter().chain(&self.packages) {
            let report = &catalog.report;
            rows.extend(project(report, &q, show_hidden, phonetic.as_ref(), &catalog.pronunciations, usage));
            partial |= report.incomplete || report.scan_incomplete
                || (phonetic.is_some() && catalog.pronunciations.len() < report.entries.len() + report.packaged.len());
        }
        rows.sort_by_key(|row| row.relevance);
        rows.truncate(MAX_VISIBLE);
        Some(AppSection {
            binding: AppBinding { query_epoch, catalog_epoch: self.epoch },
            rows, partial,
        })
    }
}

pub(super) fn search_text(saved: &SavedSearch, include_executables: bool) -> Option<String> {
    if saved.scope_id != "global" || !saved.directory.trim().is_empty()
        || !include_executables || !matches!(saved.category_id.as_str(), "All" | "Apps")
        || saved.query.has_conditions() || saved.query.flags.match_path
    {
        return None;
    }
    let query = &saved.query;
    let (text, case_sensitive) = if let Some(literal) = literal_query(query) {
        (literal.text, literal.case_sensitive)
    } else {
        (plain_app_name(query)?, query.flags.match_case)
    };
    // A file/shortcut requested literally stays in the file lane. We do not
    // change or consume that file query, and never use a path as an app alias.
    let input = text.trim();
    if saved.query.text.contains(['\\', '/', ':']) || input.rsplit_once('.').is_some_and(|(_, ext)| {
        ["lnk", "exe", "com", "appref-ms"].iter().any(|x| ext.eq_ignore_ascii_case(x))
    }) { return None; }
    // Match folded names only where the existing parser certifies a literal.
    // In the case-sensitive mode both strings are matched as entered.
    Some(if case_sensitive { format!("S{text}") } else { format!("F{text}") })
}

// The file parser represents unquoted names such as "Apple Music" as an
// implicit AND. Recover only a sequence of unchanged, ordinary name words.
// File expressions, negations, wildcards and explicit operators stay file-only.
fn plain_app_name(query: &fm_query::conditions::SearchQuery) -> Option<String> {
    use fm_query::syntax::{Expr, Field, Term, parse_with};
    fn collect<'a>(expr: &'a Expr, names: &mut Vec<&'a str>) -> Option<()> {
        match expr {
            Expr::And(left, right) => {
                collect(left, names)?;
                collect(right, names)
            }
            Expr::Term(Term::Text { field: Field::Name, value, wildcard: false, use_default: true, .. }) => {
                names.push(value);
                Some(())
            }
            _ => None,
        }
    }
    let input = query.text.trim();
    if query.flags.regex || !input.contains(' ') || input.chars().count() > 128
        || input.chars().any(char::is_control) { return None; }
    let expr = parse_with(input, fm_query::syntax::Flags { match_case: true, ..query.flags }).ok()?;
    let mut words = Vec::new();
    collect(&expr, &mut words)?;
    if words.len() < 2 || !input.split_whitespace().eq(words.iter().copied()) { return None; }
    let phrase = words.join(" ");
    Some(if query.flags.match_case { phrase } else { phrase.to_lowercase() })
}
fn display_name(name: &str) -> &str {
    let Some((stem, ext)) = name.rsplit_once('.') else { return name; };
    if !stem.is_empty() && ["lnk", "exe", "com", "appref-ms"].iter().any(|x| ext.eq_ignore_ascii_case(x)) {
        stem
    } else { name }
}
fn uninstall_label(label: &str) -> bool {
    let label=label.trim().to_ascii_lowercase();
    label=="卸载" || label.starts_with("卸载") || label.ends_with("卸载")
        || label=="uninstall" || label.starts_with("uninstall ") || label.ends_with(" uninstall")
}

fn tier(key: &str, name: &str) -> Option<u8> {
    let (mode, query) = key.split_at(1);
    let folded;
    let name = if mode == "F" { folded = name.to_lowercase(); &folded } else { name };
    if name == query { Some(0) }
    else if name.starts_with(query) { Some(1) }
    else if name.contains(query) { Some(2) }
    else { None }
}
fn project(report: &Report, key: &str, show_hidden: bool, phonetic: Option<&pinyin::Query>,
    pronunciations: &[Option<pinyin::Keys>], usage: &[fm_contracts::SearchUsageScore]) -> Vec<AppRow> {
    let relevance = |i: usize, label: &str| {
        let display = tier(key, label);
        // An app-name query must not give an uninstall shortcut an app launch slot.
        // A query that names the uninstall action can still locate its shortcut.
        if uninstall_label(label) && (!uninstall_label(&key[1..]) || display.is_none()) {
            return None;
        }
        let transliterated = phonetic.zip(pronunciations.get(i).and_then(Option::as_ref))
            .and_then(|(q, label)| q.matches(label));
        // Display-name exact/prefix wins over transliteration; a contiguous
        // phonetic head match is stronger than incidental literal/alias matches.
        // No candidate is blacklisted by label (e.g. a deliberate uninstall
        // query still sees its literal match), and there is no pinyin infix.
        match (display, transliterated) {
            (Some(0), _) => Some(AppMatch::Exact),
            (Some(1), _) => Some(AppMatch::Prefix),
            (_, Some(pinyin::Match::Exact)) => Some(AppMatch::PinyinExact),
            (_, Some(pinyin::Match::Prefix)) => Some(AppMatch::PinyinPrefix),
            (Some(_), _) => Some(AppMatch::Contains),
            _ => None,
        }
    };
    let mut matches = report.entries.iter().enumerate().filter_map(|(i, c)| {
        if !c.source.registered() || c.entry.is_dir || c.entry.is_link
            || (!is_start_shortcut(c) && c.launch.as_ref()?.merge_policy != MergePolicy::Verified)
            || c.launch.is_none()
            || (!show_hidden && (c.hidden_parent || c.entry.details.attributes.is_some_and(|a| a & 2 != 0)))
        { return None; }
        let label = display_name(&c.entry.name);
        let relevance = relevance(i, label).or_else(|| {
            if uninstall_label(label) { return None; }
            c.aliases.iter().filter_map(|a| tier(key, display_name(a))).min().map(AppMatch::Alias)
        })?;
        let opens = usage.iter().find(|score| score.file == c.entry.file.id).map_or(0, |score| score.opens);
        Some((relevance, std::cmp::Reverse(opens), c.preference(), label.to_lowercase(), label, c))
    }).collect::<Vec<_>>();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
        .then_with(|| a.3.cmp(&b.3)).then_with(|| a.5.entry.file.path.cmp(&b.5.entry.file.path)));
    let mut seen = BTreeSet::new();
    let mut rows: Vec<_> = matches.into_iter().filter(|(_,_,_,_,_,c)| match c.launch_key() {
        Ok(Some(key)) => seen.insert(key),
        Ok(None) => is_start_shortcut(c),
        Err(_) => false,
    })
        .take(MAX_VISIBLE)
        .map(|(relevance, _, _, _, name, c)| AppRow { label: name.into(), target: AppTarget::File(c.clone()), relevance }).collect();
    // Rank together before applying the final result limit. Separate app IDs
    // in one package can be distinct entries even with identical titles.
    let mut packages = report.packaged.iter().enumerate().filter_map(|(i, app)| {
        if uninstall_label(&app.label) { return None; }
        let rank = relevance(report.entries.len() + i, &app.label)
            .or_else(|| tier(key, app.package_name()).map(AppMatch::Alias))?;
        Some((rank, app))
    }).collect::<Vec<_>>();
    packages.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.label.cmp(&y.label)).then_with(|| x.id.cmp(&y.id)));
    rows.extend(packages.into_iter().take(MAX_VISIBLE).map(|(relevance, app)| AppRow {
        label: app.label.clone(), target: AppTarget::Packaged(app.clone()), relevance,
    }));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{Entry, FileId, LocatedFile};
    use fm_platform_windows::program_catalog::{LaunchIdentity, Source, WorkingDirectory};
    fn sample(name: &str, object: u64, source: Source) -> Candidate {
        Candidate {
            entry: Entry { file: LocatedFile { id:FileId {volume:1, object}, path:format!(r"C:\owned\{name}").into() },
                name:name.into(), is_dir:false, is_link:false, size:1, modified_ms:1, details:Default::default() },
            source,
            launch:Some(LaunchIdentity { merge_policy:MergePolicy::Verified, target:FileId{volume:3,object},
                target_path:format!(r"C:\owned\target-{object}.exe").into(),
                arguments:String::new(), working_directory:WorkingDirectory::Inherited, show_command:1, hotkey:0 }),
            aliases:vec![format!("target-{object}.exe")], hidden_parent:false,
        }
    }

    #[test]
    fn repeated_frames_reuse_only_the_current_launcher_projection() {
        let mut worker = Worker::default();
        let report = Report { entries: vec![sample("Designer.lnk", 3, Source::UserPrograms)], ..Default::default() };
        worker.snapshot = PreparedCatalog::new(report, &Cancel::default());
        let saved = request("design");
        let first = worker.display_section(1, &saved, vec![], &[]).unwrap();
        assert_eq!(first.rows.len(), 1);
        let same = worker.display_section(1, &saved, vec![], &[]).unwrap();
        assert!(std::rc::Rc::ptr_eq(&first, &same));
        let scores = vec![fm_contracts::SearchUsageScore { file: FileId { volume: 1, object: 3 }, opens: 2 }];
        let ranked = worker.display_section(1, &saved, scores, &[]).unwrap();
        assert!(!std::rc::Rc::ptr_eq(&first, &ranked));
        worker.clear_display();
        let hidden = [FileId { volume: 3, object: 3 }];
        assert!(worker.display_section(1, &saved, vec![], &hidden).unwrap().rows.is_empty());
        worker.clear_display();
        assert!(worker.display_section(2, &request("paper"), vec![], &[]).unwrap().rows.is_empty());
        let next = worker.display_section(3, &saved, vec![], &[]).unwrap();
        assert_ne!(next.binding, first.binding);
        worker.publish_incomplete();
        let missing = worker.display_section(3, &saved, vec![], &[]).unwrap();
        assert!(missing.rows.is_empty());
        assert_ne!(missing.binding, next.binding);
    }

    #[test]
    #[ignore = "Local timing probe for repeated launcher redraws"]
    fn launcher_projection_timing() {
        let mut worker = Worker::default();
        let entries = (1..=1000).map(|i|
            sample(&format!("设计工具 Design {i}.lnk"), i, Source::UserPrograms)
        ).collect();
        worker.snapshot = PreparedCatalog::new(Report { entries, ..Default::default() }, &Cancel::default());
        let query = request("design");
        let first = worker.display_section(1, &query, vec![], &[]).unwrap();
        assert!(!first.rows.is_empty());
        let start = Instant::now();
        for _ in 0..100 {
            std::hint::black_box(worker.section(1, &query, true, false, &[]).unwrap());
        }
        let rebuild = start.elapsed();
        let start = Instant::now();
        for _ in 0..100 {
            let display = worker.display_section(1, &query, vec![], &[]).unwrap();
            assert!(std::rc::Rc::ptr_eq(&display, &first));
        }
        eprintln!("100 redraws of 1000 entries, rebuild={rebuild:?}, reuse={:?}", start.elapsed());
    }

    #[test]
    fn squirrel_shortcut_represents_only_its_installed_program() {
        let mut candidate = sample("Discord.lnk", 1, Source::UserPrograms);
        let launch = candidate.launch.as_mut().unwrap();
        launch.target_path = r"C:\Apps\Discord\Update.exe".into();
        launch.arguments = r#"--processStart "Discord.exe" --process-start-args "--hidden""#.into();
        launch.working_directory = WorkingDirectory::Verified {
            id: FileId { volume: 1, object: 88 },
            path: r"C:\Apps\Discord\app-1.0.9266".into(),
        };
        let row = AppRow { label: "Discord".into(), target: AppTarget::File(candidate), relevance: AppMatch::Exact };
        let exe = |path: &str| LocatedFile { id: FileId { volume: 1, object: 44 }, path: path.into() };
        assert!(row.represents_squirrel_file(&exe(r"C:\Apps\Discord\Discord.exe")));
        assert!(row.represents_squirrel_file(&exe(r"C:\Apps\Discord\app-1.0.9266\Discord.exe")));
        for path in [r"C:\Apps\Discord\app-1.0.9266\DiscordSystemHelper.exe",
            r"C:\Apps\Discord\app-1.0.9266\Discord.txt", r"C:\Other\Discord.exe"] {
            assert!(!row.represents_squirrel_file(&exe(path)));
        }
    }
    fn request(text:&str) -> SavedSearch {
        let mut saved=SavedSearch::default(); saved.scope_id="global".into();
        saved.query.text=text.into(); saved
    }
    fn packaged(label: &str, component: &str) -> PackagedApp {
        PackagedApp { label: label.to_owned(), id: format!("Microsoft.WindowsCalculator_8wekyb3d8bbwe!{component}") }
    }

    #[test]
    fn partial_app_name_and_explicit_shortcut_filename_have_distinct_defaults() {
        let mut worker = Worker::default();
        worker.snapshot = PreparedCatalog::new(Report {
            entries: vec![sample("Microsoft Edge.lnk", 1, Source::CommonPrograms)],
            ..Default::default()
        }, &Cancel::default());
        let section = worker.section(1, &request("Edge"), true, false, &[]).unwrap();
        assert_eq!(section.rows[0].label, "Microsoft Edge");
        assert!(section.open_token(0).is_some());
        let files = [("Microsoft Edge.lnk", false), ("Edge.exe", false)];
        assert_eq!(crate::search_ui::quick_scope::app_position(
            &fm_settings::Preferences::default(), &request("Edge"), files.into_iter()), 0);
        for name in ["Microsoft Edge.lnk", "EDGE.LNK", "msedge.exe", r"C:\Programs\Edge"] {
            assert!(worker.section(2, &request(name), true, false, &[]).is_none(), "{name}");
        }
    }

    #[test]
    fn store_app_respects_type_order_across_file_sorts_and_a_full_page() {
        use crate::search_ui::quick_scope::app_position;
        use fm_query::ordering::{SearchSort, SortColumn};

        let mut worker = Worker::default();
        worker.packages = PreparedCatalog::new(Report {
            packaged: vec![packaged("Hills Lite", "Hills")],
            ..Default::default()
        }, &Cancel::default());
        let files = (1..=crate::search_ui::QUICK_FILE_LIMIT)
            .map(|i| format!("swamp_hills{i}.png")).collect::<Vec<_>>();
        let mut prefs = fm_settings::Preferences::default();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut order = vec!["shortcut", "application", "document", "image", "media", "folder", "other"];
        for (revision, position) in [0, 4, 3].into_iter().enumerate() {
            order.insert(position, "registered_apps");
            let rev = revision as u64 + 1;
            crate::search_order_bridge::queue_order_edit(&tx, &prefs, true, rev, rev, &serde_json::json!(order))
                .unwrap().unwrap();
            prefs = rx.try_recv().unwrap().preferences;
            order.remove(position);
            for column in SortColumn::AVAILABLE {
                for descending in [false, true] {
                    let mut saved = request("hills");
                    saved.sort = SearchSort { column, descending };
                    let apps = worker.section(1, &saved, true, false, &[]).unwrap();
                    assert!(matches!(&apps.rows[0].target, AppTarget::Packaged(app) if app.label == "Hills Lite"));
                    let images = files.iter().map(|name| (name.as_str(), false));
                    let expected = if position == 4 { files.len() } else { 0 };
                    assert_eq!(app_position(&prefs, &saved, images), expected, "{:?}", saved.sort);
                }
            }
        }
    }

    #[test]
    fn unquoted_multi_word_products_match_without_enabling_file_expressions() {
        let mut worker = Worker::default();
        worker.packages = PreparedCatalog::new(Report {
            packaged: vec![packaged("Apple Music", "Music"), packaged("Microsoft Store", "Shop")],
            ..Default::default()
        }, &Cancel::default());
        for (text, name) in [("apple music", "Apple Music"), ("Apple  Mus", "Apple Music"),
            ("Microsoft Store", "Microsoft Store"), ("\"Apple Music\"", "Apple Music")] {
            let section = worker.section(1, &request(text), true, false, &[]).unwrap();
            assert_eq!(section.rows[0].label, name);
        }
        for text in ["Apple !Music", "Apple | Music", "Apple Mus*", "Apple Music.exe",
                     "Apple path:Music", "Apple AND Music", "Apple OR Music"] {
            let mut q = request(text);
            q.query.flags.extended = true;
            assert!(search_text(&q, true).is_none(), "{text}");
        }
        let mut q = request("apple music");
        q.query.flags.match_case = true;
        assert!(worker.section(1, &q, true, false, &[]).unwrap().rows.is_empty());
        q.query.flags.regex = true;
        assert!(worker.section(1, &q, true, false, &[]).is_none());
    }

    #[test]
    fn store_names_pinyin_and_package_alias_share_the_same_app_only_action() {
        let app = packaged("计算器", "App");
        let mut worker = Worker::default();
        worker.packages = PreparedCatalog::new(Report {
            packaged: vec![app.clone()], ..Default::default()
        }, &Cancel::default());
        for name in ["计算器", "JISUANQI", "jisuan", "Calculator", "WindowsCalculator"] {
            let section = worker.section(7, &request(name), true, false, &[]).unwrap();
            assert_eq!(section.rows.len(), 1, "{name}");
            let token = section.open_token(0).unwrap();
            assert!(matches!(section.open_candidate(&token), Some(AppTarget::Packaged(p)) if p == &app));
            assert!(section.shortcut_reveal_token(0).is_none());
            assert!(section.direct_token(0).is_none());
        }
        assert!(worker.section(7, &request("计算器"), false, false, &[]).is_none());
        let mut local = request("计算器");
        local.scope_id = "directory".into();
        assert!(worker.section(7, &local, true, false, &[]).is_none());
        assert!(worker.section(7, &request("Calculator.exe"), true, false, &[]).is_none());
    }

    #[test]
    fn packages_join_slow_classic_results_by_relevance_and_reject_replaced_identity() {
        let mut worker = Worker::default();
        worker.snapshot = PreparedCatalog::new(Report {
            entries: (1..=15).map(|i| sample(&format!("Calculator {i}.lnk"), i, Source::UserPrograms)).collect(),
            ..Default::default()
        }, &Cancel::default());
        let request = request("Calculator");
        let previous = worker.section(1, &request, true, false, &[]).unwrap().open_token(0).unwrap();
        let (send, receive) = mpsc::sync_channel(1);
        worker.package_job = Some((receive, Cancel::default()));
        assert!(!worker.poll());
        send.send(PreparedCatalog::new(Report {
            packaged: vec![packaged("Calculator", "Main"), packaged("Calculator", "Alternate")],
            ..Default::default()
        }, &Cancel::default()).unwrap()).unwrap();
        assert!(worker.poll());
        assert!(!worker.pending());
        let mut section = worker.section(1, &request, true, false, &[]).unwrap();
        assert_eq!(section.rows.len(), MAX_VISIBLE);
        assert!(section.open_candidate(&previous).is_none());
        assert_eq!(section.rows[0].label, "Calculator");
        assert_eq!(section.rows[1].label, "Calculator");
        assert_ne!(section.rows[0].row_key(), section.rows[1].row_key());
        let token = section.open_token(0).unwrap();
        section.rows.remove(0);
        assert!(section.open_candidate(&token).is_none());
        assert!(section.rows[1].target.file().is_some());
    }
    #[test]
    fn common_app_moves_within_the_same_relevance_tier() {
        let report = Report { entries: vec![
            sample("Echo.lnk", 1, Source::UserPrograms),
            sample("Echo Alpha.lnk", 2, Source::UserPrograms),
            sample("Echo Beta.lnk", 3, Source::UserPrograms),
        ], ..Default::default() };
        let usage = [fm_contracts::SearchUsageScore { file: FileId { volume: 1, object: 3 }, opens: 12 }];
        let rows = project(&report, "Fecho", false, None, &[], &usage);
        assert_eq!(rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(),
            vec!["Echo", "Echo Beta", "Echo Alpha"]);
    }
    #[test]
    fn display_name_and_different_target_alias_match_independent_of_file_source() {
        let report=Report{entries:vec![sample("DistinctName.lnk",1,Source::UserPrograms)],..Default::default()};
        let mut worker=Worker::default(); worker.epoch = 9; worker.snapshot=PreparedCatalog::new(report,&Cancel::default());
        let by_name=worker.section(11,&request("distinctname"),true,false,&[]).unwrap();
        assert_eq!(by_name.rows[0].label,"DistinctName");
        assert_eq!(by_name.binding,AppBinding{query_epoch:11,catalog_epoch:9});
        let by_alias=worker.section(12,&request("target-1"),true,false,&[]).unwrap();
        assert_eq!(by_alias.rows[0].target.file().unwrap().entry.file.id.object,1);
        assert_ne!(by_name.binding,by_alias.binding);
    }
    #[test]
    fn local_file_only_hidden_and_opaque_candidates_do_not_leak() {
        let mut hidden=sample("Echo hidden.lnk",2,Source::CommonPrograms);hidden.hidden_parent=true;
        let mut opaque=sample("Echo opaque.lnk",3,Source::UserPrograms);opaque.launch=None;
        let indexed=sample("Echo loose.exe",4,Source::Indexed);
        let report=Report{entries:vec![hidden,opaque,indexed],..Default::default()};
        assert!(project(&report,"Fecho",false,None,&[],&[]).is_empty());
        assert_eq!(project(&report,"Fecho",true,None,&[],&[]).len(),1);
        for scope in ["directory","subtree"] {let mut q=request("echo");q.scope_id=scope.into();assert!(search_text(&q,true).is_none());}
        let mut q=request("echo");assert!(search_text(&q,false).is_none());
        q.query.conditions.extensions="txt".into();assert!(search_text(&q,true).is_none());
        q.query.conditions.extensions.clear();q.category_id="Documents".into();assert!(search_text(&q,true).is_none());
    }
    #[test]
    fn baidu_app_display_pinyin_and_deliberate_uninstall_use_current_catalog() {
        let canonical=sample("百度网盘.lnk",11,Source::UserPrograms);
        let mut uninstall=sample("卸载百度网盘.lnk",12,Source::UserPrograms);
        uninstall.aliases=vec!["baidu".into()];
        let folder=Candidate { entry: Entry { is_dir:true,..sample("百度网盘",13,Source::UserPrograms).entry },..sample("百度网盘",13,Source::UserPrograms) };
        let report=Report{entries:vec![folder,uninstall,canonical],..Default::default()};
        let mut worker=Worker::default();
        worker.snapshot=PreparedCatalog::new(report,&Cancel::default());
        for (n,text) in ["baidu","BAIDU","百度","百度网盘"].iter().enumerate() {
            let s=worker.section(n as u64,&request(text),true,false,&[]).unwrap();
            assert_eq!(s.rows.first().map(|row|row.label.as_str()),Some("百度网盘"));
        }
        let s=worker.section(8,&request("卸载百度网盘"),true,false,&[]).unwrap();
        assert_eq!(s.rows.first().map(|row|row.label.as_str()),Some("卸载百度网盘"));
        for text in ["百度网盘.lnk","Baidu.EXE","C:\\owned\\百度网盘.lnk"] {
            assert!(worker.section(9,&request(text),true,false,&[]).is_none());
        }
    }
    #[test]
    fn names_rank_over_aliases_and_same_action_keeps_user_shortcut() {
        let user=sample("Echo.lnk",1,Source::UserPrograms);
        let mut common=user.clone(); common.source=Source::CommonPrograms;
        common.entry.file.path=r"C:\owned\common\Echo.lnk".into();
        let mut alias=sample("Different.lnk",2,Source::UserPrograms);alias.aliases=vec!["Echo.exe".into()];
        let report=Report{entries:vec![common,user,alias],..Default::default()};
        let rows=project(&report,"Fecho",false,None,&[],&[]);
        assert_eq!(rows.len(),2);assert_eq!(rows[0].label,"Echo");
        assert_eq!(rows[0].target.file().unwrap().source,Source::UserPrograms);
        assert_eq!(rows[1].label,"Different");
    }
}

#[cfg(test)]
mod direct_activation_tests {
    use super::*;
    use fm_contracts::{Entry, FileId};
    use fm_platform_windows::program_catalog::{LaunchIdentity, WorkingDirectory};

    fn executable(name: &str) -> Candidate {
        let file = LocatedFile {id:FileId{volume:1,object:2}, path:format!(r"C:\owned\{name}").into()};
        Candidate {entry: Entry {file:file.clone(), name:name.into(), is_dir:false,
            is_link:false,size:1,modified_ms:1,details:Default::default()},
            source:Source::UserAppPaths, hidden_parent:false,aliases:vec![],
            launch:Some(LaunchIdentity {merge_policy:MergePolicy::Verified,target:file.id,
                target_path:file.path,arguments:String::new(),working_directory:WorkingDirectory::Inherited,
                show_command:1,hotkey:0})}
    }
    fn section(candidate: Candidate) -> AppSection {
        AppSection {binding:AppBinding{query_epoch:4,catalog_epoch:7}, rows:vec![AppRow{label:"Foo".into(),target:AppTarget::File(candidate),relevance:AppMatch::Exact}],partial:false}
    }
    #[test]
    fn only_direct_registered_same_target_is_eligible() {
        assert!(section(executable("Foo.exe")).direct_token(0).is_some());
        assert!(section(executable("Foo.COM")).direct_token(0).is_some());
        for name in ["Foo.lnk","Foo.txt"] {
            assert!(section(executable(name)).direct_token(0).is_none());
        }
        for change in 0..7 {
            let mut c=executable("Foo.exe");
            let l=c.launch.as_mut().unwrap();
            match change {
                0 => c.source=Source::Indexed,
                1 => l.arguments="--separate-profile".into(),
                2 => l.target.object+=1,
                3 => l.target_path=r"C:\owned\other.exe".into(),
                4 => l.show_command=3,
                5 => l.hotkey=9,
                _ => l.working_directory=WorkingDirectory::Verified{id:l.target,path:r"C:\owned".into()},
            }
            assert!(section(c).direct_token(0).is_none(), "{change}");
        }
    }
    #[test]
    fn start_shortcut_reveals_original_but_never_activates_and_stale_reveal_is_rejected() {
        let mut c=executable("Other Display.LNK");
        c.source=Source::UserPrograms;
        let launch=c.launch.as_mut().unwrap();
        launch.arguments="--separate-profile".into();
        launch.target_path=r"C:\owned\Different.exe".into();
        let original=c.entry.file.clone();
        let mut current=section(c);
        let token=current.shortcut_reveal_token(0).unwrap();
        assert!(current.direct_token(0).is_none());
        let request=current.shortcut_reveal_request(&token,8,9,fm_contracts::CommandOrigin::Menu).unwrap();
        assert_eq!(request.command,fm_contracts::SystemCommand::Reveal);
        assert_eq!(request.files,vec![original]);
        current.binding.query_epoch+=1;
        assert!(current.shortcut_reveal_request(&token,8,9,fm_contracts::CommandOrigin::Menu).is_none());
        current.binding.query_epoch-=1;
        let AppTarget::File(c) = &mut current.rows[0].target else { unreachable!() };
        c.entry.file.id.object+=1;
        assert!(current.shortcut_reveal_request(&token,8,9,fm_contracts::CommandOrigin::Menu).is_none());
        let AppTarget::File(c) = &mut current.rows[0].target else { unreachable!() };
        c.source=Source::Indexed;
        assert!(current.shortcut_reveal_token(0).is_none());
    }
    #[test]
    fn registered_shortcut_open_keeps_exact_original_and_rejects_retargeting() {
        let mut c=executable("Owned Application.lnk");
        c.source=Source::UserPrograms;
        c.launch.as_mut().unwrap().arguments="--fixture".into();
        let mut current=section(c.clone());
        let token=current.open_token(0).unwrap();
        assert_eq!(current.open_candidate(&token).unwrap().file().unwrap().entry.file,c.entry.file);
        assert!(exact_shortcut_version(&c,&c));
        let mut replaced=c.clone();
        replaced.launch.as_mut().unwrap().target.object+=1;
        assert!(!exact_shortcut_version(&c,&replaced));
        replaced=c.clone();replaced.launch.as_mut().unwrap().arguments.push('X');
        assert!(!exact_shortcut_version(&c,&replaced));
        current.binding.catalog_epoch+=1;
        assert!(current.open_candidate(&token).is_none());
        c.launch=None;
        assert!(section(c).open_token(0).is_none());
    }

    #[test]
    fn uninstall_is_not_an_app_open_suggestion_for_a_product_name() {
        let mut c=executable("Uninstall Example.lnk");
        c.source=Source::UserPrograms;
        let report=Report{entries:vec![c.clone()],..Default::default()};
        assert!(project(&report,"Fexample",false,None,&[],&[]).is_empty());
        let rows=project(&report,"Funinstall example",false,None,&[],&[]);
        assert_eq!(rows.len(),1);
        let mut s=section(c);s.rows=rows;
        assert!(s.open_token(0).is_none());
        assert!(s.shortcut_reveal_token(0).is_some());
    }

    #[test]
    fn token_cannot_follow_new_query_snapshot_or_replaced_row() {
        let c=executable("Foo.exe");
        let mut current=section(c);
        let token=current.direct_token(0).unwrap();
        assert!(current.direct_candidate(&token).is_some());
        current.binding.query_epoch+=1; assert!(current.direct_candidate(&token).is_none());
        current.binding.query_epoch-=1; current.binding.catalog_epoch+=1;
        assert!(current.direct_candidate(&token).is_none());
        current.binding.catalog_epoch-=1;
        let AppTarget::File(c) = &mut current.rows[0].target else { unreachable!() };
        c.entry.file.id.object+=1;
        assert!(current.direct_candidate(&token).is_none());
    }
}
