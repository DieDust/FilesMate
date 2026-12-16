//! Connection-local results. Directory names and file metadata are stored once,
//! and only the requested page is serialized. Cursors never start a new scan.
use super::*;

mod documents;
#[cfg(feature = "native-search-default")]
mod indexed;

pub(in crate::mcp::tools) fn schema(refine: bool) -> Value {
    let strings = json!({"type":"array","items":{"type":"string","minLength":1},"maxItems":64});
    let mut fields = json!({
        "search_id":{"type":"string"},
        "cursor":{"type":"string","description":"Pass next_cursor without filters."},
        "group_by":{"type":"string","enum":["none","directory"]},
        "limit":{"type":"integer","minimum":1,"maximum":500,"default":100},
        "query":{"type":"string","description":"Substring or glob."},
        "keywords_any":strings,"keywords_exclude":strings,"extensions":strings,
        "kind":{"type":"string","enum":["all","files","dirs"]},
        "min_size_bytes":{"type":"integer","minimum":0},"max_size_bytes":{"type":"integer","minimum":0},
        "modified_within_days":{"type":"number","minimum":0},"older_than_days":{"type":"number","minimum":0}
    });
    let (name, description, extra) = if refine {
        (
            "refine_search",
            "Filter the original search_id without rescanning. directory selects one group.",
            json!({"directory":{"type":"string"}}),
        )
    } else {
        (
            "search_files",
            "Search root or roots. Match any keyword, then exclude. Check filesystem_complete, skipped and next_cursor. Reuse search_id to page.",
            json!({
                "root":{"type":"string"},"roots":strings,
                "use_index":{"type":"boolean","default":true,"description":"False for live traversal."},
                "include_hidden":{"type":"boolean","default":false},
                "max_depth":{"type":"integer","minimum":0,"maximum":64},
                "content_contains":{"type":"string","minLength":1,"description":"UTF-8 (2 MiB), DOCX, XLSX, PPTX, PDF text/bookmarks."},
                "ocr":{"type":"boolean","default":false,"description":"Local PDF OCR with content_contains."}
            }),
        )
    };
    fields
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let mut schema = json!({"type":"object","additionalProperties":false,"properties":fields});
    if refine {
        schema["required"] = json!(["search_id"]);
    }
    json!({"name":name,"description":description,"inputSchema":schema})
}

struct Filter {
    query: String,
    any: Vec<String>,
    exclude: Vec<String>,
    exts: HashSet<String>,
    kind: String,
    min: Option<u64>,
    max: Option<u64>,
    within: Option<f64>,
    older: Option<f64>,
    now: u64,
}

fn strings(a: &Value, key: &str) -> Result<Vec<String>, String> {
    let Some(v) = a.get(key) else {
        return Ok(vec![]);
    };
    let arr = v
        .as_array()
        .filter(|v| v.len() <= 64)
        .ok_or_else(|| format!("Invalid {key} array (maximum 64)"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid string in {key}"))
        })
        .collect()
}

impl Filter {
    fn new(a: &Value) -> Result<Self, String> {
        let words =
            |key| strings(a, key).map(|w| w.into_iter().map(|s| s.to_lowercase()).collect());
        if strings(a, "extensions")?
            .iter()
            .any(|s| s.trim_matches('.').is_empty())
        {
            return Err("Invalid extension".into());
        }
        Ok(Self {
            query: a["query"].as_str().unwrap_or("").trim().to_lowercase(),
            any: words("keywords_any")?,
            exclude: words("keywords_exclude")?,
            exts: parse_extensions(a),
            kind: a["kind"].as_str().unwrap_or("all").to_owned(),
            min: a["min_size_bytes"].as_u64(),
            max: a["max_size_bytes"].as_u64(),
            within: a["modified_within_days"].as_f64(),
            older: a["older_than_days"].as_f64(),
            now: now_ms() / 1000,
        })
    }
    fn accepts(&self, name: &str, dir: bool, size: u64, modified: Option<u64>) -> bool {
        if dir
            && (self.kind == "files"
                || !self.exts.is_empty()
                || self.min.is_some()
                || self.max.is_some())
            || !dir && self.kind == "dirs"
            || self.min.is_some_and(|m| size < m)
            || self.max.is_some_and(|m| size > m)
        {
            return false;
        }
        if self.within.is_some() || self.older.is_some() {
            let Some(age) = modified.and_then(|s| self.now.checked_sub(s)) else {
                return false;
            };
            let days = age as f64 / 86400.;
            if self.within.is_some_and(|v| days > v) || self.older.is_some_and(|v| days < v) {
                return false;
            }
        }
        if !self.exts.is_empty() && !self.exts.contains(&ext_lower(name)) {
            return false;
        }
        if self.query.is_empty() && self.any.is_empty() && self.exclude.is_empty() {
            return true;
        }
        let lower = name.to_lowercase();
        (if self.query.contains(['*', '?']) {
            wildcard_match(&self.query, &lower)
        } else {
            lower.contains(&self.query)
        }) && (self.any.is_empty() || self.any.iter().any(|k| lower.contains(k)))
            && !self.exclude.iter().any(|k| lower.contains(k))
    }
}

struct Row {
    name: Box<str>,
    size: u64,
    modified: Option<u64>,
    dir: bool,
    content: Option<Box<documents::Found>>,
}

impl Row {
    fn render(&self, parent: &Path) -> Value {
        let mut out = json!({"path":parent.join(&*self.name).to_string_lossy(),"name":self.name,
            "kind":if self.dir{"dir"}else{"file"},"size_bytes":self.size,
            "size_human":(!self.dir).then(||format_size(self.size)),"modified_unix":self.modified,
            "snippet":self.content.as_ref().map(|s|&s.snippet)});
        if let Some(h) = &self.content {
            out["match_source"] = json!(h.source);
            if let Some(page) = h.page {
                out["page"] = json!(page);
            }
        }
        out
    }
}

#[derive(Default)]
struct View {
    version: u64,
    groups: Vec<(usize, Vec<usize>)>,
    total: usize,
}

pub(super) struct Results {
    pub(super) id: String,
    pub(super) bytes: usize,
    created: Instant,
    stats: Value,
    blocks: Vec<(PathBuf, Vec<Row>)>,
    total: usize,
    docs: documents::Cache,
    view: View,
}

impl Results {
    pub(super) fn remaining(&self) -> Duration {
        retention(self.bytes).saturating_sub(self.created.elapsed())
    }
    pub(super) fn status(&self) -> Value {
        snapshot_status(&self.id, self.bytes, self.created)
    }
    fn refine(&mut self, ctx: &ToolContext, a: &Value) -> Result<(), String> {
        let filter = Filter::new(a)?;
        let folder = a["directory"]
            .as_str()
            .map(|s| ctx.validate_path(s, false).map(|p| normalize_cmp(&p)))
            .transpose()?;
        let mut view = View {
            version: self.view.version + 1,
            ..View::default()
        };
        for (i, (path, rows)) in self.blocks.iter().enumerate() {
            if folder.as_ref().is_some_and(|s| *s != normalize_cmp(path)) {
                continue;
            }
            let mut indices = Vec::new();
            for (j, row) in rows.iter().enumerate() {
                if j & 255 == 0 && ctx.cancel.is_cancelled() {
                    return Err("Cancelled".into());
                }
                if filter.accepts(&row.name, row.dir, row.size, row.modified) {
                    indices.push(j);
                }
            }
            if !indices.is_empty() {
                view.total += indices.len();
                view.groups.push((i, indices));
            }
        }
        let size = |v: &View| {
            v.groups.capacity() * size_of::<(usize, Vec<usize>)>()
                + v.groups
                    .iter()
                    .map(|(_, v)| v.capacity() * size_of::<usize>())
                    .sum::<usize>()
        };
        self.bytes = self.bytes - size(&self.view) + size(&view);
        self.view = view;
        Ok(())
    }
    fn page(&self, a: &Value, refine: bool, reused: bool) -> Result<Value, String> {
        let limit = a["limit"].as_u64().unwrap_or(100).clamp(1, 500) as usize;
        let cursor = a["cursor"].as_str();
        let version = if refine { self.view.version } else { 0 };
        let prefix = format!("{}.{version}.", self.id);
        let (group, offset) = if let Some(cursor) = cursor {
            let (mode, n) = cursor
                .strip_prefix(&prefix)
                .and_then(|v| v.split_once('.'))
                .ok_or("Stale or unrelated cursor. No scan performed.")?;
            if !matches!(mode, "directory" | "none")
                || a["group_by"].as_str().is_some_and(|s| s != mode)
            {
                return Err("Invalid cursor mode".into());
            }
            (
                mode,
                n.parse::<usize>().map_err(|_| "Invalid cursor offset")?,
            )
        } else {
            (a["group_by"].as_str().unwrap_or("none"), 0)
        };
        let grouped = group == "directory";
        let (n, total) = if refine {
            (self.view.groups.len(), self.view.total)
        } else {
            (self.blocks.len(), self.total)
        };
        let count = if grouped { n } else { total };
        if cursor.is_some() && (offset == 0 || offset >= count) {
            return Err("Cursor outside this result".into());
        }
        let mut items = Vec::new();
        let mut skip = offset;
        for i in 0..n {
            let (k, selection) = if refine {
                let (k, v) = &self.view.groups[i];
                (*k, Some(v))
            } else {
                (i, None)
            };
            let (parent, rows) = &self.blocks[k];
            let len = selection.map_or(rows.len(), Vec::len);
            let span = if grouped { 1 } else { len };
            if skip >= span {
                skip -= span;
                continue;
            }
            if grouped {
                items.push(json!({"directory":parent.to_string_lossy(),"count":len}));
            } else {
                for j in (skip..len).take(limit - items.len()) {
                    items.push(rows[selection.map_or(j, |v| v[j])].render(parent));
                }
            }
            skip = 0;
            if items.len() == limit {
                break;
            }
        }
        let end = offset + items.len();
        let next = (end < count).then(|| format!("{prefix}{group}.{end}"));
        let mut out = self.stats.clone();
        out["search_id"] = json!(self.id);
        out["snapshot"] = self.status();
        out["snapshot"]["reused"] = json!(reused);
        out["total_matched"] = json!(total);
        out["returned"] = json!(items.len());
        out["limit"] = json!(limit);
        out["next_cursor"] = json!(next);
        out["truncated"] = json!(next.is_some() || out["search_complete"] != true);
        let mut reasons = Vec::new();
        if next.is_some() {
            reasons.push("page_limit");
        }
        if out["search_complete"] != true {
            reasons.push("skipped_entries");
        }
        out["truncation_reasons"] = json!(reasons);
        out["has_more"] = json!(next.is_some());
        out["total_directories"] = json!(n);
        out[if grouped { "groups" } else { "hits" }] = Value::Array(items);
        Ok(out)
    }
}

struct Search<'a> {
    ctx: &'a ToolContext,
    filter: Filter,
    hidden: bool,
    depth: usize,
    needle: Option<&'a str>,
    ocr: bool,
    docs: documents::Cache,
    rows: BTreeMap<PathBuf, Vec<Row>>,
    scanned: usize,
    skipped: BTreeMap<&'static str, usize>,
}

impl Search<'_> {
    fn skip(&mut self, why: &'static str) {
        *self.skipped.entry(why).or_default() += 1;
    }
    fn candidate(&mut self, dir: &Path, name: &str, meta: &fs::Metadata) {
        let attrs = meta.file_attributes();
        let folder = meta.is_dir();
        let size = if folder { 0 } else { meta.len() };
        let modified = sys_time_secs(meta.modified());
        if !self.filter.accepts(name, folder, size, modified) {
            return;
        }
        let mut content = None;
        if let Some(needle) = self.needle {
            if folder || size == 0 {
                return;
            }
            if is_cloud_placeholder(attrs) {
                self.skip("cloud");
                return;
            }
            if attrs & 0x400 != 0 {
                self.skip("reparse");
                return;
            }
            let path = dir.join(name);
            let result = self.docs.find(self.ctx, &path, needle, self.ocr);
            match result {
                Ok((hit, partial)) => {
                    if let Some(reason) = partial {
                        self.skip(reason);
                    }
                    let Some(h) = hit else { return };
                    content = Some(Box::new(h));
                }
                Err(reason) => {
                    self.skip(reason);
                    return;
                }
            }
        }
        let row = Row {
            name: name.into(),
            size,
            dir: folder,
            modified,
            content,
        };
        if let Some(group) = self.rows.get_mut(dir) {
            group.push(row);
        } else {
            self.rows.insert(dir.to_owned(), vec![row]);
        }
    }

    fn walk(&mut self, root: &Path) -> Result<(), String> {
        let mut stack = vec![(root.to_owned(), 0usize)];
        while let Some((dir, level)) = stack.pop() {
            if self.ctx.cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let Ok(read) = fs::read_dir(&dir) else {
                self.skip("unreadable_directories");
                continue;
            };
            for item in read {
                self.scanned += 1;
                if self.scanned & 255 == 0 && self.ctx.cancel.is_cancelled() {
                    return Err("Cancelled".into());
                }
                let Ok(entry) = item else {
                    self.skip("unreadable_entries");
                    continue;
                };
                let Ok(meta) = entry.metadata() else {
                    self.skip("unreadable_entries");
                    continue;
                };
                let attrs = meta.file_attributes();
                if !self.hidden && attrs & 2 != 0 {
                    continue;
                }
                if meta.is_dir() && level < self.depth {
                    if attrs & 0x400 != 0 {
                        self.skip("linked_directories");
                    } else {
                        stack.push((entry.path(), level + 1));
                    }
                }
                if meta.is_dir() && (self.needle.is_some() || self.filter.kind == "files") {
                    continue;
                }
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    self.skip("invalid_names");
                    continue;
                };
                self.candidate(&dir, name, &meta);
            }
        }
        Ok(())
    }
}

fn run(
    ctx: &ToolContext,
    a: &Value,
    id: String,
    docs: documents::Cache,
) -> Result<Results, String> {
    let raw = match (a.get("root"), a.get("roots")) {
        (Some(v), None) => vec![v.as_str().ok_or("Invalid root")?.to_owned()],
        (None, Some(_)) => strings(a, "roots")?,
        _ => return Err("Pass root or roots, or reuse search_id".into()),
    };
    if raw.is_empty() {
        return Err("Empty roots".into());
    }
    let mut roots = Vec::new();
    for s in raw {
        let root = ctx.validate_path(&s, false)?;
        if !root.is_dir() {
            return Err(format!("Directory not available: {s}"));
        }
        roots.push(root);
    }
    // Prefer the outer scope when nested. With max_depth, a child is a distinct
    // requested scope, so only collapse identical roots and deduplicate rows later.
    let depth = a["max_depth"]
        .as_u64()
        .map_or(usize::MAX, |d| d.min(64) as usize);
    let mut seen = HashSet::new();
    roots.retain(|p| seen.insert(normalize_cmp(p)));
    if depth == usize::MAX {
        roots.retain(|p| {
            !p.ancestors()
                .skip(1)
                .any(|s| seen.contains(&normalize_cmp(s)))
        });
    }
    let needle = a["content_contains"]
        .as_str()
        .filter(|s| !s.trim().is_empty());
    let ocr = a["ocr"] == true;
    if (a.get("content_contains").is_some() || ocr) && needle.is_none() {
        return Err("Missing content_contains".into());
    }
    let mut search = Search {
        ctx,
        filter: Filter::new(a)?,
        hidden: a["include_hidden"] == true,
        depth,
        needle,
        ocr,
        docs,
        rows: BTreeMap::new(),
        scanned: 0,
        skipped: BTreeMap::new(),
    };
    let mut sources = Vec::new();
    let mut indexed = false;
    #[cfg(feature = "native-search-default")]
    let stores = if a["use_index"] != false {
        crate::native_search_runtime::search_stores(&ctx.settings_dir, &ctx.data_dir)
    } else {
        Vec::new()
    };
    for root in &roots {
        let start = search.scanned;
        #[cfg(feature = "native-search-default")]
        if let Some(revision) = indexed::visit(&mut search, root, &stores)? {
            indexed = true;
            sources.push(json!({"root":root,"backend":"filename_index","revision":revision,"candidates":search.scanned-start}));
            continue;
        }
        search.walk(root)?;
        sources
            .push(json!({"root":root,"backend":"directory_walk","entries":search.scanned-start}));
    }
    if ctx.cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    let mut blocks = Vec::with_capacity(search.rows.len());
    let mut bytes = 0;
    let mut total = 0;
    for (parent, mut rows) in search.rows {
        if roots.len() > 1 && depth != usize::MAX {
            rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            rows.dedup_by(|a, b| a.name == b.name);
        }
        rows.shrink_to_fit();
        bytes += parent.capacity()
            + size_of::<(PathBuf, Vec<Row>)>()
            + rows.capacity() * size_of::<Row>();
        bytes += rows
            .iter()
            .map(|r| {
                r.name.len()
                    + r.content
                        .as_ref()
                        .map_or(0, |c| size_of::<documents::Found>() + c.snippet.capacity())
            })
            .sum::<usize>();
        total += rows.len();
        blocks.push((parent, rows));
    }
    blocks.sort_by_key(|(_, v)| Reverse(v.len()));
    let complete = search.skipped.is_empty();
    let mut stats = json!({"roots":roots,"sources":sources,"scanned_entries":search.scanned,"search_complete":complete,
        "coverage":if indexed{"indexed_names_may_exclude_new_or_unindexed_paths"}else{"live_directories"},
        "filesystem_complete":complete && !indexed,"skipped":search.skipped,
        "skipped_cloud_placeholders":search.skipped.get("cloud").copied().unwrap_or_default(),
        "include_hidden":search.hidden,"max_depth":a["max_depth"]});
    if roots.len() == 1 {
        stats["root"] = json!(roots[0]);
    }
    if needle.is_some() {
        stats["documents"] = search.docs.stats(ocr);
    }
    bytes += size_of::<Results>() + stats.to_string().len() + search.docs.bytes();
    Ok(Results {
        id,
        bytes,
        created: Instant::now(),
        stats,
        blocks,
        total,
        docs: search.docs,
        view: View::default(),
    })
}

impl Session {
    pub(in crate::mcp::tools) fn search(
        &self,
        ctx: &ToolContext,
        a: &Value,
        refine: bool,
    ) -> Result<Value, String> {
        let start = Instant::now();
        let fields = a.as_object().ok_or("Expected search arguments")?;
        let spec = schema(refine);
        for (key, v) in fields {
            let field = &spec["inputSchema"]["properties"][key];
            let valid = match field["type"].as_str() {
                Some("boolean") => v.is_boolean(),
                Some("number") => v.as_f64().is_some_and(|n| n >= 0.),
                Some("integer") => v.as_u64().is_some(),
                Some("array") => v.is_array(),
                Some("string") => {
                    v.is_string() && field["enum"].as_array().is_none_or(|vs| vs.contains(v))
                }
                _ => false,
            };
            if !valid {
                return Err(format!("Invalid search argument: {key}"));
            }
        }
        let reused = a.get("search_id").is_some();
        let cursor = a.get("cursor").is_some();
        if !reused && (cursor || refine) {
            return Err("Missing search_id. No scan performed.".into());
        }
        if reused
            && (!refine || cursor)
            && fields
                .keys()
                .any(|s| !matches!(s.as_str(), "search_id" | "cursor" | "group_by" | "limit"))
        {
            return Err(
                "Use refine_search with search_id to apply filters. Omit filters when paging."
                    .into(),
            );
        }
        let mut cache = self.0.lock().unwrap();
        cache.prune();
        if !reused {
            cache.serial += 1;
            let id = format!(
                "s-{:x}-{:x}-{:x}",
                std::process::id(),
                now_ms(),
                cache.serial
            );
            let docs = cache
                .search
                .take()
                .filter(|_| a.get("content_contains").is_some())
                .map(|s| s.docs)
                .unwrap_or_default();
            // The dispatcher serializes tool calls. Let the expiry thread reclaim
            // an unrelated space inventory even during a slow document search.
            drop(cache);
            let found = run(ctx, a, id, docs)?;
            cache = self.0.lock().unwrap();
            cache.search = Some(found);
        }
        let result = cache
            .search
            .as_mut()
            .filter(|s| !reused || a["search_id"] == s.id)
            .ok_or("Search expired, released or replaced. No scan performed.")?;
        if refine && !cursor {
            result.refine(ctx, a)?;
        }
        let mut out = result.page(a, refine, reused)?;
        if (!reused || refine && !cursor) && !cache.arm(Arc::downgrade(&self.0)) {
            cache.search = None;
        }
        cache.prune();
        if cache.search.is_none() {
            out["search_id"] = Value::Null;
            out["next_cursor"] = Value::Null;
            out["snapshot"] = inactive();
            if out["has_more"] == true {
                out["has_more"] = json!(false);
                out["search_complete"] = json!(false);
                out["filesystem_complete"] = json!(false);
                out["truncation_reasons"] = json!(["snapshot_unavailable"]);
            }
        }
        out["elapsed_ms"] = json!((start.elapsed().as_secs_f64() * 10000.).round() / 10.);
        Ok(out)
    }
}
