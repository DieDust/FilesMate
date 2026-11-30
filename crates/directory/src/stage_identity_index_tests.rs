//! The index changes no metadata preservation predicates or identity semantics.
use super::*;
const SQL:[&str;4]=[r#"DELETE FROM stale_access WHERE node IN(SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.base=s.base WHERE n.volume!=s.volume OR n.object!=s.object OR n.dir!=s.dir OR n.link!=s.link OR (n.size!=s.size AND NOT(n.dir=1 AND n.link=0)) OR n.modified!=s.modified OR n.available=0 OR json_extract(n.details,'$.attributes') IS NOT json_extract(s.details,'$.attributes') OR json_extract(n.details,'$.created_ms') IS NOT json_extract(s.details,'$.created_ms'))"#,
r#"DELETE FROM stale_access WHERE node IN(SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.volume=s.volume AND n.object=s.object WHERE json_extract(s.details,'$.verification')='HandleVerified')"#,
r#"INSERT OR IGNORE INTO stale_access SELECT n.id FROM node n JOIN stage s ON n.parent=?1 AND n.base=s.base WHERE json_extract(s.details,'$.verification')='DirectorySnapshot' AND json_extract(n.details,'$.verification')='HandleVerified' AND n.volume=s.volume AND n.object=s.object AND n.dir=s.dir AND n.link=s.link AND (n.size=s.size OR (n.dir=1 AND n.link=0)) AND n.modified=s.modified AND n.available=1 AND json_extract(n.details,'$.attributes') IS json_extract(s.details,'$.attributes') AND json_extract(n.details,'$.created_ms') IS json_extract(s.details,'$.created_ms') AND json_extract(n.details,'$.accessed_ms') IS NOT json_extract(s.details,'$.accessed_ms')"#,
r#"UPDATE stage SET details=(SELECT n.details FROM node n WHERE n.parent=?1 AND n.base=stage.base),size=(SELECT n.size FROM node n WHERE n.parent=?1 AND n.base=stage.base) WHERE json_extract(details,'$.verification')='DirectorySnapshot' AND EXISTS(SELECT 1 FROM node n WHERE n.parent=?1 AND n.base=stage.base AND n.volume=stage.volume AND n.object=stage.object AND n.dir=stage.dir AND n.link=stage.link AND (n.size=stage.size OR (n.dir=1 AND n.link=0)) AND n.modified=stage.modified AND n.available=1 AND json_extract(n.details,'$.attributes') IS json_extract(stage.details,'$.attributes') AND json_extract(n.details,'$.created_ms') IS json_extract(stage.details,'$.created_ms') AND (json_type(n.details,'$.verification.Failed') IS NOT NULL OR ?2=0 OR json_extract(n.details,'$.accessed_ms') IS json_extract(stage.details,'$.accessed_ms')))"#];
fn fixture(indexed:bool)->(Catalog,RowId){
 let c=Catalog::open(Path::new(":memory:")).unwrap();
 if !indexed{c.db.execute_batch("DROP INDEX stage_identity;").unwrap();}
 let mut es=vec![];
 for i in 0..24u64{let mut e=sort_metadata_tests::entry(100+i,format!("E:/owned-index/item-{i}").into(),i==6);e.name=format!("item-{i}");e.size=80+i;e.modified_ms=500;e.details.created_ms=Some(400);e.details.accessed_ms=Some(600);e.details.attributes=Some(32);es.push(e);}
 // Two hardlink names may share a physical identity: the index must not be UNIQUE.
 es[2].file.id=es[1].file.id;
 let root=sort_metadata_tests::seed(&c,Path::new("E:/owned-index"),&es);
 c.db.execute("INSERT INTO stage SELECT base,path,name,key,kind,volume,object,dir,link,size,modified,json_set(details,'$.verification','DirectorySnapshot') FROM node WHERE parent=?",[root.0]).unwrap();
 c.db.execute("INSERT INTO stale_access SELECT id FROM node WHERE parent=?",[root.0]).unwrap();
 for (name,expr) in [
  ("item-0","json_set(details,'$.verification','HandleVerified')"),
  ("item-3","json_set(details,'$.accessed_ms',999)"),
  ("item-4","json_set(details,'$.attributes',2)"),
  ("item-5","json_set(details,'$.created_ms',999)"),
  ("item-8","json_set(details,'$.accessed_ms',999)"),
 ]{c.db.execute(&format!("UPDATE stage SET details={expr} WHERE name=?"),[name]).unwrap();}
 // Prior terminal access failure remains a real failure, never a synthetic success.
 c.db.execute("UPDATE node SET details=json_set(details,'$.verification',json('{\"Failed\":\"os5\"}')) WHERE name='item-8'",[]).unwrap();
 c.db.execute_batch("UPDATE stage SET size=0 WHERE name='item-6';UPDATE stage SET link=1 WHERE name='item-7';UPDATE stage SET object=9999 WHERE name='item-9';UPDATE stage SET volume=9 WHERE name='item-10';UPDATE stage SET size=999 WHERE name='item-11';UPDATE stage SET modified=999 WHERE name='item-12';UPDATE node SET available=0 WHERE name='item-13';UPDATE stage SET base=x'1234',name='renamed' WHERE name='item-14';").unwrap();
 (c,root)
}
fn snapshot(c:&Catalog)->Vec<String>{
 let mut rows=c.db.prepare("SELECT json_array(hex(base),name,volume,object,dir,link,size,modified,details) FROM stage ORDER BY base").unwrap().query_map([],|r|r.get::<_,String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
 let stale=c.db.prepare("SELECT node FROM stale_access ORDER BY node").unwrap().query_map([],|r|r.get::<_,i64>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();rows.push(format!("{stale:?}"));rows
}
fn apply(c:&Catalog,root:RowId,track:bool){for sql in SQL{if sql.contains("?2"){c.db.execute(sql,params![root.0,track]).unwrap();}else{c.db.execute(sql,[root.0]).unwrap();}}}
#[test]fn nav178_production_plan_uses_stage_identity_lookup(){
 let(c,root)=fixture(true);let plan=c.db.prepare(&format!("EXPLAIN QUERY PLAN {}",SQL[1])).unwrap().query_map([root.0],|r|r.get::<_,String>(3)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
 assert!(plan.iter().any(|s|s.contains("stage_identity")&&s.contains("volume=? AND object=?")),"{plan:?}");assert!(!plan.iter().any(|s|s=="SCAN s"),"{plan:?}");
}
#[test]fn nav178_metadata_all_fields_failures_hardlinks_equal_unindexed(){
 for track in [false,true]{let(old,r1)=fixture(false);let(new,r2)=fixture(true);apply(&old,r1,track);apply(&new,r2,track);assert_eq!(snapshot(&old),snapshot(&new));
  assert_eq!(new.db.query_row("SELECT count(*) FROM stage WHERE volume=1 AND object=101",[],|r|r.get::<_,i64>(0)).unwrap(),2);
  let failed:String=new.db.query_row("SELECT details FROM stage WHERE name='item-8'",[],|r|r.get(0)).unwrap();assert!(failed.contains("os5"));
  let created:i64=new.db.query_row("SELECT json_extract(details,'$.created_ms') FROM stage WHERE name='item-5'",[],|r|r.get(0)).unwrap();assert_eq!(created,999);
 }
}
#[test]fn nav178_rollback_leaves_stage_and_access_marks_unchanged(){
 let(c,root)=fixture(true);let before=snapshot(&c);c.db.execute_batch("BEGIN").unwrap();apply(&c,root,false);c.db.execute_batch("ROLLBACK").unwrap();assert_eq!(before,snapshot(&c));assert!(c.db.is_autocommit());
}
#[test]fn nav178_identity_lookup_is_scoped_to_current_parent(){
 let(c,root)=fixture(true);let other=c.open_panel_entry(2,&sort_metadata_tests::entry(55,PathBuf::from("E:/other-root"),true)).unwrap();
 c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)SELECT ?1,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state FROM node WHERE parent=?2",params![other.0,root.0]).unwrap();
 c.db.execute("INSERT OR IGNORE INTO stale_access SELECT id FROM node WHERE parent=?",[other.0]).unwrap();
 let before:i64=c.db.query_row("SELECT count(*) FROM stale_access WHERE node IN(SELECT id FROM node WHERE parent=?)",[other.0],|r|r.get(0)).unwrap();apply(&c,root,false);
 let after:i64=c.db.query_row("SELECT count(*) FROM stale_access WHERE node IN(SELECT id FROM node WHERE parent=?)",[other.0],|r|r.get(0)).unwrap();assert_eq!(before,after);assert_eq!(after,24);
}

#[test]fn p48_production_retain_join_matches_old_sql_for_mixed_rows_and_other_parent(){
 let source=include_str!("catalog.rs");let start=source.find("UPDATE stage SET details=n.details,size=n.size FROM node n").unwrap();let sql=source[start..].split("\",params![id.0,track_access]").next().unwrap();
 for track in [false,true]{let(old,r1)=fixture(true);let(new,r2)=fixture(true);
  for(c,root)in[(&old,r1),(&new,r2)]{
   let other=c.open_panel_entry(2,&sort_metadata_tests::entry(55,PathBuf::from("E:/other-root"),true)).unwrap();
   c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)SELECT ?1,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state FROM node WHERE parent=?2",params![other.0,root.0]).unwrap();
   c.db.execute_batch("UPDATE stage SET details=json_remove(details,'$.created_ms') WHERE name='item-15';UPDATE stage SET details=json_set(details,'$.created_ms',NULL) WHERE name='item-16';UPDATE stage SET size=NULL WHERE name='item-17';UPDATE stage SET details=NULL WHERE name='item-18';").unwrap();
   for before in &SQL[..3]{if before.contains("?2"){c.db.execute(before,params![root.0,track]).unwrap();}else{c.db.execute(before,[root.0]).unwrap();}}
  }
  old.db.execute(SQL[3],params![r1.0,track]).unwrap();new.db.execute(sql,params![r2.0,track]).unwrap();assert_eq!(snapshot(&old),snapshot(&new));
  let before=snapshot(&new);new.db.execute_batch("BEGIN").unwrap();new.db.execute(sql,params![r2.0,track]).unwrap();new.db.execute_batch("ROLLBACK").unwrap();assert_eq!(before,snapshot(&new));
 }
}
