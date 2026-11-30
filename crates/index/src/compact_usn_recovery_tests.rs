//! Real guarded Windows SQLite crash/API-fault tests for journal updates.
//! Source identities and journal records below are deliberately synthetic. These
//! tests prove the storage protocol, not native USN reading or source authority,
//! power-loss safety, or permission to resume a native reader after recovery.
use crate::{capacity_runtime::compact::Limits, capacity_vfs::faults,
    compact_persistent_store::{Failure, OwnedStore, ReceiptCapture, RecoveryReceipt},
    guarded_sql::IoPhase};
use filesmate_compact_index_slice::{self as core,
    durable::{DurableState, Namespace, PublishedToken, Start, State, Terminal},
    durable_journal::{JournalAdvance, JournalSeed, JournalWriteToken, MetadataRefresh,
        NativeVolumeBinding, PublishedJournalToken},
    Entry, Metadata, SnapshotEntry, Token, TransactionEnd, TransactionPhase, Verification};
use serde_json::{json, Value};
use std::{ffi::OsStr, fs::{self, OpenOptions}, io::Write,
    os::windows::process::CommandExt, path::{Path, PathBuf}, process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH}};

const CHILD: &str = "compact_usn_recovery_tests::journal_recovery_child";
const MAIN: &str = "compact-r6.sqlite";
const LOGICAL: i64 = 27;
const EPOCH: i64 = 53;
const C0: i64 = 123_456;
const C1: i64 = 124_444;
const SERIAL: u64 = u64::MAX - 51;
const JOURNAL: u64 = u64::MAX - 76;
const ROOT_ID: [u8; 16] = [0x91, 2, 3, 4, 5, 6, 7, 8, 0x99, 10, 11, 12, 13, 14, 15, 0xe1];
const NAMES: [&str; 3] = ["refresh-alpha.txt", "retained-beta.txt", "retained-gamma.txt"];
const SOURCE_POLICY: &[u8] = b"R8 synthetic DB protocol fixture; no native source reads or authority";

fn limits() -> Limits {
    Limits { capacity:crate::capacity_runtime::compact::Capacity::Explicit(512 * 1024 * 1024), max_batch_bytes: 1024 * 1024 }
}
fn fixture(label: &str) -> PathBuf {
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT")
        .expect("explicit owned fixture root required"));
    crate::read_scope::path_shape(&base).unwrap();
    assert!(base.is_absolute() && base.is_dir());
    let root = base.join(format!("compact-r8-journal-{label}-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&root).unwrap();
    let mut sentinel = OpenOptions::new().write(true).create_new(true)
        .open(root.join("unrelated-sentinel")).unwrap();
    sentinel.write_all(b"retained, never adopted").unwrap(); sentinel.sync_all().unwrap();
    eprintln!("R8_JOURNAL_RECOVERY_FIXTURE {}", root.display());
    root
}
fn child_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os("FM_R8_JOURNAL_CHILD_ROOT").expect("supervisor root"));
    let base = PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap())
        .canonicalize().unwrap();
    let canonical = root.canonicalize().unwrap();
    assert_eq!(canonical.parent(), Some(base.as_path()));
    assert!(fs::symlink_metadata(&root).unwrap().is_dir());
    crate::read_scope::path_shape(&root).unwrap();
    root
}
fn run_child(root: &Path, mode: &str, scenario: u8) -> Output {
    let output = Command::new(std::env::current_exe().unwrap())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW; inherits the owned outer job.
        .args(["--exact", CHILD, "--ignored", "--nocapture", "--test-threads=1"])
        .env("FM_R8_JOURNAL_CHILD_ROOT", root).env("FM_R8_JOURNAL_CHILD_MODE", mode)
        .env("FM_R8_JOURNAL_SCENARIO", scenario.to_string()).output().unwrap();
    eprintln!("R8_JOURNAL_CHILD mode={mode} scenario={scenario} status={}\n{}\n{}",
        output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    output
}
fn read_json(path: &Path) -> Value { serde_json::from_slice(&fs::read(path).unwrap()).unwrap() }
fn write_synced(path: &Path, value: &Value) {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(&serde_json::to_vec_pretty(value).unwrap()).unwrap();
    file.write_all(b"\n").unwrap(); file.flush().unwrap(); file.sync_all().unwrap();
}
fn anchor(root: &Path) -> Vec<u16> {
    // This path is never created, enumerated, opened or used to grant a scope.
    root.join("synthetic-source-NOT-OPENED").to_string_lossy().encode_utf16().collect()
}
fn file_id(index: usize) -> [u8; 16] {
    let mut id = [0x73; 16]; id[0] = index as u8 + 1; id[8] = 0xc2; id[15] = 0xf9; id
}
fn old_metadata(index: usize) -> Metadata {
    Metadata { is_dir: false, is_link: false, size: 700 + index as u64,
        modified: u64::MAX - 100 - index as u64, created: Some(80 + index as u64),
        accessed: None, attributes: Some(32) }
}
fn new_metadata() -> Metadata {
    Metadata { is_dir: false, is_link: false, size: u64::MAX - 7,
        modified: u64::MAX - 1, created: None, accessed: Some(u64::MAX - 3), attributes: None }
}
fn seed() -> JournalSeed {
    JournalSeed { volume: NativeVolumeBinding {
        guid: "\\\\?\\Volume{10203040-5060-7080-90a0-b0c0d0e0f001}\\".into(),
        serial: SERIAL, filesystem: "NTFS".into() }, journal_id: JOURNAL, next_usn: C0,
        source_policy: SOURCE_POLICY.to_vec() }
}
fn advance(from: i64, next: i64) -> JournalAdvance {
    JournalAdvance { journal_id: JOURNAL, from_usn: from, next_usn: next }
}
fn create_published(root: &Path) -> (OwnedStore, JournalWriteToken) {
    let mut store = OwnedStore::create(root, OsStr::new("owned"), limits()).unwrap();
    let initial = store.register_namespace(LOGICAL, Namespace { anchor: anchor(root),
        volume: SERIAL, file_id: ROOT_ID }).unwrap();
    assert_eq!(initial.state, State::Unknown); assert!(initial.published.is_none());
    let cap = store.begin_journal_generation(LOGICAL, EPOCH,
        Metadata { is_dir: true, is_link: false, size: 0, modified: 91,
            created: None, accessed: Some(92), attributes: Some(16) },
        Verification::HandleVerified, Start::ExplicitRebuild, seed()).unwrap();
    let entries: Vec<_> = NAMES.iter().enumerate().map(|(index, name)| SnapshotEntry {
        components: vec![name.encode_utf16().collect()], display_name: (*name).into(),
        file_id: file_id(index), metadata: old_metadata(index),
        verification: if index == 0 { Verification::Failed("synthetic initial metadata failure".into()) }
            else { Verification::DirectorySnapshot },
    }).collect();
    let cap = store.append_generation(&cap, &entries).unwrap();
    let (state, writer) = store.finish_journal_generation(&cap, &advance(C0, C0), &[],
        Terminal::Complete, 0).unwrap();
    assert_eq!((state.last_epoch, state.publication_revision, state.state_revision), (EPOCH, 1, 2));
    assert_eq!(state.state, State::Complete);
    let writer = writer.unwrap();
    assert_eq!(state.published.as_ref(), Some(&writer.expected().published));
    assert_eq!(writer.expected().published.token.next_usn, C0);
    assert_eq!(writer.expected().published.token.revision, 1);
    (store, writer)
}
fn refresh(store: &mut OwnedStore, cap: &JournalWriteToken, index: usize) -> MetadataRefresh {
    let locations = store.published_journal_locations(cap, file_id(index)).unwrap();
    assert_eq!(locations.len(), 1);
    let location = &locations[0]; let entry = &location.entry;
    assert_eq!(location.parent_file_id, Some(ROOT_ID));
    MetadataRefresh { location: entry.location, parent: entry.parent.unwrap(),
        file_id: entry.file_id, parent_file_id: ROOT_ID, name: entry.name.clone(),
        metadata: new_metadata(), verification: Verification::HandleVerified }
}
fn token_json(token: &Token) -> Value {
    json!({"store_identity":token.store_identity,"root":token.root,"epoch":token.epoch,
        "journal":token.journal,"next_usn":token.next_usn,"revision":token.revision})
}
fn published_json(token: &PublishedToken) -> Value {
    json!({"logical_id":token.logical_id,"generation":token.generation,
        "publication_revision":token.publication_revision,"token":token_json(&token.token)})
}
fn journal_json(token: &PublishedJournalToken) -> Value {
    json!({"published":published_json(&token.published),"namespace":{"anchor":token.namespace.anchor,
        "volume":token.namespace.volume,"file_id":token.namespace.file_id},
        "volume":{"guid":token.volume.guid,"serial":token.volume.serial,"filesystem":token.volume.filesystem},
        "scan_start_usn":token.scan_start_usn,"source_policy":token.source_policy})
}
fn decode_published(value: &Value) -> PublishedToken {
    let token = &value["token"];
    PublishedToken { logical_id: value["logical_id"].as_i64().unwrap(),
        generation: value["generation"].as_i64().unwrap(),
        publication_revision: value["publication_revision"].as_i64().unwrap(), token: Token {
            store_identity: serde_json::from_value(token["store_identity"].clone()).unwrap(),
            root: token["root"].as_i64().unwrap(), epoch: token["epoch"].as_i64().unwrap(),
            journal: token["journal"].as_u64().unwrap(), next_usn: token["next_usn"].as_i64().unwrap(),
            revision: token["revision"].as_i64().unwrap() } }
}
fn state_json(state: &DurableState) -> Value {
    json!({"logical_id":state.logical_id,"last_epoch":state.last_epoch,"state":format!("{:?}",state.state),
        "failure":state.failure,"issues":state.issues,"state_revision":state.state_revision,
        "publication_revision":state.publication_revision,"active":state.active.as_ref().map(token_json),
        "published":state.published.as_ref().map(published_json)})
}
fn metadata_json(metadata: &Metadata) -> Value {
    json!({"is_dir":metadata.is_dir,"is_link":metadata.is_link,"size":metadata.size,
        "modified":metadata.modified,"created":metadata.created,"accessed":metadata.accessed,
        "attributes":metadata.attributes})
}
fn verification_json(verification: &Verification) -> Value {
    match verification {
        Verification::HandleVerified => json!({"kind":"HandleVerified","failure":null}),
        Verification::DirectorySnapshot => json!({"kind":"DirectorySnapshot","failure":null}),
        Verification::Failed(reason) => json!({"kind":"Failed","failure":reason}),
    }
}
fn entry_json(entry: &Entry) -> Value {
    json!({"location":entry.location,"parent":entry.parent,"volume":entry.volume,"file_id":entry.file_id,
        "name":entry.name,"display_name":entry.display_name,"path":entry.path,
        "metadata":metadata_json(&entry.metadata),"verification":verification_json(&entry.verification),
        "ancestor_hidden":entry.ancestor_hidden})
}
fn snapshot(store: &mut OwnedStore) -> Value {
    let state = store.durable_state(LOGICAL).unwrap();
    let journal = store.published_journal_token(LOGICAL).unwrap().unwrap();
    let published = &journal.published;
    assert_eq!(state.published.as_ref(), Some(published));
    let root_token = store.token(published.generation).unwrap();
    assert_eq!(root_token, published.token);
    let mut rows = Vec::new(); let mut after = 0;
    loop {
        let page = store.published_page(published, after, 2).unwrap();
        assert_eq!(page.token, published.token);
        for entry in &page.entries {
            assert_eq!(store.published_get(published, entry.location).unwrap(), *entry);
            rows.push(entry_json(entry));
        }
        if page.done { break; }
        assert!(page.after_id > after); after = page.after_id;
    }
    rows.sort_by_key(|row| row["location"].as_i64().unwrap());
    let root_location = rows[0]["parent"].as_i64().unwrap();
    let root = store.published_get(published, root_location).unwrap();
    // Both durable_state and published_journal_token read generations.sealed_revision
    // and refuse unless it equals roots.revision. This is indirect validation of
    // the stored seal, not a fabricated SQL query or a native-reader capability.
    json!({"identity":store.identity().unwrap(),"state":state_json(&state),
        "journal":journal_json(&journal),"root_token":token_json(&root_token),
        "validated_sealed_revision":root_token.revision,"seal_validated_by_published_token":true,
        "root_entry":entry_json(&root),"counts":store.counts(published.generation).unwrap(),"rows":rows})
}
fn expected_new(old: &Value, refreshes: &[MetadataRefresh], next_usn: i64) -> Value {
    let mut new = old.clone();
    let revision = old["root_token"]["revision"].as_i64().unwrap() + 1;
    new["root_token"]["next_usn"] = json!(next_usn);
    new["root_token"]["revision"] = json!(revision);
    new["state"]["published"]["token"] = new["root_token"].clone();
    new["journal"]["published"]["token"] = new["root_token"].clone();
    new["validated_sealed_revision"] = json!(revision);
    for refresh in refreshes {
        let row = new["rows"].as_array_mut().unwrap().iter_mut()
            .find(|row| row["location"] == json!(refresh.location)).unwrap();
        row["metadata"] = metadata_json(&refresh.metadata);
        row["verification"] = verification_json(&refresh.verification);
    }
    new
}
fn validate_initial(root: &Path, old: &Value) {
    assert_eq!(old["state"]["state"], json!("Complete"));
    assert_eq!(old["state"]["publication_revision"], json!(1));
    assert_eq!(old["state"]["state_revision"], json!(2));
    assert_eq!(old["root_token"]["next_usn"], json!(C0));
    assert_eq!(old["root_token"]["journal"], json!(JOURNAL));
    assert_eq!(old["root_token"]["epoch"], json!(EPOCH));
    assert_eq!(old["root_token"]["revision"], json!(1));
    assert_eq!(old["counts"], json!([4,4]));
    assert_eq!(old["root_entry"]["file_id"], json!(ROOT_ID));
    assert_eq!(old["root_entry"]["path"], json!(anchor(root)));
    assert_eq!(old["journal"]["namespace"], json!({"anchor":anchor(root),"volume":SERIAL,"file_id":ROOT_ID}));
    assert_eq!(old["journal"]["scan_start_usn"], json!(C0));
    assert_eq!(old["journal"]["source_policy"], json!(SOURCE_POLICY));
    assert_eq!(old["journal"]["volume"], json!({"guid":seed().volume.guid,"serial":SERIAL,"filesystem":"NTFS"}));
    let rows = old["rows"].as_array().unwrap(); assert_eq!(rows.len(), 3);
    for (index, name) in NAMES.iter().enumerate() {
        let row = rows.iter().find(|row| row["display_name"] == json!(name)).unwrap();
        let mut path = anchor(root); path.push(b'\\' as u16); path.extend(name.encode_utf16());
        assert_eq!(row["file_id"], json!(file_id(index))); assert_eq!(row["volume"], json!(SERIAL));
        assert_eq!(row["name"], json!(name.encode_utf16().collect::<Vec<_>>()));
        assert_eq!(row["path"], json!(path)); assert_eq!(row["metadata"], metadata_json(&old_metadata(index)));
        assert_eq!(row["parent"], old["root_entry"]["location"]);
        assert_eq!(row["ancestor_hidden"], json!(false));
        let verification = if index == 0 { Verification::Failed("synthetic initial metadata failure".into()) }
            else { Verification::DirectorySnapshot };
        assert_eq!(row["verification"], verification_json(&verification));
    }
}
fn crash(root: &Path, scenario: u8, capture: &ReceiptCapture, old: &Value,
    new: &Value, point: &str, fault: Option<Value>) -> ! {
    // Exact hook handshake: metadata-only capture and create_new/synced proof I/O.
    // No SQL, recursive writer gate, checkpoint, sleeps, or owner Drop here.
    let receipt = capture.capture().unwrap();
    write_synced(&root.join("writer-proof.json"), &json!({"scenario":scenario,"writer_pid":std::process::id(),
        "receipt":receipt,"old":old,"new":new,"point":point,"fault":fault,
        "source_proof":"synthetic DB protocol only; no native USN read authority"}));
    write_synced(&root.join("exit-marker.json"), &json!({"scenario":scenario,"writer_pid":std::process::id(),
        "proof_flushed":true,"exit_code":100 + scenario}));
    println!("R8_JOURNAL_PROCESS_EXIT scenario={scenario} point={point} proof_flushed=true skip_rust_drop=true");
    std::io::stdout().flush().unwrap(); std::process::exit(i32::from(100 + scenario))
}
fn crash_point(scenario: u8) -> core::fault_injection::Point {
    use core::fault_injection::Point;
    match scenario { 1 => Point::JournalAfterMetadata, 2 => Point::JournalAfterProvenance,
        3 => Point::JournalAfterCursor, 4 => Point::JournalBeforeCommit,
        5 => Point::JournalAfterCommit, _ => panic!("not a crash-hook scenario") }
}
fn writer(root: &Path, scenario: u8) {
    let (mut store, writer) = create_published(root);
    let refresh = refresh(&mut store, &writer, 0);
    let old = snapshot(&mut store); validate_initial(root, &old);
    let new = expected_new(&old, &[refresh.clone()], C1);
    let capture = store.receipt_capture().unwrap();
    if (1..=5).contains(&scenario) {
        let root = root.to_path_buf(); let expected = crash_point(scenario);
        let _hook = core::fault_injection::install(move |point| {
            if point == expected { crash(&root, scenario, &capture, &old, &new, &format!("{point:?}"), None); }
        }).unwrap();
        store.apply_published_journal(&writer, &advance(C0, C1), &[refresh]).unwrap();
        panic!("exact journal crash hook did not fire");
    }
    assert!((6..=8).contains(&scenario));
    let point = match scenario { 6 => faults::Point::WriteBefore, 7 => faults::Point::SyncBefore,
        8 => faults::Point::SyncAfter, _ => unreachable!() };
    let target = store.path().join(format!("{MAIN}-wal"));
    let guard = faults::arm(faults::FaultSpec { owned_root: store.path().to_path_buf(),
        target: target.clone(), point, phase: IoPhase::Commit, nth: 1 }).unwrap();
    let error = store.apply_published_journal(&writer, &advance(C0, C1), &[refresh]).unwrap_err();
    let extended = if scenario == 6 { rusqlite::ffi::SQLITE_IOERR_WRITE } else { rusqlite::ffi::SQLITE_IOERR_FSYNC };
    match &error {
        Failure::Core(core::Error::Transaction(failure)) => {
            assert_eq!(failure.phase, TransactionPhase::Commit); assert_eq!(failure.end, TransactionEnd::Unknown);
            let native = failure.native.as_ref().expect("actual native COMMIT evidence");
            assert_eq!(native.phase, crate::guarded_sql::Phase::Commit);
            assert_eq!(native.end, crate::guarded_sql::End::Unknown); assert_eq!(native.extended_code, Some(extended));
        }
        other => panic!("expected actual native COMMIT failure, not capacity/admission denial: {other:?}"),
    }
    let evidence = guard.receipt();
    assert_eq!(evidence.injected_errors, 1); assert_eq!(evidence.selected_calls, 1);
    assert!(evidence.matching_calls >= 1); assert_eq!(evidence.point, point);
    assert_eq!(evidence.phase, "Commit"); assert_eq!(evidence.nth, 1);
    assert_eq!(evidence.target, target.canonicalize().unwrap());
    assert_eq!(evidence.actual_path.as_ref(), Some(&target.canonicalize().unwrap()));
    assert_eq!(evidence.delegate_called, scenario == 8);
    assert_eq!(evidence.delegate_result, if scenario == 8 { Some(rusqlite::ffi::SQLITE_OK) } else { None });
    assert_eq!(evidence.returned_code, Some(extended)); assert!(store.stopped());
    // Deliberately no SQL reads or state repair after Unknown. Even an attempted
    // Failed transition must be refused by the stopped owner before reaching SQL.
    let refused = store.defer_published_journal(&writer,
        Terminal::Failed("must not overwrite unknown transaction outcome".into()), 1).unwrap_err();
    assert!(matches!(refused, Failure::Admission(_)));
    assert_eq!(serde_json::to_value(guard.receipt()).unwrap(), serde_json::to_value(&evidence).unwrap());
    crash(root, scenario, &capture, &old, &new, "native-commit-error-unknown", Some(json!({
        "vfs":evidence,"transaction_end":"Unknown","phase":"Commit","owner_stopped":true,
        "mark_failed_rejected_before_sql":true,"failure":format!("{error:?}"),
        "no_sql_queries_after_unknown":true,"no_quarantine_reset":true})));
}
fn recovery(root: &Path) {
    let proof = read_json(&root.join("supervisor-proof.json"));
    let receipt: RecoveryReceipt = serde_json::from_value(proof["receipt"].clone()).unwrap();
    let mut store = OwnedStore::recover(receipt, limits()).unwrap();
    // Recovery performs diagnostics only. It never resumes a writer or opens a
    // source scope/volume, and the serialized receipt grants no such authority.
    let actual = snapshot(&mut store);
    let old = decode_published(&proof["old"]["state"]["published"]);
    let current = decode_published(&actual["state"]["published"]);
    let stale = current != old;
    assert_eq!(store.published_page(&old, 0, 2).is_err(), stale);
    let old_location = proof["old"]["rows"][0]["location"].as_i64().unwrap();
    assert_eq!(store.published_get(&old, old_location).is_err(), stale);
    store.check().unwrap();
    write_synced(&root.join("recovery-output.json"), &json!({"recover_pid":std::process::id(),
        "snapshot":actual,"stale_old_rejected":stale,"integrity_check":true,
        "diagnostic_only_no_native_resume":true}));
}

/// Only the controlled supervisor invokes this exact ignored process entry.
#[test]
#[ignore = "child entry point; run the journal recovery supervisors"]
fn journal_recovery_child() {
    let root = child_root();
    let scenario: u8 = std::env::var("FM_R8_JOURNAL_SCENARIO").unwrap().parse().unwrap();
    match std::env::var("FM_R8_JOURNAL_CHILD_MODE").unwrap().as_str() {
        "write" => writer(&root, scenario), "recover" => recovery(&root),
        other => panic!("unknown journal child mode {other}"),
    }
}
fn case(scenario: u8) {
    let root = fixture(&format!("case-{scenario}"));
    let result = run_child(&root, "write", scenario);
    assert_eq!(result.status.code(), Some(i32::from(100 + scenario)), "writer must reach its exact exit, not panic");
    let proof = read_json(&root.join("writer-proof.json"));
    assert_eq!(proof["scenario"], json!(scenario));
    assert_eq!(proof["point"], if scenario <= 5 { json!(format!("{:?}", crash_point(scenario))) }
        else { json!("native-commit-error-unknown") });
    assert_ne!(proof["writer_pid"].as_u64().unwrap(), u64::from(std::process::id()));
    let marker = read_json(&root.join("exit-marker.json"));
    assert_eq!(marker["writer_pid"], proof["writer_pid"]); assert_eq!(marker["scenario"], json!(scenario));
    assert_eq!(marker["proof_flushed"], json!(true)); assert_eq!(marker["exit_code"], json!(100 + scenario));
    assert!(String::from_utf8_lossy(&result.stdout).contains("skip_rust_drop=true"));
    // Authority comes only from this supervisor's newly created fixture and
    // controlled writer, not a receipt/marker discovered beside an arbitrary DB.
    let receipt: RecoveryReceipt = serde_json::from_value(proof["receipt"].clone()).unwrap();
    let receipt = serde_json::to_value(receipt).unwrap();
    assert_eq!(receipt["format_version"], json!(5));
    let cache = PathBuf::from(receipt["cache"]["path"].as_str().unwrap());
    assert_eq!(cache.canonicalize().unwrap(), root.join("owned").canonicalize().unwrap());
    for (field, suffix) in [("main", ""), ("wal", "-wal"), ("shm", "-shm")] {
        assert!(!receipt[field].is_null(), "exact crash handshake must retain sidecar identities");
        assert_eq!(PathBuf::from(receipt[field]["path"].as_str().unwrap()), cache.join(format!("{MAIN}{suffix}")));
        assert!(receipt[field]["id"]["volume"].is_u64()); assert!(receipt[field]["id"]["object"].is_u64());
    }
    validate_initial(&root, &proof["old"]);
    write_synced(&root.join("supervisor-proof.json"), &proof);
    assert!(run_child(&root, "recover", scenario).status.success(), "fresh recovery process failed");
    let output = read_json(&root.join("recovery-output.json"));
    assert_ne!(output["recover_pid"], proof["writer_pid"]);
    assert_ne!(output["recover_pid"].as_u64().unwrap(), u64::from(std::process::id()));
    assert_eq!(output["integrity_check"], json!(true)); assert_eq!(output["diagnostic_only_no_native_resume"], json!(true));
    let actual = &output["snapshot"];
    assert_eq!(actual["identity"], receipt["store_identity"]);
    let is_new = actual == &proof["new"];
    if scenario <= 4 { assert_eq!(actual, &proof["old"], "every pre-COMMIT window must recover the old whole tuple"); }
    else if scenario == 5 { assert_eq!(actual, &proof["new"], "COMMIT succeeded before acknowledgement was lost"); }
    else {
        assert!(actual == &proof["old"] || is_new,
            "Unknown COMMIT may recover old or new, never mixed metadata/provenance/cursor/seal/tokens");
        // SyncBefore can already have committed WAL bytes. Do not mislabel it
        // as a guaranteed rollback merely because native xSync was not called.
        let fault = &proof["fault"]; let vfs = &fault["vfs"];
        assert_eq!(vfs["injected_errors"], json!(1)); assert_eq!(vfs["selected_calls"], json!(1));
        assert_eq!(vfs["phase"], json!("Commit")); assert_eq!(vfs["delegate_called"], json!(scenario == 8));
        assert_eq!(vfs["delegate_result"], if scenario == 8 { json!(0) } else { Value::Null });
        assert_eq!(vfs["returned_code"], json!(if scenario == 6 { rusqlite::ffi::SQLITE_IOERR_WRITE }
            else { rusqlite::ffi::SQLITE_IOERR_FSYNC }));
        assert_eq!(fault["transaction_end"], json!("Unknown")); assert_eq!(fault["owner_stopped"], json!(true));
        assert_eq!(fault["mark_failed_rejected_before_sql"], json!(true));
        assert_eq!(fault["no_sql_queries_after_unknown"], json!(true)); assert_eq!(fault["no_quarantine_reset"], json!(true));
    }
    assert_eq!(actual["state"]["publication_revision"], json!(1));
    assert_eq!(actual["state"]["state"], json!("Complete")); assert_eq!(actual["state"]["failure"], Value::Null);
    assert_eq!(actual["state"]["state_revision"], json!(2));
    assert_eq!(output["stale_old_rejected"], json!(is_new));
    assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(), b"retained, never adopted");
    println!("R8_JOURNAL_RECOVERY scenario={scenario} new_process=true trusted_receipt=true whole_tuple=true new_committed={is_new} native_source_proof=false power_loss_claim=false");
}
#[test]
fn journal_crash_matrix_recovers_only_atomic_metadata_provenance_cursor_and_seal() {
    for scenario in 1..=5 { case(scenario); }
}
#[test]
fn journal_native_commit_fault_matrix_stops_then_recovers_only_whole_tuples() {
    for scenario in 6..=8 { case(scenario); }
}
#[test]
fn journal_known_domain_errors_and_partial_defer_preserve_readable_publication() {
    let root = fixture("domain-partial");
    let (mut store, writer) = create_published(&root);
    let old = snapshot(&mut store); validate_initial(&root, &old);
    let first = refresh(&mut store, &writer, 0);
    let second = refresh(&mut store, &writer, 1);
    for missing in [true, false] {
        let mut invalid = second.clone();
        if missing { invalid.file_id = [0xfb; 16]; }
        else { invalid.parent_file_id[15] ^= 0x55; }
        let error = store.apply_published_journal(&writer, &advance(C0, C1),
            &[first.clone(), invalid]).unwrap_err();
        match &error {
            Failure::Core(core::Error::Transaction(failure)) => {
                assert_eq!(failure.phase, TransactionPhase::Body);
                assert_eq!(failure.end, TransactionEnd::RolledBack);
                assert!(failure.native.is_none(), "domain refusal must have no native failure");
                assert!(failure.rollback.is_none(), "known rollback must have no rollback error");
                if missing {
                    assert!(matches!(failure.primary.as_ref(),
                        core::Error::Invalid("journal object must have exactly one stored location")),
                        "missing second object must retain its exact domain error: {error:?}");
                } else {
                    assert!(matches!(failure.primary.as_ref(), core::Error::Conflict),
                        "wrong second parent identity must retain Conflict: {error:?}");
                }
            }
            other => panic!("expected known rolled-back domain refusal, not Unknown: {other:?}"),
        }
        assert!(!store.stopped()); assert_eq!(snapshot(&mut store), old);
    }
    // Core validates the complete refresh list before mutation. This proves a
    // valid first refresh plus bad second refresh cannot leave a partial batch;
    // it does not claim the first metadata SQL ran before domain validation.
    let state = store.defer_published_journal(&writer,
        Terminal::Partial("topology event requires a fresh full generation".into()), 1).unwrap();
    assert_eq!(state.state, State::Partial); assert_eq!(state.publication_revision, 1);
    assert_eq!(state.state_revision, 3); assert_eq!(state.issues, 1);
    assert_eq!(state.published.as_ref(), Some(&writer.expected().published));
    let mut partial = old.clone(); partial["state"] = state_json(&state);
    assert_eq!(snapshot(&mut store), partial);
    assert!(store.apply_published_journal(&writer, &advance(C0, C1), &[first]).is_err());
    assert!(store.resume_journal_writer(writer.expected()).is_err());
    assert_eq!(snapshot(&mut store), partial); assert!(!store.stopped());
    store.check().unwrap();
    write_synced(&root.join("domain-output.json"), &json!({"old":old,"partial":partial,
        "known_domain_batch_unchanged":true,"partial_blocks_incremental":true,
        "old_publication_readable":true,"native_resume_authority_not_claimed":true}));
    assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(), b"retained, never adopted");
    println!("R8_JOURNAL_DOMAIN known_errors_preserve_whole_tuple=true partial_blocks_incremental=true old_publication_readable=true native_authority=false");
}
