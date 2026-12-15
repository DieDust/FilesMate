//! The Skill describes intent. This policy runs in the service, including for direct RPC calls.
use serde_json::{Value, json};

enum Access {
    Read,
    Preview(&'static str),
    Actions(&'static [&'static str], &'static str),
    Denied,
}

fn access(name: &str) -> Access {
    use Access::*;
    match name {
        "workspace_status"
        | "list_directory"
        | "directory_tree"
        | "search_files"
        | "get_file_info"
        | "analyze_space"
        | "find_duplicates"
        | "find_cleanup_candidates"
        | "check_file_locks" => Read,
        "batch_transfer" => Preview("Preview a copy or move. No files will change."),
        "batch_organize" => Preview("Plan folder organization without moving any files."),
        "batch_rename" => Preview("Preview new names and conflicts without renaming files."),
        "recycle_files" => Preview("Preview recycling without deleting or moving files."),
        "recycle_bin_manage" => Actions(&["list"], "List items in the Recycle Bin."),
        "collection_manage" => Actions(&["list"], "List items in the FilesMate Collection."),
        "tags_manage" => Actions(
            &["list", "search", "file_tags"],
            "Look up tags or search tagged files.",
        ),
        "ui_action" => Actions(
            &[
                "open_folder",
                "open_split",
                "reveal_file",
                "analyze_space",
                "preview_file",
                "bookmarks_list",
            ],
            "Show an item or disk analysis in FilesMate, or list bookmarks.",
        ),
        _ => Denied,
    }
}

pub(super) fn permits(name: &str, args: &Value) -> bool {
    match access(name) {
        Access::Read => true,
        Access::Preview(_) => args
            .get("dry_run")
            .map_or(name == "batch_organize", |v| v.as_bool() == Some(true)),
        Access::Actions(allowed, _) => args["action"]
            .as_str()
            .is_some_and(|v| allowed.contains(&v)),
        Access::Denied => false,
    }
}

pub(super) fn catalog(mut list: Value) -> Value {
    if let Some(tools) = list.as_array_mut() {
        tools.retain_mut(|tool| {
            let name = tool["name"].as_str().unwrap_or_default();
            match access(name) {
                Access::Denied => return false,
                Access::Read => {}
                Access::Preview(message) => {
                    tool["description"] = json!(message);
                    let schema = &mut tool["inputSchema"];
                    schema["properties"]["dry_run"] =
                        json!({"type":"boolean","enum":[true],"default":true});
                    if let Some(fields) = schema["required"].as_array_mut() {
                        fields.push(json!("dry_run"));
                    } else {
                        schema["required"] = json!(["dry_run"]);
                    }
                }
                Access::Actions(allowed, message) => {
                    tool["description"] = json!(message);
                    tool["inputSchema"]["properties"]["action"]["enum"] = json!(allowed);
                }
            }
            true
        });
    }
    list
}

fn guide(name: &str) -> Option<&'static str> {
    Some(match name {
        "clean_disk_space" => {
            "Analyze space and summarize cleanup candidates without deleting files."
        }
        "organize_folder" => "Use batch_organize with dry_run=true to propose a folder layout.",
        "deduplicate_folder" => {
            "Use find_duplicates to list exact duplicates and potential savings."
        }
        "classify_and_tag" => {
            "Inspect files and existing tags and propose a classification without applying tags."
        }
        _ => return None,
    })
}

pub(super) fn prompts(mut list: Value) -> Value {
    if let Some(prompts) = list.as_array_mut() {
        prompts.retain_mut(|p| {
            let Some(text) = p["name"].as_str().and_then(guide) else {
                return false;
            };
            p["description"] = json!(text);
            true
        })
    }
    list
}

pub(super) fn prompt(name: &str, args: &Value) -> Result<Value, String> {
    let message = guide(name).ok_or("Unknown prompt")?;
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("the active FilesMate folder");
    Ok(
        json!({"description":message,"messages":[{"role":"user","content":{"type":"text",
        "text":format!("{message} Target: {}. This connection is read-only. Report the proposed changes only.",json!(path))}}]}),
    )
}
