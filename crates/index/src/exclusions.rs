//! Versioned index exclusions. Rules never mutate files or register new search roots.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const RULE_LIMIT: usize = 128;
pub const RULE_SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NameTarget { Files, Directories, Any }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Absolute location and its descendants; lexical and component-bounded, not a FileId alias.
    Directory { path: PathBuf },
    /// Basename glob only: '*' = zero or more characters, '?' = one character.
    /// A matching directory also excludes descendants. No regex or path-glob syntax.
    NameGlob { pattern: String, target: NameTarget },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: u64,
    /// None applies within all registered roots. Some binds the actual FileId volume, not a letter.
    pub volume: Option<u64>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema: u32,
    pub revision: u64,
    pub rules: Vec<Rule>,
}
impl Default for Snapshot {
    fn default() -> Self { Self { schema: RULE_SCHEMA, revision: 0, rules: Vec::new() } }
}

struct Group {
    directories: Vec<String>,
    files: regex::RegexSet,
    directory_names: regex::RegexSet,
}
pub(crate) struct Compiled {
    pub snapshot: Snapshot,
    groups: BTreeMap<Option<u64>, Group>,
}

fn under(path: &str, base: &str) -> bool {
    path == base || path.strip_prefix(base).is_some_and(|tail| tail.starts_with("005c"))
}

fn glob(pattern: &str) -> Result<String, String> {
    if pattern.is_empty() || pattern.encode_utf16().count() > 256
        || pattern.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
        || pattern.contains("**") {
        return Err("exclusions/invalid-pattern: use a basename glob of 1..256 characters; no path or **".into());
    }
    let mut out = String::from(r"\A");
    for c in pattern.chars() {
        match c { '*' => out.push_str(".*"), '?' => out.push('.'), _ => out.push_str(&regex::escape(&c.to_string())) }
    }
    out.push_str(r"\z");
    Ok(out)
}

fn directory(path: &Path) -> Result<String, String> {
    let Some(text) = path.to_str() else { return Err("exclusions/invalid-directory: path must be Unicode".into()) };
    if !path.is_absolute() || text.len() > 32768 || text.chars().any(char::is_control)
        || text.contains('*') || text.trim_start_matches(r"\\?\").contains('?')
        || text.replace('\\', "/").split('/').any(|p| p == "." || p == "..")
        || text.starts_with(r"\\.\") {
        return Err("exclusions/invalid-directory: use an absolute directory without dot components or wildcards".into());
    }
    Ok(path_key(path))
}

pub fn validate(rules: &[Rule]) -> Result<(), String> {
    Compiled::new(Snapshot { rules: rules.to_vec(), ..Default::default() }).map(|_| ())
}

impl Compiled {
    pub(crate) fn new(mut snapshot: Snapshot) -> Result<Self, String> {
        if snapshot.schema != RULE_SCHEMA || snapshot.revision > i64::MAX as u64 || snapshot.rules.len() > RULE_LIMIT {
            return Err("exclusions/invalid-snapshot: unsupported schema, revision or more than 128 rules".into());
        }
        let mut ids = HashSet::new();
        let mut parts: BTreeMap<Option<u64>, (Vec<String>, Vec<String>, Vec<String>)> = BTreeMap::new();
        for rule in &snapshot.rules {
            if rule.id == 0 || !ids.insert(rule.id) {
                return Err("exclusions/invalid-id: rule IDs must be unique and nonzero".into());
            }
            let group = parts.entry(rule.volume).or_default();
            match &rule.kind {
                Kind::Directory { path } => group.0.push(directory(path)?),
                Kind::NameGlob { pattern, target } => {
                    let pattern = glob(pattern)?;
                    if *target != NameTarget::Directories { group.1.push(pattern.clone()); }
                    if *target != NameTarget::Files { group.2.push(pattern); }
                }
            }
        }
        let set = |patterns: Vec<String>| regex::RegexSetBuilder::new(patterns)
            .case_insensitive(true).size_limit(2 * 1024 * 1024).dfa_size_limit(1024 * 1024)
            .build().map_err(|e| format!("exclusions/pattern-budget: {e}"));
        let mut groups = BTreeMap::new();
        for (volume, (directories, files, directories_glob)) in parts {
            groups.insert(volume, Group { directories, files: set(files)?, directory_names: set(directories_glob)? });
        }
        snapshot.rules.sort_by_key(|r| r.id);
        Ok(Self { snapshot, groups })
    }

    /// Whole path subtrees can be rejected before opening native handles.
    pub(crate) fn excludes_directory(&self, path: &Path, volume: u64) -> bool {
        let key = path_key(path);
        [self.groups.get(&None), self.groups.get(&Some(volume))].into_iter().flatten()
            .any(|group| group.directories.iter().any(|base| under(&key, base)))
    }
    pub fn excludes(&self, path: &Path, volume: u64, is_dir: bool) -> bool {
        if self.groups.is_empty() { return false; }
        let path_key = path_key(path);
        for group in [self.groups.get(&None), self.groups.get(&Some(volume))].into_iter().flatten() {
            if group.directories.iter().any(|base| under(&path_key, base)) { return true; }
            if !is_dir && path.file_name().is_some_and(|name| group.files.is_match(&name.to_string_lossy())) { return true; }
            let directories = if is_dir { Some(path) } else { path.parent() };
            if directories.into_iter().flat_map(Path::ancestors).filter_map(Path::file_name)
                .any(|name| group.directory_names.is_match(&name.to_string_lossy())) { return true; }
        }
        false
    }
}

pub(crate) fn load(db: &Connection) -> Result<Arc<Compiled>, String> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS index_exclusions(singleton INTEGER PRIMARY KEY CHECK(singleton=1),json TEXT NOT NULL);")
        .map_err(error)?;
    let text = db.query_row("SELECT json FROM index_exclusions WHERE singleton=1", [], |r| r.get::<_, String>(0));
    let snapshot = match text {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("exclusions/corrupt-store: {e}"))?,
        Err(rusqlite::Error::QueryReturnedNoRows) => Snapshot::default(),
        Err(e) => return Err(error(e)),
    };
    Compiled::new(snapshot).map(Arc::new)
}

fn affects(rule: &Rule, root: &LocatedFile) -> bool {
    if rule.volume.is_some_and(|v| v != root.id.volume) { return false; }
    match &rule.kind {
        Kind::NameGlob { .. } => true,
        Kind::Directory { path } => {
            let a = path_key(path); let b = path_key(&root.path);
            under(&a, &b) || under(&b, &a)
        }
    }
}

/// Compare-and-swap of the complete rule set. All disk state commits before live state changes.
pub(crate) fn replace(store: &mut Store, roots: &mut HashMap<PathBuf, Root>, expected: u64, rules: Vec<Rule>) -> Result<(), String> {
    let old = &store.exclusions.snapshot;
    if old.revision != expected { return Err("exclusions/stale-revision: inspect before retrying".into()); }
    let revision = expected.checked_add(1).filter(|r| *r <= i64::MAX as u64)
        .ok_or("exclusions/revision-exhausted")?;
    let next = Arc::new(Compiled::new(Snapshot { schema: RULE_SCHEMA, revision, rules })?);
    if next.snapshot.rules == old.rules { return Ok(()); }
    let changed: Vec<_> = old.rules.iter().filter(|r| !next.snapshot.rules.contains(r))
        .chain(next.snapshot.rules.iter().filter(|r| !old.rules.contains(r))).collect();
    let affected: Vec<_> = roots.iter().filter(|(_, r)| changed.iter().any(|rule| affects(rule, &r.file)))
        .map(|(path, r)| r.epoch.checked_add(1).map(|e| (path.clone(), e)).ok_or("exclusions/root-epoch-exhausted"))
        .collect::<Result<_, _>>()?;
    let json = serde_json::to_string(&next.snapshot).map_err(error)?;
    let tx = store.db.transaction().map_err(error)?;
    tx.execute("INSERT INTO index_exclusions VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET json=excluded.json", [json]).map_err(error)?;
    for (path, epoch) in &affected {
        tx.execute("UPDATE roots SET epoch=?,state='exclusion rules changed' WHERE path=?", params![epoch,raw(path)]).map_err(error)?;
        // Erase only private metadata for affected roots, never source files.
        crate::range_mutation::apply(&tx,crate::range_mutation::Selection::Root(raw(path)),crate::range_mutation::Change::Delete).map_err(error)?;
        tx.execute("DELETE FROM cursor_checkpoint WHERE root=?", [raw(path)]).map_err(error)?;
        tx.execute("DELETE FROM volume_cursor WHERE root=?", [raw(path)]).map_err(error)?;
    }
    tx.execute("DELETE FROM results WHERE id NOT IN(SELECT id FROM entry)", []).map_err(error)?;
    tx.execute("DELETE FROM selected WHERE id NOT IN(SELECT id FROM entry)", []).map_err(error)?;
    tx.commit().map_err(error)?;
    for (path, epoch) in affected {
        let r = roots.get_mut(&path).unwrap();
        r.scan_cancel.cancel();
        r.scan_cancel = Cancel::default();
        r.epoch = epoch;
        r.recovery = None; r.cursor = None; r.journal = None;
        r.queued = !r.build_paused && !r.awaiting_receipt;
        r.state = if r.build_paused { LoadState::Cancelled } else { LoadState::Loading };
        r.issues = 0;
    }
    store.exclusions = next;
    Ok(())
}
