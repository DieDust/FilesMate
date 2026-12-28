//! One user-scoped inventory per MCP connection. Never shared with the elevated
//! UI scanner, persisted, or consulted to authorize filesystem changes.
use super::*;
use fm_application::space_analysis::scan::{self, Audit, Tree};
use fm_application::space_analysis::file_names::{by_extension, suffix};
use std::{
    collections::{BinaryHeap, VecDeque},
    os::windows::ffi::OsStrExt,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

mod expiry;
mod pending;
pub(super) mod search;

const MAX_ITEMS: usize = 200;

fn retention(bytes: usize) -> Duration {
    const MIB: usize = 1 << 20;
    Duration::from_secs(match bytes / MIB {
        0..=31 => 120,
        32..=127 => 60,
        _ => 30,
    })
}

#[derive(Clone, Default)]
pub(crate) struct Session(Arc<Mutex<Cache>>);

#[derive(Default)]
struct Cache {
    entry: Option<Snapshot>,
    pending: Option<pending::Scan>,
    search: Option<search::Results>,
    watch: Option<Arc<expiry::Watch>>,
    serial: u64,
}

struct Snapshot {
    tree: Tree,
    audit: Audit,
    id: String,
    created: Instant,
    summaries: VecDeque<(u32, bool, Summary)>,
    candidates: VecDeque<(u32, u64, f64, Candidates)>,
}

impl Snapshot {
    // Count retained allocations, not disk usage or temporary scan buffers.
    // Only the bounded top-N summaries are visited, never all files.
    fn estimated_bytes(&self) -> usize {
        fn slots<T>(q: &VecDeque<T>) -> usize {
            q.capacity() * size_of::<T>()
        }
        let summaries = self
            .summaries
            .iter()
            .map(|(_, _, s)| {
                s.largest.heap_bytes()
                    + s.children.heap_bytes()
                    + s.empty.capacity() * size_of::<u32>()
                    + s.types.capacity() * size_of::<(String, u64, u32)>()
                    + s.types
                        .iter()
                        .map(|(name, ..)| name.capacity())
                        .sum::<usize>()
            })
            .sum::<usize>();
        let lists = self
            .candidates
            .iter()
            .map(|(_, _, _, c)| {
                c.large.heap_bytes()
                    + c.temp.heap_bytes()
                    + c.empty.heap_bytes()
                    + c.zero.heap_bytes()
            })
            .sum::<usize>();
        size_of::<Self>()
            + self.id.capacity()
            + self.tree.heap_bytes()
            + self.audit.modified_ms.capacity() * size_of::<u64>()
            + self.audit.skipped.capacity() * size_of::<(u32, (u64, u64))>()
            + self.audit.shared.capacity() * size_of::<(u64, u64)>()
            + slots(&self.summaries)
            + summaries
            + slots(&self.candidates)
            + lists
    }

    fn remaining(&self) -> Duration {
        retention(self.estimated_bytes()).saturating_sub(self.created.elapsed())
    }

    fn status(&self) -> Value {
        snapshot_status(&self.id, self.estimated_bytes(), self.created)
    }
}

fn snapshot_status(id: &str, bytes: usize, created: Instant) -> Value {
    let age = created.elapsed();
    let ttl = retention(bytes);
    let left = ttl.saturating_sub(age).as_millis() as u64;
    json!({
        "active":true,"id":id,"estimated_bytes":bytes,"estimated_human":format_size(bytes as u64),
        "age_ms":age.as_millis() as u64,"ttl_ms":ttl.as_millis() as u64,
        "expires_in_ms":left,"expires_at_unix_ms":now_ms().saturating_add(left)
    })
}

fn inactive() -> Value {
    json!({"active":false,"estimated_bytes":0,"expires_in_ms":0})
}

impl Session {
    pub(in crate::mcp) fn invalidate(&self) {
        self.0.lock().unwrap().clear();
    }

    pub(super) fn status(&self) -> Value {
        let mut cache = self.0.lock().unwrap();
        cache.prune();
        let mut value = json!({
            "space_snapshot":cache.entry.as_ref().map_or_else(inactive, Snapshot::status),
            "search_snapshot":cache.search.as_ref().map_or_else(inactive, search::Results::status)
        });
        if let Some(scan) = &cache.pending {
            value["space_scan"] = scan.status();
        }
        value
    }

    pub(super) fn release(&self, args: &Value) -> Result<Value, String> {
        if let Some(scan) = args.get("scan_id") {
            let id = scan.as_str().filter(|s| !s.is_empty()).ok_or("Invalid scan_id")?;
            if args.get("snapshot_id").is_some() || args.get("search_id").is_some() {
                return Err("Pass exactly one scan_id, snapshot_id or search_id".into());
            }
            let mut cache = self.0.lock().unwrap();
            cache.prune();
            let released = cache.pending.as_ref().is_some_and(|p| p.id == id);
            if released {
                cache.pending = None;
                cache.wake();
            }
            return Ok(json!({"released":released,"active":cache.pending.is_some()}));
        }
        let id = match (args.get("snapshot_id"), args.get("search_id")) {
            (Some(v), None) | (None, Some(v)) => v.as_str().filter(|s| !s.trim().is_empty()),
            _ => None,
        }
        .ok_or("Pass exactly one snapshot_id or search_id")?;
        let mut cache = self.0.lock().unwrap();
        cache.prune();
        let bytes = if cache.entry.as_ref().is_some_and(|s| s.id == id) {
            cache.entry.take().map(|s| s.estimated_bytes())
        } else if cache.search.as_ref().is_some_and(|s| s.id == id) {
            cache.search.take().map(|s| s.bytes)
        } else {
            None
        };
        if bytes.is_some() {
            cache.wake();
        }
        Ok(
            json!({"released":bytes.is_some(),"estimated_released_bytes":bytes.unwrap_or_default(),
            "active":if id.starts_with("s-") {cache.search.is_some()} else {cache.entry.is_some()}}),
        )
    }

    pub(super) fn query(
        &self,
        ctx: &ToolContext,
        args: &Value,
        cleanup: bool,
    ) -> Result<Value, String> {
        let key = if cleanup && args.get("path").is_none() {
            "root"
        } else {
            "path"
        };
        let path = ctx.validate_path(
            args[key]
                .as_str()
                .ok_or_else(|| format!("Missing '{key}'"))?,
            false,
        )?;
        let refresh = args["refresh"].as_bool().unwrap_or(false);
        let pin = args
            .get("snapshot_id")
            .map(|v| {
                v.as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or("Invalid snapshot_id")
            })
            .transpose()?;
        if refresh && pin.is_some() {
            return Err("Use either refresh or snapshot_id.".into());
        }
        let ticket = args.get("scan_id").map(|v| {
            v.as_str().filter(|s| !s.is_empty()).ok_or("Invalid scan_id")
        }).transpose()?;
        if ticket.is_some() && (pin.is_some() || refresh) {
            return Err("Do not combine scan_id with refresh or snapshot_id.".into());
        }
        let wait = pending::wait_time(args, ticket.is_some())?;
        let start = Instant::now();
        let mut cache = self.0.lock().unwrap();
        cache.prune();
        let hit = cache
            .entry
            .as_ref()
            .filter(|s| ticket.is_none() && !refresh && pin.is_none_or(|id| id == s.id))
            .and_then(|s| s.scope(&path));
        if hit.is_none() && pin.is_some() {
            return Err("Snapshot expired, changed or out of scope. No scan performed. Ask before running a new scan.".into());
        }
        let Some(scope) = hit else {
            if refresh {
                cache.pending = None;
            }
            if let Some(id) = ticket {
                if !cache.pending.as_ref().is_some_and(|p| p.id == id && p.path == path) {
                    return Err("Scan expired, cancelled or out of scope. No scan performed.".into());
                }
            } else if cache.pending.is_some() {
                // A second request might have different filters. Never return
                // the first caller's results as the answer to a new request.
                return Err("A space scan is pending. Use its scan_id to continue or release it first.".into());
            } else {
                self.start_scan(&mut cache, path, args, cleanup, &ctx.cancel)?;
            }
            return self.wait_for_scan(cache, &ctx.cancel, wait, key);
        };
        let snap = cache.entry.as_mut().unwrap();
        let prior_ttl = retention(snap.estimated_bytes());
        let result = snap.render(scope, args, cleanup, &ctx.cancel)?;
        let rearm = retention(snap.estimated_bytes()) != prior_ttl;
        Ok(self.publish(&mut cache, result, true, rearm, start))
    }

    fn publish(&self, cache: &mut Cache, mut result: Value, reused: bool, rearm: bool, start: Instant) -> Value {
        let snap = cache.entry.as_ref().unwrap();
        let mut status = snap.status();
        status["reused"] = json!(reused);
        status["source"] = json!(if snap.tree.physical {
            "directory_metadata"
        } else {
            "directory_walk"
        });
        status["scan_ms"] = json!(snap.tree.elapsed.as_millis() as u64);
        // A refresh or a larger retained summary may shorten the current timeout.
        // Return even under pressure, but don't promise a reusable ID when uncached.
        if rearm && !cache.arm(Arc::downgrade(&self.0)) {
            cache.entry = None;
        }
        cache.prune();
        if cache.entry.is_none() {
            status["active"] = json!(false);
            status["estimated_bytes"] = json!(0);
            status["estimated_human"] = json!(format_size(0));
            status["expires_in_ms"] = json!(0);
            status["expires_at_unix_ms"] = Value::Null;
            status["id"] = Value::Null;
        }
        result["snapshot"] = status;
        result["elapsed_ms"] = json!((start.elapsed().as_secs_f64() * 10000.0).round() / 10.0);
        result
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Snapshot {
    fn render(&mut self, scope: u32, args: &Value, cleanup: bool, cancel: &Cancel) -> Result<Value, String> {
        let mut out = if cleanup {
            self.cleanup(scope, args, cancel)?
        } else {
            self.analyze(scope, args, cancel)?
        };
        if !cleanup && args["include_cleanup"].as_bool() == Some(true) {
            out["cleanup"] = self.cleanup(scope, args, cancel)?;
        }
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        Ok(out)
    }

    fn scope(&self, path: &Path) -> Option<u32> {
        let tree = &self.tree;
        let mut dir = 0;
        for part in path.strip_prefix(&tree.root.path).ok()?.components() {
            let Component::Normal(name) = part else {
                return None;
            };
            let utf16: Vec<_> = name.encode_wide().collect();
            dir = tree
                .counts(dir)
                .children()
                .find(|&child| tree.get(child).folder() && tree.name(child) == utf16)?;
        }
        tree.checked_location(dir)?;
        Some(dir)
    }
}

// Only retain IDs for the largest displayed items. Counts and byte totals
// include all entries, including those beyond the display limit.
#[derive(Default)]
struct Ranked {
    count: u64,
    bytes: u64,
    best: BinaryHeap<(Reverse<u64>, u32)>,
}
impl Ranked {
    fn heap_bytes(&self) -> usize {
        self.best.capacity() * size_of::<(Reverse<u64>, u32)>()
    }

    fn add(&mut self, size: u64, id: u32) {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(size);
        let item = (Reverse(size), id);
        if self.best.len() < MAX_ITEMS {
            self.best.push(item)
        } else if item < *self.best.peek().unwrap() {
            *self.best.peek_mut().unwrap() = item
        }
    }
    fn top(&self, limit: usize) -> impl Iterator<Item = (u64, u32)> {
        self.best
            .clone()
            .into_sorted_vec()
            .into_iter()
            .take(limit)
            .map(|(Reverse(size), id)| (size, id))
    }
}

#[derive(Default)]
struct Summary {
    largest: Ranked,
    children: Ranked,
    types: Vec<(String, u64, u32)>,
    extra_disk: u64,
    links: u64,
    unreadable: u64,
    shared: u64,
    empty: Vec<u32>,
}

impl Summary {
    fn build(
        tree: &Tree,
        audit: &Audit,
        scope: u32,
        use_disk: bool,
        cancel: &Cancel,
    ) -> Result<Self, String> {
        let mut out = Self::default();
        let mut types = HashMap::<String, (u64, u32)>::new();
        let mut stack = vec![(scope, scope)];
        let mut seen = HashSet::new();
        let mut extra = HashMap::new();
        if scope == 0 {
            out.shared = tree.shared;
        }
        while let Some((i, ancestor)) = stack.pop() {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            if let Some(&(l, e)) = audit.skipped.get(&i) {
                out.links += l;
                out.unreadable += e;
            } else if i != scope && tree.counts(i).children().is_empty() && out.empty.len() < 50 {
                out.empty.push(i);
            }
            for id in tree.counts(i).children() {
                if id & 4095 == 0 && cancel.is_cancelled() {
                    return Err("Cancelled".into());
                }
                let n = tree.get(id);
                let branch = if i == scope { id } else { ancestor };
                if n.folder() {
                    stack.push((id, branch));
                    continue;
                }
                let mut b = n.bytes(use_disk);
                // DFS matches Tree::assign_shared. A link's original owner
                // can be outside this subtree, so count it once here.
                if scope != 0
                    && let Some(&disk) = audit.shared.get(&n.object)
                {
                    if seen.insert(n.object) {
                        let diff = disk.saturating_sub(n.disk);
                        out.extra_disk += diff;
                        if use_disk {
                            *extra.entry(branch).or_insert(0u64) += diff;
                            b = disk;
                        }
                    } else {
                        out.shared += 1;
                    }
                }
                let mut scratch = [0; 32];
                by_extension(&mut types, suffix(tree.name(id), &mut scratch), |value| {
                    value.0 = value.0.saturating_add(b);
                    value.1 += 1;
                });
                out.largest.add(b, id);
            }
        }
        for id in tree.counts(scope).children() {
            out.children.add(
                tree.get(id)
                    .bytes(use_disk)
                    .saturating_add(extra.get(&id).copied().unwrap_or(0)),
                id,
            );
        }
        out.types = types
            .into_iter()
            .map(|(e, (bytes, count))| {
                (
                    if e.is_empty() {
                        "(no ext)".into()
                    } else {
                        format!(".{e}")
                    },
                    bytes,
                    count,
                )
            })
            .collect();
        let order = |a: &(String, u64, u32), b: &(String, u64, u32)| {
            b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
        };
        if out.types.len() > 100 {
            out.types.select_nth_unstable_by(100, order);
            out.types.truncate(100);
        }
        out.types.sort_unstable_by(order);
        out.types.shrink_to_fit();
        Ok(out)
    }
}

#[derive(Default)]
struct Candidates {
    large: Ranked,
    temp: Ranked,
    empty: Ranked,
    zero: Ranked,
    links: u64,
    unreadable: u64,
    now: u64,
}
impl Candidates {
    fn age(&self, ms: u64) -> f64 {
        if ms == 0 {
            0.0
        } else {
            self.now.saturating_sub(ms) as f64 / 86_400_000.0
        }
    }
    fn build(
        tree: &Tree,
        audit: &Audit,
        scope: u32,
        min: u64,
        days: f64,
        cancel: &Cancel,
    ) -> Result<Self, String> {
        let mut out = Self {
            now: now_ms(),
            ..Default::default()
        };
        let mut dirs = vec![scope];
        while let Some(i) = dirs.pop() {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            if let Some(&(l, e)) = audit.skipped.get(&i) {
                out.links += l;
                out.unreadable += e;
            } else if i != scope && tree.counts(i).children().is_empty() {
                out.empty.add(0, i);
            }
            for id in tree.counts(i).children() {
                if id & 4095 == 0 && cancel.is_cancelled() {
                    return Err("Cancelled".into());
                }
                let n = tree.get(id);
                if n.folder() {
                    dirs.push(id);
                    continue;
                }
                let size = n.size;
                if size == 0 {
                    out.zero.add(0, id);
                }
                let name = tree.name(id);
                if name.starts_with(&[126, 36])
                    || matches!(
                        suffix(name, &mut [0; 32]).as_ref(),
                        "tmp" | "temp" | "bak" | "old" | "dmp" | "log" | "crdownload" | "part"
                    )
                {
                    out.temp.add(size, id);
                }
                if size >= min && out.age(audit.modified_ms[id as usize]) >= days {
                    out.large.add(size, id);
                }
            }
        }
        Ok(out)
    }
}

impl Snapshot {
    fn cleanup(&mut self, scope: u32, args: &Value, cancel: &Cancel) -> Result<Value, String> {
        let tree = &self.tree;
        let root = tree.path(scope);
        let min = (args["large_min_mb"].as_f64().unwrap_or(50.0) * 1048576.0) as u64;
        let days = args["stale_days"].as_f64().unwrap_or(90.0);
        let cap = args["limit_per_category"]
            .as_u64()
            .unwrap_or(30)
            .clamp(1, 200) as usize;
        let pos = if let Some(i) = self
            .candidates
            .iter()
            .position(|(dir, b, d, _)| (*dir, *b, *d) == (scope, min, days))
        {
            i
        } else {
            let values = Candidates::build(tree, &self.audit, scope, min, days, cancel)?;
            if self.candidates.len() == 4 {
                self.candidates.remove(1);
            }
            self.candidates.push_back((scope, min, days, values));
            self.candidates.len() - 1
        };
        let c = &self.candidates[pos].3;
        let list = |key: &str, items: &Ranked, sized: bool, age: bool| {
            let enabled = args[key].as_bool().unwrap_or(true);
            let paths = items
                .top(if enabled { cap } else { 0 })
                .map(|(b, id)| {
                    let p = tree.path(id).display().to_string();
                    if !sized {
                        return json!(p);
                    }
                    let mut f = json!({"path":p,"size_bytes":b,"size_human":format_size(b)});
                    if age {
                        f["age_days"] = json!(
                            (c.age(self.audit.modified_ms[id as usize]) * 10.0).round() / 10.0
                        );
                    }
                    f
                })
                .collect::<Vec<_>>();
            let mut out = json!({"total_count":if enabled{items.count}else{0},"items":paths});
            if sized {
                let total = if enabled { items.bytes } else { 0 };
                out["total_bytes"] = json!(total);
                out["total_human"] = json!(format_size(total));
            }
            out
        };
        Ok(
            json!({"root":root.display().to_string(),"skipped_links":c.links,"unreadable_entries":c.unreadable,
            "large_stale_files":list("",&c.large,true,true),
            "temp_and_backup_files":list("include_temp_files",&c.temp,true,false),
            "zero_byte_files":list("include_zero_byte",&c.zero,false,false),
            "empty_directories":list("include_empty_dirs",&c.empty,false,false)}),
        )
    }
    fn analyze(&mut self, scope: u32, args: &Value, cancel: &Cancel) -> Result<Value, String> {
        let tree = &self.tree;
        let use_disk = args["metric"].as_str() != Some("size") && tree.physical;
        let pos = if let Some(i) = self
            .summaries
            .iter()
            .position(|(dir, d, _)| (*dir, *d) == (scope, use_disk))
        {
            i
        } else {
            let summary = Summary::build(tree, &self.audit, scope, use_disk, cancel)?;
            if self.summaries.len() == 4 {
                self.summaries.remove(1);
            }
            self.summaries.push_back((scope, use_disk, summary));
            self.summaries.len() - 1
        };
        let data = &self.summaries[pos].2;
        let root_node = tree.get(scope);
        let disk = root_node.disk.saturating_add(data.extra_disk);
        let total_bytes = if use_disk { disk } else { root_node.size };
        let count = |key: &str, n: u64| args[key].as_u64().unwrap_or(n).clamp(1, 100) as usize;
        let pct_of = |b: u64| {
            if total_bytes == 0 {
                0.0
            } else {
                (b as f64 / total_bytes as f64 * 1000.0).round() / 10.0
            }
        };
        let item = |(b, id): (u64, u32)| {
            json!({"name":tree.label(id),"path":tree.path(id).display().to_string(),
            "bytes":b,"human":format_size(b),"percent":pct_of(b)})
        };
        let top_children: Vec<_> = data
            .children
            .top(count("top_folders", 15))
            .map(|(b, id)| {
                let mut entry = item((b, id));
                let n = tree.get(id);
                entry["kind"] = json!(if n.folder() { "dir" } else { "file" });
                entry["files"] = json!(tree.counts(id).files);
                entry["folders"] = json!(tree.counts(id).folders);
                entry
            })
            .collect();
        let top_files: Vec<_> = data.largest.top(count("top_files", 20)).map(item).collect();
        let top_types:Vec<_>=data.types.iter().take(count("top_types",15)).map(|(ext,b,n)|json!({
            "extension":ext,"bytes":b,"human":format_size(*b),"percent":pct_of(*b),"file_count":n
        })).collect();
        let empty_dirs: Vec<_> = data
            .empty
            .iter()
            .take(if args["include_empty_dirs"].as_bool() == Some(false) {
                0
            } else {
                50
            })
            .map(|&id| tree.path(id).display().to_string())
            .collect();
        Ok(json!({
            "root": tree.path(scope).display().to_string(),
            "metric": if use_disk { "disk" } else { "size" },
            "physical_supported": tree.physical,
            "total_bytes": total_bytes,
            "total_human": format_size(total_bytes),
            "logical_bytes": root_node.size,
            "logical_human": format_size(root_node.size),
            "disk_bytes": disk,
            "disk_human": format_size(disk),
            "files": tree.counts(scope).files,
            "folders": tree.counts(scope).folders,
            "hard_links_deduplicated": data.shared,
            "skipped_links": data.links,
            "unreadable_entries": data.unreadable,
            "volume_capacity": tree.capacity.map(|c| json!({
                "total_bytes": c.total_bytes,
                "used_bytes": c.used_bytes,
                "free_bytes": c.free_bytes,
                "total_human": format_size(c.total_bytes),
                "used_human": format_size(c.used_bytes),
                "free_human": format_size(c.free_bytes),
            })),
            "top_entries": top_children,
            "top_types": top_types,
            "largest_files": top_files,
            "empty_directories": empty_dirs,
        }))
    }
}
