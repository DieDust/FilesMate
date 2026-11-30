use super::*;
const INDEX:&str="node_directory_event_path";
const QUERY:&str="SELECT id FROM node WHERE dir=1 AND (path=?1 OR path=?2)";
fn database()->Catalog{Catalog::open(Path::new(":memory:")).unwrap()}
fn insert(c:&Catalog,p:&Path,dir:bool,link:bool)->RowId{
 c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state)VALUES(NULL,?1,?1,'fixture','','',1,1,?2,?3,0,0,'\"Unknown\"')",params![raw(p),dir,link]).unwrap();RowId(c.db.last_insert_rowid())
}
fn set(c:&Catalog,p:&Path)->std::collections::BTreeSet<i64>{c.affected(p).unwrap().into_iter().map(|id|id.0).collect()}
fn plan(c:&Catalog,p:&Path)->Vec<String>{c.db.prepare(&format!("EXPLAIN QUERY PLAN {QUERY}")).unwrap().query_map(params![raw(p),raw(p.parent().unwrap_or(p))],|r|r.get(3)).unwrap().collect::<rusqlite::Result<_>>().unwrap()}
#[test]fn query_plan_and_case_reparse_byte_semantics_match_original_scan(){
 let c=database();let a=PathBuf::from(r"E:\case\Folder");let lower=PathBuf::from(r"E:\case\folder");let unicode=PathBuf::from(r"E:\case\中文目录");insert(&c,&a,true,false);insert(&c,&lower,true,false);insert(&c,&unicode,true,true);insert(&c,&unicode,false,false);
 let cases=[a.clone(),a.join("child.txt"),lower.clone(),lower.join("child.txt"),unicode.clone(),unicode.join("child.txt"),PathBuf::from(r"e:\CASE\FOLDER"),PathBuf::from(r"E:\case\missing")];
 let indexed:Vec<_>=cases.iter().map(|p|set(&c,p)).collect();assert!(plan(&c,&a).iter().any(|p|p.contains(INDEX)));
 c.db.execute_batch("DROP INDEX node_directory_event_path").unwrap();assert!(plan(&c,&a).iter().any(|p|p.contains("SCAN node")));assert_eq!(indexed,cases.iter().map(|p|set(&c,p)).collect::<Vec<_>>());
 assert_ne!(set(&c,&a),set(&c,&lower),"Preserve existing exact UTF16 path bytes; do not silently case-fold");assert_eq!(set(&c,&unicode).len(),1,"Keep link-directory lookup, never follow it");
}
#[test]fn directory_file_duplicate_root_and_parent_event_routes_are_unchanged(){
 let c=database();let p=PathBuf::from(r"E:\fixture\same");let a=insert(&c,&p,true,false);let b=insert(&c,&p,true,false);insert(&c,&p,false,false);let expected=std::collections::BTreeSet::from([a.0,b.0]);assert_eq!(set(&c,&p),expected);assert_eq!(set(&c,&p.join("file.txt")),expected);assert!(set(&c,&p.join("deeper/file.txt")).is_empty(),"Do not broaden to arbitrary nearest ancestor");
 c.db.execute("UPDATE node SET available=0 WHERE id=?",params![a.0]).unwrap();assert_eq!(set(&c,&p),expected,"Keep original stale-node invalidation semantics");
}
#[test]fn path_index_tracks_rename_delete_and_rollback_without_stale_rows(){
 let c=database();let a=PathBuf::from(r"E:\fixture\before");let b=PathBuf::from(r"E:\fixture\after");let id=insert(&c,&a,true,false);c.db.execute("UPDATE node SET path=?1 WHERE id=?2",params![raw(&b),id.0]).unwrap();assert!(set(&c,&a).is_empty());assert_eq!(set(&c,&b),std::collections::BTreeSet::from([id.0]));
 c.db.execute_batch("BEGIN").unwrap();c.db.execute("UPDATE node SET path=?1 WHERE id=?2",params![raw(&a),id.0]).unwrap();assert!(c.db.execute("INSERT INTO node(path)VALUES(NULL)",[]).is_err());c.db.execute_batch("ROLLBACK").unwrap();assert!(set(&c,&a).is_empty());assert_eq!(set(&c,&b),std::collections::BTreeSet::from([id.0]));c.db.execute("DELETE FROM node WHERE id=?",params![id.0]).unwrap();assert!(set(&c,&b).is_empty());
}
#[test]fn partial_index_remains_bounded_to_directories_and_updates_dir_changes(){
 let c=database();let path=PathBuf::from(r"E:\fixture\kind");let id=insert(&c,&path,false,false);assert!(set(&c,&path).is_empty());c.db.execute("UPDATE node SET dir=1 WHERE id=?",params![id.0]).unwrap();assert_eq!(set(&c,&path),std::collections::BTreeSet::from([id.0]));c.db.execute("UPDATE node SET dir=0 WHERE id=?",params![id.0]).unwrap();assert!(set(&c,&path).is_empty());let sql:String=c.db.query_row("SELECT sql FROM sqlite_master WHERE name=?",params![INDEX],|r|r.get(0)).unwrap();assert!(sql.ends_with("WHERE dir=1"));
}
