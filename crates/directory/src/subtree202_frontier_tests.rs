//! Real catalog/native scan: cached depth0 may never steal descendantAll work.
use super::*;
use std::path::PathBuf;
fn drain(c:&mut Catalog){let mut count=0;while let Some((row,depth))=c.next_work(1).unwrap(){count+=1;assert!(count<30);c.scan(row,&Cancel::default()).unwrap();c.finish_work(1,row,depth,true).unwrap();}}
fn fixture(label:&str)->(PathBuf,Catalog,RowId,RowId,RowId){
 let base=PathBuf::from(std::env::var_os("FM_WATCH196_TEST_ROOT").unwrap()).join(format!("frontier-{label}-{}",std::process::id()));assert!(!base.exists());let root=base.join("ancestor");std::fs::create_dir_all(root.join("games/old")).unwrap();std::fs::create_dir_all(root.join("sibling")).unwrap();std::fs::write(root.join("games/old/old.txt"),b"old").unwrap();std::fs::write(root.join("sibling/old.txt"),b"old").unwrap();let mut c=Catalog::open(&base.join("cache.sqlite")).unwrap();let id=c.open_panel(1,&root).unwrap();c.scan(id,&Cancel::default()).unwrap();let child=|c:&Catalog,name:&str|c.db.query_row("SELECT id FROM node WHERE parent=? AND name=?",params![id.0,name],|r|Ok(RowId(r.get(0)?))).unwrap();let target=child(&c,"games");let other=child(&c,"sibling");c.enqueue_expansion(1,target,Expansion::All).unwrap();drain(&mut c);c.scan(other,&Cancel::default()).unwrap();(base,c,id,target,other)
}
#[test]fn cached_old_directory_new_depth_is_not_lost_to_refresh_work(){
 let(base,mut c,_,target,other)=fixture("new-depth");let root=base.join("ancestor");std::fs::create_dir_all(root.join("games/old/new")).unwrap();std::fs::write(root.join("games/old/new/new-file.txt"),b"new").unwrap();std::fs::write(root.join("sibling/added.txt"),b"outside").unwrap();
 c.enqueue_expansion(1,target,Expansion::All).unwrap();c.reconcile_outside_subtree(1,target).unwrap();drain(&mut c);
 let exists:bool=c.db.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE path=?)",[raw(&root.join("games").join("old").join("new").join("new-file.txt"))],|r|r.get(0)).unwrap();assert!(exists,"cached descendantAll must discover new nested membership");
 assert!(c.db.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE parent=? AND name='added.txt')",[other.0],|r|r.get::<_,bool>(0)).unwrap());
}
#[test]fn pending_all_depth_is_preserved_and_unknown_sibling_not_traversed(){
 let(base,mut c,root,target,other)=fixture("intent");let hidden=base.join("ancestor").join("sibling").join("unknown");std::fs::create_dir_all(&hidden).unwrap();std::fs::write(hidden.join("not-read.txt"),b"not-read").unwrap();c.enqueue_expansion(1,target,Expansion::All).unwrap();c.reconcile_outside_subtree(1,target).unwrap();assert_eq!(c.db.query_row("SELECT depth FROM work WHERE panel=1 AND node=?",[target.0],|r|r.get::<_,i64>(0)).unwrap(),-1);assert!(c.db.query_row("SELECT EXISTS(SELECT 1 FROM work WHERE panel=1 AND node=?)",[root.0],|r|r.get::<_,bool>(0)).unwrap());assert!(c.db.query_row("SELECT EXISTS(SELECT 1 FROM work WHERE panel=1 AND node=?)",[other.0],|r|r.get::<_,bool>(0)).unwrap());
 let count:usize=c.db.query_row("WITH RECURSIVE t(id) AS(SELECT id FROM node WHERE parent=?1 UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT count(*) FROM work WHERE panel=1 AND node IN(SELECT id FROM t)",[target.0],|r|r.get(0)).unwrap();assert_eq!(count,0);drain(&mut c);assert!(!c.db.query_row("SELECT EXISTS(SELECT 1 FROM node WHERE path=?)",[raw(&hidden.join("not-read.txt"))],|r|r.get::<_,bool>(0)).unwrap());
}
