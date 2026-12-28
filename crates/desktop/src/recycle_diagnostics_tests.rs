use super::*;
use fm_settings::localization::{Language, format_at, lookup};

#[::core::prelude::v1::test]
fn recycle_diagnostics_messages_are_available_in_every_language() {
    for lang in Language::ALL {
        for key in [
            "operation.recycle.removable_retained",
            "operation.recycle.removable_warning",
            "operation.permanent_delete",
            "operation.permanent_delete_cancelled",
            "operation.recycle.confirm_many",
            "operation.recycle.confirm_one",
            "debug.recycle.event",
            "debug.recycle.share",
            "debug.recycle.empty",
            "debug.recycle.export_failed",
        ] {
            let s = lookup(lang, key).unwrap();
            assert!(!s.is_empty() && s != key);
        }
        assert!(
            lookup(lang, "debug.recycle.share")
                .unwrap()
                .contains("recycle-diagnostics.json")
        );
        assert!(
            format_at(
                lang,
                "debug.recycle.export_failed",
                &[("err", "test-123".into())]
            )
            .contains("test-123")
        );
    }
}

// Uses the real Windows Shell on a file that cannot be removed while held.
// Run separately because the debug flag and current UI language are process-wide.
#[::core::prelude::v1::test]
#[ignore = "isolated Windows Shell test, run alone with --ignored --test-threads=1"]
fn recycle_diagnostics_real_locked_file_and_private_export() {
    use fm_contracts::{
        Cancel, CommandOrigin, ConflictChoice, FileCommand, FileRequest, ItemState,
        OPERATION_SCHEMA, OperationIntent, OperationKind,
    };
    use fm_operations::coordinator::Coordinator;
    use std::os::windows::fs::OpenOptionsExt;
    let root = std::env::temp_dir().join(format!("fm-usb-diag-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let src = root.join("PrivateSource");
    fs::create_dir(&src).unwrap();
    let path = src.join("PrivateNeverExport.jar");
    fs::write(&path, b"never export data").unwrap();
    let _lock = OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(&path)
        .unwrap();
    let mut c = Coordinator::new(vec![root.clone()], &root.join("history.jsonl")).unwrap();
    let req = FileRequest {
        schema: OPERATION_SCHEMA,
        command: FileCommand::Recycle,
        captured: OperationIntent {
            id: 100,
            origin: CommandOrigin::Menu,
            kind: OperationKind::Move,
            sources: vec![fm_platform_windows::locate(&path).unwrap()],
            target: fm_platform_windows::locate(&src).unwrap(),
        },
    };
    init();
    clear_events();
    assert!(!is_debug_mode());
    recycle_gate(98, "unconfirmed_history");
    assert!(recycle_report()["records"].as_array().unwrap().is_empty());
    let prev = fm_settings::localization::current();
    recorder().lock().unwrap().log_path = Some(root.join("test.log"));
    DEBUG_MODE.store(true, Ordering::Release);
    let reply = c.run(&req, &Cancel::default(), |_| {}, |_| ConflictChoice::Cancel);
    assert_eq!(fs::read(&path).unwrap(), b"never export data");
    assert!(
        matches!(reply.items[0].state, ItemState::Failed(_)),
        "{reply:?}"
    );
    recycle_gate(101, "unconfirmed_history");
    let records = recycle_report()["records"].clone();
    println!("isolated Windows diagnostic: {records}");
    assert_eq!(records[0]["status"], "failed");
    assert_eq!(records[0]["failed_step"], "recycle_item");
    assert_eq!(records[0]["original_check"], "intact");
    assert_eq!(records[0]["writes_paused"], false);
    assert_eq!(
        records[0]["access_after_failure"]["delete"]["win32_error"],
        32
    );
    assert!(records[0]["volume"]["filesystem"].is_string());
    assert_eq!(records[1]["status"], "blocked");
    assert_eq!(records[1]["attempted"], false);
    for lang in Language::ALL {
        fm_settings::localization::set_current(lang);
        for masked in [false, true] {
            let out = export_report_to(&root.join(format!("{}-{masked}", lang.tag())), masked, &[])
                .unwrap();
            let text = fs::read_to_string(out.join("recycle-diagnostics.json")).unwrap();
            for marker in [
                "PrivateSource",
                "PrivateNeverExport",
                ".jar",
                "never export data",
                "fm-usb-diag-",
                "serial",
                "C:",
            ] {
                assert!(!text.contains(marker));
            }
            let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(doc["records"], records);
            assert!(
                fs::read_to_string(out.join("SUMMARY.md"))
                    .unwrap()
                    .contains(tr("debug.recycle.share"))
            );
        }
    }
    for i in 0..140 {
        recycle_gate(i, "unconfirmed_history");
    }
    assert_eq!(recycle_report()["records"].as_array().unwrap().len(), 128);
    clear_events();
    for lang in Language::ALL {
        fm_settings::localization::set_current(lang);
        let dir = export_report_to(&root.join(lang.tag()), true, &[]).unwrap();
        assert!(
            fs::read_to_string(dir.join("SUMMARY.md"))
                .unwrap()
                .contains(tr("debug.recycle.empty"))
        );
    }
    fm_settings::localization::set_current(prev);
    set_debug_mode(false);
    drop(c);
    drop(_lock);
    fs::remove_dir_all(root).unwrap();
}
