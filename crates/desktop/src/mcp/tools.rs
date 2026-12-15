//! High-efficiency, safe, structured FilesMate MCP toolset, resources & prompts.
//!
//! Designed around real user workflows when delegating file management to AI:
//! - Workspace awareness (active folder, tabs, split panes, Space Analyzer, drives, bookmarks)
//! - Fast browsing, filtering, recursive search & content snippet inspection
//! - Hard-link-deduplicated NTFS disk space analysis (`space_map::scan`)
//! - Fast multi-stage duplicate detection & safe cleanup discovery
//! - Dry-run-capable batch move/copy & batch rename with upfront collision checks
//! - Reversible Recycle Bin deletion & restoration (never permanent `rm -rf`)
//! - Native lock-owner inspection (`host_lock_owners::native`)
//! - Live FilesMate GUI collaboration (Collection, Tags, Space Analyzer, Preview, Reveal, Split)

use super::bridge::{self, BridgeRequest};
use crate::columns::format_size;
use fm_contracts::Cancel;
use fm_recycle_bin::Provider as RecycleProvider;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
pub(crate) struct ToolContext {
    pub settings_dir: PathBuf,
    pub data_dir: PathBuf,
    pub allowed_roots: Vec<PathBuf>,
    pub read_only: bool,
}

impl ToolContext {
    pub fn validate_path(&self, raw: &str, write: bool) -> Result<PathBuf, String> {
        if write && self.read_only {
            return Err("MCP server is running in --read-only mode; write operation refused".into());
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
            return Err("Invalid empty or malformed path".into());
        }
        let path = PathBuf::from(trimmed);
        if !path.is_absolute() {
            return Err(format!("Path must be absolute: {trimmed}"));
        }
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!("Parent traversal ('..') is not allowed: {trimmed}"));
        }
        let resolved = resolve_soft(&path);
        if !self.allowed_roots.is_empty() {
            let allowed = self.allowed_roots.iter().any(|root| {
                let root_norm = normalize_cmp(&resolve_soft(root));
                let target_norm = normalize_cmp(&resolved);
                target_norm == root_norm
                    || target_norm
                        .strip_prefix(&root_norm)
                        .is_some_and(|rest| rest.starts_with('\\') || root_norm.ends_with('\\'))
            });
            if !allowed {
                return Err(format!(
                    "Path is outside configured --allowed-root boundaries: {}",
                    path.display()
                ));
            }
        }
        Ok(path)
    }

    pub fn guard_destructive(&self, path: &Path) -> Result<(), String> {
        if path.parent().is_none() || path.file_name().is_none() {
            return Err(format!(
                "Refusing destructive operation on drive/volume root: {}",
                path.display()
            ));
        }
        let lower = normalize_cmp(&resolve_soft(path));
        for protected in [
            r"c:\windows",
            r"c:\program files",
            r"c:\program files (x86)",
            r"c:\programdata",
            r"c:\users",
            r"c:\$recycle.bin",
            r"c:\system volume information",
        ] {
            if lower == protected {
                return Err(format!(
                    "Refusing destructive operation on protected system path: {}",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    fn bridge_call(&self, req: &BridgeRequest) -> Result<Option<Value>, String> {
        match bridge::send(&self.settings_dir, &self.data_dir, req) {
            Ok(Some(resp)) if resp.ok => Ok(Some(resp.data.unwrap_or(Value::Null))),
            Ok(Some(resp)) => Err(resp.error.unwrap_or_else(|| "FilesMate UI bridge error".into())),
            Ok(None) => Ok(None),
            Err(e) => Err(format!("FilesMate UI bridge failed: {e}")),
        }
    }
}

fn resolve_soft(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return strip_verbatim(canon);
    }
    let mut missing = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(canon) = fs::canonicalize(cur) {
            let mut out = strip_verbatim(canon);
            for part in missing.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        match cur.file_name() {
            Some(name) => {
                missing.push(name.to_os_string());
                match cur.parent() {
                    Some(p) => cur = p,
                    None => return strip_verbatim(path.to_path_buf()),
                }
            }
            None => return strip_verbatim(path.to_path_buf()),
        }
    }
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn normalize_cmp(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\").to_lowercase();
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// Windows cloud-only placeholder attributes (OneDrive / iCloud / Dropbox Files On-Demand).
/// Never open these files for hashing or content search, or Windows will silently hydrate/download them.
const CLOUD_PLACEHOLDER_MASK: u32 = 0x0000_1000 | 0x0004_0000 | 0x0010_0000 | 0x0040_0000;

fn is_cloud_placeholder(attrs: u32) -> bool {
    attrs & CLOUD_PLACEHOLDER_MASK != 0
}

fn is_known_binary_ext(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "heic" | "avif"
            | "psd" | "ai" | "raw" | "cr2" | "nef" | "dng" | "arw"
            | "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "m4v" | "ts" | "mts"
            | "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus"
            | "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "cab" | "iso" | "img"
            | "exe" | "dll" | "sys" | "msi" | "msix" | "appx" | "pdb" | "lib" | "obj" | "o" | "so" | "dylib" | "wasm" | "class" | "jar" | "pyc"
            | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "ttf" | "otf" | "woff" | "woff2" | "eot"
            | "db" | "sqlite" | "sqlite3" | "mdb" | "pak" | "bin" | "dat" | "dmp" | "vhdx" | "vmdk"
    )
}

fn organize_category(ext: &str) -> &'static str {
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" | "tif" | "tiff" | "heic" | "avif" | "raw" | "dng" | "cr2" | "nef" | "arw" => "Images",
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "webm" | "m4v" | "mts" | "m2ts" => "Videos",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "wma" | "opus" => "Audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "csv" | "odt" | "ods" | "odp" | "epub" => "Documents",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => "Archives",
        "exe" | "msi" | "msix" | "appx" | "bat" | "cmd" | "ps1" => "Installers",
        "rs" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "cpp" | "h" | "hpp" | "cs" | "java" | "go" | "rb" | "php" | "swift" | "kt" | "html" | "css" | "scss" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "sh" => "Code",
        "psd" | "ai" | "fig" | "sketch" | "xd" | "blend" | "fbx" | "obj" | "stl" => "Design",
        _ => "Other",
    }
}

fn unix_year_month(secs: u64) -> String {
    // Civil date conversion (Howard Hinnant's algorithm) without extra dependencies.
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}")
}

pub(crate) fn list_tools() -> Value {
    json!([
        {
            "name": "workspace_status",
            "description": "Inspect the live FilesMate workspace (active folder, open tabs, split panes, active Disk Space Analyzer, Collection count, Bookmarks/Pinned folders) plus local drive capacities. Call this first when the user refers to 'current folder', 'open tabs', or 'my drives'.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "list_directory",
            "description": "Fast structured listing of a directory with sorting, extension/glob/size filtering, and pagination. Much faster and cleaner than shelling out to dir/ls.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute directory path." },
                    "sort_by": { "type": "string", "enum": ["name", "size", "modified", "extension"], "default": "name" },
                    "order": { "type": "string", "enum": ["asc", "desc"], "default": "asc" },
                    "kind": { "type": "string", "enum": ["all", "files", "dirs"], "default": "all" },
                    "extensions": { "type": "array", "items": { "type": "string" }, "description": "Filter by extensions, e.g. ['mp4', 'mkv'] or ['.pdf']." },
                    "glob": { "type": "string", "description": "Case-insensitive wildcard pattern (* and ?)." },
                    "min_size_bytes": { "type": "integer", "minimum": 0 },
                    "max_size_bytes": { "type": "integer", "minimum": 0 },
                    "include_hidden": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 200 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "required": ["path"]
            }
        },
        {
            "name": "directory_tree",
            "description": "Compact multi-level directory tree overview in a single low-token call (with direct file counts and sizes per folder, skipping reparse loops). Prefer this over calling list_directory repeatedly to explore a folder hierarchy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string", "description": "Absolute root directory path." },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 8, "default": 3 },
                    "max_nodes": { "type": "integer", "minimum": 10, "maximum": 500, "default": 150 },
                    "include_files": { "type": "boolean", "default": false, "description": "If true, also include top files inside each visited directory." },
                    "include_hidden": { "type": "boolean", "default": false }
                },
                "required": ["root"]
            }
        },
        {
            "name": "search_files",
            "description": "Fast recursive file search with name/glob, extension, size, age, depth, and optional UTF-8 text content matching. Returns bounded structured hits with sizes and timestamps.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string", "description": "Absolute directory to search under." },
                    "query": { "type": "string", "description": "Case-insensitive filename substring or glob (* / ?)." },
                    "extensions": { "type": "array", "items": { "type": "string" } },
                    "kind": { "type": "string", "enum": ["all", "files", "dirs"], "default": "all" },
                    "min_size_bytes": { "type": "integer", "minimum": 0 },
                    "max_size_bytes": { "type": "integer", "minimum": 0 },
                    "modified_within_days": { "type": "number", "minimum": 0 },
                    "older_than_days": { "type": "number", "minimum": 0 },
                    "max_depth": { "type": "integer", "minimum": 0, "maximum": 64 },
                    "content_contains": { "type": "string", "description": "Optional case-insensitive substring match inside text files <= 2 MB." },
                    "include_hidden": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 100 }
                },
                "required": ["root"]
            }
        },
        {
            "name": "get_file_info",
            "description": "Get detailed metadata for a file or folder: logical & physical size, timestamps, attributes, FilesMate tags, optional SHA-256 hash, and optional text preview snippet.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "include_sha256": { "type": "boolean", "default": false },
                    "preview_text_bytes": { "type": "integer", "minimum": 0, "maximum": 32768, "default": 0 }
                },
                "required": ["path"]
            }
        },
        {
            "name": "analyze_space",
            "description": "Run FilesMate's native hard-link-deduplicated disk space analyzer on a drive or folder. Returns total physical & logical bytes, drive capacity, top folders, top file types, largest files, and empty directories in one fast call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute folder or drive root path." },
                    "metric": { "type": "string", "enum": ["disk", "size"], "default": "disk", "description": "'disk' = NTFS physical allocated size (hard-link deduplicated); 'size' = logical file size." },
                    "top_folders": { "type": "integer", "minimum": 1, "maximum": 100, "default": 15 },
                    "top_types": { "type": "integer", "minimum": 1, "maximum": 100, "default": 15 },
                    "top_files": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
                    "include_empty_dirs": { "type": "boolean", "default": true }
                },
                "required": ["path"]
            }
        },
        {
            "name": "find_duplicates",
            "description": "Fast multi-stage duplicate file detector (exact size -> lazy NTFS hard-link dedup -> 64KB head+tail fingerprint -> full SHA-256). Skips cloud-only OneDrive placeholders so nothing is accidentally downloaded. Returns duplicate groups sorted by reclaimable bytes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "roots": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                    "min_size_bytes": { "type": "integer", "minimum": 1, "default": 1024 },
                    "extensions": { "type": "array", "items": { "type": "string" } },
                    "skip_dirs": { "type": "array", "items": { "type": "string" }, "description": "Directory names to skip (defaults to ['.git', 'node_modules', '$RECYCLE.BIN', 'System Volume Information']). Pass [] to scan all." },
                    "include_hidden": { "type": "boolean", "default": false },
                    "max_groups": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
                },
                "required": ["roots"]
            }
        },
        {
            "name": "find_cleanup_candidates",
            "description": "Read-only audit of common cleanup opportunities under a folder: large stale files, temporary/backup files (.tmp/.bak/.old/.log), zero-byte files, and empty directories.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root": { "type": "string" },
                    "large_min_mb": { "type": "number", "minimum": 0.1, "default": 50 },
                    "stale_days": { "type": "number", "minimum": 0, "default": 90 },
                    "include_empty_dirs": { "type": "boolean", "default": true },
                    "include_zero_byte": { "type": "boolean", "default": true },
                    "include_temp_files": { "type": "boolean", "default": true },
                    "limit_per_category": { "type": "integer", "minimum": 1, "maximum": 200, "default": 30 }
                },
                "required": ["root"]
            }
        },
        {
            "name": "create_directory",
            "description": "Create one or more directories cleanly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                    "parents": { "type": "boolean", "default": true }
                },
                "required": ["paths"]
            }
        },
        {
            "name": "batch_transfer",
            "description": "Safely move or copy multiple files/folders in one call with conflict handling (skip / rename / overwrite) and optional dry_run preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["move", "copy"] },
                    "operations": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 500,
                        "items": {
                            "type": "object",
                            "properties": {
                                "source": { "type": "string" },
                                "destination": { "type": "string", "description": "Full target path (file or directory destination)." }
                            },
                            "required": ["source", "destination"]
                        }
                    },
                    "conflict": { "type": "string", "enum": ["skip", "rename", "overwrite"], "default": "skip" },
                    "create_parents": { "type": "boolean", "default": true },
                    "dry_run": { "type": "boolean", "default": false }
                },
                "required": ["mode", "operations"]
            }
        },
        {
            "name": "batch_organize",
            "description": "One-call smart folder organizer for messy folders (e.g. Downloads / Desktop). Groups top-level files into clean subfolders by file 'category' (Images/Videos/Audio/Documents/Archives/Installers/Code/Design/Other), 'extension', or 'year_month'. Defaults to dry_run: true so you always preview before moving!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Absolute path of the folder to organize." },
                    "by": { "type": "string", "enum": ["category", "extension", "year_month"], "default": "category" },
                    "conflict": { "type": "string", "enum": ["rename", "skip"], "default": "rename" },
                    "include_hidden": { "type": "boolean", "default": false },
                    "dry_run": { "type": "boolean", "default": true, "description": "Defaults to true for safety; set to false to execute the organization plan." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "batch_rename",
            "description": "Batch rename files/folders using explicit mappings OR find/replace + prefix/suffix/numbering rules, with upfront collision checks and dry_run preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mappings": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "new_name": { "type": "string", "description": "New filename (name only, no directory separators)." }
                            },
                            "required": ["path", "new_name"]
                        }
                    },
                    "directory": { "type": "string", "description": "Alternative rule mode: target directory." },
                    "extensions": { "type": "array", "items": { "type": "string" } },
                    "find": { "type": "string" },
                    "replace": { "type": "string" },
                    "prefix": { "type": "string" },
                    "suffix": { "type": "string", "description": "Inserted before the file extension." },
                    "numbering_start": { "type": "integer" },
                    "numbering_pad": { "type": "integer", "minimum": 1, "maximum": 8, "default": 3 },
                    "dry_run": { "type": "boolean", "default": false }
                }
            }
        },
        {
            "name": "recycle_files",
            "description": "Safely move files or folders to the Windows Recycle Bin (reversible! NEVER permanently deletes). Supports dry_run preview and refuses drive roots or protected system folders.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 256 },
                    "dry_run": { "type": "boolean", "default": false }
                },
                "required": ["paths"]
            }
        },
        {
            "name": "recycle_bin_manage",
            "description": "List items currently in the Windows Recycle Bin or restore items back to their original location.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "restore"] },
                    "query": { "type": "string", "description": "Optional filename/path substring filter for 'list'." },
                    "original_paths": { "type": "array", "items": { "type": "string" }, "description": "Original paths to restore (for 'restore')." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 100 }
                },
                "required": ["action"]
            }
        },
        {
            "name": "check_file_locks",
            "description": "Find which Windows processes (PID & executable path) currently hold an open handle/lock on given files or folders.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 64 }
                },
                "required": ["paths"]
            }
        },
        {
            "name": "collection_manage",
            "description": "Interact with FilesMate's Collection (收纳箱): list staged files, add AI-curated files so the user can visually review/preview/drag them in FilesMate, remove items, or clear.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove", "clear"] },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "open_drawer": { "type": "boolean", "default": true, "description": "When adding files while FilesMate GUI is open, reveal the Collection drawer." }
                },
                "required": ["action"]
            }
        },
        {
            "name": "tags_manage",
            "description": "Manage FilesMate's native file Tags database: list all tags, create a new tag, assign/remove tags on files, query tags of a file, or find all files carrying a tag.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "create", "assign", "remove", "search", "file_tags"] },
                    "tag_name": { "type": "string" },
                    "tag_id": { "type": "integer" },
                    "cursor": { "type": "string", "description": "For search, pass next_cursor from the previous page of the same tag. Continue while has_more is true." },
                    "color_hex": { "type": "string", "description": "Hex RGB color for 'create', e.g. '#3b82f6'." },
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 256, "default": 100 }
                },
                "required": ["action"]
            }
        },
        {
            "name": "ui_action",
            "description": "Collaborate visually with the running FilesMate desktop window: open a folder (tab or split pane), reveal & highlight a file, open Disk Space Analyzer on a path, pop up Quick Preview on a file, or list the user's Pinned folders & Bookmarks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["open_folder", "open_split", "reveal_file", "analyze_space", "preview_file", "bookmarks_list"] },
                    "path": { "type": "string", "description": "Target file or folder path (required except for 'bookmarks_list')." }
                },
                "required": ["action"]
            }
        }
    ])
}

pub(crate) fn list_resources() -> Value {
    json!([
        {
            "uri": "filesmate://workspace",
            "name": "FilesMate Live Workspace",
            "description": "Current active folder, tabs, split panes, Space Analyzer status, and drives.",
            "mimeType": "application/json"
        },
        {
            "uri": "filesmate://drives",
            "name": "Local Drives & Capacity",
            "description": "Available Windows drives with used, free, and total capacity.",
            "mimeType": "application/json"
        },
        {
            "uri": "filesmate://bookmarks",
            "name": "FilesMate Pinned Folders & Bookmarks",
            "description": "User's sidebar pinned locations and bookmark bar entries.",
            "mimeType": "application/json"
        },
        {
            "uri": "filesmate://collection",
            "name": "FilesMate Collection (收纳箱)",
            "description": "Currently staged items in FilesMate's Collection drawer.",
            "mimeType": "application/json"
        },
        {
            "uri": "filesmate://tags",
            "name": "FilesMate Tags Catalog",
            "description": "All defined file tags and tag categories in FilesMate.",
            "mimeType": "application/json"
        }
    ])
}

pub(crate) fn read_resource(ctx: &ToolContext, uri: &str) -> Result<Value, String> {
    let payload = match uri {
        "filesmate://workspace" => call_tool(ctx, "workspace_status", &json!({}))?,
        "filesmate://drives" => json!({ "drives": read_drives() }),
        "filesmate://bookmarks" => call_tool(ctx, "ui_action", &json!({ "action": "bookmarks_list" }))?,
        "filesmate://collection" => call_tool(ctx, "collection_manage", &json!({ "action": "list" }))?,
        "filesmate://tags" => call_tool(ctx, "tags_manage", &json!({ "action": "list" }))?,
        _ => return Err(format!("Unknown resource URI: {uri}")),
    };
    Ok(json!({
        "contents": [{
            "uri": uri,
            "mimeType": "application/json",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_default()
        }]
    }))
}

pub(crate) fn list_prompts() -> Value {
    json!([
        {
            "name": "clean_disk_space",
            "description": "Analyze disk usage, detect safe cleanup candidates and duplicates, stage them into FilesMate Collection for visual review, and open Disk Space Analyzer.",
            "arguments": [
                { "name": "path", "description": "Folder or drive to analyze (defaults to active FilesMate folder).", "required": false }
            ]
        },
        {
            "name": "organize_folder",
            "description": "Inspect a messy folder (like Downloads or Desktop), propose a clean organization plan using dry_run first, then apply safely.",
            "arguments": [
                { "name": "path", "description": "Folder to organize (defaults to active FilesMate folder).", "required": false }
            ]
        },
        {
            "name": "deduplicate_folder",
            "description": "Find exact duplicate files by SHA-256, summarize wasted space, and stage duplicate copies into FilesMate Collection or Recycle Bin.",
            "arguments": [
                { "name": "path", "description": "Folder to deduplicate.", "required": true }
            ]
        },
        {
            "name": "classify_and_tag",
            "description": "Classify files in a folder and apply FilesMate native tags so the user can filter them instantly.",
            "arguments": [
                { "name": "path", "description": "Folder to classify and tag.", "required": true }
            ]
        }
    ])
}

pub(crate) fn get_prompt(name: &str, args: &Value) -> Result<Value, String> {
    let target = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("the user's active FilesMate folder (check workspace_status first)");
    let (description, prompt_text) = match name {
        "clean_disk_space" => (
            "Guided safe disk space cleanup with FilesMate",
            format!(
                "Analyze disk space for {target}:\n1. Call `analyze_space` and `find_cleanup_candidates`.\n2. If large folders may contain duplicates, call `find_duplicates`.\n3. Present top space consumers and safe reclaimable items clearly.\n4. Call `ui_action` (`analyze_space`) so the user can inspect visually, and stage recommended cleanup files into `collection_manage` (`add`) before calling `recycle_files` only after user confirmation."
            ),
        ),
        "organize_folder" => (
            "Safe folder organization with dry-run preview",
            format!(
                "Organize {target}:\n1. Call `directory_tree` (or `list_directory`) to understand the folder structure.\n2. Preview an automatic grouping plan with `batch_organize` (`by: 'category'`, `dry_run: true`) or custom moves with `batch_transfer` (`dry_run: true`).\n3. Present the categorized plan clearly to the user.\n4. After confirmation, execute with `dry_run: false` and open the organized folder with `ui_action` (`open_folder`)."
            ),
        ),
        "deduplicate_folder" => (
            "Exact SHA-256 duplicate cleanup",
            format!(
                "Find duplicates in {target}:\n1. Call `find_duplicates`.\n2. Summarize duplicate groups and total reclaimable space.\n3. Stage redundant copies into `collection_manage` (`add`) so the user can review them in FilesMate before safely recycling with `recycle_files`."
            ),
        ),
        "classify_and_tag" => (
            "Auto-classify and tag files in FilesMate",
            format!(
                "Classify files in {target}:\n1. Call `list_directory` and `tags_manage` (`list`).\n2. Reuse existing FilesMate tags or create concise tags via `tags_manage` (`create`).\n3. Assign tags with `tags_manage` (`assign`) and summarize the tagged groups."
            ),
        ),
        _ => return Err(format!("Unknown prompt: {name}")),
    };
    Ok(json!({
        "description": description,
        "messages": [{
            "role": "user",
            "content": { "type": "text", "text": prompt_text }
        }]
    }))
}

pub(crate) fn call_tool(ctx: &ToolContext, name: &str, args: &Value) -> Result<Value, String> {
    if ctx.read_only && !super::readonly::permits(name, args) {
        return Err("FilesMate is read-only. Changes are blocked. Use dry_run=true for supported previews.".into());
    }
    match name {
        "workspace_status" => tool_workspace_status(ctx),
        "list_directory" => tool_list_directory(ctx, args),
        "directory_tree" => tool_directory_tree(ctx, args),
        "search_files" => tool_search_files(ctx, args),
        "get_file_info" => tool_get_file_info(ctx, args),
        "analyze_space" => tool_analyze_space(ctx, args),
        "find_duplicates" => tool_find_duplicates(ctx, args),
        "find_cleanup_candidates" => tool_find_cleanup_candidates(ctx, args),
        "create_directory" => tool_create_directory(ctx, args),
        "batch_transfer" => tool_batch_transfer(ctx, args),
        "batch_organize" => tool_batch_organize(ctx, args),
        "batch_rename" => tool_batch_rename(ctx, args),
        "recycle_files" => tool_recycle_files(ctx, args),
        "recycle_bin_manage" => tool_recycle_bin_manage(ctx, args),
        "check_file_locks" => tool_check_file_locks(ctx, args),
        "collection_manage" => tool_collection_manage(ctx, args),
        "tags_manage" => tool_tags_manage(ctx, args),
        "ui_action" => tool_ui_action(ctx, args),
        _ => Err(format!("Unknown tool: {name}")),
    }
}

// ---------- Tool Implementations ----------

fn read_drives() -> Vec<Value> {
    let mut drives = Vec::new();
    for letter in b'A'..=b'Z' {
        let root = format!("{}:\\", letter as char);
        let p = Path::new(&root);
        if p.exists() {
            let cap = fm_platform_windows::shell_commands::features::home::capacity::read(p).ok();
            drives.push(json!({
                "path": root,
                "total_bytes": cap.map(|c| c.total_bytes),
                "used_bytes": cap.map(|c| c.used_bytes),
                "free_bytes": cap.map(|c| c.free_bytes),
                "total_human": cap.map(|c| format_size(c.total_bytes)),
                "free_human": cap.map(|c| format_size(c.free_bytes)),
            }));
        }
    }
    drives
}

fn read_settings_snapshot(ctx: &ToolContext) -> Option<fm_settings::Preferences> {
    let path = ctx.settings_dir.join("settings.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<fm_settings::Preferences>(&raw).ok()
}

fn pin_json(pin: &fm_settings::Pin) -> Value {
    json!({
        "label": pin.label,
        "path": pin.location().map(|f| f.path.display().to_string()),
        "url": pin.website(),
    })
}

fn tool_workspace_status(ctx: &ToolContext) -> Result<Value, String> {
    let drives = read_drives();
    match ctx.bridge_call(&BridgeRequest::WorkspaceStatus) {
        Ok(Some(mut live)) => {
            if let Some(obj) = live.as_object_mut() {
                obj.insert("gui_connected".into(), json!(true));
                obj.insert("drives".into(), json!(drives));
                obj.insert("read_only".into(), json!(ctx.read_only));
                if !ctx.allowed_roots.is_empty() {
                    obj.insert(
                        "allowed_roots".into(),
                        json!(ctx.allowed_roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()),
                    );
                }
            }
            Ok(live)
        }
        Ok(None) => {
            let prefs = read_settings_snapshot(ctx);
            let bookmarks: Vec<Value> = prefs
                .as_ref()
                .map(|p| {
                    p.navigation
                        .pins
                        .iter()
                        .chain(p.navigation.bookmarks.as_deref().unwrap_or(&[]).iter())
                        .map(pin_json)
                        .collect()
                })
                .unwrap_or_default();
            let collection_count = prefs.as_ref().map_or(0, |p| p.collection.items.len());
            Ok(json!({
                "gui_connected": false,
                "note": "FilesMate GUI is not currently running for this profile; all headless filesystem, disk analysis, search, tag, and recycle tools remain fully available.",
                "read_only": ctx.read_only,
                "collection_count": collection_count,
                "bookmarks": bookmarks,
                "drives": drives,
            }))
        }
        Err(err) => Ok(json!({
            "gui_connected": false,
            "bridge_note": err,
            "read_only": ctx.read_only,
            "drives": drives,
        })),
    }
}

fn parse_extensions(args: &Value) -> HashSet<String> {
    args.get("extensions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().trim_start_matches('.').to_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn ext_lower(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default()
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn name_matches_query(query: &str, name: &str) -> bool {
    if query.contains('*') || query.contains('?') {
        wildcard_match(query, name)
    } else {
        name.to_lowercase().contains(&query.to_lowercase())
    }
}

fn sys_time_secs(t: Result<SystemTime, std::io::Error>) -> Option<u64> {
    t.ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

fn tool_list_directory(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("path").and_then(Value::as_str).ok_or("Missing 'path'")?;
    let dir = ctx.validate_path(raw, false)?;
    let sort_by = args.get("sort_by").and_then(Value::as_str).unwrap_or("name");
    let desc = args.get("order").and_then(Value::as_str) == Some("desc");
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or("all");
    let exts = parse_extensions(args);
    let glob = args.get("glob").and_then(Value::as_str);
    let min_sz = args.get("min_size_bytes").and_then(Value::as_u64);
    let max_sz = args.get("max_size_bytes").and_then(Value::as_u64);
    let include_hidden = args.get("include_hidden").and_then(Value::as_bool).unwrap_or(false);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(200).clamp(1, 1000) as usize;
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

    struct Row {
        name: String,
        path: String,
        is_dir: bool,
        is_link: bool,
        cloud_only: bool,
        size: u64,
        modified: u64,
        ext: String,
        hidden: bool,
    }

    let read = fs::read_dir(&dir).map_err(|e| format!("Cannot read directory {}: {e}", dir.display()))?;
    let mut rows = Vec::new();
    let mut skipped = 0usize;
    let mut total_file_bytes = 0u64;
    let mut dir_count = 0usize;
    let mut file_count = 0usize;

    for entry in read {
        let Ok(entry) = entry else {
            skipped += 1;
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            skipped += 1;
            continue;
        };
        let attrs = meta.file_attributes();
        let hidden = attrs & 0x2 != 0;
        if hidden && !include_hidden {
            continue;
        }
        let is_dir = meta.is_dir();
        let is_link = attrs & 0x400 != 0;
        let cloud_only = !is_dir && is_cloud_placeholder(attrs);
        if kind == "files" && is_dir {
            continue;
        }
        if kind == "dirs" && !is_dir {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(pat) = glob
            && !wildcard_match(pat, &name)
        {
            continue;
        }
        let ext = if is_dir { String::new() } else { ext_lower(&name) };
        if !exts.is_empty() && (is_dir || !exts.contains(&ext)) {
            continue;
        }
        let size = if is_dir { 0 } else { meta.len() };
        if let Some(m) = min_sz
            && (is_dir || size < m)
        {
            continue;
        }
        if let Some(m) = max_sz
            && (is_dir || size > m)
        {
            continue;
        }
        if is_dir {
            dir_count += 1;
        } else {
            file_count += 1;
            total_file_bytes = total_file_bytes.saturating_add(size);
        }
        rows.push(Row {
            name,
            path: entry.path().display().to_string(),
            is_dir,
            is_link,
            cloud_only,
            size,
            modified: sys_time_secs(meta.modified()).unwrap_or(0),
            ext,
            hidden,
        });
    }

    rows.sort_by(|a, b| {
        let ord = match sort_by {
            "size" => a.size.cmp(&b.size).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            "modified" => a.modified.cmp(&b.modified).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            "extension" => a.ext.cmp(&b.ext).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            _ => b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
        };
        if desc { ord.reverse() } else { ord }
    });

    let total_matched = rows.len();
    let page: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|r| {
            json!({
                "name": r.name,
                "path": r.path,
                "kind": if r.is_dir { "dir" } else { "file" },
                "size_bytes": r.size,
                "size_human": if r.is_dir { None } else { Some(format_size(r.size)) },
                "extension": if r.ext.is_empty() { None } else { Some(r.ext) },
                "modified_unix": r.modified,
                "hidden": r.hidden,
                "reparse_point": r.is_link,
                "cloud_only": r.cloud_only,
            })
        })
        .collect();

    Ok(json!({
        "directory": dir.display().to_string(),
        "total_matched": total_matched,
        "directories": dir_count,
        "files": file_count,
        "total_file_bytes": total_file_bytes,
        "total_file_human": format_size(total_file_bytes),
        "unreadable_skipped": skipped,
        "offset": offset,
        "returned": page.len(),
        "truncated": offset + page.len() < total_matched,
        "items": page,
    }))
}

fn tool_directory_tree(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("root").and_then(Value::as_str).ok_or("Missing 'root'")?;
    let root = ctx.validate_path(raw, false)?;
    if !root.is_dir() {
        return Err(format!("Root must be an existing directory: {}", root.display()));
    }
    let max_depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(3).clamp(1, 8) as usize;
    let max_nodes = args.get("max_nodes").and_then(Value::as_u64).unwrap_or(150).clamp(10, 500) as usize;
    let include_files = args.get("include_files").and_then(Value::as_bool).unwrap_or(false);
    let include_hidden = args.get("include_hidden").and_then(Value::as_bool).unwrap_or(false);

    fn build_node(
        dir: &Path,
        depth: usize,
        max_depth: usize,
        include_files: bool,
        include_hidden: bool,
        nodes_used: &mut usize,
        max_nodes: usize,
        truncated: &mut bool,
    ) -> Value {
        *nodes_used += 1;
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.display().to_string());
        let mut subdirs: Vec<PathBuf> = Vec::new();
        let mut files: Vec<(String, u64)> = Vec::new();
        let mut direct_file_count = 0usize;
        let mut direct_file_bytes = 0u64;
        let mut unreadable = 0usize;

        match fs::read_dir(dir) {
            Ok(read) => {
                for entry in read {
                    let Ok(entry) = entry else {
                        unreadable += 1;
                        continue;
                    };
                    let Ok(meta) = entry.metadata() else {
                        unreadable += 1;
                        continue;
                    };
                    let attrs = meta.file_attributes();
                    if !include_hidden && attrs & 0x2 != 0 {
                        continue;
                    }
                    if meta.is_dir() {
                        if attrs & 0x400 == 0 {
                            subdirs.push(entry.path());
                        }
                    } else {
                        let sz = meta.len();
                        direct_file_count += 1;
                        direct_file_bytes = direct_file_bytes.saturating_add(sz);
                        if include_files {
                            files.push((entry.file_name().to_string_lossy().into_owned(), sz));
                        }
                    }
                }
            }
            Err(_) => {
                return json!({
                    "name": name,
                    "path": dir.display().to_string(),
                    "unreadable": true,
                });
            }
        }

        subdirs.sort();
        let total_subdirs = subdirs.len();
        let mut children = Vec::new();
        if depth < max_depth {
            for sub in subdirs {
                if *nodes_used >= max_nodes {
                    *truncated = true;
                    break;
                }
                children.push(build_node(
                    &sub,
                    depth + 1,
                    max_depth,
                    include_files,
                    include_hidden,
                    nodes_used,
                    max_nodes,
                    truncated,
                ));
            }
        } else if total_subdirs > 0 {
            *truncated = true;
        }

        let mut node = json!({
            "name": name,
            "path": dir.display().to_string(),
            "direct_files": direct_file_count,
            "direct_subdirs": total_subdirs,
            "direct_file_bytes": direct_file_bytes,
            "direct_file_human": format_size(direct_file_bytes),
        });
        if unreadable > 0 {
            node["unreadable_entries"] = json!(unreadable);
        }
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        if include_files && !files.is_empty() {
            files.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let cap = 15usize;
            let file_items: Vec<Value> = files
                .into_iter()
                .take(cap)
                .map(|(n, s)| json!({ "name": n, "size_bytes": s, "size_human": format_size(s) }))
                .collect();
            node["top_files"] = json!(file_items);
        }
        node
    }

    let mut nodes_used = 0usize;
    let mut truncated = false;
    let tree = build_node(
        &root,
        0,
        max_depth,
        include_files,
        include_hidden,
        &mut nodes_used,
        max_nodes,
        &mut truncated,
    );

    Ok(json!({
        "root": root.display().to_string(),
        "max_depth": max_depth,
        "nodes_visited": nodes_used,
        "truncated": truncated,
        "tree": tree,
    }))
}

fn tool_search_files(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("root").and_then(Value::as_str).ok_or("Missing 'root'")?;
    let root = ctx.validate_path(raw, false)?;
    let query = args.get("query").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let exts = parse_extensions(args);
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or("all");
    let min_sz = args.get("min_size_bytes").and_then(Value::as_u64);
    let max_sz = args.get("max_size_bytes").and_then(Value::as_u64);
    let within_days = args.get("modified_within_days").and_then(Value::as_f64);
    let older_days = args.get("older_than_days").and_then(Value::as_f64);
    let max_depth = args.get("max_depth").and_then(Value::as_u64).map(|v| v as usize);
    let content_needle = args
        .get("content_contains")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase());
    let include_hidden = args.get("include_hidden").and_then(Value::as_bool).unwrap_or(false);
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 500) as usize;

    let now = SystemTime::now();
    let mut stack = vec![(root.clone(), 0usize)];
    let mut hits = Vec::new();
    let mut scanned_entries = 0usize;
    let mut skipped_cloud = 0usize;
    let mut truncated = false;
    // Reusable bounded read buffer so content search doesn't allocate per file.
    let mut content_buf: Vec<u8> = Vec::new();
    const MAX_SCAN_ENTRIES: usize = 200_000;
    const MAX_CONTENT_SCAN_BYTES: u64 = 512 * 1024;

    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            scanned_entries += 1;
            if scanned_entries > MAX_SCAN_ENTRIES {
                truncated = true;
                break;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            let hidden = attrs & 0x2 != 0;
            if hidden && !include_hidden {
                continue;
            }
            let is_link = attrs & 0x400 != 0;
            let is_dir = meta.is_dir();
            let path = entry.path();
            if is_dir && !is_link && max_depth.is_none_or(|m| depth < m) {
                stack.push((path.clone(), depth + 1));
            }
            if kind == "files" && is_dir {
                continue;
            }
            if kind == "dirs" && !is_dir {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(q) = query
                && !name_matches_query(q, &name)
            {
                continue;
            }
            let ext = if is_dir { String::new() } else { ext_lower(&name) };
            if !exts.is_empty() && (is_dir || !exts.contains(&ext)) {
                continue;
            }
            let size = if is_dir { 0 } else { meta.len() };
            if let Some(m) = min_sz
                && (is_dir || size < m)
            {
                continue;
            }
            if let Some(m) = max_sz
                && (is_dir || size > m)
            {
                continue;
            }
            let age_days = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .map(|d| d.as_secs_f64() / 86400.0);
            if let Some(w) = within_days
                && age_days.is_none_or(|a| a > w)
            {
                continue;
            }
            if let Some(o) = older_days
                && age_days.is_none_or(|a| a < o)
            {
                continue;
            }
            let mut snippet = None;
            if let Some(ref needle) = content_needle {
                if is_dir || size == 0 || size > 2 * 1024 * 1024 || is_known_binary_ext(&ext) {
                    continue;
                }
                // Never hydrate cloud-only OneDrive/iCloud placeholders during text search.
                if is_cloud_placeholder(attrs) {
                    skipped_cloud += 1;
                    continue;
                }
                let Ok(f) = File::open(&path) else { continue };
                content_buf.clear();
                if f.take(MAX_CONTENT_SCAN_BYTES).read_to_end(&mut content_buf).is_err() {
                    continue;
                }
                if content_buf.iter().take(4096).any(|&b| b == 0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&content_buf);
                let lower = text.to_lowercase();
                let Some(pos) = lower.find(needle) else { continue };
                let start = pos.saturating_sub(60);
                let end = (pos + needle.len() + 80).min(text.len());
                let safe_s = text.floor_char_boundary(start);
                let safe_e = text.ceil_char_boundary(end);
                snippet = Some(text[safe_s..safe_e].replace(['\r', '\n'], " "));
            }
            hits.push(json!({
                "name": name,
                "path": path.display().to_string(),
                "kind": if is_dir { "dir" } else { "file" },
                "size_bytes": size,
                "size_human": if is_dir { None } else { Some(format_size(size)) },
                "modified_unix": sys_time_secs(meta.modified()),
                "snippet": snippet,
            }));
            if hits.len() >= limit {
                truncated = true;
                break;
            }
        }
        if truncated {
            break;
        }
    }

    Ok(json!({
        "root": root.display().to_string(),
        "scanned_entries": scanned_entries,
        "skipped_cloud_placeholders": skipped_cloud,
        "returned": hits.len(),
        "truncated": truncated,
        "hits": hits,
    }))
}

fn tool_get_file_info(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("path").and_then(Value::as_str).ok_or("Missing 'path'")?;
    let path = ctx.validate_path(raw, false)?;
    let include_sha256 = args.get("include_sha256").and_then(Value::as_bool).unwrap_or(false);
    let preview_bytes = args
        .get("preview_text_bytes")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(32768) as usize;

    let meta = fs::symlink_metadata(&path)
        .map_err(|e| format!("Cannot inspect {}: {e}", path.display()))?;
    let attrs = meta.file_attributes();
    let cloud_only = !meta.is_dir() && is_cloud_placeholder(attrs);
    let located = fm_platform_windows::locate(&path).ok();
    let tags = located.as_ref().and_then(|loc| {
        fm_application::tag_metadata::Store::open_read_only(&ctx.data_dir)
            .ok().flatten()
            .and_then(|store| store.tags_for(loc.id).ok())
            .map(|list| {
                list.into_iter()
                    .map(|t| json!({ "id": t.id, "name": t.name, "color": format!("#{:06x}", t.color) }))
                    .collect::<Vec<_>>()
            })
    });

    let sha256 = if include_sha256 && meta.is_file() && !cloud_only {
        let mut buf = vec![0u8; 65536];
        Some(sha256_file_with_buf(&path, &mut buf)?)
    } else {
        None
    };

    let text_preview = if preview_bytes > 0 && meta.is_file() {
        if cloud_only {
            Some("<cloud-only placeholder; skipped to avoid downloading>".to_owned())
        } else {
            let mut f = File::open(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
            let mut buf = vec![0u8; preview_bytes.min(meta.len() as usize)];
            let n = f.read(&mut buf).map_err(|e| e.to_string())?;
            buf.truncate(n);
            if buf.contains(&0) {
                Some("<binary content>".to_owned())
            } else {
                Some(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    } else {
        None
    };

    Ok(json!({
        "path": path.display().to_string(),
        "name": path.file_name().map(|n| n.to_string_lossy().into_owned()),
        "kind": if meta.is_dir() { "dir" } else { "file" },
        "size_bytes": meta.len(),
        "size_human": format_size(meta.len()),
        "created_unix": sys_time_secs(meta.created()),
        "modified_unix": sys_time_secs(meta.modified()),
        "readonly": attrs & 0x1 != 0,
        "hidden": attrs & 0x2 != 0,
        "system": attrs & 0x4 != 0,
        "reparse_point": attrs & 0x400 != 0,
        "cloud_only": cloud_only,
        "file_id": located.as_ref().map(|l| format!("{:016x}:{:016x}", l.id.volume, l.id.object)),
        "tags": tags.unwrap_or_default(),
        "sha256": sha256,
        "text_preview": text_preview,
    }))
}

fn tool_analyze_space(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("path").and_then(Value::as_str).ok_or("Missing 'path'")?;
    let path = ctx.validate_path(raw, false)?;
    let disk_metric = args.get("metric").and_then(Value::as_str) != Some("size");
    let top_folders_n = args.get("top_folders").and_then(Value::as_u64).unwrap_or(15).clamp(1, 100) as usize;
    let top_types_n = args.get("top_types").and_then(Value::as_u64).unwrap_or(15).clamp(1, 100) as usize;
    let top_files_n = args.get("top_files").and_then(Value::as_u64).unwrap_or(20).clamp(1, 100) as usize;
    let include_empty = args.get("include_empty_dirs").and_then(Value::as_bool).unwrap_or(true);

    let cancel = Cancel::default();
    let progress = crate::space_map::scan::Progress::default();
    let tree = crate::space_map::scan::run(&path, &cancel, &progress)
        .map_err(|f| format!("Space scan failed: {}", f.label()))?;

    let use_disk = disk_metric && tree.physical;
    let root_node = tree.get(0);
    let total_bytes = root_node.bytes(use_disk);

    let pct_of = |b: u64| -> f64 {
        if total_bytes == 0 {
            0.0
        } else {
            ((b as f64 / total_bytes as f64) * 1000.0).round() / 10.0
        }
    };

    // Top immediate children (folders & files)
    let mut children: Vec<u32> = root_node.children().collect();
    children.sort_unstable_by_key(|&id| Reverse(tree.get(id).bytes(use_disk)));
    let top_children: Vec<Value> = children
        .into_iter()
        .take(top_folders_n)
        .map(|id| {
            let n = tree.get(id);
            let b = n.bytes(use_disk);
            json!({
                "name": tree.label(id),
                "path": tree.path(id).display().to_string(),
                "kind": if n.folder() { "dir" } else { "file" },
                "bytes": b,
                "human": format_size(b),
                "percent": pct_of(b),
                "files": n.files,
                "folders": n.folders,
            })
        })
        .collect();

    // Extension breakdown + largest files + empty directories
    let mut by_ext: HashMap<String, (u64, u32)> = HashMap::new();
    let mut all_files: Vec<(u64, u32)> = Vec::new();
    tree.walk_files(0, &cancel, |id| {
        let b = tree.get(id).bytes(use_disk);
        let label = tree.label(id);
        let e = ext_lower(&label);
        let key = if e.is_empty() { "(no ext)".into() } else { format!(".{e}") };
        let entry = by_ext.entry(key).or_default();
        entry.0 = entry.0.saturating_add(b);
        entry.1 += 1;
        all_files.push((b, id));
    });
    let mut ext_vec: Vec<(String, u64, u32)> = by_ext.into_iter().map(|(k, (b, c))| (k, b, c)).collect();
    ext_vec.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_types: Vec<Value> = ext_vec
        .into_iter()
        .take(top_types_n)
        .map(|(ext, b, count)| {
            json!({
                "extension": ext,
                "bytes": b,
                "human": format_size(b),
                "percent": pct_of(b),
                "file_count": count,
            })
        })
        .collect();

    all_files.sort_unstable_by_key(|&(b, id)| (Reverse(b), id));
    let top_files: Vec<Value> = all_files
        .into_iter()
        .take(top_files_n)
        .map(|(b, id)| {
            json!({
                "name": tree.label(id),
                "path": tree.path(id).display().to_string(),
                "bytes": b,
                "human": format_size(b),
                "percent": pct_of(b),
            })
        })
        .collect();

    let empty_dirs: Vec<String> = if include_empty {
        tree.nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, n)| n.folder() && n.files == 0 && n.folders == 0)
            .take(50)
            .map(|(id, _)| tree.path(id as u32).display().to_string())
            .collect()
    } else {
        Vec::new()
    };

    Ok(json!({
        "root": tree.root.path.display().to_string(),
        "metric": if use_disk { "disk" } else { "size" },
        "physical_supported": tree.physical,
        "total_bytes": total_bytes,
        "total_human": format_size(total_bytes),
        "logical_bytes": root_node.size,
        "logical_human": format_size(root_node.size),
        "disk_bytes": root_node.disk,
        "disk_human": format_size(root_node.disk),
        "files": root_node.files,
        "folders": root_node.folders,
        "hard_links_deduplicated": tree.shared,
        "skipped_links": tree.links,
        "unreadable_entries": tree.unreadable,
        "elapsed_ms": (tree.elapsed.as_secs_f64() * 1000.0 * 10.0).round() / 10.0,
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

fn quick_fingerprint(path: &Path, size: u64, buf: &mut [u8]) -> Result<[u8; 32], String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    h.update(size.to_le_bytes());
    let n = f.read(buf).map_err(|e| e.to_string())?;
    h.update(&buf[..n]);
    if size > buf.len() as u64 {
        let tail_start = size.saturating_sub(buf.len() as u64);
        f.seek(SeekFrom::Start(tail_start)).map_err(|e| e.to_string())?;
        let m = f.read(buf).map_err(|e| e.to_string())?;
        h.update(&buf[..m]);
    }
    Ok(h.finalize().into())
}

fn sha256_file_with_buf(path: &Path, buf: &mut [u8]) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("Cannot hash {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    loop {
        let n = f.read(buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn tool_find_duplicates(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw_roots = args
        .get("roots")
        .and_then(Value::as_array)
        .ok_or("Missing 'roots'")?;
    if raw_roots.is_empty() {
        return Err("'roots' must contain at least one directory".into());
    }
    let mut roots = Vec::new();
    for v in raw_roots {
        let s = v.as_str().ok_or("Root path must be a string")?;
        roots.push(ctx.validate_path(s, false)?);
    }
    let min_size = args.get("min_size_bytes").and_then(Value::as_u64).unwrap_or(1024).max(1);
    let exts = parse_extensions(args);
    let include_hidden = args.get("include_hidden").and_then(Value::as_bool).unwrap_or(false);
    let max_groups = args.get("max_groups").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as usize;
    let skip_dirs: HashSet<String> = match args.get("skip_dirs").and_then(Value::as_array) {
        Some(arr) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        None => [
            ".git",
            "node_modules",
            "$recycle.bin",
            "system volume information",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    };

    const MAX_DUP_SCAN_FILES: usize = 500_000;
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    let mut scanned = 0usize;
    let mut skipped_cloud = 0usize;
    let mut hard_links_skipped = 0usize;
    let mut truncated = false;
    let mut stack = roots.clone();

    // Stage 1: pure metadata walk — ZERO CreateFileW/locate() handles opened here!
    while let Some(dir) = stack.pop() {
        let Ok(read) = fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            if !include_hidden && attrs & 0x2 != 0 {
                continue;
            }
            if attrs & 0x400 != 0 {
                continue; // skip reparse points / junctions
            }
            let path = entry.path();
            if meta.is_dir() {
                let lower_name = entry.file_name().to_string_lossy().to_lowercase();
                if !skip_dirs.contains(&lower_name) {
                    stack.push(path);
                }
                continue;
            }
            // Never trigger OneDrive / cloud-only hydration during duplicate detection.
            if is_cloud_placeholder(attrs) {
                skipped_cloud += 1;
                continue;
            }
            let size = meta.len();
            if size < min_size {
                continue;
            }
            if !exts.is_empty() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !exts.contains(&ext_lower(&name)) {
                    continue;
                }
            }
            scanned += 1;
            by_size.entry(size).or_default().push(path);
            if scanned >= MAX_DUP_SCAN_FILES {
                truncated = true;
                break;
            }
        }
        if truncated {
            break;
        }
    }

    // Single reusable 64 KB I/O buffer across Stage 2 & Stage 3 (zero repeated allocations).
    let mut io_buf = vec![0u8; 65536];

    // Stage 1.5 + Stage 2: lazy NTFS hard-link dedup ONLY on size-colliding buckets,
    // followed by 64 KB head+tail fingerprint. Eliminates ~95% of CreateFileW syscalls!
    let mut by_partial: HashMap<(u64, [u8; 32]), Vec<PathBuf>> = HashMap::new();
    for (size, paths) in by_size {
        if paths.len() < 2 {
            continue;
        }
        let mut seen_file_ids: HashSet<(u64, u64)> = HashSet::with_capacity(paths.len());
        let mut unique_paths = Vec::with_capacity(paths.len());
        for path in paths {
            if let Ok(loc) = fm_platform_windows::locate(&path)
                && loc.id.object != 0
                && !seen_file_ids.insert((loc.id.volume, loc.id.object))
            {
                hard_links_skipped += 1;
                continue;
            }
            unique_paths.push(path);
        }
        if unique_paths.len() < 2 {
            continue;
        }
        for path in unique_paths {
            if let Ok(fp) = quick_fingerprint(&path, size, &mut io_buf) {
                by_partial.entry((size, fp)).or_default().push(path);
            }
        }
    }

    // Stage 3: full SHA-256 on partial collisions
    let mut groups: Vec<(u64, u64, String, Vec<String>)> = Vec::new();
    for ((size, _), paths) in by_partial {
        if paths.len() < 2 {
            continue;
        }
        let mut by_sha: HashMap<String, Vec<String>> = HashMap::new();
        for path in paths {
            if let Ok(hash) = sha256_file_with_buf(&path, &mut io_buf) {
                by_sha.entry(hash).or_default().push(path.display().to_string());
            }
        }
        for (hash, mut group_paths) in by_sha {
            if group_paths.len() >= 2 {
                group_paths.sort();
                let wasted = size.saturating_mul((group_paths.len() - 1) as u64);
                groups.push((wasted, size, hash, group_paths));
            }
        }
    }

    groups.sort_unstable_by_key(|g| Reverse(g.0));
    let total_groups = groups.len();
    let total_wasted: u64 = groups.iter().map(|g| g.0).fold(0u64, u64::saturating_add);
    let out_groups: Vec<Value> = groups
        .into_iter()
        .take(max_groups)
        .map(|(wasted, size, sha256, paths)| {
            json!({
                "file_size_bytes": size,
                "file_size_human": format_size(size),
                "reclaimable_bytes": wasted,
                "reclaimable_human": format_size(wasted),
                "count": paths.len(),
                "sha256": sha256,
                "paths": paths,
            })
        })
        .collect();

    Ok(json!({
        "scanned_files": scanned,
        "truncated": truncated,
        "hard_links_skipped": hard_links_skipped,
        "skipped_cloud_placeholders": skipped_cloud,
        "total_duplicate_groups": total_groups,
        "total_reclaimable_bytes": total_wasted,
        "total_reclaimable_human": format_size(total_wasted),
        "returned_groups": out_groups.len(),
        "groups": out_groups,
    }))
}

fn tool_find_cleanup_candidates(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("root").and_then(Value::as_str).ok_or("Missing 'root'")?;
    let root = ctx.validate_path(raw, false)?;
    let large_min_bytes = (args.get("large_min_mb").and_then(Value::as_f64).unwrap_or(50.0) * 1024.0 * 1024.0) as u64;
    let stale_days = args.get("stale_days").and_then(Value::as_f64).unwrap_or(90.0);
    let want_empty = args.get("include_empty_dirs").and_then(Value::as_bool).unwrap_or(true);
    let want_zero = args.get("include_zero_byte").and_then(Value::as_bool).unwrap_or(true);
    let want_temp = args.get("include_temp_files").and_then(Value::as_bool).unwrap_or(true);
    let cap = args.get("limit_per_category").and_then(Value::as_u64).unwrap_or(30).clamp(1, 200) as usize;

    let temp_exts: HashSet<&str> = ["tmp", "temp", "bak", "old", "dmp", "log", "crdownload", "part"].into();
    let now = SystemTime::now();
    let mut large_stale: Vec<(u64, f64, String)> = Vec::new();
    let mut temp_files: Vec<(u64, String)> = Vec::new();
    let mut zero_files: Vec<String> = Vec::new();
    let mut empty_dirs: Vec<String> = Vec::new();

    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(read) = fs::read_dir(&dir) else { continue };
        let mut child_count = 0usize;
        for entry in read.flatten() {
            child_count += 1;
            let Ok(meta) = entry.metadata() else { continue };
            let attrs = meta.file_attributes();
            if attrs & 0x400 != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let size = meta.len();
            let name = entry.file_name().to_string_lossy().into_owned();
            let ext = ext_lower(&name);
            let age_days = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .map(|d| d.as_secs_f64() / 86400.0)
                .unwrap_or(0.0);
            if want_zero && size == 0 {
                zero_files.push(path.display().to_string());
            }
            if want_temp && (temp_exts.contains(ext.as_str()) || name.starts_with("~$")) {
                temp_files.push((size, path.display().to_string()));
            }
            if size >= large_min_bytes && age_days >= stale_days {
                large_stale.push((size, age_days, path.display().to_string()));
            }
        }
        if want_empty && child_count == 0 && dir != root {
            empty_dirs.push(dir.display().to_string());
        }
    }

    large_stale.sort_unstable_by_key(|x| Reverse(x.0));
    temp_files.sort_unstable_by_key(|x| Reverse(x.0));
    let large_bytes: u64 = large_stale.iter().map(|x| x.0).sum();
    let temp_bytes: u64 = temp_files.iter().map(|x| x.0).sum();

    Ok(json!({
        "root": root.display().to_string(),
        "large_stale_files": {
            "total_count": large_stale.len(),
            "total_bytes": large_bytes,
            "total_human": format_size(large_bytes),
            "items": large_stale.into_iter().take(cap).map(|(b, days, p)| json!({
                "path": p,
                "size_bytes": b,
                "size_human": format_size(b),
                "age_days": (days * 10.0).round() / 10.0,
            })).collect::<Vec<_>>(),
        },
        "temp_and_backup_files": {
            "total_count": temp_files.len(),
            "total_bytes": temp_bytes,
            "total_human": format_size(temp_bytes),
            "items": temp_files.into_iter().take(cap).map(|(b, p)| json!({
                "path": p,
                "size_bytes": b,
                "size_human": format_size(b),
            })).collect::<Vec<_>>(),
        },
        "zero_byte_files": {
            "total_count": zero_files.len(),
            "items": zero_files.into_iter().take(cap).collect::<Vec<_>>(),
        },
        "empty_directories": {
            "total_count": empty_dirs.len(),
            "items": empty_dirs.into_iter().take(cap).collect::<Vec<_>>(),
        },
    }))
}

fn tool_create_directory(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let paths = args.get("paths").and_then(Value::as_array).ok_or("Missing 'paths'")?;
    let parents = args.get("parents").and_then(Value::as_bool).unwrap_or(true);
    let mut results = Vec::new();
    for v in paths {
        let s = v.as_str().ok_or("Path must be a string")?;
        let p = ctx.validate_path(s, true)?;
        let existed = p.exists();
        let res = if existed {
            Ok(())
        } else if parents {
            fs::create_dir_all(&p)
        } else {
            fs::create_dir(&p)
        };
        match res {
            Ok(()) => results.push(json!({ "path": p.display().to_string(), "ok": true, "already_existed": existed })),
            Err(e) => results.push(json!({ "path": p.display().to_string(), "ok": false, "error": e.to_string() })),
        }
    }
    Ok(json!({ "results": results }))
}

fn unique_destination(dest: &Path) -> Result<PathBuf, String> {
    if !dest.exists() {
        return Ok(dest.to_path_buf());
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new(""));
    let stem = dest.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
    let ext = dest.extension().and_then(|s| s.to_str());
    for i in 1..10_000 {
        let candidate_name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let cand = parent.join(candidate_name);
        if !cand.exists() {
            return Ok(cand);
        }
    }
    Err(format!("No free destination name for {}", dest.display()))
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_attributes() & 0x400 != 0 {
        return Err(std::io::Error::other("A linked item cannot be copied recursively"));
    }
    if meta.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        fs::copy(src, dst)?;
    }
    Ok(())
}

// The requested destination may point back to the source via an alias. Verify
// the final name *after* applying the directory and conflict rules, before making
// parents. In particular, never remove a source tree after a failed rename.
fn validate_transfer_pair(ctx: &ToolContext, src: &Path, dst: &Path, write: bool) -> Result<(), String> {
    ctx.validate_path(dst.to_str().ok_or("Invalid destination name")?, write)?;
    let from = PathBuf::from(normalize_cmp(&resolve_soft(src)));
    let to = PathBuf::from(normalize_cmp(&resolve_soft(dst)));
    if from.starts_with(&to) || to.starts_with(&from) {
        return Err("Source and destination must not be the same or contain one another".into());
    }
    if let Ok(meta) = fs::symlink_metadata(dst) {
        if meta.file_attributes() & 0x400 != 0 || meta.is_dir() {
            return Err("Cannot overwrite a directory or link. Choose a new destination or use rename.".into());
        }
        let a = fm_platform_windows::locate(src).map_err(|e| e.to_string())?;
        let b = fm_platform_windows::locate(dst).map_err(|e| e.to_string())?;
        if a.id == b.id {
            return Err("Source and destination refer to the same file".into());
        }
    }
    Ok(())
}

fn transfer_item(src: &Path, dst: &Path, copy: bool, overwrite: bool) -> std::io::Result<()> {
    let publish = |file: &Path| {
        if overwrite {
            // Windows can replace a regular file during rename. A sharing error
            // or unsupported move must leave both original paths intact.
            fs::rename(file, dst)
        } else {
            fm_platform_windows::publish_no_replace(file, dst)
        }
    };
    if !copy {
        return publish(src);
    }
    let parent = dst.parent().ok_or_else(|| std::io::Error::other("Missing destination directory"))?;
    // Publish only complete copies. On failure TempDir owns only our staged
    // files, never the original or an existing destination.
    let stage = tempfile::Builder::new().prefix(".filesmate-copy-").tempdir_in(parent)?;
    let staged = stage.path().join("payload");
    copy_recursive(src, &staged)?;
    publish(&staged)
}

fn tool_batch_transfer(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let mode = args.get("mode").and_then(Value::as_str).ok_or("Missing 'mode'")?;
    if !matches!(mode, "move" | "copy") {
        return Err("mode must be 'move' or 'copy'".into());
    }
    let ops = args.get("operations").and_then(Value::as_array).ok_or("Missing 'operations'")?;
    let conflict = args.get("conflict").and_then(Value::as_str).unwrap_or("skip");
    if !matches!(conflict, "skip" | "rename" | "overwrite") {
        return Err(format!("Unsupported conflict policy: {conflict}"));
    }
    let create_parents = args.get("create_parents").and_then(Value::as_bool).unwrap_or(true);
    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(false);

    let mut results = Vec::new();
    let mut succeeded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for op in ops {
        let src_s = op.get("source").and_then(Value::as_str).ok_or("Missing operation 'source'")?;
        let dst_s = op.get("destination").and_then(Value::as_str).ok_or("Missing operation 'destination'")?;
        let src = ctx.validate_path(src_s, !dry_run && mode == "move")?;
        let raw_dst = ctx.validate_path(dst_s, !dry_run)?;
        if mode == "move" {
            ctx.guard_destructive(&src)?;
        }
        if !src.exists() {
            failed += 1;
            results.push(json!({ "source": src_s, "destination": dst_s, "status": "error", "error": "Source does not exist" }));
            continue;
        }
        // If destination is an existing directory and source is a file (or different folder), place inside it.
        let target = if raw_dst.is_dir() && normalize_cmp(&raw_dst) != normalize_cmp(&src) {
            match src.file_name() {
                Some(name) => raw_dst.join(name),
                None => raw_dst,
            }
        } else {
            raw_dst
        };

        let final_dest = if target.exists() {
            match conflict {
                "skip" => {
                    skipped += 1;
                    results.push(json!({
                        "source": src.display().to_string(),
                        "destination": target.display().to_string(),
                        "status": "skipped_conflict",
                    }));
                    continue;
                }
                "rename" => unique_destination(&target)?,
                "overwrite" => target,
                other => return Err(format!("Unsupported conflict policy: {other}")),
            }
        } else {
            target
        };

        if let Err(error) = validate_transfer_pair(ctx, &src, &final_dest, !dry_run) {
            failed += 1;
            results.push(json!({ "source": src_s, "destination": final_dest, "status": "error", "error": error }));
            continue;
        }
        let overwrite = conflict == "overwrite" && final_dest.is_file();
        if dry_run {
            succeeded += 1;
            results.push(json!({
                "source": src.display().to_string(),
                "destination": final_dest.display().to_string(),
                "status": "planned",
            }));
            continue;
        }

        if create_parents
            && let Some(parent) = final_dest.parent()
            && !parent.exists()
            && let Err(e) = fs::create_dir_all(parent)
        {
            failed += 1;
            results.push(json!({ "source": src.display().to_string(), "destination": final_dest.display().to_string(), "status": "error", "error": e.to_string() }));
            continue;
        }

        let outcome = transfer_item(&src, &final_dest, mode == "copy", overwrite);
        match outcome {
            Ok(()) => {
                succeeded += 1;
                results.push(json!({
                    "source": src.display().to_string(),
                    "destination": final_dest.display().to_string(),
                    "status": "ok",
                }));
            }
            Err(e) => {
                failed += 1;
                results.push(json!({
                    "source": src.display().to_string(),
                    "destination": final_dest.display().to_string(),
                    "status": "error",
                    "error": e.to_string(),
                }));
            }
        }
    }

    Ok(json!({
        "mode": mode,
        "dry_run": dry_run,
        "succeeded": succeeded,
        "skipped": skipped,
        "failed": failed,
        "results": results,
    }))
}

fn tool_batch_organize(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw = args.get("directory").and_then(Value::as_str).ok_or("Missing 'directory'")?;
    let by = args.get("by").and_then(Value::as_str).unwrap_or("category");
    if !matches!(by, "category" | "extension" | "year_month") {
        return Err(format!("Unsupported 'by' mode: {by}"));
    }
    let conflict = args.get("conflict").and_then(Value::as_str).unwrap_or("rename");
    if !matches!(conflict, "rename" | "skip") {
        return Err(format!("Unsupported 'conflict' policy: {conflict}"));
    }
    let include_hidden = args.get("include_hidden").and_then(Value::as_bool).unwrap_or(false);
    // Safety-first default: preview before moving unless caller explicitly sets dry_run: false.
    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(true);
    let dir = ctx.validate_path(raw, !dry_run)?;
    ctx.guard_destructive(&dir)?;
    if !dir.is_dir() {
        return Err(format!("Target must be an existing directory: {}", dir.display()));
    }

    let read = fs::read_dir(&dir).map_err(|e| format!("Cannot read {}: {e}", dir.display()))?;
    let mut plan: Vec<(PathBuf, String, u64)> = Vec::new();
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let attrs = meta.file_attributes();
        if !include_hidden && attrs & 0x2 != 0 {
            continue;
        }
        // Only organize top-level regular files; never sweep existing subfolders or symlinks.
        if meta.is_dir() || attrs & 0x400 != 0 {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ext = ext_lower(&name);
        let bucket = match by {
            "category" => organize_category(&ext).to_owned(),
            "extension" => {
                if ext.is_empty() {
                    "NoExtension".to_owned()
                } else {
                    ext.to_uppercase()
                }
            }
            "year_month" => sys_time_secs(meta.modified())
                .map(unix_year_month)
                .unwrap_or_else(|| "UnknownDate".to_owned()),
            _ => unreachable!(),
        };
        plan.push((path, bucket, meta.len()));
    }
    plan.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut groups: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut items = Vec::new();
    let mut moved = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;

    for (src, bucket, size) in plan {
        let Some(fname) = src.file_name() else { continue };
        validate_filename(&bucket)?;
        let bucket_dir = dir.join(&bucket);
        ctx.validate_path(bucket_dir.to_str().ok_or("Invalid group name")?, !dry_run)?;
        let raw_dest = bucket_dir.join(fname);
        let final_dest = if raw_dest.exists() {
            if conflict == "skip" {
                skipped += 1;
                items.push(json!({
                    "from": src.display().to_string(),
                    "to": raw_dest.display().to_string(),
                    "group": bucket,
                    "status": "skipped_conflict",
                }));
                continue;
            }
            unique_destination(&raw_dest)?
        } else {
            raw_dest
        };

        let entry = groups.entry(bucket.clone()).or_default();
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(size);

        if dry_run {
            items.push(json!({
                "from": src.display().to_string(),
                "to": final_dest.display().to_string(),
                "group": bucket,
                "status": "planned",
            }));
            continue;
        }

        if !bucket_dir.exists()
            && let Err(e) = fs::create_dir_all(&bucket_dir)
        {
            failed += 1;
            items.push(json!({
                "from": src.display().to_string(),
                "to": final_dest.display().to_string(),
                "group": bucket,
                "status": "error",
                "error": e.to_string(),
            }));
            continue;
        }
        match fm_platform_windows::publish_no_replace(&src, &final_dest) {
            Ok(()) => {
                moved += 1;
                items.push(json!({
                    "from": src.display().to_string(),
                    "to": final_dest.display().to_string(),
                    "group": bucket,
                    "status": "ok",
                }));
            }
            Err(e) => {
                failed += 1;
                items.push(json!({
                    "from": src.display().to_string(),
                    "to": final_dest.display().to_string(),
                    "group": bucket,
                    "status": "error",
                    "error": e.to_string(),
                }));
            }
        }
    }

    let summary: Vec<Value> = groups
        .into_iter()
        .map(|(name, (count, bytes))| {
            json!({
                "folder": name,
                "files": count,
                "bytes": bytes,
                "human": format_size(bytes),
            })
        })
        .collect();

    Ok(json!({
        "directory": dir.display().to_string(),
        "by": by,
        "dry_run": dry_run,
        "total_planned_or_moved": if dry_run { items.len() - skipped } else { moved },
        "moved": moved,
        "skipped": skipped,
        "failed": failed,
        "groups": summary,
        "items": items,
    }))
}

fn validate_filename(name: &str) -> Result<(), String> {
    fm_operations::coordinator::validate_name(name).map_err(|e| format!("{name}: {e}"))
}

fn tool_batch_rename(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();

    if let Some(mappings) = args.get("mappings").and_then(Value::as_array) {
        for m in mappings {
            let src_s = m.get("path").and_then(Value::as_str).ok_or("Missing mapping 'path'")?;
            let new_name = m.get("new_name").and_then(Value::as_str).ok_or("Missing mapping 'new_name'")?;
            validate_filename(new_name)?;
            let src = ctx.validate_path(src_s, !dry_run)?;
            ctx.guard_destructive(&src)?;
            let dst = src.parent().ok_or("Cannot rename drive root")?.join(new_name);
            plan.push((src, dst));
        }
    } else if let Some(dir_s) = args.get("directory").and_then(Value::as_str) {
        let dir = ctx.validate_path(dir_s, !dry_run)?;
        let exts = parse_extensions(args);
        let find = args.get("find").and_then(Value::as_str);
        let replace = args.get("replace").and_then(Value::as_str).unwrap_or("");
        let prefix = args.get("prefix").and_then(Value::as_str).unwrap_or("");
        let suffix = args.get("suffix").and_then(Value::as_str).unwrap_or("");
        let num_start = args.get("numbering_start").and_then(Value::as_i64);
        let num_pad = args.get("numbering_pad").and_then(Value::as_u64).unwrap_or(3).clamp(1, 8) as usize;

        let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("Cannot read {}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                if exts.is_empty() {
                    true
                } else {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| exts.contains(&ext_lower(n)))
                }
            })
            .collect();
        entries.sort();

        for (idx, src) in entries.into_iter().enumerate() {
            let old_name = src.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let is_dir = src.is_dir();
            let (mut stem, ext) = if is_dir {
                (old_name.to_owned(), None)
            } else {
                match old_name.rfind('.') {
                    Some(dot) if dot > 0 => (old_name[..dot].to_owned(), Some(old_name[dot..].to_owned())),
                    _ => (old_name.to_owned(), None),
                }
            };
            if let Some(f) = find
                && !f.is_empty()
            {
                stem = stem.replace(f, replace);
            }
            let num = num_start
                .map(|start| format!("{:0width$}", start + idx as i64, width = num_pad))
                .unwrap_or_default();
            let new_name = format!("{prefix}{stem}{suffix}{num}{}", ext.as_deref().unwrap_or(""));
            if new_name != old_name {
                validate_filename(&new_name)?;
                plan.push((src, dir.join(new_name)));
            }
        }
    } else {
        return Err("Provide either 'mappings' or 'directory' for batch_rename".into());
    }

    // Upfront collision detection
    let mut target_set: HashSet<String> = HashSet::new();
    let mut source_set = HashSet::new();
    let mut conflicts = Vec::new();
    for (src, dst) in &plan {
        if !src.exists() {
            conflicts.push(format!("Source missing: {}", src.display()));
        }
        let key = normalize_cmp(dst);
        if !target_set.insert(key.clone()) {
            conflicts.push(format!("Duplicate target in batch: {}", dst.display()));
        }
        if !source_set.insert(normalize_cmp(src)) {
            conflicts.push(format!("Duplicate source in batch: {}", src.display()));
        }
        // This is a sequential rename, not a cycle-aware transaction. A target
        // which is also another input must never be overwritten.
        if dst != src && fs::symlink_metadata(dst).is_ok() {
            conflicts.push(format!("Target already exists: {}", dst.display()));
        }
    }
    if !conflicts.is_empty() {
        return Ok(json!({
            "dry_run": dry_run,
            "ok": false,
            "conflicts": conflicts,
            "planned_count": plan.len(),
        }));
    }

    let mut items = Vec::new();
    if dry_run {
        for (src, dst) in plan {
            items.push(json!({ "from": src.display().to_string(), "to": dst.display().to_string(), "status": "planned" }));
        }
        return Ok(json!({ "dry_run": true, "ok": true, "renamed": 0, "items": items }));
    }

    let mut renamed = 0usize;
    let planned = plan.len();
    for (src, dst) in plan {
        let result = if src == dst { Ok(()) } else { fm_platform_windows::publish_no_replace(&src, &dst) };
        match result {
            Ok(()) => {
                renamed += 1;
                items.push(json!({ "from": src.display().to_string(), "to": dst.display().to_string(), "status": "ok" }));
            }
            Err(e) => {
                items.push(json!({ "from": src.display().to_string(), "to": dst.display().to_string(), "status": "error", "error": e.to_string() }));
            }
        }
    }
    Ok(json!({ "dry_run": false, "ok": renamed == planned, "renamed": renamed, "items": items }))
}

fn tool_recycle_files(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw_paths = args.get("paths").and_then(Value::as_array).ok_or("Missing 'paths'")?;
    let dry_run = args.get("dry_run").and_then(Value::as_bool).unwrap_or(false);
    let cancel = Cancel::default();
    let mut results = Vec::new();
    let mut recycled = 0usize;

    for v in raw_paths {
        let s = v.as_str().ok_or("Path must be a string")?;
        let path = ctx.validate_path(s, !dry_run)?;
        ctx.guard_destructive(&path)?;
        if !path.exists() {
            results.push(json!({ "path": path.display().to_string(), "status": "error", "error": "Path does not exist" }));
            continue;
        }
        if dry_run {
            let size = fs::symlink_metadata(&path).map(|m| m.len()).unwrap_or(0);
            results.push(json!({
                "path": path.display().to_string(),
                "status": "planned_recycle",
                "size_bytes": size,
                "size_human": format_size(size),
            }));
            continue;
        }
        let located = match fm_platform_windows::locate(&path) {
            Ok(l) => l,
            Err(e) => {
                results.push(json!({ "path": path.display().to_string(), "status": "error", "error": e.to_string() }));
                continue;
            }
        };
        match fm_platform_windows::mutations::recycle(&located, &cancel) {
            Ok(_) => {
                recycled += 1;
                results.push(json!({ "path": path.display().to_string(), "status": "recycled" }));
            }
            Err(e) => {
                results.push(json!({ "path": path.display().to_string(), "status": "error", "error": e.to_string() }));
            }
        }
    }

    Ok(json!({
        "dry_run": dry_run,
        "recycled_count": recycled,
        "results": results,
    }))
}

fn tool_recycle_bin_manage(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).ok_or("Missing 'action'")?;
    let cancel = Cancel::default();
    let mut provider = fm_recycle_bin::WindowsProvider::new()
        .map_err(|e| format!("Cannot open Recycle Bin provider: {}", e.message))?;

    match action {
        "list" => {
            let query = args.get("query").and_then(Value::as_str).map(|s| s.to_lowercase());
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 500) as usize;
            let mut items = Vec::new();
            provider
                .enumerate(&cancel, &mut |entry| {
                    let orig = entry.original_path.as_ref().map(|p| p.display().to_string());
                    if let Some(ref q) = query {
                        let hit = entry.name.to_lowercase().contains(q)
                            || orig.as_ref().is_some_and(|p| p.to_lowercase().contains(q));
                        if !hit {
                            return true;
                        }
                    }
                    items.push(json!({
                        "name": entry.name,
                        "original_path": orig,
                        "size_bytes": entry.size,
                        "size_human": entry.size.map(format_size),
                        "is_dir": entry.directory,
                        "deleted_filetime": entry.deleted_filetime,
                    }));
                    items.len() < limit
                })
                .map_err(|e| format!("Recycle Bin list failed: {}", e.message))?;
            Ok(json!({ "count": items.len(), "items": items }))
        }
        "restore" => {
            if ctx.read_only {
                return Err("MCP server is running in --read-only mode; restore refused".into());
            }
            let targets: HashSet<String> = args
                .get("original_paths")
                .and_then(Value::as_array)
                .ok_or("Missing 'original_paths' for restore")?
                .iter()
                .filter_map(Value::as_str)
                .map(|s| normalize_cmp(Path::new(s)))
                .collect();
            for t in &targets {
                ctx.validate_path(t, true)?;
            }
            let mut latest_by_path: HashMap<String, fm_recycle_bin::RecycleIdentity> = HashMap::new();
            provider
                .enumerate(&cancel, &mut |entry| {
                    if let Some(id) = entry.identity {
                        let key = normalize_cmp(&id.original_path);
                        if targets.contains(&key) {
                            let replace = latest_by_path
                                .get(&key)
                                .is_none_or(|prev| id.deleted_filetime > prev.deleted_filetime);
                            if replace {
                                latest_by_path.insert(key, id);
                            }
                        }
                    }
                    true
                })
                .map_err(|e| format!("Recycle Bin scan failed: {}", e.message))?;
            let matched: Vec<_> = latest_by_path.into_values().collect();
            if !matched.is_empty() {
                provider
                    .prepare_restore(&matched, &cancel, &mut || {})
                    .map_err(|e| format!("Recycle Bin prepare_restore failed: {}", e.message))?;
            }
            let mut results = Vec::new();
            let mut restored = 0usize;
            for id in matched {
                let report = provider.restore(&id, &cancel, &mut || {});
                let ok = report.error.is_none();
                if ok {
                    restored += 1;
                }
                results.push(json!({
                    "original_path": id.original_path.display().to_string(),
                    "ok": ok,
                    "error": report.error.map(|e| e.message),
                }));
            }
            Ok(json!({ "restored_count": restored, "results": results }))
        }
        other => Err(format!("Unknown recycle_bin_manage action: {other}")),
    }
}

fn tool_check_file_locks(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let raw_paths = args.get("paths").and_then(Value::as_array).ok_or("Missing 'paths'")?;
    let mut located = Vec::new();
    for v in raw_paths {
        let s = v.as_str().ok_or("Path must be a string")?;
        let p = ctx.validate_path(s, false)?;
        located.push(
            fm_platform_windows::locate(&p)
                .map_err(|e| format!("Cannot locate {}: {e}", p.display()))?,
        );
    }
    let cancel = Cancel::default();
    let report = crate::host_lock_owners::native::query(&located, &cancel)?;
    let owners: Vec<Value> = report
        .owners
        .into_iter()
        .map(|o| {
            json!({
                "pid": o.pid,
                "image": o.image,
                "files": o.files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>(),
                "references": o.references,
            })
        })
        .collect();
    Ok(json!({
        "locked": !owners.is_empty(),
        "scanned": report.scanned,
        "partial": report.partial,
        "notices": report.notices,
        "owners": owners,
    }))
}

fn tool_collection_manage(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).ok_or("Missing 'action'")?;
    let paths: Vec<String> = args
        .get("paths")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let open_drawer = args.get("open_drawer").and_then(Value::as_bool).unwrap_or(true);

    for p in &paths {
        ctx.validate_path(p, false)?;
    }
    if action != "list" && ctx.read_only {
        return Err("MCP server is running in --read-only mode; collection mutation refused".into());
    }

    let req = match action {
        "list" => BridgeRequest::CollectionList,
        "add" => BridgeRequest::CollectionAdd { paths: paths.clone(), open_drawer },
        "remove" => BridgeRequest::CollectionRemove { paths: paths.clone() },
        "clear" => BridgeRequest::CollectionClear,
        other => return Err(format!("Unknown collection_manage action: {other}")),
    };

    if let Some(live) = ctx.bridge_call(&req)? {
        return Ok(live);
    }

    // Headless fallback: read or mutate persisted settings.json safely via fm_settings::Store
    let (mut store, loaded) = fm_settings::Store::open(ctx.settings_dir.clone(), None)?;
    let mut snapshot = loaded.snapshot;
    match action {
        "list" => Ok(json!({
            "gui_connected": false,
            "count": snapshot.preferences.collection.items.len(),
            "items": snapshot.preferences.collection.items.iter().map(|i| json!({
                "id": i.id,
                "path": i.file.path.display().to_string(),
            })).collect::<Vec<_>>(),
        })),
        "add" => {
            let mut located = Vec::new();
            for raw in &paths {
                located.push(
                    fm_platform_windows::locate(Path::new(raw))
                        .map_err(|e| format!("Cannot locate {raw}: {e}"))?,
                );
            }
            let rev = snapshot.preferences.collection.revision;
            snapshot
                .preferences
                .collection
                .command(rev, fm_settings::collection::Command::Add(located))?;
            snapshot.revision += 1;
            store.save(&snapshot)?;
            Ok(json!({ "gui_connected": false, "ok": true, "count": snapshot.preferences.collection.items.len() }))
        }
        "remove" => {
            let want: HashSet<String> = paths.iter().map(|p| normalize_cmp(Path::new(p))).collect();
            let ids: Vec<u64> = snapshot
                .preferences
                .collection
                .items
                .iter()
                .filter(|i| want.contains(&normalize_cmp(&i.file.path)))
                .map(|i| i.id)
                .collect();
            if !ids.is_empty() {
                let rev = snapshot.preferences.collection.revision;
                snapshot
                    .preferences
                    .collection
                    .command(rev, fm_settings::collection::Command::Remove(ids))?;
                snapshot.revision += 1;
                store.save(&snapshot)?;
            }
            Ok(json!({ "gui_connected": false, "ok": true, "count": snapshot.preferences.collection.items.len() }))
        }
        "clear" => {
            let rev = snapshot.preferences.collection.revision;
            snapshot
                .preferences
                .collection
                .command(rev, fm_settings::collection::Command::Clear)?;
            snapshot.revision += 1;
            store.save(&snapshot)?;
            Ok(json!({ "gui_connected": false, "ok": true, "count": 0 }))
        }
        _ => unreachable!(),
    }
}

fn parse_color_hex(raw: Option<&str>) -> u32 {
    let Some(s) = raw else { return 0x3b82f6 };
    let clean = s.trim().trim_start_matches('#');
    u32::from_str_radix(clean, 16).ok().filter(|&c| c <= 0xffffff).unwrap_or(0x3b82f6)
}

fn tool_tags_manage(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).ok_or("Missing 'action'")?;
    let mutating = matches!(action, "create" | "assign" | "remove");
    if mutating && ctx.read_only {
        return Err("MCP server is running in --read-only mode; tag mutation refused".into());
    }
    let cancel = Cancel::default();
    use fm_application::tag_metadata::Store;
    let existing = if mutating { Some(Store::open(&ctx.data_dir)?) } else { Store::open_read_only(&ctx.data_dir)? };
    if action == "file_tags" {
        let mut files = BTreeMap::new();
        for path in args["paths"].as_array().ok_or("Missing 'paths'")? {
            let path = ctx.validate_path(path.as_str().ok_or("Path must be a string")?, false)?;
            let loc = fm_platform_windows::locate(&path)
                .map_err(|e| format!("Cannot locate {}: {e}", path.display()))?;
            let tags = existing.as_ref().map(|db| db.tags_for(loc.id)).transpose()?.unwrap_or_default();
            files.insert(path.display().to_string(), tags.into_iter()
                .map(|t| json!({ "id": t.id, "name": t.name, "color": format!("#{:06x}", t.color) }))
                .collect::<Vec<_>>());
        }
        return Ok(json!({ "files": files }));
    }
    let Some(mut store) = existing else {
        return match action {
            "list" => Ok(json!({"tags":[],"types":[],"revision":0})),
            "search" => Err("Tag not found".into()),
            _ => Err("Unsupported tag action".into()),
        };
    };
    let snap = store.snapshot()?;

    let resolve_tag_id = |args: &Value, snap: &fm_application::tag_metadata::Snapshot| -> Result<i64, String> {
        if let Some(id) = args.get("tag_id").and_then(Value::as_i64) {
            return Ok(id);
        }
        let name = args
            .get("tag_name")
            .and_then(Value::as_str)
            .ok_or("Provide 'tag_id' or 'tag_name'")?;
        snap.tags
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name.trim()))
            .map(|t| t.id)
            .ok_or_else(|| format!("Tag not found: {name}"))
    };

    let result = match action {
        "list" => json!({
            "revision": snap.revision,
            "tags": snap.tags.iter().map(|t| json!({
                "id": t.id,
                "name": t.name,
                "color": format!("#{:06x}", t.color),
                "type_id": snap.tag_type(t.id),
            })).collect::<Vec<_>>(),
            "types": snap.types.iter().map(|ty| json!({
                "id": ty.id,
                "name": ty.name,
                "icon": ty.icon,
            })).collect::<Vec<_>>(),
        }),
        "create" => {
            let name = args.get("tag_name").and_then(Value::as_str).ok_or("Missing 'tag_name'")?;
            let color = parse_color_hex(args.get("color_hex").and_then(Value::as_str));
            let created = store.create(name, color, snap.revision, &cancel)?;
            let _ = ctx.bridge_call(&BridgeRequest::TagsChanged);
            json!({
                "created": {
                    "id": created.value.id,
                    "name": created.value.name,
                    "color": format!("#{:06x}", created.value.color),
                },
                "revision": created.revision,
            })
        }
        "assign" | "remove" => {
            let tag_id = resolve_tag_id(args, &snap)?;
            let raw_paths = args.get("paths").and_then(Value::as_array).ok_or("Missing 'paths'")?;
            let mut located = Vec::new();
            for v in raw_paths {
                let s = v.as_str().ok_or("Path must be a string")?;
                let p = ctx.validate_path(s, false)?;
                located.push(
                    fm_platform_windows::locate(&p)
                        .map_err(|e| format!("Cannot locate {}: {e}", p.display()))?,
                );
            }
            let mode = if action == "assign" {
                fm_application::tag_metadata::Assignment::Add
            } else {
                fm_application::tag_metadata::Assignment::Remove
            };
            let change = store.assign(&located, &[tag_id], mode, snap.revision, &cancel)?;
            let _ = ctx.bridge_call(&BridgeRequest::TagsChanged);
            json!({
                "ok": true,
                "action": action,
                "tag_id": tag_id,
                "files_updated": located.len(),
                "revision": change.revision,
            })
        }
        "search" => {
            let tag_id = resolve_tag_id(args, &snap)?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(100).clamp(1, 256) as usize;
            // Use the catalog's keyset cursor rather than starting from the first file each time.
            // Keep 64-bit identities in a string so JavaScript clients never round them.
            let after = if let Some(raw) = args.get("cursor") {
                let (id, revision, file): (i64, u64, fm_contracts::FileId) =
                    serde_json::from_str(raw.as_str().ok_or("Expected a tag cursor")?)
                        .map_err(|_| "Invalid tag cursor")?;
                if id != tag_id || revision != snap.revision {
                    return Err("Tag or catalog changed. Restart the search.".into());
                }
                Some(file)
            } else { None };
            let page = store.find(tag_id, after, limit)?;
            if page.revision != snap.revision {
                return Err("Tag catalog changed. Restart the search.".into());
            }
            let files: Vec<String> = page.files.iter()
                .filter_map(|file| {
                    let name = file.path.to_str()?;
                    ctx.validate_path(name, false).ok().map(|_| name.to_owned())
                }).collect();
            let next = page.next.map(|file| json!([tag_id,page.revision,file]).to_string());
            json!({
                "tag_id": tag_id, "count": files.len(), "files": files,
                "has_more": next.is_some(), "next_cursor": next,
            })
        }
        other => return Err(format!("Unknown tags_manage action: {other}")),
    };

    Ok(result)
}

fn tool_ui_action(ctx: &ToolContext, args: &Value) -> Result<Value, String> {
    let action = args.get("action").and_then(Value::as_str).ok_or("Missing 'action'")?;
    if action == "bookmarks_list" {
        if let Some(live) = ctx.bridge_call(&BridgeRequest::BookmarksList)? {
            return Ok(live);
        }
        let prefs = read_settings_snapshot(ctx);
        let pins: Vec<Value> = prefs
            .as_ref()
            .map(|p| p.navigation.pins.iter().map(pin_json).collect())
            .unwrap_or_default();
        let bookmarks: Vec<Value> = prefs
            .as_ref()
            .map(|p| {
                p.navigation
                    .bookmarks
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(pin_json)
                    .collect()
            })
            .unwrap_or_default();
        return Ok(json!({ "gui_connected": false, "pinned": pins, "bookmarks": bookmarks }));
    }

    let raw = args.get("path").and_then(Value::as_str).ok_or("Missing 'path'")?;
    let path = ctx.validate_path(raw, false)?;
    let metadata = path.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if matches!(action, "open_folder" | "open_split" | "analyze_space") && !metadata.is_dir() {
        return Err(format!("Expected a directory: {}", path.display()));
    }
    let path_str = path.display().to_string();
    let req = match action {
        "open_folder" => BridgeRequest::OpenFolder { path: path_str, split: false },
        "open_split" => BridgeRequest::OpenFolder { path: path_str, split: true },
        "reveal_file" => BridgeRequest::RevealFile { path: path_str },
        "analyze_space" => BridgeRequest::AnalyzeSpace { path: path_str },
        "preview_file" => BridgeRequest::PreviewFile { path: path_str },
        other => return Err(format!("Unknown ui_action: {other}")),
    };

    match ctx.bridge_call(&req)? {
        Some(data) => Ok(data),
        None => Ok(json!({
            "gui_connected": false,
            "ok": false,
            "message": "FilesMate desktop window is not currently running for this profile. Launch FilesMate to use live UI handoff actions.",
        })),
    }
}
