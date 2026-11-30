use super::*;
use std::fs::FileTimes;

#[test]
fn same_file_under_replaced_parent_is_rejected() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let r = receipt(&p);
    let parent = f.source.path.parent().unwrap();
    let parked = f.root.join("parked-parent");
    fs::rename(parent, &parked).unwrap();
    fs::create_dir(parent).unwrap();
    fs::rename(parked.join("original.txt"), &f.source.path).unwrap();
    assert_eq!(platform::locate(&f.source.path).unwrap().id, f.source.id);
    let review = store.review(p, r, &Cancel::default()).unwrap();
    assert_eq!(review.reason, ReviewReason::SourceNotVerified);
    assert!(!review.cleanup_enabled());
    f.original();
}

#[test]
fn journal_transplant_from_another_owned_store_is_rejected() {
    let a = Fixture::new();
    let b = Fixture::new();
    let mut store_a = a.store();
    let mut store_b = b.store();
    let p = a.prepare(&mut store_a);
    let id = p.id;
    drop(p);
    let p = b.prepare(&mut store_b);
    assert_eq!(p.id, id);
    drop(p);
    drop(store_a);
    drop(store_b);
    let bytes = fs::read(journal_path(&a, id)).unwrap();
    fs::write(journal_path(&b, id), &bytes).unwrap();
    let reviews = b.store().recovery_reviews().unwrap();
    assert!(!reviews[0].valid);
    assert_eq!(fs::read(journal_path(&b, id)).unwrap(), bytes);
    a.original();
    b.original();
}

#[test]
fn journal_write_failure_poisoning_never_changes_source() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let id = p.id;
    let r = receipt(&p);
    let path = journal_path(&f, id);
    let bytes = fs::read(&path).unwrap();
    let original_permissions = fs::metadata(&path).unwrap().permissions();
    let mut readonly = original_permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert!(store.review(p, r, &Cancel::default()).is_err());
    fs::set_permissions(&path, original_permissions).unwrap();
    assert!(
        store
            .prepare(
                1,
                &f.scope(),
                std::slice::from_ref(&f.source),
                &Cancel::default()
            )
            .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
    f.original();
}

#[test]
fn oversized_durable_record_is_rejected_before_file_creation() {
    let f = Fixture::new();
    let mut store = f.store();
    let fake = LocatedFile {
        id: f.source.id,
        path: PathBuf::from("x".repeat(1100 * 1024)),
    };
    assert!(store.start(1, &[fake]).is_err());
    assert!(store.recovery_reviews().unwrap().is_empty());
    f.original();
}
static FIXTURES: AtomicU64 = AtomicU64::new(1);

struct Fixture {
    root: PathBuf,
    profile: LocatedFile,
    source: LocatedFile,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::var_os("FM_NATIVE_MOVE_PREP_FIXTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join("FilesMate-native-move-preparation-tests")
            });
        fs::create_dir_all(&base).unwrap();
        let root = base.join(format!(
            "owned-{}-{}-{}",
            std::process::id(),
            FIXTURES.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("profile")).unwrap();
        fs::create_dir(root.join("source")).unwrap();
        fs::write(root.join("source/original.txt"), b"owned original bytes").unwrap();
        Self {
            profile: platform::locate(&root.join("profile")).unwrap(),
            source: platform::locate(&root.join("source/original.txt")).unwrap(),
            root,
        }
    }
    fn scope(&self) -> ExecutionScope {
        ExecutionScope::Isolated(vec![self.root.clone()])
    }
    fn store(&self) -> Store {
        Store::open(&self.profile).unwrap()
    }
    fn prepare(&self, store: &mut Store) -> Prepared {
        store
            .prepare(
                7,
                &self.scope(),
                std::slice::from_ref(&self.source),
                &Cancel::default(),
            )
            .unwrap()
    }
    fn original(&self) {
        assert_eq!(
            fs::read(&self.source.path).unwrap(),
            b"owned original bytes"
        );
        assert_eq!(
            platform::locate(&self.source.path).unwrap().id,
            self.source.id
        );
    }
}
fn receipt(p: &Prepared) -> Receipt {
    Receipt {
        capture_id: p.id,
        sources: p.snapshots.iter().map(|s| s.source.clone()).collect(),
        returned: 0x40100,
        effect: 2,
        performed: Some(2),
        logical: Some(2),
        paste_succeeded: Some(2),
        completion: Completion::Ended {
            result: 0,
            effect: 2,
        },
        feedback_conflict: false,
        source_cleanup_rejected: false,
    }
}
fn journal_path(f: &Fixture, id: u64) -> PathBuf {
    f.profile
        .path
        .join("native-move-preparation-v1")
        .join(format!("move-{id:016x}.jsonl"))
}

#[test]
fn matching_review_and_restart_never_enable_cleanup() {
    let f = Fixture::new();
    let before =
        platform::source_snapshot::read(&platform::source_lease(&f.source.path, false).unwrap())
            .unwrap();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let id = p.id;
    assert_eq!(
        p.snapshots()[0].sha256,
        <[u8; 32]>::from(Sha256::digest(b"owned original bytes"))
    );
    assert_eq!(p.snapshots()[0].facts, before);
    let r = receipt(&p);
    let review = store.review(p, r, &Cancel::default()).unwrap();
    assert_eq!(review.reason, ReviewReason::PlanningOnly);
    assert!(review.receipt_confirmed && review.content_matches);
    assert!(!review.cleanup_enabled());
    drop(store);
    let reopened = f.store();
    let reviews = reopened.recovery_reviews().unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].capture_id, id);
    assert_eq!(reviews[0].phase, "Reviewed");
    assert!(reviews[0].valid);
    assert!(!reviews[0].cleanup_enabled && !reviews[0].automatic_recovery_enabled);
    assert_eq!(
        platform::source_snapshot::read(&platform::source_lease(&f.source.path, false).unwrap())
            .unwrap(),
        before
    );
    f.original();
}

#[test]
fn same_identity_size_and_modified_time_still_detect_content_edit() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let r = receipt(&p);
    let time = fs::metadata(&f.source.path).unwrap().modified().unwrap();
    fs::write(&f.source.path, b"OWNED original bytes").unwrap();
    File::options()
        .write(true)
        .open(&f.source.path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
    assert_eq!(platform::locate(&f.source.path).unwrap().id, f.source.id);
    assert_eq!(
        fs::metadata(&f.source.path).unwrap().modified().unwrap(),
        time
    );
    let review = store.review(p, r, &Cancel::default()).unwrap();
    assert_eq!(review.reason, ReviewReason::SourceNotVerified);
    assert!(!review.content_matches && !review.cleanup_enabled());
    assert_eq!(fs::read(&f.source.path).unwrap(), b"OWNED original bytes");
}

#[test]
fn replacement_identity_and_missing_source_are_preserved_for_manual_review() {
    for replace in [false, true] {
        let f = Fixture::new();
        let mut store = f.store();
        let p = f.prepare(&mut store);
        let r = receipt(&p);
        let parked = f.root.join("source/parked-original.txt");
        fs::rename(&f.source.path, &parked).unwrap();
        if replace {
            fs::write(&f.source.path, b"owned original bytes").unwrap();
        }
        let review = store.review(p, r, &Cancel::default()).unwrap();
        assert_eq!(review.reason, ReviewReason::SourceNotVerified);
        assert!(!review.cleanup_enabled());
        assert_eq!(fs::read(parked).unwrap(), b"owned original bytes");
        assert_eq!(f.source.path.exists(), replace);
        drop(store);
        assert!(f.store().recovery_reviews().unwrap()[0].valid);
        assert_eq!(f.source.path.exists(), replace);
    }
}

#[test]
fn read_lease_denies_write_and_rename_then_releases() {
    let f = Fixture::new();
    let _parents = authorization::Capture::external(std::slice::from_ref(&f.source)).unwrap();
    let owned = OwnedSource::open(&f.source, LIMITS).unwrap();
    assert!(File::options().write(true).open(&f.source.path).is_err());
    assert!(fs::rename(&f.source.path, f.root.join("source/renamed.txt")).is_err());
    drop(owned);
    assert!(File::options().write(true).open(&f.source.path).is_ok());
    f.original();
}

#[test]
fn directory_hardlink_and_alternate_stream_are_rejected() {
    for kind in 0..3 {
        let f = Fixture::new();
        let mut store = f.store();
        let source = match kind {
            0 => platform::locate(f.source.path.parent().unwrap()).unwrap(),
            1 => {
                fs::hard_link(&f.source.path, f.root.join("source/hardlink.txt")).unwrap();
                f.source.clone()
            }
            _ => {
                let mut path = f.source.path.as_os_str().to_os_string();
                path.push(":owned-stream");
                fs::write(PathBuf::from(path), b"ads").unwrap();
                f.source.clone()
            }
        };
        assert!(
            store
                .prepare(8, &f.scope(), &[source], &Cancel::default())
                .is_err()
        );
        assert_eq!(store.recovery_reviews().unwrap()[0].phase, "Started");
        f.original();
    }
}

#[test]
fn duplicate_outside_root_and_byte_budgets_reject_without_source_changes() {
    let f = Fixture::new();
    let mut store = f.store();
    assert!(
        store
            .prepare(
                1,
                &f.scope(),
                &[f.source.clone(), f.source.clone()],
                &Cancel::default()
            )
            .is_err()
    );
    let wrong_scope = ExecutionScope::Isolated(vec![f.profile.path.clone()]);
    assert!(
        store
            .prepare(
                2,
                &wrong_scope,
                std::slice::from_ref(&f.source),
                &Cancel::default()
            )
            .is_err()
    );
    assert!(
        store
            .prepare_with_limits(
                3,
                &f.scope(),
                std::slice::from_ref(&f.source),
                &Cancel::default(),
                Limits {
                    files: 1,
                    per_file: 1,
                    total: 1
                }
            )
            .is_err()
    );
    let second = f.root.join("source/second.txt");
    fs::write(&second, b"owned original bytes").unwrap();
    assert!(
        store
            .prepare_with_limits(
                4,
                &f.scope(),
                &[f.source.clone(), platform::locate(&second).unwrap()],
                &Cancel::default(),
                Limits {
                    files: 2,
                    per_file: 20,
                    total: 21
                }
            )
            .is_err()
    );
    assert!(
        store
            .recovery_reviews()
            .unwrap()
            .iter()
            .all(|r| r.phase == "Started")
    );
    f.original();
}

#[test]
fn count_and_cancel_are_bounded_before_journal_creation() {
    let f = Fixture::new();
    let mut store = f.store();
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(
        store
            .prepare(1, &f.scope(), std::slice::from_ref(&f.source), &cancel)
            .is_err()
    );
    assert!(
        store
            .prepare(
                2,
                &f.scope(),
                &vec![f.source.clone(); 17],
                &Cancel::default()
            )
            .is_err()
    );
    assert!(store.recovery_reviews().unwrap().is_empty());
    f.original();
}

#[test]
fn cancelled_hash_and_cancelled_review_do_not_grant_readiness() {
    let f = Fixture::new();
    let mut owned = OwnedSource::open(&f.source, LIMITS).unwrap();
    let cancel = Cancel::default();
    cancel.cancel();
    assert_eq!(
        owned.snapshot(&cancel).unwrap_err().kind(),
        io::ErrorKind::Interrupted
    );
    drop(owned);
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let r = receipt(&p);
    assert_eq!(
        store.review(p, r, &cancel).unwrap().reason,
        ReviewReason::Cancelled
    );
    f.original();
}

#[test]
fn target_protocol_matrix_preserves_sources() {
    // Each case is a separate durable capture; unconfirmed target reports cannot reach a content-ready review.
    let f = Fixture::new();
    let mut store = f.store();
    for case in 0..18 {
        let p = f.prepare(&mut store);
        let mut r = receipt(&p);
        match case {
            0 => r.returned = 0x40101,
            1 => r.effect = 1,
            2 => r.performed = None,
            3 => r.performed = Some(0),
            4 => r.logical = Some(1),
            5 => r.paste_succeeded = Some(0),
            6 => r.feedback_conflict = true,
            7 => r.source_cleanup_rejected = true,
            8 => r.completion = Completion::TimedOut,
            9 => r.completion = Completion::WaitingCancelled,
            10 => r.completion = Completion::ProtocolError,
            11 => {
                r.completion = Completion::Ended {
                    result: -1,
                    effect: 2,
                }
            }
            12 => {
                r.completion = Completion::Ended {
                    result: 0,
                    effect: 0,
                }
            }
            13 => r.capture_id += 1,
            14 => r.sources.clear(),
            15 => r.sources[0].id.object ^= 1,
            16 => r.effect = 3,
            _ => r.returned = -1,
        }
        let review = store.review(p, r, &Cancel::default()).unwrap();
        assert_eq!(
            review.reason,
            ReviewReason::ReceiptUnconfirmed,
            "case {case}"
        );
        assert!(!review.receipt_confirmed && !review.content_matches && !review.cleanup_enabled());
        f.original();
    }
}

#[test]
fn synchronous_complete_report_is_planning_only_and_native_strings_are_ignored() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let outcome = platform::native_drag::Outcome {
        returned: 0x40100,
        effect: 2,
        performed: Some(2),
        logical: None,
        paste_succeeded: None,
        completion: platform::native_drag::Completion::Synchronous,
        feedback_conflict: false,
        source_cleanup_rejected: false,
        sources: vec![(f.source.clone(), "Unchanged".into())],
    };
    let r = Receipt::from_outcome(p.capture_id(), &outcome);
    fs::write(&f.source.path, b"modified fixture").unwrap();
    let review = store.review(p, r, &Cancel::default()).unwrap();
    assert!(review.receipt_confirmed);
    assert_eq!(review.reason, ReviewReason::SourceNotVerified);
    assert!(!review.cleanup_enabled());
}

#[test]
fn live_writer_is_exclusive_and_prepared_capture_is_bound_to_store() {
    let f = Fixture::new();
    let mut store = f.store();
    assert!(Store::open(&f.profile).is_err());
    let other = Fixture::new();
    let mut other_store = other.store();
    let p = f.prepare(&mut store);
    let r = receipt(&p);
    assert!(other_store.review(p, r, &Cancel::default()).is_err());
    assert!(other_store.recovery_reviews().unwrap().is_empty());
    f.original();
    other.original();
}

#[test]
fn started_and_captured_records_survive_without_automatic_action() {
    let f = Fixture::new();
    let mut store = f.store();
    assert!(
        store
            .prepare(
                1,
                &ExecutionScope::Isolated(vec![]),
                std::slice::from_ref(&f.source),
                &Cancel::default()
            )
            .is_err()
    );
    let p = f.prepare(&mut store);
    drop(p);
    drop(store);
    let reviews = f.store().recovery_reviews().unwrap();
    assert_eq!(reviews.len(), 2);
    assert_eq!(reviews[0].phase, "Started");
    assert_eq!(reviews[1].phase, "Captured");
    assert!(
        reviews
            .iter()
            .all(|r| r.valid && !r.cleanup_enabled && !r.automatic_recovery_enabled)
    );
    f.original();
}

#[test]
fn torn_corrupt_future_schema_and_reordered_journals_require_review_without_repair() {
    for mode in 0..4 {
        let f = Fixture::new();
        let mut store = f.store();
        let p = f.prepare(&mut store);
        let id = p.id;
        drop(p);
        drop(store);
        let path = journal_path(&f, id);
        let mut bytes = fs::read(&path).unwrap();
        match mode {
            0 => {
                bytes.pop();
            }
            1 => {
                let index = bytes.iter().position(|b| *b == b'7').unwrap();
                bytes[index] = b'8';
            }
            _ => {
                let mut lines = bytes
                    .split(|b| *b == b'\n')
                    .filter(|l| !l.is_empty())
                    .map(|l| l.to_vec())
                    .collect::<Vec<_>>();
                let mut envelope: serde_json::Value = serde_json::from_slice(&lines[0]).unwrap();
                envelope["body"][if mode == 2 { "schema" } else { "index" }] =
                    serde_json::json!(99);
                lines[0] = serde_json::to_vec(&envelope).unwrap();
                bytes = lines.join(&b'\n');
                bytes.push(b'\n');
            }
        }
        fs::write(&path, &bytes).unwrap();
        let mut reopened = f.store();
        let review = &reopened.recovery_reviews().unwrap()[0];
        assert!(!review.valid && !review.cleanup_enabled && !review.automatic_recovery_enabled);
        assert!(
            reopened
                .prepare(
                    9,
                    &f.scope(),
                    std::slice::from_ref(&f.source),
                    &Cancel::default()
                )
                .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), bytes);
        f.original();
    }
}

#[test]
fn unowned_directory_and_unknown_entries_are_never_repermissioned_or_deleted() {
    let f = Fixture::new();
    let path = f.profile.path.join("native-move-preparation-v1");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("user-owned.txt"), b"keep").unwrap();
    assert!(Store::open(&f.profile).is_err());
    assert_eq!(fs::read(path.join("user-owned.txt")).unwrap(), b"keep");
    let owned = Fixture::new();
    drop(owned.store());
    let path = owned
        .profile
        .path
        .join("native-move-preparation-v1/unrecognized.txt");
    fs::write(&path, b"keep").unwrap();
    assert!(Store::open(&owned.profile).is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
    f.original();
    owned.original();
}

#[test]
fn ownership_marker_is_bound_to_directory_and_profile_identity() {
    let f = Fixture::new();
    drop(f.store());
    let marker = f.profile.path.join("native-move-preparation-v1/owner.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    value["schema"] = serde_json::json!(999);
    let bytes = serde_json::to_vec(&value).unwrap();
    fs::write(&marker, &bytes).unwrap();
    assert!(Store::open(&f.profile).is_err());
    assert_eq!(fs::read(marker).unwrap(), bytes);
    f.original();
}

#[test]
fn terminal_records_reject_duplicate_reports_and_store_capacity_is_bounded() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    let id = p.id;
    let r = receipt(&p);
    store.review(p, r.clone(), &Cancel::default()).unwrap();
    assert!(
        store
            .append(id, journal::Event::TargetReported { receipt: r })
            .is_err()
    );
    for _ in 1..64 {
        let p = f.prepare(&mut store);
        drop(p);
    }
    assert!(
        store
            .prepare(
                7,
                &f.scope(),
                std::slice::from_ref(&f.source),
                &Cancel::default()
            )
            .is_err()
    );
    assert_eq!(store.recovery_reviews().unwrap().len(), 64);
    f.original();
}

#[test]
fn missing_source_is_not_opened_or_restored_during_restart_review() {
    let f = Fixture::new();
    let mut store = f.store();
    let p = f.prepare(&mut store);
    drop(p);
    drop(store);
    let parked = f.root.join("parked-original.txt");
    fs::rename(&f.source.path, &parked).unwrap();
    let reopened = f.store();
    assert!(reopened.recovery_reviews().unwrap()[0].valid);
    assert!(!f.source.path.exists());
    assert_eq!(fs::read(parked).unwrap(), b"owned original bytes");
}

#[test]
#[ignore = "Requires an explicitly owned fixture root on another fixed local source volume"]
fn mixed_real_source_volumes_are_rejected_without_moving_either_file() {
    let f = Fixture::new();
    let base = PathBuf::from(
        std::env::var_os("FM_NATIVE_MOVE_PREP_CROSS_FIXTURES")
            .expect("explicit second-volume fixture root"),
    );
    assert!(base.is_dir());
    let path = base.join(format!(
        "owned-native-prep-{}-{}.txt",
        std::process::id(),
        FIXTURES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    file.write_all(b"owned cross-volume fixture").unwrap();
    drop(file);
    let second = platform::locate(&path).unwrap();
    assert_ne!(f.source.id.volume, second.id.volume);
    let scope = ExecutionScope::Isolated(vec![f.root.clone(), base]);
    let mut store = f.store();
    assert!(
        store
            .prepare(
                1,
                &scope,
                &[f.source.clone(), second.clone()],
                &Cancel::default()
            )
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"owned cross-volume fixture");
    assert_eq!(platform::locate(&path).unwrap().id, second.id);
    f.original();
}
