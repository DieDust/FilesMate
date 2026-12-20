use super::*;
use std::path::Path;
fn context(base: &Path) -> ToolContext {
    for part in ["data", "settings", "fixtures"] {
        fs::create_dir_all(base.join(part)).unwrap();
    }
    ToolContext {
        settings_dir: base.join("settings"),
        data_dir: base.join("data"),
        allowed_roots: vec![base.join("fixtures")],
        auth: policy::Session::default(),
        space: Default::default(),
        cancel: Default::default(),
        read_only: false,
    }
}
fn join(ctx: &ToolContext) {
    for t in ctx.auth.jobs.tasks.borrow_mut().drain(..) {
        t.join().unwrap()
    }
}
#[test]
fn preview_and_disabled_recycling_do_not_enqueue_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ctx = context(tmp.path());
    let path = ctx.allowed_roots[0].join("kept");
    fs::create_dir(&path).unwrap();
    for mode in [true, false] {
        ctx.read_only = mode;
        if mode {
            assert!(call(&ctx, "recycle_files", &json!({"paths":[path]})).is_err());
        }
        let preview = call(
            &ctx,
            "recycle_files",
            &json!({"paths":[path],"dry_run":true}),
        )
        .unwrap();
        assert_eq!(preview["results"][0]["status"], "planned_recycle");
        assert!(preview.get("job_id").is_none());
        assert!(
            call(
                &ctx,
                "recycle_files",
                &json!({"paths":[path],"dry_run":false})
            )
            .is_err()
        );
        if mode {
            assert!(call(&ctx, "operation_status", &json!({})).is_err());
            assert!(
                call(
                    &ctx,
                    "create_directory",
                    &json!({"paths":[path.join("never")]})
                )
                .is_err()
            );
        }
        assert!(ctx.auth.jobs.tasks.borrow().is_empty());
        assert!(!Store::new(&ctx).unwrap().dir.exists());
        assert!(path.exists() && !path.join("never").exists());
    }
}
#[test]
fn replay_returns_original_receipt_and_pages_are_stable_after_reconnect() {
    let tmp = tempfile::tempdir().unwrap();
    let mut ctx = context(tmp.path());
    ctx.auth.review_stub = true;
    let paths: Vec<_> = (0..3)
        .map(|n| ctx.allowed_roots[0].join(format!("文件夹{n}")))
        .collect();
    let args = json!({"paths":paths,"request_id":"one"});
    let first = call(&ctx, "create_directory", &args).unwrap();
    join(&ctx);
    assert!(paths.iter().all(|p| p.is_dir()));
    let ctx = context(tmp.path());
    let status = |offset| {
        call(
            &ctx,
            "operation_status",
            &json!({"job_id":first["job_id"],"offset":offset,"limit":2}),
        )
        .unwrap()
    };
    let page = status(0);
    assert_eq!(page["status"], "completed");
    assert_eq!(page["total_items"], 3);
    assert_eq!(page["next_offset"], 2);
    assert_eq!(page["result"]["results"][1]["path"], json!(paths[1]));
    let last = status(2);
    assert_eq!(last["result"]["results"].as_array().unwrap().len(), 1);
    assert!(last["next_offset"].is_null());
    assert!(call(&ctx, "operation_status", &json!({})).is_err());
    assert!(call(&ctx, "operation_status", &json!({"job_id":"../other"})).is_err());
    let other = tempfile::tempdir().unwrap();
    assert!(
        call(
            &context(other.path()),
            "operation_status",
            &json!({"job_id":first["job_id"]})
        )
        .is_err()
    );
    let again = call(&ctx, "create_directory", &args).unwrap();
    assert_eq!(again["job_id"], first["job_id"]);
    assert_eq!(again["reused"], true);
    assert_eq!(again["result"]["results"][0]["already_existed"], false);
    let conflict = call(
        &ctx,
        "create_directory",
        &json!({"paths":[paths[1]],"request_id":"one"}),
    )
    .unwrap_err();
    assert!(conflict.starts_with("MCP_REQUEST_CONFLICT"));
    assert!(ctx.auth.jobs.tasks.borrow().is_empty());
}
#[test]
fn abandoned_lease_cancels_before_commit_and_never_replays_after_commit() {
    for (initial, after) in [
        (State::Queued, "cancelled"),
        (State::PendingApproval, "cancelled"),
        (State::Running, "unknown"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = context(tmp.path());
        let store = Store::new(&ctx).unwrap();
        let args = json!({"paths":[ctx.allowed_roots[0].join("never")]});
        let id = access::nonce().unwrap();
        let lease = store.lease(&id).unwrap().unwrap();
        let row = Record {
            id: id.clone(),
            tool: "create_directory".into(),
            fingerprint: fingerprint("create_directory", &args),
            request: None,
            state: initial,
            count: Some(1),
            updated: now(),
            receipt: false,
        };
        store.save(None, &[row.clone()]).unwrap();
        let w = Writer {
            store,
            row,
            turn: None,
            ack: None,
            _lease: lease,
        };
        let view = || call(&ctx, "operation_status", &json!({"job_id":id})).unwrap();
        assert_eq!(view()["status"], json!(initial));
        let duplicate = call(&ctx, "create_directory", &args).unwrap();
        assert_eq!(duplicate["reused"], true);
        assert_eq!(duplicate["job_id"], id);
        // A separate, non-interactive job no longer has to wait for this prompt.
        let mut simultaneous = context(tmp.path());
        simultaneous.auth.review_stub = true;
        let other = simultaneous.allowed_roots[0].join("other");
        let job = call(&simultaneous, "create_directory", &json!({"paths":[other]})).unwrap();
        join(&simultaneous);
        assert_ne!(job["job_id"], id);
        assert!(other.is_dir());
        assert_eq!(view()["status"], json!(initial));
        drop(w);
        assert_eq!(view()["status"], after);
        if initial == State::Running {
            assert_eq!(
                call(&ctx, "create_directory", &args).unwrap()["status"],
                "unknown"
            );
        }
        assert!(!ctx.allowed_roots[0].join("never").exists());
    }
}
#[test]
fn recycle_is_order_independent_and_kept_or_uncertain_items_are_not_success() {
    let a = json!({"paths":["a","b"],"dry_run":false,"request_id":"x"});
    let b = json!({"paths":["b","a"],"dry_run":false,"request_id":"y"});
    assert!(asynchronous("recycle_files", &a));
    assert!(!asynchronous("recycle_files", &json!({"paths":["a"]})));
    assert_eq!(
        fingerprint("recycle_files", &a),
        fingerprint("recycle_files", &b)
    );
    assert_ne!(
        fingerprint("batch_rename", &a),
        fingerprint("batch_rename", &b)
    );
    for (value, state) in [
        (json!({"results":[{"status":"recycled"}]}), State::Completed),
        (
            json!({"results":[{"status":"recycled"},{"status":"excluded_by_user"}]}),
            State::Partial,
        ),
        (
            json!({"results":[{"status":"recycled"},{"status":"unknown"}]}),
            State::Unknown,
        ),
        (
            json!({"items":[{"status":"skipped_conflict"}]}),
            State::Failed,
        ),
        (
            json!({"results":[{"ok":true},{"ok":false}]}),
            State::Partial,
        ),
    ] {
        assert_eq!(classify(&value), state);
    }
}
