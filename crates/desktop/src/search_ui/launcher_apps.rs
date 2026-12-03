//! Independent read-only discovery for the ordinary external-index launcher.
//! Not a DirectoryRow producer; file actor IDs and capture do not enter here.
use fm_contracts::{Cancel, LocatedFile};
use fm_platform_windows::program_catalog::{self, Candidate, MergePolicy, Report, Source};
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

// Index phonetic names once with each catalog snapshot, on the existing
// discovery worker rather than on the editor/render thread. No new worker.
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
    source: Source,
    file: LocatedFile,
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
    pub candidate: Candidate,
    relevance: AppMatch,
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
    pub fn mirrors(&self, file: &LocatedFile) -> bool {
        let entry = &self.candidate.entry.file;
        entry.id == file.id && fm_contracts::path_key(&entry.path) == fm_contracts::path_key(&file.path)
    }

    pub fn represents_squirrel_file(&self, file: &LocatedFile) -> bool {
        if !activatable_shortcut(&self.candidate) { return false; }
        let Some(launch) = &self.candidate.launch else { return false; };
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

    pub fn precedes_file(&self, name_tier: u8) -> bool {
        match self.relevance {
            AppMatch::Exact => true,
            AppMatch::Prefix => name_tier > 0,
            AppMatch::Contains | AppMatch::PinyinExact | AppMatch::PinyinPrefix
            | AppMatch::Alias(_) => name_tier > 2,
        }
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
    /// No file actor row or token; pair only the currently offered app context and identity.
    pub fn direct_token(&self, row: usize) -> Option<AppToken> {
        let candidate = &self.rows.get(row)?.candidate;
        program_catalog::is_direct_launcher_entry(candidate).then(|| AppToken {
            binding: self.binding, source: candidate.source, file: candidate.entry.file.clone(),
        })
    }

    pub fn open_token(&self, row: usize) -> Option<AppToken> {
        let candidate=&self.rows.get(row)?.candidate;
        if uninstall_label(&self.rows.get(row)?.label) {return None;}
        self.direct_token(row).or_else(|| activatable_shortcut(candidate).then(||AppToken {
            binding:self.binding,source:candidate.source,file:candidate.entry.file.clone(),
        }))
    }
    pub fn open_candidate(&self, token: &AppToken) -> Option<&Candidate> {
        self.direct_candidate(token).or_else(|| {
            if token.binding!=self.binding {return None;}
            self.rows.iter().map(|row| &row.candidate).find(|candidate|
                token.source==candidate.source && token.file==candidate.entry.file
                    && activatable_shortcut(candidate))
        })
    }

    /// Separate from row activation: the caller must render an explicit
    /// "定位快捷方式" control, not a default action on the app name.
    pub fn shortcut_reveal_token(&self, row: usize) -> Option<ShortcutRevealToken> {
        let candidate = &self.rows.get(row)?.candidate;
        is_start_shortcut(candidate).then(|| ShortcutRevealToken {
            binding: self.binding, source: candidate.source, file: candidate.entry.file.clone(),
        })
    }

    /// The host consumes only on a current explicit control activation. Native
    /// Reveal revalidates scope and FileId before showing the original .lnk.
    pub fn shortcut_reveal_request(&self, token: &ShortcutRevealToken, id: u64,
        session: u64, origin: fm_contracts::CommandOrigin) -> Option<fm_contracts::SystemRequest> {
        if token.binding != self.binding { return None; }
        let candidate = self.rows.iter().map(|row| &row.candidate).find(|candidate|
            token.source == candidate.source && token.file == candidate.entry.file
                && is_start_shortcut(candidate))?;
        Some(fm_contracts::SystemRequest {
            schema: fm_contracts::SYSTEM_COMMAND_SCHEMA, id, session, origin,
            command: fm_contracts::SystemCommand::Reveal,
            files: vec![candidate.entry.file.clone()],
        })
    }

    pub fn direct_candidate(&self, token: &AppToken) -> Option<&Candidate> {
        if token.binding != self.binding { return None; }
        self.rows.iter().map(|row| &row.candidate).find(|candidate| {
            token.source == candidate.source && token.file == candidate.entry.file
                && program_catalog::is_direct_launcher_entry(candidate)
        })
    }
}
#[derive(Default)]
pub(super) struct Worker {
    job: Option<(Receiver<(PreparedCatalog, Option<RecommendedWatcher>)>, Cancel)>,
    snapshot: Option<(Instant, u64, PreparedCatalog)>,
    attempted: Option<Instant>,
    start_watcher: Option<RecommendedWatcher>,
    start_changed: Arc<AtomicBool>,
    epoch: u64,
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
    }
}
impl Worker {
    pub fn pending(&self) -> bool { self.job.is_some() }
    /// Call for a launcher activation/accepted eligible request, never from render.
    /// Bounded by the existing scanner and one job per launcher.
    pub fn refresh_if_due(&mut self, now: Instant, saved: &SavedSearch, include_executables: bool) {
        if self.job.is_some() || search_text(saved, include_executables).is_none()
            || self.attempted.is_some_and(|at| now.saturating_duration_since(at) < REFRESH_AFTER)
                && !self.start_changed.load(Ordering::Acquire)
        {
            return;
        }
        self.attempted = Some(now);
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
            self.publish_incomplete(now);
        }
    }

    pub fn poll(&mut self, now: Instant) -> bool {
        let Some((rx, _)) = &self.job else { return false; };
        let report = match rx.try_recv() {
            Ok(report) => Some(report),
            Err(TryRecvError::Disconnected) => None,
            Err(TryRecvError::Empty) => return false,
        };
        self.job = None;
        if let Some((report, watcher)) = report {
            if watcher.is_some() { self.start_watcher = watcher; }
            self.epoch = self.epoch.wrapping_add(1);
            self.snapshot = Some((now, self.epoch, report));
        } else {
            self.publish_incomplete(now);
        }
        true
    }

    fn publish_incomplete(&mut self, now: Instant) {
        self.epoch = self.epoch.wrapping_add(1);
        let mut report = Report::default();
        report.scan_issue("Launcher application discovery did not complete");
        self.snapshot = Some((now, self.epoch, PreparedCatalog { report, pronunciations: Vec::new() }));
    }

    /// Project current accepted request onto the snapshot; stale file panel
    /// callbacks do not mutate this state. A new app epoch clears prior bindings.
    pub fn section(&self, query_epoch: u64, saved: &SavedSearch,
        include_executables: bool, show_hidden: bool, usage: &[fm_contracts::SearchUsageScore]) -> Option<AppSection> {
        let q = search_text(saved, include_executables)?;
        let (_, catalog_epoch, catalog) = self.snapshot.as_ref()?;
        let phonetic = q.strip_prefix('F').and_then(pinyin::Query::new);
        let report = &catalog.report;
        Some(AppSection {
            binding: AppBinding { query_epoch, catalog_epoch: *catalog_epoch },
            rows: project(report, &q, show_hidden, phonetic.as_ref(), &catalog.pronunciations, usage),
            partial: report.incomplete || report.scan_incomplete
                || (phonetic.is_some() && catalog.pronunciations.len() < report.entries.len()),
        })
    }
}

fn search_text(saved: &SavedSearch, include_executables: bool) -> Option<String> {
    if saved.scope_id != "global" || !saved.directory.trim().is_empty()
        || !include_executables || !matches!(saved.category_id.as_str(), "All" | "Apps")
        || saved.query.has_conditions() || saved.query.flags.match_path
    {
        return None;
    }
    let literal = literal_query(&saved.query)?;
    // A file/shortcut requested literally stays in the file lane. We do not
    // change or consume that file query, and never use a path as an app alias.
    let input = literal.text.trim();
    if saved.query.text.contains(['\\', '/', ':']) || input.rsplit_once('.').is_some_and(|(_, ext)| {
        ["lnk", "exe", "com", "appref-ms"].iter().any(|x| ext.eq_ignore_ascii_case(x))
    }) { return None; }
    // Match folded names only where the existing parser certifies a literal.
    // In the case-sensitive mode both strings are matched as entered.
    Some(if literal.case_sensitive { format!("S{}", literal.text) }
        else { format!("F{}", literal.text) })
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
    let mut matches = report.entries.iter().enumerate().filter_map(|(i, c)| {
        if !c.source.registered() || c.entry.is_dir || c.entry.is_link
            || (!is_start_shortcut(c) && c.launch.as_ref()?.merge_policy != MergePolicy::Verified)
            || c.launch.is_none()
            || (!show_hidden && (c.hidden_parent || c.entry.details.attributes.is_some_and(|a| a & 2 != 0)))
        { return None; }
        let label = display_name(&c.entry.name);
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
        let relevance = match (display, transliterated) {
            (Some(0), _) => Some(AppMatch::Exact),
            (Some(1), _) => Some(AppMatch::Prefix),
            (_, Some(pinyin::Match::Exact)) => Some(AppMatch::PinyinExact),
            (_, Some(pinyin::Match::Prefix)) => Some(AppMatch::PinyinPrefix),
            (Some(_), _) => Some(AppMatch::Contains),
            _ => c.aliases.iter().filter_map(|a| tier(key, display_name(a))).min().map(AppMatch::Alias),
        }?;
        let opens = usage.iter().find(|score| score.file == c.entry.file.id).map_or(0, |score| score.opens);
        Some((relevance, std::cmp::Reverse(opens), c.preference(), label.to_lowercase(), label, c))
    }).collect::<Vec<_>>();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
        .then_with(|| a.3.cmp(&b.3)).then_with(|| a.5.entry.file.path.cmp(&b.5.entry.file.path)));
    let mut seen = BTreeSet::new();
    matches.into_iter().filter(|(_,_,_,_,_,c)| match c.launch_key() {
        Ok(Some(key)) => seen.insert(key),
        Ok(None) => is_start_shortcut(c),
        Err(_) => false,
    })
        .take(MAX_VISIBLE)
        .map(|(relevance, _, _, _, name, c)| AppRow { label: name.into(), candidate: c.clone(), relevance }).collect()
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
    fn squirrel_shortcut_represents_only_its_installed_program() {
        let mut candidate = sample("Discord.lnk", 1, Source::UserPrograms);
        let launch = candidate.launch.as_mut().unwrap();
        launch.target_path = r"C:\Apps\Discord\Update.exe".into();
        launch.arguments = r#"--processStart "Discord.exe" --process-start-args "--hidden""#.into();
        launch.working_directory = WorkingDirectory::Verified {
            id: FileId { volume: 1, object: 88 },
            path: r"C:\Apps\Discord\app-1.0.9266".into(),
        };
        let row = AppRow { label: "Discord".into(), candidate, relevance: AppMatch::Exact };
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
        let mut worker=Worker::default(); worker.snapshot=Some((Instant::now(),9,PreparedCatalog::new(report,&Cancel::default()).unwrap()));
        let by_name=worker.section(11,&request("distinctname"),true,false,&[]).unwrap();
        assert_eq!(by_name.rows[0].label,"DistinctName");
        assert_eq!(by_name.binding,AppBinding{query_epoch:11,catalog_epoch:9});
        let by_alias=worker.section(12,&request("target-1"),true,false,&[]).unwrap();
        assert_eq!(by_alias.rows[0].candidate.entry.file.id.object,1);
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
        worker.snapshot=Some((Instant::now(),4,PreparedCatalog::new(report,&Cancel::default()).unwrap()));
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
        assert_eq!(rows[0].candidate.source,Source::UserPrograms);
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
        AppSection {binding:AppBinding{query_epoch:4,catalog_epoch:7}, rows:vec![AppRow{label:"Foo".into(),candidate,relevance:AppMatch::Exact}],partial:false}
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
        current.binding.query_epoch-=1; current.rows[0].candidate.entry.file.id.object+=1;
        assert!(current.shortcut_reveal_request(&token,8,9,fm_contracts::CommandOrigin::Menu).is_none());
        current.rows[0].candidate.source=Source::Indexed;
        assert!(current.shortcut_reveal_token(0).is_none());
    }
    #[test]
    fn registered_shortcut_open_keeps_exact_original_and_rejects_retargeting() {
        let mut c=executable("Owned Application.lnk");
        c.source=Source::UserPrograms;
        c.launch.as_mut().unwrap().arguments="--fixture".into();
        let mut current=section(c.clone());
        let token=current.open_token(0).unwrap();
        assert_eq!(current.open_candidate(&token).unwrap().entry.file,c.entry.file);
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
        current.rows[0].candidate.entry.file.id.object+=1;
        assert!(current.direct_candidate(&token).is_none());
    }
}
