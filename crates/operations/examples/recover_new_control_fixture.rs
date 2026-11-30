//! One-shot diagnostic for the new 27B fixture ONLY. Not the original329 bin.
use fm_contracts::*;
use fm_operations::coordinator::{Coordinator,history::RecoveryStatus};
use fm_platform_windows as platform;
use sha2::{Digest,Sha256};
use std::{fs,path::{Path,PathBuf},io::Write};
fn main() {
    let leaf=Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../").canonicalize().unwrap();
    let receipt=leaf.join("fixtures/failed-observer-own-01/BEFORE.json");
    let input:serde_json::Value=serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    let root=PathBuf::from(input["root"].as_str().unwrap());
    assert!(fs::canonicalize(&root).unwrap().starts_with(leaf.join("temporary")) && root.file_name().unwrap()=="fm-lifecycle-26432-10");
    let journal=PathBuf::from(input["journal"].as_str().unwrap());assert_eq!(journal,root.join("history.jsonl"));
    assert_eq!(format!("{:x}",Sha256::digest(fs::read(&journal).unwrap())),input["journal_sha256"].as_str().unwrap());
    let source_id:FileId=serde_json::from_value(input["source_id"].clone()).unwrap();
    let bin=PathBuf::from(input["bin_path"].as_str().unwrap());assert_eq!(platform::locate(&bin).unwrap().id,source_id);
    assert_eq!(format!("{:x}",Sha256::digest(fs::read(&bin).unwrap())),input["backup_sha256"].as_str().unwrap());
    for row in input["independent_records"].as_array().unwrap() {
        let p=PathBuf::from(row["path"].as_str().unwrap());assert!(p.starts_with(PathBuf::from(format!("{}.shell-recovery-v1",journal.display()))));
        assert_eq!(format!("{:x}",Sha256::digest(fs::read(p).unwrap())),row["sha256"].as_str().unwrap());
    }
    assert_eq!(Coordinator::review_journal(&journal).unwrap().status,RecoveryStatus::Ready);
    let mut c=Coordinator::resume(vec![root.clone()],&journal).unwrap();
    assert_eq!(c.history_snapshot().next_operation_id,Some(202));
    let request=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Undo,captured:OperationIntent{
        id:202,origin:CommandOrigin::Keyboard,kind:OperationKind::Move,sources:vec![],target:platform::locate(&root).unwrap()}};
    let report=c.run(&request,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
    assert!(report.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"{report:?}");
    let original=root.join("small-owned.txt");assert_eq!(platform::locate(&original).unwrap().id,source_id);
    assert_eq!(fs::read(&original).unwrap(),fs::read(root.join("independent-backup.bin")).unwrap());assert!(!bin.exists());
    drop(c);assert_eq!(Coordinator::review_journal(&journal).unwrap().status,RecoveryStatus::Ready);
    let after=serde_json::to_vec(&serde_json::json!({"report":report,"journal_sha256":format!("{:x}",Sha256::digest(fs::read(journal).unwrap())),"recovered_id":source_id,"original":original,"exact_bin_absent":true,"original4093_recovery":false})).unwrap();
    let mut file=fs::OpenOptions::new().write(true).create_new(true).open(receipt.with_file_name("AFTER.json")).unwrap();file.write_all(&after).unwrap();file.sync_all().unwrap();
}
