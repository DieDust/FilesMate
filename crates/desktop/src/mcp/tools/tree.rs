//! Hierarchy statistics and optional examples are separate coverage dimensions.
use super::*;
use std::collections::BinaryHeap;
const FILES: usize = 15;

struct Tree<'a> {
    cancel: &'a Cancel,
    depth: usize,
    nodes: usize,
    files: bool,
    hidden: bool,
    compact: bool,
    visited: usize,
    by_depth: usize,
    by_nodes: usize,
    unreadable: usize,
    omitted: usize,
}

impl Tree<'_> {
    fn node(&mut self, dir: &Path, level: usize) -> Result<Value, String> {
        if self.cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        self.visited += 1;
        let mut out = json!({"name":dir.file_name().unwrap_or(dir.as_os_str()).to_string_lossy()});
        if !self.compact {
            out["path"] = json!(dir.to_string_lossy());
        }
        let mut subdirs = Vec::new();
        let mut files = BinaryHeap::new();
        let (mut count, mut bytes, mut errors) = (0usize, 0u64, 0usize);
        let Ok(entries) = fs::read_dir(dir) else {
            self.unreadable += 1;
            out["unreadable"] = json!(true);
            return Ok(out);
        };
        for (i, item) in entries.enumerate() {
            if i & 255 == 0 && self.cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let Ok(item) = item else {
                errors += 1;
                continue;
            };
            let Ok(meta) = item.metadata() else {
                errors += 1;
                continue;
            };
            let attrs = meta.file_attributes();
            if !self.hidden && attrs & 2 != 0 {
                continue;
            }
            if meta.is_dir() {
                if attrs & 0x400 == 0 {
                    subdirs.push(item.path());
                }
            } else {
                count += 1;
                bytes = bytes.saturating_add(meta.len());
                if self.files {
                    files.push((
                        Reverse(meta.len()),
                        item.file_name().to_string_lossy().into_owned(),
                    ));
                    if files.len() > FILES {
                        files.pop();
                    }
                }
            }
        }
        out["direct_files"] = json!(count);
        out["direct_subdirs"] = json!(subdirs.len());
        out["direct_file_bytes"] = json!(bytes);
        if !self.compact {
            out["direct_file_human"] = json!(format_size(bytes));
        }
        if errors > 0 {
            self.unreadable += errors;
            out["unreadable_entries"] = json!(errors);
        }
        if self.files {
            self.omitted += count - files.len();
            out["files_listed"] = json!(files.len());
            out["files_truncated"] = json!(count > files.len());
            if !files.is_empty() {
                out["top_files"] = Value::Array(
                    files
                        .into_sorted_vec()
                        .into_iter()
                        .map(|(Reverse(size), name)| {
                            let mut item = json!({"name":name,"size_bytes":size});
                            if !self.compact {
                                item["size_human"] = json!(format_size(size));
                            }
                            item
                        })
                        .collect(),
                );
            }
        }
        let mut children = Vec::new();
        if level < self.depth && self.visited < self.nodes {
            subdirs.sort_unstable();
            for sub in &subdirs {
                if self.visited >= self.nodes {
                    break;
                }
                children.push(self.node(sub, level + 1)?);
            }
        }
        let omitted = subdirs.len() - children.len();
        if omitted > 0 {
            if level >= self.depth {
                self.by_depth += omitted;
            } else {
                self.by_nodes += omitted;
            }
            out["unexpanded_subdirs"] = json!(omitted);
        }
        if !children.is_empty() {
            out["children"] = Value::Array(children);
        }
        Ok(out)
    }
}

pub(super) fn read(ctx: &ToolContext, a: &Value) -> Result<Value, String> {
    let root = ctx.validate_path(a["root"].as_str().ok_or("Missing root")?, false)?;
    if !root.is_dir() {
        return Err(format!(
            "Root must be an existing directory: {}",
            root.display()
        ));
    }
    let mut t = Tree {
        cancel: &ctx.cancel,
        depth: a["max_depth"].as_u64().unwrap_or(3).clamp(1, 8) as usize,
        nodes: a["max_nodes"].as_u64().unwrap_or(150).clamp(1, 500) as usize,
        files: a["include_files"] == true,
        hidden: a["include_hidden"] == true,
        compact: a["compact"] == true,
        visited: 0,
        by_depth: 0,
        by_nodes: 0,
        unreadable: 0,
        omitted: 0,
    };
    let tree = t.node(&root, 0)?;
    let reasons: Vec<_> = [
        ("max_depth", t.by_depth),
        ("max_nodes", t.by_nodes),
        ("file_samples", t.omitted),
        ("unreadable", t.unreadable),
    ]
    .into_iter()
    .filter_map(|(k, n)| (n > 0).then_some(k))
    .collect();
    Ok(
        json!({"root":root.to_string_lossy(),"max_depth":t.depth,"max_nodes":t.nodes,"nodes_visited":t.visited,
        "truncated":!reasons.is_empty(),"directories_truncated":t.by_depth+t.by_nodes!=0,
        "unexpanded_directories":t.by_depth+t.by_nodes,"unreadable_entries":t.unreadable,
        "files_included":t.files,"files_truncated":t.omitted>0,"files_omitted":t.omitted,
        "truncation_reasons":reasons,"tree":tree}),
    )
}
