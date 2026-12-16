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
