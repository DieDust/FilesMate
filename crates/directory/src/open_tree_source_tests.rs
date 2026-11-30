//! In-memory production catalog regressions; no directory enumeration/native calls.
use super::*;
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
fn entry(id:u64,name:&str,dir:bool)->Entry {
    let mut entry=sort_metadata_tests::entry(id,PathBuf::from(format!("C:/FilesMate-owned-memory-only/{name}")),dir);
    entry.name=name.into();entry.details.attributes=Some(if dir{16}else{32});entry
}
fn fixture(leaves:usize)->(Catalog,RowId,RowId,RowId) {
    let c=Catalog::open_with_tag_catalog(Path::new(":memory:"),None).unwrap();
    let mut rows=vec![entry(2,"a",true),entry(3,"z",true)];
    rows.extend((0..leaves).map(|n|entry(n as u64+10,&format!("file-{n}"),false)));
    let root=sort_metadata_tests::seed(&c,Path::new("C:/FilesMate-owned-memory-only"),&rows);
    let id=|name:&str|RowId(c.db.query_row("SELECT id FROM node WHERE parent=? AND name=?",params![root.0,name],|r|r.get(0)).unwrap());
    let(a,z)=(id("a"),id("z"));(c,root,a,z)
}
#[test]
fn open_root_and_directory_validation_do_not_visit_unrelated_cached_files() {
    let(c,root,a,_)=fixture(4096);
    let steps=Arc::new(AtomicUsize::new(0));let counted=steps.clone();
    c.db.progress_handler(1,Some(move||{counted.fetch_add(1,Ordering::Relaxed);false})).unwrap();
    c.enqueue_expansion(1,a,Expansion::One).unwrap();
    c.db.progress_handler(0,None::<fn()->bool>).unwrap();
    assert!(steps.load(Ordering::Relaxed)<1000);
    c.enqueue_expansion(1,root,Expansion::One).unwrap();
    assert_eq!(c.next_work(1).unwrap(),Some((root,1)));
}
#[test]
fn viewport_demand_orders_real_claims_and_ready_head_with_no_membership_loss() {
    let(c,root,a,z)=fixture(32);
    c.enqueue_expansion(1,root,Expansion::All).unwrap();c.finish_work(1,root,-1,true).unwrap();
    for(seq,row)in[(0,a),(100,z)] {c.db.execute("INSERT INTO visible VALUES(1,?,?,0)",params![seq,row.0]).unwrap();}
    assert_eq!(c.next_work_at(1,100).unwrap(),Some((z,-1)));
    assert_eq!(c.next_unclaimed_work_at(1,&[],100).unwrap(),Some((z,-1)));
    assert_eq!(c.next_unclaimed_work_at(1,&[z],100).unwrap(),Some((a,-1)));
    c.finish_work(1,z,-1,true).unwrap();assert_eq!(c.next_work_at(1,100).unwrap(),Some((a,-1)));
    c.finish_work(1,a,-1,true).unwrap();assert_eq!(c.next_work_at(1,100).unwrap(),None);
    assert_eq!(c.db.query_row("SELECT count(*) FROM node WHERE parent=?",[root.0],|r|r.get::<_,usize>(0)).unwrap(),34);
    c.stop_work(1).unwrap();c.enqueue_expansion(1,root,Expansion::All).unwrap();
    assert_eq!(c.next_work_at(1,100).unwrap(),Some((root,-1)));
}
#[test]
fn collapse_keeps_full_membership_selection_and_anchor_on_nearest_visible_parent() {
    let(mut c,root,a,_)=fixture(32);
    let e=entry(100,"leaf",false);
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?,?,?,?,?,'',1,100,0,0,0,0,?)",params![a.0,raw(&e.file.path),raw(Path::new("leaf")),"leaf","leaf",state_text(&LoadState::Complete)]).unwrap();
    let leaf=RowId(c.db.last_insert_rowid());
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[a.0]).unwrap();
    c.db.execute("INSERT INTO selection VALUES(1,?)",[leaf.0]).unwrap();
    c.project(1,&ViewOptions::default(),Some(leaf),0).unwrap();
    let before=c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,usize>(0)).unwrap();
    c.enqueue_expansion(1,a,Expansion::Collapse).unwrap();
    let result=c.project(1,&ViewOptions::default(),Some(leaf),0).unwrap();
    let anchor=c.db.query_row("SELECT node FROM visible WHERE panel=1 AND seq=?",[result.3 as i64],|r|r.get::<_,i64>(0)).unwrap();
    assert_eq!(anchor,a.0);assert_eq!(result.2,1);assert!(c.expanded(1,root).unwrap());
    assert!(!c.expanded(1,a).unwrap());
    assert_eq!(c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,usize>(0)).unwrap(),before);
}
