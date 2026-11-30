//! Second-admission tests on the real production Catalog, not a cache model.
use super::*;

fn cache_rows(c:&Catalog)->usize {
    c.db.query_row("SELECT count(*) FROM projection_reuse",[],|r|r.get(0)).unwrap()
}
#[test]
fn projection_admission_commits_first_preserves_flat_then_fills_and_hits_across_panel() {
    let (mut c,root,dir)=fixture(70);let options=ViewOptions::default();
    c.project(1,&options,None,0).unwrap();
    let seen=c.projection_reuse.seen.clone();assert!(seen.is_some());
    assert!(c.projection_reuse.key.is_none());assert_eq!(cache_rows(&c),0);
    let expected=rows(&c,1);
    c.enqueue_expansion(1,root,Expansion::Collapse).unwrap();c.project(1,&options,None,0).unwrap();
    assert_eq!(c.projection_reuse.seen,seen);assert_eq!(cache_rows(&c),0);
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[dir.0]).unwrap();
    c.db.execute("INSERT INTO panel VALUES(2,?)",[root.0]).unwrap();
    c.db.execute("INSERT INTO expanded SELECT 2,node FROM expanded WHERE panel=1",[]).unwrap();
    c.db.execute("INSERT INTO selection VALUES(2,?)",[dir.0]).unwrap();
    let result=c.project(2,&options,Some(dir),9).unwrap();
    assert_eq!(result.2,1);assert_eq!(rows(&c,2),expected);
    assert_eq!(c.projection_reuse.hits,0);assert_eq!(c.projection_reuse.key,seen);assert_eq!(cache_rows(&c),expected.len());
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,1);
    // A new option or node revision is a first input again, not an automatic copy.
    let old_key=c.projection_reuse.key.clone();
    let other=ViewOptions{descending:true,..Default::default()};
    c.project(1,&other,None,0).unwrap();assert_eq!(c.projection_reuse.key,old_key);
    assert_ne!(c.projection_reuse.seen,old_key);assert_eq!(c.projection_reuse.hits,1);
    let observed=c.projection_reuse.seen.clone();
    insert(&c,dir,70000,"write-invalidates.txt",false,false);
    c.project(1,&other,None,0).unwrap();assert_ne!(c.projection_reuse.seen,observed);assert_eq!(c.projection_reuse.key,old_key);
}
#[test]
fn projection_admission_work_prefix_and_partial_never_count_as_first_success() {
    let (mut c,_,dir)=fixture(20);let options=ViewOptions::default();
    c.db.execute("INSERT INTO work VALUES(1,?,0)",[dir.0]).unwrap();
    c.project(1,&options,None,0).unwrap();assert!(c.projection_reuse.seen.is_none());assert!(c.projection_reuse.key.is_none());
    c.db.execute("DELETE FROM work",[]).unwrap();
    c.set_state(dir,LoadState::Partial("private permission".into())).unwrap();
    c.project(1,&options,None,0).unwrap();assert!(c.projection_reuse.seen.is_none());
    c.set_state(dir,LoadState::Complete).unwrap();c.project(1,&options,None,0).unwrap();
    assert!(c.projection_reuse.seen.is_some());assert!(c.projection_reuse.key.is_none());assert_eq!(cache_rows(&c),0);
    // Ineligible work with a different expanded prefix cannot replace this memory.
    let seen=c.projection_reuse.seen.clone();
    let nested=insert(&c,dir,80000,"branch",true,false);
    c.db.execute("INSERT INTO work VALUES(1,?,0)",[nested.0]).unwrap();
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.seen,seen);
    c.db.execute("DELETE FROM work",[]).unwrap();c.project(1,&options,None,0).unwrap();
    assert_ne!(c.projection_reuse.seen,seen);assert!(c.projection_reuse.key.is_none());
}
#[test]
fn projection_admission_sql_and_commit_failure_do_not_record_or_replace_keys() {
    let (mut c,_,_)=fixture(90);let options=ViewOptions::default();
    c.db.execute_batch("CREATE TEMP TRIGGER fail_first BEFORE INSERT ON visible BEGIN SELECT RAISE(ABORT,'private first projection failure'); END;").unwrap();
    assert!(c.project(1,&options,None,0).unwrap_err().contains("private first projection failure"));
    assert!(c.projection_reuse.seen.is_none());assert!(c.projection_reuse.key.is_none());assert_eq!(cache_rows(&c),0);
    c.db.execute_batch("DROP TRIGGER fail_first").unwrap();
    c.db.commit_hook(Some(||true)).unwrap();assert!(c.project(1,&options,None,0).is_err());
    assert!(c.projection_reuse.seen.is_none());assert!(c.projection_reuse.key.is_none());assert!(c.db.is_autocommit());
    c.db.commit_hook(None::<fn()->bool>).unwrap();c.project(1,&options,None,0).unwrap();
    let seen=c.projection_reuse.seen.clone();let before=rows(&c,1);
    c.db.commit_hook(Some(||true)).unwrap();assert!(c.project(1,&options,None,0).is_err());
    assert_eq!(c.projection_reuse.seen,seen);assert!(c.projection_reuse.key.is_none());assert_eq!(cache_rows(&c),0);assert_eq!(rows(&c,1),before);
    c.db.commit_hook(None::<fn()->bool>).unwrap();compare(&mut c,&options,None);
    let old_key=c.projection_reuse.key.clone();let old_rows=cache_rows(&c);
    let other=ViewOptions{descending:true,..Default::default()};c.project(1,&other,None,0).unwrap();
    let seen=c.projection_reuse.seen.clone();let before=rows(&c,1);
    c.db.execute_batch("CREATE TEMP TRIGGER fail_fill BEFORE INSERT ON projection_reuse BEGIN SELECT RAISE(ABORT,'private second copy failure'); END;").unwrap();
    assert!(c.project(1,&other,None,0).unwrap_err().contains("private second copy failure"));
    assert_eq!(c.projection_reuse.seen,seen);assert_eq!(c.projection_reuse.key,old_key);assert_eq!(cache_rows(&c),old_rows);assert_eq!(rows(&c,1),before);
}
#[test]
fn projection_admission_first_and_second_copy_cancel_roll_back_without_success() {
    use std::sync::{Arc,atomic::{AtomicU64,AtomicUsize,Ordering}};
    let (mut c,_,_)=fixture(2400);let options=ViewOptions::default();
    let cancel=Cancel::default();let count=Arc::new(AtomicUsize::new(0));let comparisons=count.clone();let token=cancel.clone();
    c.db.create_collation("FM_NATURAL",move|a,b|{if comparisons.fetch_add(1,Ordering::Relaxed)==100 {token.cancel();}natural(a,b)}).unwrap();
    let control=|cancel|projection_control::Control{epoch:Arc::new(AtomicU64::new(7)),expected:7,cancel:Some(cancel),page:None};
    assert_eq!(c.project_interruptible(1,&options,None,0,Some(control(cancel))).unwrap(),None);
    assert!(count.load(Ordering::Relaxed)>100);assert!(c.projection_reuse.seen.is_none());assert!(c.projection_reuse.key.is_none());assert!(rows(&c,1).is_empty());
    c.db.create_collation("FM_NATURAL",natural).unwrap();c.project(1,&options,None,0).unwrap();
    let seen=c.projection_reuse.seen.clone();let before=rows(&c,1);let cancel=Cancel::default();let token=cancel.clone();
    c.db.create_scalar_function("fm_test_cancel_fill",0,rusqlite::functions::FunctionFlags::SQLITE_UTF8,move |_|{token.cancel();Ok(1i64)}).unwrap();
    c.db.execute_batch("CREATE TEMP TRIGGER cancel_fill AFTER INSERT ON projection_reuse BEGIN SELECT fm_test_cancel_fill(); END;").unwrap();
    assert_eq!(c.project_interruptible(1,&options,None,0,Some(control(cancel))).unwrap(),None);
    assert_eq!(c.projection_reuse.seen,seen);assert!(c.projection_reuse.key.is_none());assert_eq!(cache_rows(&c),0);assert_eq!(rows(&c,1),before);assert!(c.db.is_autocommit());
    c.db.execute_batch("DROP TRIGGER cancel_fill").unwrap();c.project(1,&options,None,0).unwrap();
    assert_eq!(c.projection_reuse.key,seen);assert_eq!(c.projection_reuse.hits,0);
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,1);
}

#[test]
#[ignore="Explicit bounded admission A/B driver only"]
fn perf_admission_four_stage_ab() {
    assert_eq!(std::env::var("FM_DIRECTORY_DIAGNOSTICS").unwrap(),"0");
    assert_eq!(std::env::var("FM_DIRECTORY_TIMING").unwrap(),"0");
    assert!(!fm_contracts::directory_timing::enabled());
    println!("ADMISSION_ENV {}",serde_json::json!({"FM_DIRECTORY_DIAGNOSTICS":"0","FM_DIRECTORY_TIMING":"0","timing_enabled":false}));
    let mut c=observed_catalog();let options=ViewOptions::default();
    for (label,root,expected) in [("tree3420",4136,3420),("tree300330",7557,300330)] {
        for sample in 0..3 {for baseline in [true,false] {
            c.db.execute("DELETE FROM panel",[]).unwrap();c.db.execute("INSERT INTO panel VALUES(1,?)",[root]).unwrap();
            expand_fixture(&c,root,true);c.projection_reuse.key=None;c.projection_reuse.seen=None;
            c.db.execute("DELETE FROM projection_reuse",[]).unwrap();
            let anchor:i64=c.db.query_row("SELECT id FROM node WHERE parent=? ORDER BY id LIMIT 1",[root],|r|r.get(0)).unwrap();
            c.db.execute("INSERT INTO selection VALUES(1,?)",[anchor]).unwrap();
            for phase in ["first-complete","first-reopen-fill","later-reopen-hit","after-write-first"] {
                if phase=="first-reopen-fill" || phase=="later-reopen-hit" {
                    expand_fixture(&c,root,false);c.projection_reuse.enabled=!baseline;c.project(1,&options,None,0).unwrap();expand_fixture(&c,root,true);
                } else if phase=="after-write-first" {
                    c.db.execute("UPDATE node SET modified=modified WHERE id=?",[root]).unwrap();
                }
                c.projection_reuse.enabled=!baseline;let hits=c.projection_reuse.hits;
                let start=Instant::now();let result=c.project(1,&options,Some(RowId(anchor)),17).unwrap();let ms=start.elapsed().as_secs_f64()*1000.;
                let hit=c.projection_reuse.hits>hits;let actual=rows(&c,1);
                let matching=c.projection_reuse.candidate(&c.db,1,RowId(root),&options).unwrap();
                let cache_matches=matching.is_some() && c.projection_reuse.key==matching;
                let seen_matches=matching.is_some() && c.projection_reuse.seen==matching;
                c.projection_reuse.enabled=false;let oracle=c.project(1,&options,Some(RowId(anchor)),17).unwrap();
                assert_eq!(actual,rows(&c,1));assert_eq!(result,oracle);assert_eq!(result.0,expected);assert_eq!(result.2,1);
                assert_eq!(hit,!baseline && phase=="later-reopen-hit");
                assert_eq!(cache_matches,!baseline && matches!(phase,"first-reopen-fill"|"later-reopen-hit"));
                assert_eq!(seen_matches,!baseline);
                if phase=="first-complete" {assert_eq!(cache_rows(&c),0);}
                let pages:i64=c.db.query_row("PRAGMA temp.page_count",[],|r|r.get(0)).unwrap();let size:i64=c.db.query_row("PRAGMA temp.page_size",[],|r|r.get(0)).unwrap();
                assert!(cache_rows(&c)<=projection_reuse::MAX_ROWS);
                println!("ADMISSION {}",serde_json::json!({"fixture":label,"phase":phase,"mode":if baseline{"oracle"}else{"candidate"},"sample":sample,"ms":ms,"summary":result,"full_order_verified":true,"summary_verified":true,"hit":hit,"cache_matches":cache_matches,"seen_matches":seen_matches,"cache_rows":cache_rows(&c),"temp_bytes":pages*size,"working_peak_bytes":memory()}));
            }
        }}
    }
}
