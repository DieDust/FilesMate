//! Real Windows child-process termination and native VFS failure evidence.
//! This proves controlled process crash/API-fault behavior, not power-loss safety.
use crate::{capacity_runtime::compact::Limits, capacity_vfs::faults,
    compact_persistent_store::{Failure, OwnedStore, ReceiptCapture, RecoveryReceipt},
    guarded_sql::IoPhase};
use filesmate_compact_index_slice::{self as core, durable::{DurableState, Namespace,
    PublishedToken, Start, State, Terminal}, Entry, Metadata, SnapshotEntry,
    Token, TransactionEnd, TransactionPhase, Verification};
use serde_json::{json, Value};
use std::{collections::BTreeMap, ffi::OsStr, fs::{self, File, OpenOptions},
    io::Write, os::windows::process::CommandExt, path::{Path, PathBuf}, process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH}};

const CHILD: &str = "compact_durable_recovery_tests::durable_recovery_child";
const MAIN: &str = "compact-r6.sqlite";
const LOGICAL: i64 = 17;
const OLD_EPOCH: i64 = 41;
const NEW_EPOCH: i64 = 42;
const OLD_NAMES: [&str; 3] = ["old-alpha.txt", "old-beta.txt", "old-gamma.txt"];
const NEW_NAMES: [&str; 4] = ["new-one.txt", "new-two.txt", "new-three.txt", "new-four.txt"];

fn limits() -> Limits {
    Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(512 * 1024 * 1024), max_batch_bytes: 1024 * 1024 }
}
fn fixture(label: &str) -> PathBuf {
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
        .expect("explicit owned fixture root required"));
    crate::read_scope::path_shape(&base).unwrap();
    assert!(base.is_absolute() && base.is_dir());
    let root = base.join(format!("compact-r7-{label}-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("unrelated-sentinel"), b"retained, never adopted").unwrap();
    eprintln!("R7_RECOVERY_FIXTURE {}", root.display());
    root
}
fn child_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("FM_R7_CHILD_ROOT").expect("supervisor root"));
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap())
        .canonicalize().unwrap();
    let canonical = root.canonicalize().unwrap();
    assert!(canonical != base && canonical.starts_with(&base));
    assert!(fs::symlink_metadata(&root).unwrap().is_dir());
    crate::read_scope::path_shape(&root).unwrap();
    root
}
fn run_child(root: &Path, mode: &str, scenario: u8) -> Output {
    let output = Command::new(std::env::current_exe().unwrap())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW; remains in the supervisor's job.
        .args(["--exact", CHILD, "--ignored", "--nocapture", "--test-threads=1"])
        .env("FM_R7_CHILD_ROOT", root).env("FM_R7_CHILD_MODE", mode)
        .env("FM_R7_SCENARIO", scenario.to_string()).output().unwrap();
    eprintln!("R7_CHILD mode={mode} scenario={scenario} status={}\n{}\n{}",
        output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    output
}
fn read_json(path: &Path) -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() }
fn write_synced(path: &Path, value: &Value) {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(&serde_json::to_vec_pretty(value).unwrap()).unwrap();
    file.write_all(b"\n").unwrap();
    file.flush().unwrap();
    file.sync_all().unwrap();
}
fn metadata(dir: bool, ordinal: u64) -> Metadata {
    Metadata { is_dir: dir, is_link: false, size: if dir { 0 } else { 700 + ordinal },
        modified: u64::MAX - 100 - ordinal, created: Some(ordinal), accessed: None,
        attributes: Some(if dir { 16 } else { 32 }) }
}
fn input(name: &str, ordinal: u64) -> SnapshotEntry {
    let mut file_id = [0u8; 16];
    file_id[..8].copy_from_slice(&ordinal.to_le_bytes()); file_id[15] = 0x79;
    SnapshotEntry { components: vec![name.encode_utf16().collect()], display_name: name.into(),
        file_id, metadata: metadata(false, ordinal), verification: Verification::DirectorySnapshot }
}
fn entries(names: &[&str], first: u64) -> Vec<SnapshotEntry> {
    names.iter().enumerate().map(|(n, name)| input(name, first + n as u64)).collect()
}
fn anchor(root: &Path) -> Vec<u16> { root.join("private-source").to_string_lossy().encode_utf16().collect() }
fn create(root: &Path) -> OwnedStore {
    let mut store = OwnedStore::create(root, OsStr::new("owned"), limits()).unwrap();
    let initial = store.register_namespace(LOGICAL, Namespace { anchor: anchor(root),
        volume: 0x1020304050607080, file_id: [0x53; 16] }).unwrap();
    assert_eq!(initial.state, State::Unknown); assert!(initial.published.is_none());
    assert_eq!((initial.last_epoch, initial.publication_revision, initial.state_revision), (0, 0, 0));
    store
}
fn publish_old(store: &mut OwnedStore) -> PublishedToken {
    let cap = store.begin_generation(LOGICAL, OLD_EPOCH, metadata(true, 0),
        Verification::HandleVerified, Start::ExplicitRebuild).unwrap();
    let cap = store.append_generation(&cap, &entries(&OLD_NAMES, 10)).unwrap();
    let state = store.finish_generation(&cap, Terminal::Complete, 0).unwrap();
    assert_eq!((state.last_epoch, state.publication_revision, state.state_revision), (OLD_EPOCH, 1, 2));
    state.published.unwrap()
}
fn token_json(token: &Token) -> Value {
    json!({"store_identity":token.store_identity,"root":token.root,"epoch":token.epoch,
        "journal":token.journal,"next_usn":token.next_usn,"revision":token.revision})
}
fn published_json(token: &PublishedToken) -> Value {
    json!({"logical_id":token.logical_id,"generation":token.generation,
        "publication_revision":token.publication_revision,"token":token_json(&token.token)})
}
fn old_token(value: &Value) -> Option<PublishedToken> {
    if value.is_null() { return None; }
    let t = &value["token"];
    Some(PublishedToken { logical_id: value["logical_id"].as_i64().unwrap(),
        generation: value["generation"].as_i64().unwrap(),
        publication_revision: value["publication_revision"].as_i64().unwrap(),
        token: Token { store_identity: serde_json::from_value(t["store_identity"].clone()).unwrap(),
            root: t["root"].as_i64().unwrap(), epoch: t["epoch"].as_i64().unwrap(),
            journal: t["journal"].as_u64().unwrap(), next_usn: t["next_usn"].as_i64().unwrap(),
            revision: t["revision"].as_i64().unwrap() } })
}
fn crash(root: &Path, scenario: u8, capture: &ReceiptCapture,
    old: Option<&PublishedToken>, point: &str, fault: Option<Value>) -> ! {
    // Only metadata/file I/O here. In particular, no SQL or recursive writer gate.
    let receipt = capture.capture().unwrap();
    write_synced(&root.join("writer-proof.json"), &json!({"scenario":scenario,
        "writer_pid":std::process::id(),"receipt":receipt,
        "old":old.map(published_json),"point":point,"fault":fault}));
    write_synced(&root.join("exit-marker.json"), &json!({"scenario":scenario,
        "writer_pid":std::process::id(),"proof_flushed":true,"exit_code":70 + scenario}));
    println!("R7_PROCESS_EXIT scenario={scenario} point={point} proof_flushed=true skip_rust_drop=true");
    std::io::stdout().flush().unwrap();
    // Controlled child termination, not unwind/Drop, delay, or external kill.
    std::process::exit(i32::from(70 + scenario))
}
fn post_close_quarantine_exit(root: &Path, receipt: RecoveryReceipt,
    old: &PublishedToken, fault: Value) -> ! {
    // Distinct from the skip-Drop crash windows: the native owner has already
    // closed, then metadata was recaptured, then every capture pin was released.
    // This receipt describes the post-close filesystem, not pre-close sidecars.
    write_synced(&root.join("writer-proof.json"), &json!({"scenario":10,
        "writer_pid":std::process::id(),"receipt":receipt,"old":published_json(old),
        "point":"post-native-close-quarantine","fault":fault}));
    write_synced(&root.join("exit-marker.json"), &json!({"scenario":10,
        "writer_pid":std::process::id(),"proof_flushed":true,"exit_code":80,
        "owner_native_close_completed":true,"receipt_captured_after_close":true}));
    println!("R7_PROCESS_EXIT scenario=10 point=post-native-close-quarantine proof_flushed=true owner_native_close_completed=true");
    std::io::stdout().flush().unwrap();
    std::process::exit(80)
}
fn writer(root: &Path, scenario: u8) {
    let mut store = create(root);
    if scenario == 1 {
        let cap = store.begin_generation(LOGICAL, OLD_EPOCH, metadata(true, 0),
            Verification::HandleVerified, Start::ExplicitRebuild).unwrap();
        store.append_generation(&cap, &entries(&NEW_NAMES[..2], 20)).unwrap();
        crash(root, scenario, &store.receipt_capture().unwrap(), None, "unpublished-batch-committed", None);
    }
    let old = publish_old(&mut store);
    if scenario == 9 {
        let identity = store.identity().unwrap();
        let receipt = store.close_with_receipt().unwrap();
        write_synced(&root.join("writer-proof.json"), &json!({"scenario":scenario,
            "writer_pid":std::process::id(),"receipt":receipt,"old":published_json(&old),
            "point":"clean-close","identity":identity,"fault":null}));
        return;
    }
    let cap = store.begin_generation(LOGICAL, NEW_EPOCH, metadata(true, 0),
        Verification::HandleVerified, Start::ExplicitRebuild).unwrap();
    let cap = store.append_generation(&cap, &entries(&NEW_NAMES[..2], 20)).unwrap();
    let capture = store.receipt_capture().unwrap();
    if scenario == 5 {
        let root = root.to_path_buf();
        let _hook = core::fault_injection::install(move |point| {
            if point == core::fault_injection::Point::AppendBeforeCommit {
                crash(&root, scenario, &capture, Some(&old), "append-before-commit", None);
            }
        }).unwrap();
        store.append_generation(&cap, &entries(&NEW_NAMES[2..], 22)).unwrap();
        panic!("append exit hook did not fire");
    }
    let cap = store.append_generation(&cap, &entries(&NEW_NAMES[2..], 22)).unwrap();
    if scenario == 2 {
        crash(root, scenario, &capture, Some(&old), "last-batch-committed-before-publication", None);
    }
    if scenario == 3 || scenario == 4 {
        let root = root.to_path_buf();
        let _hook = core::fault_injection::install(move |point| {
            let expected = if scenario == 3 { core::fault_injection::Point::PublishBeforeCommit }
                else { core::fault_injection::Point::PublishAfterCommit };
            if point == expected {
                crash(&root, scenario, &capture, Some(&old),
                    if scenario == 3 { "publication-pointer-before-commit" } else { "commit-success-before-ack" }, None);
            }
        }).unwrap();
        store.finish_generation(&cap, Terminal::Complete, 0).unwrap();
        panic!("publication exit hook did not fire");
    }
    assert!((6..=8).contains(&scenario) || scenario == 10);
    let point = match scenario { 6 => faults::Point::WriteBefore, 7 => faults::Point::SyncBefore,
        8 | 10 => faults::Point::SyncAfter, _ => unreachable!() };
    let target = store.path().join(format!("{MAIN}-wal"));
    let guard = faults::arm(faults::FaultSpec { owned_root: store.path().to_path_buf(),
        target: target.clone(), point, phase: IoPhase::Commit, nth: 1 }).unwrap();
    let error = store.finish_generation(&cap, Terminal::Complete, 0).unwrap_err();
    match &error {
        Failure::Core(core::Error::Transaction(failure)) => {
            assert_eq!(failure.phase, TransactionPhase::Commit);
            assert_eq!(failure.end, TransactionEnd::Unknown);
            let native = failure.native.as_ref().expect("native commit evidence");
            assert_eq!(native.phase, crate::guarded_sql::Phase::Commit);
            assert_eq!(native.end, crate::guarded_sql::End::Unknown);
            assert_eq!(native.extended_code, Some(if scenario == 6 { rusqlite::ffi::SQLITE_IOERR_WRITE }
                else { rusqlite::ffi::SQLITE_IOERR_FSYNC }));
        }
        other => panic!("expected actual native commit failure, not admission denial: {other:?}"),
    }
    let evidence = guard.receipt();
    assert_eq!(evidence.injected_errors, 1, "capacity denial is not an injected fault");
    assert_eq!(evidence.selected_calls, 1); assert!(evidence.matching_calls >= 1);
    assert_eq!(evidence.point, point); assert_eq!(evidence.phase, "Commit");
    assert_eq!(evidence.nth, 1);
    assert_eq!(evidence.actual_path.as_ref(), Some(&target.canonicalize().unwrap()));
    assert_eq!(evidence.target, target.canonicalize().unwrap());
    assert_eq!(evidence.delegate_called, scenario == 8 || scenario == 10);
    assert_eq!(evidence.delegate_result, if scenario == 8 || scenario == 10 { Some(rusqlite::ffi::SQLITE_OK) } else { None });
    assert_eq!(evidence.returned_code, Some(if scenario == 6 { rusqlite::ffi::SQLITE_IOERR_WRITE }
        else { rusqlite::ffi::SQLITE_IOERR_FSYNC }));
    assert!(store.stopped());
    assert!(store.durable_state(LOGICAL).is_err());
    assert!(store.published_page(&old, 0, 2).is_err());
    assert!(store.begin_generation(LOGICAL, 43, metadata(true, 0),
        Verification::HandleVerified, Start::ExplicitRebuild).is_err());
    assert!(store.checkpoint().is_err()); assert!(store.reopen().is_err());
    assert_eq!(serde_json::to_value(guard.receipt()).unwrap(), serde_json::to_value(&evidence).unwrap(),
        "rejected operations must not reach additional matching native I/O");
    if scenario == 10 {
        drop(guard);
        // sqlite3_close may rollback/checkpoint, even after Unknown. Retain only
        // the metadata capture's original base/owner pins across that teardown.
        drop(store);
        let receipt = capture.capture().unwrap();
        drop(capture);
        let before = file_snapshot(&root.join("owned"));
        // All owner/capture handles are gone. This constructs another Factory,
        // reaches the global gate, and must refuse BEFORE opening native SQLite.
        let retry_error = match OwnedStore::recover(receipt.clone(), limits()) {
            Err(error) => error,
            Ok(_) => panic!("a new owner/Factory reset the quarantined process gate"),
        };
        match &retry_error {
            Failure::Native(rusqlite::Error::SqliteFailure(code, Some(message))) => {
                assert_eq!(code.extended_code, rusqlite::ffi::SQLITE_ABORT);
                assert_eq!(message, "Writer quarantined before open");
            }
            other => panic!("must reach the quarantined gate, not fail on stale receipt/pins: {other:?}"),
        }
        assert_eq!(file_snapshot(&root.join("owned")), before,
            "same-process recovery refusal must not open SQLite or change files");
        post_close_quarantine_exit(root, receipt, &old, json!({"vfs":evidence,
            "transaction_end":"Unknown","phase":"Commit","owner_stopped":true,
            "subsequent_sql_rejected":true,"failure":format!("{error:?}"),
            "same_process_recovery_rejected":true,"same_process_error":format!("{retry_error:?}"),
            "same_process_recovery_unchanged":true,"owner_native_close_completed":true,
            "receipt_captured_after_close":true,"capture_pins_released":true}));
    }
    // The sole recovery is a new process. Never reset the quarantined writer gate.
    crash(root, scenario, &capture, Some(&old), "native-commit-error-unknown", Some(json!({
        "vfs":evidence,"transaction_end":"Unknown","phase":"Commit", "owner_stopped":true,
        "subsequent_sql_rejected":true,"failure":format!("{error:?}")})));
}

fn state_json(state: &DurableState) -> Value {
    json!({"logical_id":state.logical_id,"last_epoch":state.last_epoch,
        "state":format!("{:?}", state.state),"failure":state.failure,"issues":state.issues,
        "state_revision":state.state_revision,"publication_revision":state.publication_revision,
        "active":state.active.as_ref().map(token_json),"published":state.published.as_ref().map(published_json)})
}
fn entry_json(entry: &Entry) -> Value {
    json!({"location":entry.location,"parent":entry.parent,"volume":entry.volume,
        "file_id":entry.file_id,"name":entry.name,"display_name":entry.display_name,"path":entry.path,
        "metadata":{"is_dir":entry.metadata.is_dir,"is_link":entry.metadata.is_link,
            "size":entry.metadata.size,"modified":entry.metadata.modified,"created":entry.metadata.created,
            "accessed":entry.metadata.accessed,"attributes":entry.metadata.attributes},
        "verification":format!("{:?}",entry.verification),"ancestor_hidden":entry.ancestor_hidden})
}
fn recovery(root: &Path, reject: bool) {
    let proof = read_json(&root.join("supervisor-proof.json"));
    let receipt: RecoveryReceipt = serde_json::from_value(proof["receipt"].clone()).unwrap();
    let outcome = OwnedStore::recover(receipt, limits());
    if reject {
        let error = match outcome { Err(error) => error, Ok(_) => panic!("invalid receipt accepted") };
        write_synced(&root.join("rejection.json"), &json!({"error":error.to_string(),
            "recover_pid":std::process::id(),"rejected":true}));
        return;
    }
    let mut store = outcome.unwrap();
    let state = store.durable_state(LOGICAL).unwrap();
    let identity = store.identity().unwrap();
    let mut rows = Vec::new();
    let mut published_counts = None;
    if let Some(token) = &state.published {
        let mut after = 0;
        loop {
            let page = store.published_page(token, after, 2).unwrap();
            assert_eq!(page.token, token.token);
            for entry in &page.entries {
                assert_eq!(store.published_get(token, entry.location).unwrap(), *entry);
            }
            rows.extend(page.entries.iter().map(entry_json));
            if page.done { break; }
            assert!(page.after_id > after); after = page.after_id;
        }
        published_counts = Some(store.counts(token.generation).unwrap());
    }
    let active_counts = state.active.as_ref().map(|t| store.counts(t.root).unwrap());
    let old = old_token(&proof["old"]);
    let stale_rejected = old.as_ref().is_some_and(|old| state.published.as_ref() != Some(old));
    if let Some(old) = &old {
        let result = store.published_page(old, 0, 2);
        assert_eq!(result.is_err(), stale_rejected);
        if stale_rejected { assert!(store.published_get(old, 1).is_err()); }
    }
    store.check().unwrap();
    write_synced(&root.join("recovery-output.json"), &json!({"recover_pid":std::process::id(),
        "state":state_json(&state),"identity":identity,"rows":rows,"published_counts":published_counts,
        "active_counts":active_counts,"stale_old_rejected":stale_rejected,"integrity_check":true}));
}

/// Only the exact supervisor invocation runs this test. It never targets a user DB.
#[test]
#[ignore = "child-process entry point; run through the durable recovery supervisors"]
fn durable_recovery_child() {
    let root = child_root();
    let scenario: u8 = std::env::var("FM_R7_SCENARIO").unwrap().parse().unwrap();
    match std::env::var("FM_R7_CHILD_MODE").unwrap().as_str() {
        "write" => writer(&root, scenario), "recover" => recovery(&root, false),
        "reject" => recovery(&root, true), other => panic!("unknown owned child mode {other}"),
    }
}

fn supervise_writer(root: &Path, scenario: u8) -> Value {
    let result = run_child(root, "write", scenario);
    assert_eq!(result.status.code(), Some(if scenario == 9 { 0 } else { i32::from(70 + scenario) }),
        "writer must reach its designated exit, never panic or admission-deny");
    let proof = read_json(&root.join("writer-proof.json"));
    assert_eq!(proof["scenario"], json!(scenario));
    assert_ne!(proof["writer_pid"].as_u64().unwrap(), u64::from(std::process::id()));
    // Trust derives from this newly created fixture and its controlled writer,
    // not a marker discovered beside an arbitrary pre-existing database.
    let receipt: RecoveryReceipt = serde_json::from_value(proof["receipt"].clone()).unwrap();
    let receipt = serde_json::to_value(receipt).unwrap();
    assert_eq!(receipt["format_version"], json!(5));
    let cache = PathBuf::from(receipt["cache"]["path"].as_str().unwrap());
    assert_eq!(cache.canonicalize().unwrap(), root.join("owned").canonicalize().unwrap());
    if scenario != 9 {
        let marker = read_json(&root.join("exit-marker.json"));
        assert_eq!(marker["writer_pid"], proof["writer_pid"]);
        assert_eq!(marker["scenario"], json!(scenario));
        assert_eq!(marker["exit_code"], json!(70 + scenario));
        assert_eq!(marker["proof_flushed"], json!(true));
        if scenario == 10 {
            assert_eq!(marker["owner_native_close_completed"], json!(true));
            assert_eq!(marker["receipt_captured_after_close"], json!(true));
            assert!(String::from_utf8_lossy(&result.stdout).contains("owner_native_close_completed=true"));
            assert_eq!(proof["point"], json!("post-native-close-quarantine"));
        } else {
            assert!(String::from_utf8_lossy(&result.stdout).contains("skip_rust_drop=true"));
            assert!(!receipt["wal"].is_null(), "crash proof must bind the actual WAL");
            assert!(!receipt["shm"].is_null(), "crash proof must bind the actual SHM");
        }
    }
    proof
}
fn expected_rows(root: &Path, names: &[&str], first: u64) -> BTreeMap<String, Value> {
    names.iter().enumerate().map(|(index, name)| {
        let ordinal = first + index as u64;
        let mut file_id = [0u8; 16]; file_id[..8].copy_from_slice(&ordinal.to_le_bytes()); file_id[15] = 0x79;
        let mut path = anchor(root); path.push(b'\\' as u16); path.extend(name.encode_utf16());
        ((*name).to_owned(), json!({"volume":0x1020304050607080u64,"file_id":file_id,
            "name":name.encode_utf16().collect::<Vec<_>>(),"display_name":name,"path":path,
            "metadata":{"is_dir":false,"is_link":false,"size":700+ordinal,
                "modified":u64::MAX-100-ordinal,"created":ordinal,"accessed":null,"attributes":32},
            "verification":"DirectorySnapshot","ancestor_hidden":false}))
    }).collect()
}
fn validate_recovery(root: &Path, scenario: u8, proof: &Value, output: &Value) {
    assert_ne!(output["recover_pid"], proof["writer_pid"]);
    assert_ne!(output["recover_pid"].as_u64().unwrap(), u64::from(std::process::id()));
    assert_eq!(output["identity"], proof["receipt"]["store_identity"]);
    assert_eq!(output["integrity_check"], json!(true));
    let state = &output["state"];
    assert_eq!(state["logical_id"], json!(LOGICAL));
    assert_eq!(state["failure"], Value::Null); assert_eq!(state["issues"], json!(0));
    let publication = state["publication_revision"].as_i64().unwrap();
    let new = publication == 2;
    if scenario == 1 { assert_eq!(publication, 0); }
    else if scenario == 4 { assert_eq!(publication, 2); }
    else if (6..=8).contains(&scenario) || scenario == 10 { assert!(publication == 1 || publication == 2,
        "an Unknown COMMIT may recover the full old or full new generation"); }
    else { assert_eq!(publication, 1); }
    let building = scenario != 9 && !new;
    assert_eq!(state["state"], json!(if building { "Building" } else { "Complete" }));
    assert_eq!(state["last_epoch"], json!(if scenario == 1 || scenario == 9 { OLD_EPOCH } else { NEW_EPOCH }));
    assert_eq!(state["state_revision"], json!(if scenario == 1 { 1 } else if scenario == 9 { 2 }
        else if new { 4 } else { 3 }));
    if building {
        assert_eq!(state["active"]["store_identity"], output["identity"]);
        assert_eq!(state["active"]["root"], json!(if scenario == 1 { 1 } else { 2 }));
        assert_eq!(state["active"]["epoch"], state["last_epoch"]);
        assert_eq!(state["active"]["journal"], json!(0));
        assert_eq!(state["active"]["next_usn"], json!(0));
        assert_eq!(state["active"]["revision"], json!(if scenario == 1 || scenario == 5 { 1 } else { 2 }));
        let expected_count = if scenario == 1 || scenario == 5 { 3 } else { 5 };
        assert_eq!(output["active_counts"], json!([expected_count, expected_count]),
            "append-before-COMMIT must roll back the entire final batch");
    } else { assert!(state["active"].is_null()); assert!(output["active_counts"].is_null()); }
    let expected = if scenario == 1 { BTreeMap::new() } else if new {
        expected_rows(root, &NEW_NAMES, 20)
    } else { expected_rows(root, &OLD_NAMES, 10) };
    let mut actual = BTreeMap::new();
    let mut locations = std::collections::BTreeSet::new();
    for row in output["rows"].as_array().unwrap() {
        let mut row = row.clone();
        assert!(locations.insert(row["location"].as_i64().unwrap()));
        let parent = row["parent"].as_i64().unwrap();
        assert_eq!(parent, i64::MAX - if new { 2 } else { 1 });
        row.as_object_mut().unwrap().remove("location"); row.as_object_mut().unwrap().remove("parent");
        let name = row["display_name"].as_str().unwrap().to_owned();
        assert!(actual.insert(name, row).is_none(), "no duplicate/partially mixed rows");
    }
    assert_eq!(actual, expected, "independent full content, raw path, identity and metadata set");
    assert_eq!(output["rows"].as_array().unwrap().len(), expected.len());
    if scenario == 1 {
        assert!(state["published"].is_null()); assert!(output["published_counts"].is_null());
    } else {
        let published = &state["published"];
        assert_eq!(published["logical_id"], json!(LOGICAL));
        assert_eq!(published["generation"], json!(if new { 2 } else { 1 }));
        assert_eq!(published["publication_revision"], json!(if new { 2 } else { 1 }));
        assert_eq!(published["token"]["store_identity"], output["identity"]);
        assert_eq!(published["token"]["root"], published["generation"]);
        assert_eq!(published["token"]["epoch"], json!(if new { NEW_EPOCH } else { OLD_EPOCH }));
        assert_eq!(published["token"]["revision"], json!(if new { 2 } else { 1 }));
        assert_eq!(published["token"]["journal"], json!(0));
        assert_eq!(published["token"]["next_usn"], json!(0));
        assert_eq!(output["published_counts"], json!([expected.len()+1, expected.len()+1]));
    }
    assert_eq!(output["stale_old_rejected"], json!(new));
    assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(), b"retained, never adopted");
}
fn case(scenario: u8) {
    let root = fixture(&format!("case-{scenario}"));
    let proof = supervise_writer(&root, scenario);
    // A supervisor-issued proof file is forwarded to an actual new process.
    write_synced(&root.join("supervisor-proof.json"), &proof);
    let recovered = run_child(&root, "recover", scenario);
    assert!(recovered.status.success(), "recovery child failed");
    let output = read_json(&root.join("recovery-output.json"));
    validate_recovery(&root, scenario, &proof, &output);
    if (6..=8).contains(&scenario) || scenario == 10 {
        let fault = &proof["fault"];
        assert_eq!(fault["vfs"]["injected_errors"], json!(1));
        assert_eq!(fault["vfs"]["selected_calls"], json!(1));
        assert_eq!(fault["transaction_end"], json!("Unknown"));
        assert_eq!(fault["owner_stopped"], json!(true));
        assert_eq!(fault["subsequent_sql_rejected"], json!(true));
        assert_eq!(fault["vfs"]["phase"], json!("Commit"));
        assert_eq!(fault["vfs"]["delegate_called"], json!(scenario == 8 || scenario == 10));
        if scenario == 8 || scenario == 10 { assert_eq!(fault["vfs"]["delegate_result"], json!(0)); }
        if scenario == 10 {
            assert_eq!(fault["same_process_recovery_rejected"], json!(true));
            assert_eq!(fault["same_process_recovery_unchanged"], json!(true));
            assert_eq!(fault["owner_native_close_completed"], json!(true));
            assert_eq!(fault["receipt_captured_after_close"], json!(true));
            assert_eq!(fault["capture_pins_released"], json!(true));
            assert!(fault["same_process_error"].as_str().unwrap().contains("Writer quarantined before open"));
        }
    }
    println!("R7_DURABLE_RECOVERY scenario={scenario} new_process=true trusted_receipt=true full_state_and_content=true publication_revision={} controlled_process_exit_not_power_loss=true",
        output["state"]["publication_revision"]);
}
#[test]
fn crash_matrix_recovers_only_complete_published_generations() { for scenario in 1..=5 { case(scenario); } }
#[test]
fn native_commit_fault_matrix_stops_owner_then_recovers_in_new_process() { for scenario in 6..=8 { case(scenario); } }
#[test]
fn clean_close_receipt_recovers_in_new_process_with_same_identity() { case(9); }
#[test]
fn unknown_after_native_close_refuses_new_owner_in_same_process() { case(10); }

fn file_snapshot(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn collect(root: &Path, path: &Path, rows: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path(); let metadata = fs::symlink_metadata(&path).unwrap();
            assert!(!metadata.file_type().is_symlink());
            if metadata.is_dir() { collect(root, &path, rows); }
            else { assert!(metadata.is_file()); rows.insert(path.strip_prefix(root).unwrap().to_path_buf(), fs::read(path).unwrap()); }
        }
    }
    let mut rows = BTreeMap::new(); collect(path, path, &mut rows); rows
}
#[test]
fn invalid_recovery_proofs_and_sidecars_are_refused_without_file_changes() {
    for kind in ["tampered-identity", "missing-wal", "unexpected-wal", "foreign-header"] {
        let root = fixture(kind);
        let scenario = if kind == "missing-wal" { 2 } else { 9 };
        let mut proof = supervise_writer(&root, scenario);
        let owned = root.join("owned");
        match kind {
            "tampered-identity" => {
                let old = proof["receipt"]["store_identity"][0].as_u64().unwrap();
                proof["receipt"]["store_identity"][0] = json!((old + 1) % 256);
            }
            "missing-wal" => fs::rename(owned.join(format!("{MAIN}-wal")), root.join("retained-original-wal")).unwrap(),
            "unexpected-wal" => { let mut f = File::create(owned.join(format!("{MAIN}-wal"))).unwrap();
                f.write_all(b"foreign sidecar must not be adopted").unwrap(); f.sync_all().unwrap(); },
            "foreign-header" => { let path = owned.join(MAIN); let mut bytes = fs::read(&path).unwrap();
                bytes[68..72].copy_from_slice(&123u32.to_be_bytes()); let mut f = File::create(path).unwrap();
                f.write_all(&bytes).unwrap(); f.sync_all().unwrap(); },
            _ => unreachable!(),
        }
        let before = file_snapshot(&owned);
        write_synced(&root.join("supervisor-proof.json"), &proof);
        assert!(run_child(&root, "reject", scenario).status.success());
        assert_eq!(read_json(&root.join("rejection.json"))["rejected"], json!(true));
        assert_eq!(file_snapshot(&owned), before, "refusal must not mutate or delete {kind}");
        if kind == "missing-wal" { assert!(root.join("retained-original-wal").is_file()); }
        assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(), b"retained, never adopted");
    }
}

#[path="compact_reclaim_recovery_tests.rs"]
mod reclaim;

#[path="compact_observed_recovery_tests.rs"]
mod observed;

#[path="compact_persistent_selection_tests.rs"]
mod selection;
