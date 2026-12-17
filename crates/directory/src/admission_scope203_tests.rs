//! Prepared query reuse must never become a cached directory-identity result.
use super::*;
fn fixture()->(tests::Sample,Catalog,RowId,LocatedFile){
 let sample=tests::Sample::new();let root=sample.root();std::fs::create_dir(root.join("target")).unwrap();
 let mut c=sample.catalog();let row=c.open_panel(1,&root).unwrap();c.scan(row,&Cancel::default()).unwrap();
 let id=c.db.query_row("SELECT id FROM node WHERE parent=? AND name='target'",[row.0],|r|Ok(RowId(r.get(0)?))).unwrap();let file=c.entry(id).unwrap().file;(sample,c,id,file)
}
#[test]fn prepared_query_rereads_identity_in_the_same_phase(){
 let(_s,c,id,file)=fixture();let mut reader=c.admission_binding_reader().unwrap();assert!(reader.matches(id,&file));
 c.db.execute("UPDATE node SET object=object+1 WHERE id=?",[id.0]).unwrap();
 assert!(!reader.matches(id,&file),"phase reader must reread changed identity, not reuse the earlier proof");
 c.db.execute("UPDATE node SET object=object-1 WHERE id=?",[id.0]).unwrap();assert!(reader.matches(id,&file));
}
#[test]fn path_dir_link_and_missing_rows_are_not_cached(){
 let(_s,c,id,file)=fixture();let mut reader=c.admission_binding_reader().unwrap();assert!(reader.matches(id,&file));let moved=file.path.with_file_name("moved");
 c.db.execute("UPDATE node SET path=? WHERE id=?",params![raw(&moved),id.0]).unwrap();assert!(!reader.matches(id,&file));
 c.db.execute("UPDATE node SET path=?,link=1 WHERE id=?",params![raw(&file.path),id.0]).unwrap();assert!(!reader.matches(id,&file));
 c.db.execute("UPDATE node SET link=0,dir=0 WHERE id=?",[id.0]).unwrap();assert!(!reader.matches(id,&file));
 c.db.execute("UPDATE node SET dir=1 WHERE id=?",[id.0]).unwrap();assert!(reader.matches(id,&file));
 c.db.execute("DELETE FROM node WHERE id=?",[id.0]).unwrap();assert!(!reader.matches(id,&file));
}
#[test]fn complete_entry_decode_errors_and_recovery_are_preserved(){
 let(_s,c,id,file)=fixture();let original=c.entry(id).unwrap();let mut reader=c.admission_binding_reader().unwrap();assert_eq!(reader.entry(id).unwrap(),original);
 let details:String=c.db.query_row("SELECT details FROM node WHERE id=?",[id.0],|r|r.get(0)).unwrap();
 // Partial JSON indexes reject malformed text before it reaches the reader.
 // Also inject valid JSON with an invalid entry schema to exercise decode recovery.
 assert!(c.db.execute("UPDATE node SET details='not-json' WHERE id=?",[id.0]).is_err());
 assert_eq!(reader.entry(id).unwrap(),original);
 c.db.execute("UPDATE node SET details='[]' WHERE id=?",[id.0]).unwrap();let corrupt=c.entry(id).unwrap();assert!(matches!(corrupt.details.verification,EntryVerification::Failed(_)));assert_eq!(reader.entry(id).unwrap(),corrupt);assert_eq!(reader.matches(id,&file),c.entry(id).is_ok_and(|entry|entry.file==file&&entry.is_dir&&!entry.is_link));
 c.db.execute("UPDATE node SET size='not-an-integer' WHERE id=?",[id.0]).unwrap();assert!(c.entry(id).is_err());assert!(reader.entry(id).is_err());assert!(!reader.matches(id,&file));
 c.db.execute("UPDATE node SET details=?,size=?,modified=modified+1 WHERE id=?",params![details,original.size+123,id.0]).unwrap();assert_eq!(reader.entry(id).unwrap(),c.entry(id).unwrap());assert!(reader.matches(id,&file));
}
#[test]fn externally_changed_catalog_is_observed_between_queries(){
 let(sample,c,id,file)=fixture();let mut reader=c.admission_binding_reader().unwrap();assert!(reader.matches(id,&file));
 let external=crate::sqlite_paths::open(&sample.0.join("cache.sqlite"), rusqlite::OpenFlags::default()).unwrap();// Match the live catalog's persistent rollback journal. A second
 // writer must not try to delete the still-open journal on Windows.
 external.pragma_update(None, "journal_mode", "PERSIST").unwrap();
 external.busy_timeout(std::time::Duration::from_millis(500)).unwrap();
 external.execute("UPDATE node SET object=object+99 WHERE id=?",[id.0]).unwrap();assert!(!reader.matches(id,&file));
 external.execute("UPDATE node SET object=object-99 WHERE id=?",[id.0]).unwrap();assert!(reader.matches(id,&file));
}
#[test]fn schema_failure_is_not_hidden_and_statement_can_recover(){
 let(_s,c,id,file)=fixture();let mut reader=c.admission_binding_reader().unwrap();assert!(reader.matches(id,&file));
 c.db.execute_batch("ALTER TABLE node RENAME TO owned_reader_node").unwrap();assert!(!reader.matches(id,&file));
 c.db.execute_batch("ALTER TABLE owned_reader_node RENAME TO node").unwrap();assert!(reader.matches(id,&file));
}
#[test]fn native_changes_require_a_new_phase_and_do_not_reuse_old_path(){
 let(sample,mut c,id,file)=fixture();{let mut reader=c.admission_binding_reader().unwrap();assert!(reader.matches(id,&file));}
 let root=file.path.parent().unwrap();std::fs::rename(&file.path,root.join("moved")).unwrap();let row=c.root(1).unwrap();c.scan(row,&Cancel::default()).unwrap();
 let mut reader=c.admission_binding_reader().unwrap();assert!(!reader.matches(id,&file));let changed=c.entry(id).unwrap();assert_eq!(changed.file.id,file.id);assert_ne!(changed.file.path,file.path);assert!(reader.matches(id,&changed.file));drop(reader);drop(c);drop(sample);
}
