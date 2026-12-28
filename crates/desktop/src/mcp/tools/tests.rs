use super::*;
use serde_json::json;
use std::fs;

fn context(base: &Path, read_only: bool) -> ToolContext {
    for name in ["root", "settings", "data"] {
        fs::create_dir_all(base.join(name)).unwrap();
    }
    ToolContext {
        auth:crate::mcp::policy::Session::default(),
        data_dir: base.join("data"),
        settings_dir: base.join("settings"),
        allowed_roots: vec![base.join("root")],
        read_only,
        space: Default::default(),
        cancel: Default::default(),
    }
}

#[test]
fn tree_samples_are_independent_of_unexpanded_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    for i in 0..20 {
        fs::write(root.join(format!("sample{i}")), vec![1; i]).unwrap();
    }
    let result = call_tool(
        &ctx,
        "directory_tree",
        &json!({"root":root,"include_files":true}),
    )
    .unwrap();
    assert_eq!(result["tree"]["files_listed"], 15);
    assert_eq!(result["tree"]["files_truncated"], true);
    assert_eq!(result["tree"]["top_files"][0]["size_bytes"], 19);
    assert_eq!(result["files_omitted"], 5);
    assert_eq!(result["truncated"], true);
    assert_eq!(result["directories_truncated"], false);
    for i in 0..11 {
        fs::create_dir_all(root.join(format!("d{i}/sub"))).unwrap();
    }
    for n in [1, 5, 10, 11] {
        let r = call_tool(
            &ctx,
            "directory_tree",
            &json!({"root":root,"compact":true,"max_nodes":n,"max_depth":1}),
        )
        .unwrap();
        assert_eq!(r["nodes_visited"], n);
        assert_eq!(r["max_nodes"], n);
        assert!(r["tree"].get("path").is_none());
        assert_eq!(r["unexpanded_directories"], 11);
        assert_eq!(r["files_truncated"], false);
    }
}

#[test]
fn search_pages_refinements_and_release_are_scoped() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    let a = root.join("a");
    let b = root.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    for name in [
        "313真题.pdf",
        "313历史学考研.PDF",
        "模拟题313.pdf",
        "日语313.doc",
        "313.txt",
    ] {
        fs::write(a.join(name), b"").unwrap();
    }
    fs::write(b.join("历史学考研.doc"), b"").unwrap();
    let call = |name: &str, args: Value| call_tool(&ctx, name, &args);
    let s = call("analyze_space", json!({"path":root})).unwrap();
    let first=call("search_files",json!({"roots":[a,b,a],"keywords_any":["历史学考研","313"],"keywords_exclude":["日语","模拟题"],
        "extensions":[".PDF","doc"],"group_by":"directory","limit":1})).unwrap();
    let id = &first["search_id"];
    assert_eq!(first["total_matched"], 3);
    assert_eq!(first["groups"][0]["count"], 2);
    let page = call(
        "search_files",
        json!({"search_id":id,"cursor":first["next_cursor"]}),
    )
    .unwrap();
    assert_eq!(page["groups"][0]["directory"], json!(b));
    assert!(page["next_cursor"].is_null());
    let sub = call(
        "refine_search",
        json!({"search_id":id,"directory":a,"limit":1}),
    )
    .unwrap();
    assert_eq!(sub["total_matched"], 2);
    let next = call(
        "refine_search",
        json!({"search_id":id,"cursor":sub["next_cursor"]}),
    )
    .unwrap();
    assert_ne!(sub["hits"][0]["name"], next["hits"][0]["name"]);
    let other = call("refine_search", json!({"search_id":id,"query":"*.doc"})).unwrap();
    assert_eq!(other["total_matched"], 1);
    assert!(
        call(
            "refine_search",
            json!({"search_id":id,"cursor":sub["next_cursor"]})
        )
        .is_err()
    );
    assert!(
        call(
            "search_files",
            json!({"cursor":first["next_cursor"],"root":root})
        )
        .is_err()
    );
    assert_eq!(
        call("release_snapshot", json!({"search_id":id})).unwrap()["released"],
        true
    );
    assert!(call("search_files", json!({"search_id":id})).is_err());
    assert_eq!(
        call("workspace_status", json!({"view":"snapshots"})).unwrap()["space_snapshot"]["id"],
        s["snapshot"]["id"]
    );
    assert!(call("search_files", json!({"roots":[a,tmp.path()]})).is_err());
}

#[test]
fn document_cache_is_revalidated_and_utf8_offsets_are_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    let p = root.join("test.md");
    fs::write(&p, format!("{}中文NEEDLE", "İ".repeat(300000))).unwrap();
    let query = |needle: &str| {
        call_tool(
            &ctx,
            "search_files",
            &json!({"root":root,"content_contains":needle}),
        )
        .unwrap()
    };
    let r = query("needle");
    assert!(
        r["hits"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("中文NEEDLE")
    );
    assert_eq!(query("中文")["documents"]["cache_hits"], 1);
    fs::write(&p, b"changed").unwrap();
    let next = query("needle");
    assert_eq!(next["total_matched"], 0);
    assert_eq!(next["documents"]["cache_hits"], 0);
}

#[cfg(feature = "native-search-default")]
#[test]
fn native_index_or_terms_do_not_leak_sibling_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    let dir = root.join("scope");
    fs::create_dir(&dir).unwrap();
    for name in ["313真题.pdf", "313.docx", "其他真题.doc"] {
        fs::write(dir.join(name), b"x").unwrap();
    }
    fs::write(root.join("313不可见.doc"), b"x").unwrap();
    let store = ctx.data_dir.join("native-filenames-v1/test-index");
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    fm_index::native_filename_index::build_directory(root, &store).unwrap();
    let result = call_tool(
        &ctx,
        "search_files",
        &json!({"root":dir,"keywords_any":["真题","313"]}),
    )
    .unwrap();
    assert_eq!(
        result["sources"][0]["backend"], "filename_index",
        "{result}"
    );
    assert_eq!(result["total_matched"], 3, "{result}");
    assert_eq!(result["filesystem_complete"], false);
    fs::write(dir.join("新增真题.pdf"), b"y").unwrap();
    let live = call_tool(
        &ctx,
        "search_files",
        &json!({"root":dir,"use_index":false,"query":"*真题*"}),
    )
    .unwrap();
    assert_eq!(live["total_matched"], 3);
    assert_eq!(live["filesystem_complete"], true);
}

#[test]
fn recent_documents_are_filtered_before_sorting_and_paging() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    for (name, bytes) in [
        ("latest.pdf", 4),
        ("exam.pdf", 8),
        ("old.pdf", 12),
        ("readme.txt", 16),
    ] {
        fs::write(root.join(name), vec![0; bytes]).unwrap();
    }
    File::options()
        .write(true)
        .open(root.join("old.pdf"))
        .unwrap()
        .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1234567890))
        .unwrap();
    let out = call_tool(
        &ctx,
        "list_directory",
        &json!({"path": root, "modified_within_days":7,
        "extensions":["pdf"],"sort_by":"size","order":"desc","limit":1}),
    )
    .unwrap();
    assert_eq!(out["total_matched"], 2);
    assert_eq!(out["items"][0]["name"], "exam.pdf");
    assert_eq!(out["truncated"], true);
}

#[test]
fn space_scan_continuation_returns_original_filters_once_and_keeps_snapshot_semantics() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = context(tmp.path(), true);
    let root = &ctx.allowed_roots[0];
    let sub = root.join("space-child");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("a.tmp"), b"abc").unwrap();
    fs::write(sub.join("b.bin"), b"hello").unwrap();
    let call = |name, args| call_tool(&ctx, name, &args);
    let first = call("analyze_space", json!({
        "path":root, "metric":"size", "include_cleanup":true, "top_files":1, "wait_ms":0
    })).unwrap();
    assert_eq!(first["status"], "scanning");
    assert!(first.get("snapshot").is_none() && first.get("cleanup").is_none());
    assert!(first["progress"]["files"].is_u64());
    let id = &first["scan_id"];
    assert!(id.as_str().unwrap().starts_with("scan-"));
    let state = call("workspace_status",json!({"view":"snapshots"})).unwrap();
    assert_eq!(state["space_scan"]["scan_id"], *id);
    assert_eq!(state["space_snapshot"]["active"], false);
    for bad in [
        json!({"path":root, "scan_id":"wrong"}),
        json!({"path":sub, "scan_id":id}),
        json!({"path":tmp.path(), "scan_id":id}),
        json!({"path":root, "scan_id":id, "refresh":true}),
        json!({"path":root, "scan_id":id, "snapshot_id":"wrong"}),
        json!({"path":root, "wait_ms":0}),
    ] {
        assert!(call("analyze_space",bad).is_err());
    }
    assert!(call("release_snapshot",json!({"scan_id":id,"search_id":"wrong"})).is_err());
    let resume = first["continue_with"].clone();
    assert_eq!(resume["scan_id"], *id);
    let result = call("analyze_space",resume.clone()).unwrap();
    assert_eq!(result["files"],2);
    assert_eq!(result["largest_files"].as_array().unwrap().len(),1);
    assert_eq!(result["largest_files"][0]["bytes"],5);
    assert_eq!(result["cleanup"]["temp_and_backup_files"]["total_count"],1);
    assert_eq!(result["snapshot"]["reused"],false);
    assert!(call("analyze_space",resume).is_err());
    let pin = &result["snapshot"]["id"];
    let inside = call("analyze_space",json!({"path":sub,"snapshot_id":pin})).unwrap();
    assert_eq!(inside["snapshot"]["id"],*pin);
    assert_eq!(inside["snapshot"]["reused"],true);
    assert_eq!(call("release_snapshot",json!({"snapshot_id":pin})).unwrap()["released"],true);
    assert!(call("analyze_space",json!({"path":sub,"snapshot_id":pin})).is_err());
}

#[test]
fn space_scan_release_refresh_cancellation_and_invalidation_discard_late_results() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ctx = context(tmp.path(), false);
    let root = ctx.allowed_roots[0].clone();
    let begin = |ctx: &ToolContext, refresh| {
        call_tool(ctx,"find_cleanup_candidates",&json!({"root":root,"wait_ms":0,"refresh":refresh})).unwrap()
    };
    for invalid in [json!(-1),json!(45_001),json!("10"),Value::Null] {
        assert!(call_tool(&ctx,"analyze_space",&json!({"path":root,"wait_ms":invalid})).is_err());
    }
    let first = begin(&ctx,false);
    let second = begin(&ctx,true);
    assert_ne!(first["scan_id"],second["scan_id"]);
    let resume = |ctx: &ToolContext, ticket: &Value| {
        call_tool(ctx,"find_cleanup_candidates",&ticket["continue_with"])
    };
    assert!(resume(&ctx,&first).is_err());
    let release = |id:&Value| call_tool(&ctx,"release_snapshot",&json!({"scan_id":id})).unwrap()["released"].clone();
    assert_eq!(release(&first["scan_id"]),false);
    assert_eq!(release(&second["scan_id"]),true);
    assert_eq!(release(&second["scan_id"]),false);
    assert!(resume(&ctx,&second).is_err());
    let cancelled = begin(&ctx,false);
    ctx.cancel.cancel();
    ctx.cancel = Cancel::default();
    assert!(resume(&ctx,&cancelled).is_err());
    let stale = begin(&ctx,false);
    ctx.space.invalidate();
    assert!(resume(&ctx,&stale).is_err());
    let fresh = begin(&ctx,false);
    let done = resume(&ctx,&fresh).unwrap();
    assert!(done.get("large_stale_files").is_some());
    assert!(done.get("top_entries").is_none());
    assert_eq!(done["snapshot"]["reused"], false);
}
