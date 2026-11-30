//! Actual production SQLite/native-stage atomicity; no test delay in release code.
use super::*;
use crate::commit_test_gate::{self,Point};
use std::time::Duration;
#[test]fn persistent_journal_retains_rollback_and_has_bounded_retention(){
 let s=tests::Sample::new();let c=s.catalog();
 let mode:String=c.db.query_row("PRAGMA journal_mode",[],|r|r.get(0)).unwrap();assert_eq!(mode,"persist");
 let limit:i64=c.db.query_row("PRAGMA journal_size_limit",[],|r|r.get(0)).unwrap();assert_eq!(limit,4194304);
 c.db.execute_batch("CREATE TABLE owned_journal_probe(id INTEGER PRIMARY KEY,payload BLOB);INSERT INTO owned_journal_probe VALUES(1,zeroblob(5242880));").unwrap();
 c.db.execute_batch("BEGIN;UPDATE owned_journal_probe SET payload=zeroblob(1);ROLLBACK;").unwrap();
 let bytes:i64=c.db.query_row("SELECT length(payload) FROM owned_journal_probe",[],|r|r.get(0)).unwrap();assert_eq!(bytes,5242880);
 c.db.execute_batch("DELETE FROM owned_journal_probe;").unwrap();
 let file:String=c.db.query_row("SELECT file FROM pragma_database_list WHERE name='main'",[],|r|r.get(0)).unwrap();
 assert!(fs::metadata(format!("{file}-journal")).unwrap().len()<=4194304);
 let check:String=c.db.query_row("PRAGMA quick_check",[],|r|r.get(0)).unwrap();assert_eq!(check,"ok");
}
fn setup()->(tests::Sample,Catalog,RowId){
 let sample=tests::Sample::new();let path=sample.root();fs::write(path.join("old.txt"),b"old").unwrap();
 let mut c=sample.catalog();let root=c.open_panel(186,&path).unwrap();c.scan(root,&Cancel::default()).unwrap();c.enqueue_expansion(186,root,Expansion::All).unwrap();
 fs::create_dir_all(path.join("new/deep")).unwrap();fs::write(path.join("new.txt"),b"new").unwrap();(sample,c,root)
}
fn stage(sample:&tests::Sample,c:&Catalog,id:RowId)->ScanStage {
 prepare_scan_for_view(c.entry(id).unwrap(),sample.0.join("owned-stage.sqlite"),&Cancel::default(),true).unwrap()
}
fn children(c:&Catalog,id:RowId)->usize{c.db.query_row("SELECT count(*) FROM node WHERE parent=?",[id.0],|r|r.get(0)).unwrap()}
fn pending(c:&Catalog)->Vec<(i64,i64)>{let mut s=c.db.prepare("SELECT node,depth FROM work WHERE panel=186 ORDER BY node").unwrap();s.query_map([],|r|Ok((r.get(0)?,r.get(1)?))).unwrap().map(std::result::Result::unwrap).collect()}
fn before(c:&Catalog,id:RowId){assert_eq!(children(c,id),1);assert_eq!(pending(c),vec![(id.0,-1)]);assert!(c.db.is_autocommit());}
fn after(c:&Catalog,id:RowId){assert_eq!(children(c,id),3);let work=pending(c);assert_eq!(work.len(),1);assert_ne!(work[0].0,id.0);assert_eq!(work[0].1,-1);assert!(c.expanded(186,id).unwrap());assert!(c.db.is_autocommit());}
fn failing_delete(c:&Catalog){c.db.execute_batch("CREATE TEMP TRIGGER owned_fail_work BEFORE DELETE ON work BEGIN SELECT RAISE(ABORT,'owned frontier failure'); END;").unwrap();}
#[test]fn alt186_legacy_red_writes_data_before_frontier_sql_failure(){
 let(s,mut c,id)=setup();failing_delete(&c);let stage=stage(&s,&c,id);assert!(matches!(c.apply_scan_publication(id,stage,&Cancel::default(),true).unwrap(),ScanPublication::Applied(_)));
 assert!(c.complete_expansion_work(186,id,-1,true).unwrap_err().contains("owned frontier failure"));assert_eq!(children(&c,id),3);assert_eq!(pending(&c),vec![(id.0,-1)]);
}
#[test]fn alt186_frontier_sql_failure_rolls_back_data_and_intent_then_retry(){
 let(s,mut c,id)=setup();failing_delete(&c);let st=stage(&s,&c,id);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);
 assert!(r.unwrap_err().contains("owned frontier failure"));assert_eq!(f,FrontierPublication::AtomicPending);before(&c,id);
 c.db.execute_batch("DROP TRIGGER owned_fail_work").unwrap();let st=stage(&s,&c,id);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);assert!(matches!(r.unwrap(),ScanPublication::Applied(_)));assert_eq!(f,FrontierPublication::Committed);after(&c,id);
}
#[test]fn alt186_real_commit_failure_rolls_back_data_and_frontier(){
 let(s,mut c,id)=setup();c.db.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE owned_deferred(value INTEGER REFERENCES node(id) DEFERRABLE INITIALLY DEFERRED); CREATE TEMP TRIGGER owned_fail_commit AFTER DELETE ON work BEGIN INSERT INTO owned_deferred VALUES(-987654321); END;").unwrap();
 let st=stage(&s,&c,id);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);assert!(r.unwrap_err().contains("FOREIGN KEY"));assert_eq!(f,FrontierPublication::AtomicPending);before(&c,id);assert_eq!(c.db.query_row("SELECT count(*) FROM owned_deferred",[],|r|r.get::<_,usize>(0)).unwrap(),0);
 c.db.execute_batch("DROP TRIGGER owned_fail_commit").unwrap();let st=stage(&s,&c,id);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);assert!(r.is_ok());assert_eq!(f,FrontierPublication::Committed);after(&c,id);
}
#[test]fn alt186_apply_sql_failure_rolls_back_without_advancing_frontier(){
 let(s,mut c,id)=setup();c.db.execute_batch("CREATE TEMP TRIGGER owned_fail_node BEFORE INSERT ON node BEGIN SELECT RAISE(ABORT,'owned node failure'); END;").unwrap();let st=stage(&s,&c,id);let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);assert!(r.unwrap_err().contains("owned node failure"));assert_eq!(f,FrontierPublication::AtomicPending);before(&c,id);
}
fn cancelled_at(point:Point){
 let(s,mut c,id)=setup();let st=stage(&s,&c,id);let cancel=Cancel::default();let token=cancel.clone();let(rx,mut release)=commit_test_gate::install(&c.entry(id).unwrap().file.path,point);
 let task=std::thread::spawn(move||{let(r,f)=c.apply_scan_and_frontier(id,st,&token,true,186,-1);(c,r,f)});
 let hit=rx.recv_timeout(Duration::from_secs(4)).unwrap();assert_eq!(hit.in_transaction,point==Point::BeforeCommit);cancel.cancel();release.release();let(c,r,f)=task.join().unwrap();
 if point==Point::BeforeCommit{assert_eq!(r.unwrap(),ScanPublication::Cancelled);assert_eq!(f,FrontierPublication::AtomicPending);before(&c,id)}else{assert!(matches!(r.unwrap(),ScanPublication::Applied(_)));assert_eq!(f,FrontierPublication::Committed);after(&c,id)}
}
#[test]fn alt186_cancel_inside_transaction_rolls_back_both(){cancelled_at(Point::BeforeCommit)}
#[test]fn alt186_cancel_after_commit_keeps_both(){cancelled_at(Point::AfterCommit)}
#[test]fn alt186_cancel_before_apply_leaves_data_and_intent(){let(s,mut c,id)=setup();let st=stage(&s,&c,id);let cancel=Cancel::default();cancel.cancel();let(r,f)=c.apply_scan_and_frontier(id,st,&cancel,true,186,-1);assert_eq!(r.unwrap(),ScanPublication::Cancelled);assert_eq!(f,FrontierPublication::Separate);before(&c,id);}
#[test]fn alt186_changed_intent_and_identity_cannot_publish_stale_stage(){
 for changed_identity in [false,true]{let(s,mut c,id)=setup();let st=stage(&s,&c,id);
 if changed_identity{c.db.execute("UPDATE node SET object=object+1 WHERE id=?",[id.0]).unwrap();}else{c.db.execute("UPDATE work SET depth=1 WHERE panel=186",[]).unwrap();}
 let(r,_)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,-1);assert_eq!(r.unwrap(),ScanPublication::Superseded);assert_eq!(children(&c,id),1);assert_eq!(pending(&c),vec![(id.0,if changed_identity{-1}else{1})]);}
}
#[test]fn alt186_depth_and_link_frontier_match_existing_queue_semantics(){
 for (depth,link) in [(0,false),(1,false),(2,false),(-1,false),(-1,true)]{let(s,mut c,id)=setup();c.db.execute("DELETE FROM expanded WHERE panel=186",[]).unwrap();c.db.execute("UPDATE work SET depth=? WHERE panel=186",[depth]).unwrap();let st=stage(&s,&c,id);if link{c.db.execute("UPDATE node SET link=1 WHERE id=?",[id.0]).unwrap();}
 let(r,f)=c.apply_scan_and_frontier(id,st,&Cancel::default(),true,186,depth);assert!(r.is_ok());assert_eq!(f,FrontierPublication::Committed);assert_eq!(c.expanded(186,id).unwrap(),depth!=0);assert_eq!(pending(&c).len(),usize::from(!link&&(depth<0||depth>1)));
 }
}
