//! Bounded, read-only program sources. No launch, Shell Resolve, index or config writes.
use fm_contracts::{Cancel, Entry, FileId};
use serde::Serialize;
use std::{collections::BTreeSet, path::PathBuf,time::{Duration,Instant}};
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub mod packaged;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
pub use registry::tool_paths;
mod target_policy;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
pub(crate) use native::application_shortcut_path;
#[cfg(windows)]
pub(crate) use shortcut::{icon_location, icon_target, relative_icon_target};

/// Measured full native generation: ~4.8 s / 317 paths on the validation machine.
/// Cooperative background limit, not a hard bound on one synchronous OS call.
pub const DISCOVERY_BUDGET: Duration = Duration::from_secs(8);
pub const MAX_ENTRIES: usize = 4096;
pub const MAX_NODES: usize = 16384;
pub const MAX_DEPTH: usize = 16;
pub const MAX_SOURCE_BYTES:usize=8*1024*1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source { UserPrograms, CommonPrograms, Indexed, UserAppPaths, MachineAppPaths }
impl Source {
    pub fn priority(self) -> i64 { self as i64 }
    pub fn registered(self) -> bool {self != Self::Indexed}
    fn discovery_priority(self)->i64 {if self==Self::Indexed {100}else{self.priority()}}
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum WorkingDirectory { Inherited, Verified { id: FileId, path: PathBuf } }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum MergePolicy { Verified, EntryOnly }
/// Exact arguments and target spelling are intentional: argv[0], case-sensitive
/// directories, quoting, working directories and elevation may change behavior.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaunchIdentity {
    /// EntryOnly fields describe the current observation, never equivalence.
    pub merge_policy: MergePolicy,
    pub target: FileId,
    pub target_path: PathBuf,
    pub arguments: String,
    pub working_directory: WorkingDirectory,
    pub show_command: i32,
    pub hotkey: u16,
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub entry: Entry,
    pub source: Source,
    pub launch: Option<LaunchIdentity>,
    pub aliases: Vec<String>,
    pub hidden_parent: bool,
}
impl Candidate {
    pub fn launch_key(&self) -> Result<Option<String>, String> {
        if self.launch.as_ref().is_some_and(|v|v.merge_policy==MergePolicy::EntryOnly) {return Ok(None);}
        self.launch.as_ref().map(|launch| {
            let mut launch=launch.clone();launch.target_path=drive_spelling(&launch.target_path);
            if let WorkingDirectory::Verified {path,..}=&mut launch.working_directory {*path=drive_spelling(path);}
            serde_json::to_string(&launch)
        }).transpose().map_err(|e|e.to_string())
    }
    pub fn preference(&self)->i64 {
        let shortcut=self.entry.file.path.extension().and_then(|s|s.to_str())
            .is_some_and(|s|s.eq_ignore_ascii_case("lnk") || s.eq_ignore_ascii_case("appref-ms"));
        self.source.priority()+if shortcut {0}else{10}
    }
}
/// Normalize only the verbatim prefix of an ordinary drive path. Do not fold
/// case, short names, trailing dots/spaces, reserved names, device or UNC paths.
fn drive_spelling(path:&std::path::Path)->PathBuf {
    let Some(text)=path.to_str() else {return path.to_path_buf();};
    let Some(plain)=text.strip_prefix(r"\\?\") else {return path.to_path_buf();};
    let bytes=plain.as_bytes();
    if bytes.len()<3 || !bytes[0].is_ascii_alphabetic() || bytes[1]!=b':' || bytes[2]!=b'\\' {return path.to_path_buf();}
    let ordinary=plain[3..].split('\\').all(|part| {
        let stem=part.split('.').next().unwrap_or("").to_ascii_uppercase();
        !part.is_empty() && !part.ends_with(['.',' ']) && !part.contains(['/',':','\0'])
            && !["CON","PRN","AUX","NUL"].contains(&stem.as_str())
            && !(stem.len()==4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3],b'1'..=b'9'))
    });
    if ordinary {plain.into()} else {path.to_path_buf()}
}
#[derive(Default, Debug)]
pub struct Report {
    pub entries: Vec<Candidate>, pub issues: Vec<String>, pub notes:Vec<String>, pub incomplete: bool,
    /// Launcher-only Shell registrations. These have no filesystem identity.
    #[cfg(windows)]
    pub packaged: Vec<packaged::App>,
    /// Some intended source/frontier was not visited. Distinct from a visited
    /// entry with an invalid value, missing target, or unavailable launch metadata.
    pub scan_incomplete: bool,
}
impl Report {
    pub fn scan_issue(&mut self, text: impl Into<String>) {
        self.scan_incomplete = true;
        self.issue(text);
    }
    pub fn issue(&mut self, text: impl Into<String>) {
        self.incomplete = true;
        if self.issues.len() < 16 { self.issues.push(text.into()); }
    }
}
#[derive(Clone, Debug)]
pub struct Node { pub path: PathBuf, pub directory: bool, pub reparse: bool }
#[derive(Default)]
pub struct Plan {
    pub scan_incomplete: bool,
    pub directories: Vec<(PathBuf, Source)>,
    pub direct: Vec<(PathBuf, Source, String)>,
    pub issues: Vec<String>,
    pub notes: Vec<String>,
    /// App Paths with environment/DropTarget semantics are visible but opaque.
    pub opaque_paths: BTreeSet<PathBuf>,
}
/// Tests provide an in-memory directory tree; never call system discovery.
pub trait Provider {
    fn children(&self, directory: &std::path::Path, remaining: usize, cancel: &Cancel) -> Result<Vec<Node>, String>;
    fn candidate(&self, path: &std::path::Path, source: Source, alias: &str, cancel: &Cancel) -> Result<Candidate, String>;
    /// A launch-metadata failure may leave a valid, independently visible entry.
    fn candidate_with_issue(&self, path: &std::path::Path, source: Source, alias: &str, cancel: &Cancel) -> Result<(Candidate, Option<String>), String> {
        self.candidate(path,source,alias,cancel).map(|candidate|(candidate,None))
    }
}
const MAX_LAUNCH_ISSUE_BYTES:usize=1024;
fn launch_issue(path:&std::path::Path,error:&str)->String {
    fn bounded(text:&str,limit:usize)->String {
        if text.len()<=limit {return text.to_owned();}
        let mut end=limit.saturating_sub(3);
        while !text.is_char_boundary(end) {end-=1;}
        format!("{}...",&text[..end])
    }
    // Include only the entry name; the diagnostic needs no full user path.
    let name=path.file_name().unwrap_or_default().to_string_lossy();
    let mut issue=format!("Program launch metadata unavailable for {}: ",bounded(&name,128));
    issue.push_str(&bounded(error,MAX_LAUNCH_ISSUE_BYTES-issue.len()));
    issue
}
pub fn collect(plan: Plan, provider: &impl Provider, cancel: &Cancel) -> Report {
    collect_until(plan,provider,cancel,Instant::now()+DISCOVERY_BUDGET)
}
fn collect_until(plan: Plan, provider: &impl Provider, cancel: &Cancel, deadline:Instant) -> Report {
    collect_until_with_clock(plan, provider, cancel, deadline, Instant::now)
}
fn collect_until_with_clock(mut plan: Plan, provider: &impl Provider, cancel: &Cancel, deadline:Instant, now:impl Fn()->Instant) -> Report {
    let mut report = Report::default();
    report.scan_incomplete = plan.scan_incomplete;
    report.incomplete = plan.scan_incomplete;
    for issue in plan.issues.drain(..).take(16) { report.issue(issue); }
    report.notes.extend(plan.notes.drain(..).take(16));
    if plan.direct.len()>MAX_NODES || plan.directories.len()>16 {
        report.scan_issue("Program source plan exceeds budget");return report;
    }
    let mut source_bytes=plan.direct.iter().map(|(p,_,a)|p.as_os_str().len().saturating_add(a.len())).chain(plan.directories.iter().map(|(p,_)|p.as_os_str().len())).fold(0usize,usize::saturating_add);
    if source_bytes>MAX_SOURCE_BYTES {report.scan_issue("Program source byte budget exceeded");return report;}
    let mut queue: BTreeSet<_> = plan.directories.into_iter().map(|(p,s)|(0usize,p,s)).collect();
    let mut files: BTreeSet<_> = plan.direct.into_iter().map(|(p,s,a)|(s.discovery_priority(),p,s,a)).collect();
    let mut remaining = MAX_NODES;
    'scan: while let Some((depth, path, source)) = queue.pop_first() {
        if cancel.is_cancelled() || now()>deadline { report.scan_issue("Program discovery cancelled or timed out"); return report; }
        match provider.children(&path, remaining,cancel) {
            Err(e) => report.scan_issue(e),
            Ok(nodes) => {
                if nodes.len() > remaining { report.scan_issue("Program directory node budget exceeded"); break; }
                remaining -= nodes.len();
                for node in nodes {
                    source_bytes=source_bytes.saturating_add(node.path.as_os_str().len());
                    if source_bytes>MAX_SOURCE_BYTES {report.scan_issue("Program source byte budget exceeded");break 'scan;}
                    if node.reparse { if node.directory {report.scan_issue("Reparse program entry skipped");} else {report.issue("Reparse program entry skipped");} continue; }
                    if node.directory {
                        if depth >= MAX_DEPTH { report.scan_issue("Program directory depth exceeded"); }
                        else { queue.insert((depth+1,node.path,source)); }
                    } else if supported_extension(&node.path) { files.insert((source.discovery_priority(),node.path,source,String::new())); }
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut entry_bytes=0usize;
    for (_,path,source,alias) in files {
        if cancel.is_cancelled() || now()>deadline { report.scan_issue("Program discovery cancelled or timed out"); break; }
        // Same original path from two sources is one entry; source order is stable.
        if !seen.insert(path.clone()) { continue; }
        if report.entries.len() == MAX_ENTRIES { report.scan_issue("Program entry budget exceeded"); break; }
        match provider.candidate_with_issue(&path, source, &alias,cancel) {
            Ok((mut candidate,issue)) => {
                if let Some(issue)=issue {report.issue(launch_issue(&path,&issue));}
                if plan.opaque_paths.contains(&path) {candidate.launch=None;}
                let size=(||->Result<usize,String> {
                    Ok(serde_json::to_vec(&candidate.entry).map_err(|e|e.to_string())?.len()
                        +serde_json::to_vec(&candidate.aliases).map_err(|e|e.to_string())?.len()
                        +serde_json::to_vec(&candidate.launch).map_err(|e|e.to_string())?.len())
                })();
                let Ok(size)=size else {report.issue("Program entry encoding failed");continue;};
                entry_bytes=entry_bytes.saturating_add(size);
                if entry_bytes>MAX_SOURCE_BYTES {report.scan_issue("Program entry byte budget exceeded");break;}
                report.entries.push(candidate);
            },
            Err(e) => report.issue(e),
        }
    }
    if cancel.is_cancelled() && !report.scan_incomplete {report.scan_issue("Program discovery cancelled or timed out");}
    report
}
fn supported_extension(path: &std::path::Path) -> bool {
    path.extension().and_then(|s|s.to_str()).is_some_and(|s|
        ["exe","com","lnk","appref-ms"].iter().any(|ext|s.eq_ignore_ascii_case(ext)))
}
#[cfg(windows)]
pub fn discover(cancel: &Cancel, indexed: Vec<PathBuf>) -> Report {
    let deadline=Instant::now()+DISCOVERY_BUDGET;
    let mut plan=native::plan(cancel,deadline);
    for path in indexed {plan.direct.push((path,Source::Indexed,String::new()));}
    collect_until(plan,&native::Native,cancel,deadline)
}
/// Launcher-only registered sources, with Start roots as logical visibility boundaries.
#[cfg(windows)]
pub fn discover_launcher(cancel: &Cancel) -> Report {
    let deadline = Instant::now() + DISCOVERY_BUDGET;
    let plan = native::plan(cancel, deadline);
    let roots = plan.directories.clone();
    collect_until(plan, &native::LauncherNative::new(&roots), cancel, deadline)
}
#[cfg(not(windows))]
pub fn discover_launcher(cancel: &Cancel) -> Report {
    discover(cancel, Vec::new())
}

#[cfg(windows)]
pub fn launcher_start_menu_paths() -> Vec<PathBuf> {
    native::start_menu_roots().into_iter().map(|(path, _)| path).collect()
}

#[cfg(windows)]
pub fn recheck_start_menu_entry(path: &std::path::Path, source: Source, cancel: &Cancel) -> Result<Candidate, String> {
    native::LauncherNative::new(&native::start_menu_roots()).candidate(path, source, "", cancel)
}

/// Shape check only; never grants authority to launch. A shortcut requires a
/// separate exact target/argument/working-directory witness in the shell helper.
pub fn is_direct_launcher_entry(c: &Candidate) -> bool {
    c.source.registered() && !c.entry.is_dir && !c.entry.is_link
        && c.entry.file.path.extension().and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"))
        && c.launch.as_ref().is_some_and(|x| {
            x.merge_policy == MergePolicy::Verified && x.target == c.entry.file.id
                && x.target_path == c.entry.file.path && x.arguments.is_empty()
                && x.working_directory == WorkingDirectory::Inherited
                && x.show_command == 1 && x.hotkey == 0
        })
}

/// Recheck the selected registered executable without discovering a new target.
/// Caller must separately enforce the offered app-result token and use the
/// existing scoped SystemRequest::Open handoff with its unchanged guards.
#[cfg(windows)]
pub fn revalidate_direct_launcher_entry(c: &Candidate, cancel: &Cancel) -> Result<fm_contracts::LocatedFile,String> {
    if cancel.is_cancelled() || !is_direct_launcher_entry(c) {
        return Err("Invalid or cancelled launcher application selection".into());
    }
    let actual = native::verified(&c.entry.file.path, cancel)?;
    if actual.is_dir || actual.is_link || actual.file != c.entry.file
        || actual.size != c.entry.size || actual.modified_ms != c.entry.modified_ms
        || cancel.is_cancelled()
    {
        return Err("Launcher application changed; refresh and select it again".into());
    }
    Ok(actual.file)
}

#[cfg(not(windows))]
pub fn discover(_: &Cancel,_: Vec<PathBuf>) -> Report {
    let mut report=Report::default(); report.scan_issue("Program discovery requires Windows"); report
}
#[cfg(test)]
mod tests;

#[cfg(test)]
mod coverage_tests;
