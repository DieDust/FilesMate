use super::*;
#[test]
fn shell_destination_collision_never_replaces_foreign_stage() {
    let base=PathBuf::from(std::env::var_os("FM_V82_FIXTURE_ROOT").expect("Explicit v82 fixture base required"));
    let marker:serde_json::Value=serde_json::from_slice(&std::fs::read(base.join("OWNED-V82-FIXTURE.json")).unwrap()).unwrap();assert_eq!(marker["filesmate_v82_owned_fixture"],true);
    let root=base.join(format!("fm-v82-shell-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));std::fs::create_dir(&root).unwrap();
    let original=root.join("owned.txt");std::fs::write(&original,b"owned Shell collision payload").unwrap();let source=locate(&original).unwrap();
    let receipt=recycle(&source,&Cancel::default()).unwrap();let stage=root.join("stage.txt");std::fs::write(&stage,b"foreign stage payload").unwrap();let foreign=locate(&stage).unwrap();
    // Directly exercise the native operation after the best-effort vacancy
    // check: a collision is already present when Shell processes the move.
    let observation=shell_operation_observed(&receipt.file,&receipt.parsing,Some(&stage),&Cancel::default()).unwrap();
    assert_eq!(locate(&stage).unwrap(),foreign);assert_eq!(std::fs::read(&stage).unwrap(),b"foreign stage payload");
    let owned=observation.completed.as_ref().map(|r|&r.file).unwrap_or(&receipt.file);verify(owned).unwrap();assert_eq!(owned.id,source.id);
    assert_eq!(std::fs::read(&owned.path).unwrap(),b"owned Shell collision payload");assert_ne!(owned.path,stage);
    std::fs::write(root.join("SHELL-COLLISION.json"),serde_json::to_vec_pretty(&serde_json::json!({"source":source,"foreign":foreign,"owned":owned,
        "observed":observation.observed,"aggregateFailure":observation.failure})).unwrap()).unwrap();
}
