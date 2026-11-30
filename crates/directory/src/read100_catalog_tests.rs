use super::*;
use crate::diagnostic_failure::NativeReadFailure;
fn sample(name: &str, object: u64) -> Entry {
    Entry { file: LocatedFile { path: PathBuf::from(format!("E:/read100-owned/{name}")),
        id: FileId { volume: 7, object } }, name: name.into(), is_dir:false,
        is_link:false, size:123, modified_ms:42,
        details:EntryDetails { verification:EntryVerification::DirectorySnapshot, attributes:Some(32), ..Default::default() } }
}
fn model() -> (Catalog, RowId) {
    let c=Catalog::open(Path::new(":memory:")).unwrap(); let mut root=sample("",1);
    root.is_dir=true; root.details.verification=EntryVerification::HandleVerified;
    let root=c.open_panel_entry(1,&root).unwrap(); (c,root)
}
fn insert(c:&Catalog,parent:RowId,e:&Entry)->RowId {
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,'txt',?,?,?,?,?,?,?,?)",params![parent.0,raw(&e.file.path),raw(Path::new(&e.name)),e.name,e.name.to_lowercase(),e.file.id.volume,e.file.id.object,e.is_dir,e.is_link,e.size,e.modified_ms,serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Unknown)]).unwrap();
    RowId(c.db.last_insert_rowid())
}
#[test] fn actual_long_diagnostic_must_preserve_observed_native_code() {
    let (mut c,root)=model();let e=sample(&format!("{}sample.txt","长路径/".repeat(80)),2);
    let row=insert(&c,root,&e);c.project(1,&ViewOptions::default(),None,0).unwrap();
    let failure=NativeReadFailure::from_io("metadata.resolve",&e.file.path,&std::io::Error::from_raw_os_error(5));
    c.apply_metadata(row,&e,Err(failure.encode())).unwrap().unwrap();
    let report=c.diagnostics(1,root).unwrap();let p=&report.problems[0];
    assert_eq!(p.path,e.file.path,"identity must never use a shortened display path");
    let saved=NativeReadFailure::decode(&p.reason).expect("native record was truncated by cache publication");
    assert_eq!(saved,failure);assert_eq!(saved.raw_os_error,Some(5));
}
#[test] fn short_long_denied_share_and_unknown_errors_keep_fields_and_recover_on_refresh() {
    for code in [5,32,12345] { for length in [1,70] {
        let (mut c,root)=model();let e=sample(&format!("{}item.txt","component/".repeat(length)),2);
        let row=insert(&c,root,&e);c.project(1,&ViewOptions::default(),None,0).unwrap();
        let failure=NativeReadFailure::from_io("metadata.resolve",&e.file.path,&std::io::Error::from_raw_os_error(code));
        let patch=c.apply_metadata(row,&e,Err(failure.encode())).unwrap().unwrap().0;
        assert!(patch.available);assert_eq!(patch.entry.size,123);assert!(!patch.entry.details.verification.verified());
        assert_eq!(NativeReadFailure::decode(patch.entry.details.verification.notice().unwrap()).unwrap(),failure);
        c.retry_failed_metadata(root).unwrap();let pending=c.entry(row).unwrap();assert!(pending.details.verification.pending());
        let mut exact=pending.clone();exact.details.verification=EntryVerification::HandleVerified;
        c.apply_metadata(row,&pending,Ok(exact.clone())).unwrap();
        assert_eq!(c.diagnostics(1,root).unwrap().metadata.failed,0);
        c.apply_metadata(row,&e,Err(failure.encode())).unwrap();assert_eq!(c.entry(row).unwrap(),exact,"late old error must not poison recovered row");
    }}
}
#[test] fn stale_identity_and_file_version_never_publish_native_failure() {
    for change_identity in [false,true] {
        let (c,root)=model();let e=sample("item.txt",2);let row=insert(&c,root,&e);
        let failure=NativeReadFailure::from_io("metadata.resolve",&e.file.path,&std::io::Error::from_raw_os_error(32));
        let mut current=e.clone();if change_identity{current.file.id.object=3;}else{current.size+=1;current.modified_ms+=1;}
        c.db.execute("UPDATE node SET volume=?,object=?,size=?,modified=? WHERE id=?",params![current.file.id.volume,current.file.id.object,current.size,current.modified_ms,row.0]).unwrap();
        c.apply_metadata(row,&e,Err(failure.encode())).unwrap();assert_eq!(c.entry(row).unwrap(),current);
    }
}
