//! Deterministic real-SQL interruption; no sleeps or delayed production worker.
use super::*;
use std::sync::{Arc,atomic::{AtomicU64,AtomicUsize,Ordering as AtomicOrdering}};
use projection_control::Control;
fn fixture()->Catalog {
    let mut c=Catalog::open(Path::new(":memory:")).unwrap();
    let rows=(2..5002).rev().map(|id|{
        let mut e=sort_metadata_tests::entry(id,PathBuf::from(format!("E:/owned/item-{id}.txt")),false);
        e.details.attributes=Some(32);e
    }).collect::<Vec<_>>();
    sort_metadata_tests::seed(&c,Path::new("E:/owned"),&rows);
    c.project(1,&ViewOptions::default(),None,0).unwrap();c
}
fn visible(c:&Catalog)->Vec<(i64,i64,i64)> {
    c.db.prepare("SELECT seq,node,depth FROM visible WHERE panel=1 ORDER BY seq").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
}
#[test]fn tree101_mid_insert_epoch_yield_rolls_back_and_preserves_anchor_selection(){
    let mut c=fixture();let before=visible(&c);let anchor=RowId(before[123].1);
    c.db.execute("INSERT INTO selection(panel,node) VALUES(1,?)",[anchor.0]).unwrap();
    let epoch=Arc::new(AtomicU64::new(4));let observed=Arc::new(AtomicUsize::new(0));
    let e=epoch.clone();let count=observed.clone();
    c.db.create_collation("FM_NATURAL",move|a,b|{if count.fetch_add(1,AtomicOrdering::Relaxed)==100{e.fetch_add(1,AtomicOrdering::Release);}natural(a,b)}).unwrap();
    let base=Arc::strong_count(&epoch);
    let options=ViewOptions{descending:true,..Default::default()};
    let result=c.project_interruptible(1,&options,Some(anchor),0,Some(Control{epoch:epoch.clone(),expected:4,cancel:None,page:None})).unwrap();
    assert_eq!(result,None);assert!(observed.load(AtomicOrdering::Relaxed)>100);
    assert_eq!(visible(&c),before);assert!(c.db.is_autocommit());assert_eq!(Arc::strong_count(&epoch),base);
    c.db.execute_batch("BEGIN;ROLLBACK;").unwrap();
    let next=c.project_interruptible(1,&options,Some(anchor),0,Some(Control{epoch:epoch.clone(),expected:5,cancel:None,page:None})).unwrap().unwrap();
    let expected=c.project(1,&options,Some(anchor),0).unwrap();assert_eq!(next,expected);
    assert_eq!(next.0,5000);assert_eq!(next.2,1);assert_eq!(Arc::strong_count(&epoch),base);
    epoch.fetch_add(1,AtomicOrdering::Release);
    assert_eq!(c.db.query_row("SELECT count(*) FROM node a JOIN node b ON a.id=b.id",[],|r|r.get::<_,usize>(0)).unwrap(),5001);
}
#[test]fn tree101_cancel_edge_yields_once_but_cancelled_terminal_projects(){
    let mut c=fixture();let before=visible(&c);let epoch=Arc::new(AtomicU64::new(0));let cancel=Cancel::default();let observed=Arc::new(AtomicUsize::new(0));
    let flag=cancel.clone();let count=observed.clone();
    c.db.create_collation("FM_NATURAL",move|a,b|{if count.fetch_add(1,AtomicOrdering::Relaxed)==100{flag.cancel();}natural(a,b)}).unwrap();
    let control=Control{epoch:epoch.clone(),expected:0,cancel:Some(cancel.clone()),page:None};
    assert_eq!(c.project_interruptible(1,&ViewOptions::default(),None,0,Some(control.clone())).unwrap(),None);
    assert_eq!(visible(&c),before);assert!(c.db.is_autocommit());
    assert_eq!(c.project_interruptible(1,&ViewOptions::default(),None,0,Some(control)).unwrap().unwrap().0,5000);
}
#[test]fn tree101_real_sql_error_is_not_a_benign_yield_and_handler_is_released(){
    let mut c=fixture();let epoch=Arc::new(AtomicU64::new(9));let base=Arc::strong_count(&epoch);
    c.db.execute_batch("DROP TABLE visible").unwrap();
    let result=c.project_interruptible(1,&ViewOptions::default(),None,0,Some(Control{epoch:epoch.clone(),expected:9,cancel:None,page:None}));
    assert!(result.unwrap_err().contains("no such table"));assert!(c.db.is_autocommit());assert_eq!(Arc::strong_count(&epoch),base);
    epoch.fetch_add(1,AtomicOrdering::Release);assert_eq!(c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,usize>(0)).unwrap(),5001);
}

#[test]fn page235_mid_projection_page_yield_preserves_old_rows_and_next_retry(){
 let mut c=fixture();let before=visible(&c);let page=Arc::new(std::sync::atomic::AtomicBool::new(false));let counter=Arc::new(AtomicUsize::new(0));let flag=page.clone();let seen=counter.clone();
 c.db.create_collation("FM_NATURAL",move|a,b|{if seen.fetch_add(1,AtomicOrdering::Relaxed)==100{flag.store(true,AtomicOrdering::Release);}natural(a,b)}).unwrap();
 let options=ViewOptions{descending:true,..Default::default()};let anchor=RowId(before[100].1);c.db.execute("INSERT INTO selection(panel,node) VALUES(1,?)",[anchor.0]).unwrap();
 let control=Control{epoch:Arc::new(AtomicU64::new(0)),expected:0,cancel:None,page:Some(page)};
 assert_eq!(c.project_interruptible(1,&options,Some(anchor),0,Some(control)).unwrap(),None);assert_eq!(visible(&c),before);assert!(c.db.is_autocommit());
 assert!(!c.page(1,0).unwrap().is_empty());let retry=c.project_interruptible(1,&options,Some(anchor),0,None).unwrap().unwrap();let reference=c.project(1,&options,Some(anchor),0).unwrap();assert_eq!(retry,reference);assert_eq!(retry.0,5000);assert_eq!(retry.2,1);
}
