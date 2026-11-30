//! Production projection over immutable QA catalog membership; never reads a user tree.
use super::*;
use std::time::Instant;
#[path="projection_admission_tests.rs"] mod admission;
fn observed_catalog()->Catalog {
    let source=std::env::var_os("FM_PROJECTION_FIXTURE_DB").expect("explicit private QA catalog required");
    let c=Catalog::open_with_tag_catalog(Path::new(":memory:"),Some(std::env::temp_dir().join("fm-projection-absent-tags"))).unwrap();
    let uri=format!("file:{}?mode=ro&immutable=1",PathBuf::from(source).display().to_string().replace('\\',"/"));
    c.db.execute("ATTACH DATABASE ? AS observed",[uri]).unwrap();
    c.db.execute("INSERT INTO node SELECT * FROM observed.node ORDER BY id",[]).unwrap();
    assert_eq!(c.db.query_row("SELECT count(*) FROM node",[],|r|r.get::<_,usize>(0)).unwrap(),307887);
    c
}
fn expand_fixture(c:&Catalog,root:i64,all:bool) {
    c.db.execute("DELETE FROM expanded WHERE panel=1",[]).unwrap();
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[root]).unwrap();
    if all {c.db.execute("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id WHERE n.dir=1) INSERT OR IGNORE INTO expanded SELECT 1,id FROM t",[root]).unwrap();}
}
fn project_mode(c:&mut Catalog,options:&ViewOptions,baseline:bool)->(usize,usize,usize,usize) {
    c.projection_reuse.enabled=!baseline;c.project(1,options,None,0).unwrap()
}
fn rows(c:&Catalog,panel:u64)->Vec<(i64,i64,i64)> {
    c.db.prepare("SELECT seq,node,depth FROM visible WHERE panel=? ORDER BY seq").unwrap()
        .query_map([panel as i64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
        .collect::<rusqlite::Result<Vec<_>>>().unwrap()
}
fn insert(c:&Catalog,parent:RowId,id:u64,name:&str,dir:bool,hidden:bool)->RowId {
    let mut e=sort_metadata_tests::entry(id,PathBuf::from(format!("E:/projection-private/{id}/{name}")),dir);
    e.name=name.into();e.details.attributes=Some(if hidden {2}else{32});
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![parent.0,raw(&e.file.path),raw(Path::new(name)),name,name.to_lowercase(),if dir{""}else{"txt"},1,id as i64,dir,false,id as i64,id as i64,serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Complete)]).unwrap();
    RowId(c.db.last_insert_rowid())
}
fn fixture(count:usize)->(Catalog,RowId,RowId) {
    let c=Catalog::open_with_tag_catalog(Path::new(":memory:"),Some(std::env::temp_dir().join("fm-reuse-private-absent-tags"))).unwrap();
    let root=sort_metadata_tests::seed(&c,Path::new("E:/projection-private"),&[]);
    let dir=insert(&c,root,2,"中文folder2",true,false);
    for (id,name,hidden) in [(3,"a10.txt",false),(4,"a2.txt",false),(5,"A2.txt",false),(6,"中文02.txt",false),(7,"中文2.txt",false),(8,"hidden.txt",true)] {insert(&c,root,id,name,false,hidden);}
    for i in 0..count {insert(&c,dir,100+i as u64,&format!("leaf{}.txt",count-i),false,false);}
    c.db.execute("UPDATE node SET state=? WHERE id=?",params![state_text(&LoadState::Complete),root.0]).unwrap();
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[dir.0]).unwrap();
    (c,root,dir)
}
fn compare(c:&mut Catalog,options:&ViewOptions,anchor:Option<RowId>) {
    c.projection_reuse.enabled=true;
    c.project(1,options,anchor,17).unwrap(); // first successful observation
    c.project(1,options,anchor,17).unwrap(); // second observation may fill
    let result=c.project(1,options,anchor,17).unwrap();
    let actual=rows(c,1);
    let pages=(0..result.0).step_by(DIRECTORY_PAGE).flat_map(|start|c.page(1,start).unwrap()).map(|r|(r.id,r.depth,r.selected,r.entry)).collect::<Vec<_>>();
    c.projection_reuse.enabled=false;
    let oracle=c.project(1,options,anchor,17).unwrap();
    assert_eq!(actual,rows(c,1));assert_eq!(result,oracle);
    let reference=(0..oracle.0).step_by(DIRECTORY_PAGE).flat_map(|start|c.page(1,start).unwrap()).map(|r|(r.id,r.depth,r.selected,r.entry)).collect::<Vec<_>>();
    assert_eq!(pages,reference);
    c.projection_reuse.enabled=true;
}
#[test] fn projection_reuse_order_depth_pages_sort_and_fallback_match_oracle() {
    let (mut c,_,dir)=fixture(330);
    let nested=insert(&c,dir,10000,"nested",true,false);let leaf=insert(&c,nested,10001,"emoji🙂.txt",false,false);
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[nested.0]).unwrap();
    c.db.execute("INSERT INTO selection VALUES(1,?)",[leaf.0]).unwrap();
    for sort in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Type,SortKey::Extension,SortKey::Created,SortKey::Accessed,SortKey::Attributes,SortKey::Location,SortKey::FullPath,SortKey::Tags] {
        for grouping in [EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst] {
            for descending in [false,true] {for show_hidden in [false,true] {
                let options=ViewOptions{sort,grouping,descending,show_hidden,..Default::default()};
                let hits=c.projection_reuse.hits;compare(&mut c,&options,Some(leaf));
                assert_eq!(c.projection_reuse.hits>hits,matches!(sort,SortKey::Name|SortKey::Type|SortKey::Extension|SortKey::Location|SortKey::FullPath));
            }}
        }
    }
    for options in [ViewOptions{filter:"leaf2".into(),..Default::default()},ViewOptions{query:Some("a2".into()),query_offset:1,..Default::default()}] {
        let hits=c.projection_reuse.hits;compare(&mut c,&options,None);assert_eq!(c.projection_reuse.hits,hits);
    }
}
#[test] fn projection_reuse_node_writes_rollback_expansion_and_panel_selection_are_dependencies() {
    let (mut c,root,dir)=fixture(270);let options=ViewOptions::default();compare(&mut c,&options,Some(dir));
    // Collapsing uses the ordinary fast path; reopening can reuse the retained tree.
    c.db.execute("DELETE FROM expanded WHERE panel=1 AND node=?",[dir.0]).unwrap();compare(&mut c,&options,Some(dir));
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[dir.0]).unwrap();let hits=c.projection_reuse.hits;
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits+1);
    let added=insert(&c,dir,20000,"new-中文.txt",false,false);
    let hits=c.projection_reuse.hits;c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits);compare(&mut c,&options,None);
    for sql in [format!("UPDATE node SET key='changed',name='changed' WHERE id={}",added.0),format!("UPDATE node SET volume=7,object=80000,path=x'45003a002f00' WHERE id={}",added.0),format!("UPDATE node SET details='{{\"attributes\":2}}',size=999 WHERE id={}",added.0),format!("UPDATE node SET parent={} WHERE id={}",root.0,added.0),format!("DELETE FROM node WHERE id={}",added.0)] {
        c.db.execute_batch(&sql).unwrap();let hits=c.projection_reuse.hits;
        c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits);compare(&mut c,&options,None);
    }
    c.db.execute_batch("BEGIN; UPDATE node SET key='rolled-back'; ROLLBACK;").unwrap();
    let hits=c.projection_reuse.hits;c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits);
    compare(&mut c,&options,None); // re-establish a filled key after rollback invalidation
    c.db.execute("INSERT INTO panel VALUES(2,?)",[root.0]).unwrap();
    c.db.execute("INSERT INTO expanded SELECT 2,node FROM expanded WHERE panel=1",[]).unwrap();
    c.db.execute("INSERT INTO selection VALUES(2,?)",[dir.0]).unwrap();let hits=c.projection_reuse.hits;
    let result=c.project(2,&options,Some(dir),9).unwrap();assert_eq!(c.projection_reuse.hits,hits+1);assert_eq!(result.2,1);assert_eq!(rows(&c,1),rows(&c,2));
    assert_eq!(c.project(1,&options,None,0).unwrap().2,0);
    // A running or terminal partial expanded directory never populates or hits.
    for state in [LoadState::Loading,LoadState::Partial("permission".into())] {
        c.db.execute("UPDATE node SET state=? WHERE id=?",params![state_text(&state),dir.0]).unwrap();let hits=c.projection_reuse.hits;compare(&mut c,&options,None);assert_eq!(c.projection_reuse.hits,hits);
    }
    c.set_state(dir,LoadState::Complete).unwrap();compare(&mut c,&options,None);
    c.db.execute("INSERT INTO work VALUES(1,?,0)",[dir.0]).unwrap();
    let hits=c.projection_reuse.hits;compare(&mut c,&options,None);assert_eq!(c.projection_reuse.hits,hits);
    c.db.execute("DELETE FROM work WHERE panel=1",[]).unwrap();
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits+1);
}
#[test] fn projection_reuse_bounded_expansion_and_failed_copy_keep_original_projection() {
    let (mut c,root,_)=fixture(50);let options=ViewOptions::default();compare(&mut c,&options,None);
    let changed=ViewOptions{descending:true,..Default::default()};
    c.project(1,&changed,None,0).unwrap(); // new input's first observation must not copy
    let before=rows(&c,1);let key=c.projection_reuse.key.clone();let seen=c.projection_reuse.seen.clone();
    c.db.execute_batch("CREATE TEMP TRIGGER fail_reuse BEFORE INSERT ON projection_reuse BEGIN SELECT RAISE(ABORT,'injected cache copy failure'); END;").unwrap();
    assert!(c.project(1,&changed,None,0).unwrap_err().contains("injected cache copy failure"));
    assert_eq!(rows(&c,1),before);assert_eq!(c.projection_reuse.key,key);assert_eq!(c.projection_reuse.seen,seen);assert!(c.db.is_autocommit());
    c.db.execute_batch("DROP TRIGGER fail_reuse").unwrap();compare(&mut c,&changed,None);
    for id in 30000..34100 {let dir=insert(&c,root,id,&format!("dir-{id}"),true,false);c.db.execute("INSERT INTO expanded VALUES(1,?)",[dir.0]).unwrap();}
    let hits=c.projection_reuse.hits;compare(&mut c,&options,None);assert_eq!(c.projection_reuse.hits,hits);
    assert!(c.projection_reuse.candidate(&c.db,1,root,&options).unwrap().is_none());
}
#[test] fn projection_reuse_real_known_expansion_frontier_reaches_same_cached_terminal() {
    let (mut c,root,_)=fixture(100);
    for id in 40000..40070 {
        let dir=insert(&c,root,id,&format!("branch-{id}"),true,false);
        insert(&c,dir,id+1000,"leaf.txt",false,false);
        c.db.execute("INSERT INTO expanded VALUES(1,?)",[dir.0]).unwrap();
    }
    let options=ViewOptions::default();compare(&mut c,&options,None);
    let complete=rows(&c,1);let key=c.projection_reuse.key.clone();let hits=c.projection_reuse.hits;
    c.enqueue_expansion(1,root,Expansion::Collapse).unwrap();c.project(1,&options,None,0).unwrap();
    c.enqueue_expansion(1,root,Expansion::All).unwrap();
    let mut batches=0;
    while c.next_work(1).unwrap().is_some() {
        assert!(batches<8);assert!(c.reuse_known_expansion_work(1,&[]).unwrap()>0);batches+=1;
        if c.next_work(1).unwrap().is_some() {
            c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits);assert_eq!(c.projection_reuse.key,key);
        }
    }
    assert!(batches>=3);
    c.project(1,&options,None,0).unwrap();assert_eq!(c.projection_reuse.hits,hits+1);assert_eq!(rows(&c,1),complete);
    compare(&mut c,&options,None);
}
#[test] fn projection_reuse_hit_and_miss_yield_roll_back_and_retry_without_stale_publish() {
    use std::sync::{Arc,atomic::{AtomicBool,AtomicU64,AtomicUsize,Ordering}};
    for mode in 0..3 {
        let (mut c,_,_)=fixture(2200);let options=ViewOptions::default();compare(&mut c,&options,None);let before=rows(&c,1);
        let epoch=Arc::new(AtomicU64::new(7));let page=Arc::new(AtomicBool::new(mode==1));let cancel=Cancel::default();
        if mode==2 {
            let token=cancel.clone();
            c.db.create_scalar_function("fm_test_cancel",0,rusqlite::functions::FunctionFlags::SQLITE_UTF8,move |_|{token.cancel();Ok(1i64)}).unwrap();
            c.db.execute_batch("CREATE TEMP TRIGGER cancel_hit AFTER INSERT ON visible BEGIN SELECT fm_test_cancel(); END;").unwrap();
        }
        let control=projection_control::Control{epoch:epoch.clone(),expected:if mode==0 {6}else{7},cancel:Some(cancel.clone()),page:Some(page.clone())};
        assert_eq!(c.project_interruptible(1,&options,None,0,Some(control)).unwrap(),None);assert_eq!(rows(&c,1),before);assert!(c.db.is_autocommit());
        page.store(false,Ordering::Release);
        // A miss interrupted during the original sort must not install its new key.
        let seen=Arc::new(AtomicUsize::new(0));let count=seen.clone();let token=cancel.clone();
        c.db.create_collation("FM_NATURAL",move|a,b|{if count.fetch_add(1,Ordering::Relaxed)==100 {token.cancel();}natural(a,b)}).unwrap();
        let other=ViewOptions{descending:true,..Default::default()};let key=c.projection_reuse.key.clone();
        if mode!=2 {
            assert_eq!(c.project_interruptible(1,&other,None,0,Some(projection_control::Control{epoch,expected:7,cancel:Some(cancel),page:None})).unwrap(),None);
            assert_eq!(rows(&c,1),before);assert_eq!(c.projection_reuse.key,key);
        }
        compare(&mut c,&other,None);
    }
}
#[cfg(windows)] fn memory()->(usize,usize) {
    #[repr(C)] struct Counters {cb:u32,faults:u32,peak:usize,working:usize,pool_peak:usize,pool:usize,nonpaged_peak:usize,nonpaged:usize,pagefile:usize,pagefile_peak:usize}
    #[link(name="kernel32")] unsafe extern "system" {fn GetCurrentProcess()->isize;}
    #[link(name="psapi")] unsafe extern "system" {fn GetProcessMemoryInfo(process:isize,counters:*mut Counters,size:u32)->i32;}
    let mut m=std::mem::MaybeUninit::<Counters>::zeroed();unsafe {let p=m.as_mut_ptr();(*p).cb=std::mem::size_of::<Counters>() as u32;assert_ne!(GetProcessMemoryInfo(GetCurrentProcess(),p,(*p).cb),0);let m=m.assume_init();(m.working,m.peak)}
}
#[test]
#[ignore="Explicit immutable QA input; run only via the bounded performance driver"]
fn perf_projection_reuse_component_ab() {
    let mut c=observed_catalog();let options=ViewOptions::default();
    for (label,root,expected,tree) in [("small",6,32,false),("large",39,4096,false),("tree3420",4136,3420,true),("tree300330",7557,300330,true)] {
        c.db.execute("DELETE FROM panel",[]).unwrap();c.db.execute("INSERT INTO panel VALUES(1,?)",[root]).unwrap();expand_fixture(&c,root,tree);
        for phase in ["cold-ranking","cached-reopen"] {
            for sample in 0..3 {
                for baseline in [true,false] {
                    if phase=="cold-ranking" {c.projection_reuse.key=None;c.db.execute("DELETE FROM projection_reuse",[]).unwrap();c.db.execute("DELETE FROM visible",[]).unwrap();}
                    else {
                        // Prime the same settled tree; collapse through the real flat path.
                        c.projection_reuse.enabled=true;c.project(1,&options,None,0).unwrap();
                        expand_fixture(&c,root,false);c.project(1,&options,None,0).unwrap();expand_fixture(&c,root,tree);
                    }
                    let hits=c.projection_reuse.hits;let started=Instant::now();let result=project_mode(&mut c,&options,baseline);let ms=started.elapsed().as_secs_f64()*1000.;let working=memory();
                    assert_eq!(result.0,expected);
                    let actual=rows(&c,1);c.projection_reuse.enabled=false;let oracle=c.project(1,&options,None,0).unwrap();assert_eq!(actual,rows(&c,1));assert_eq!(result,oracle);
                    let pages:i64=c.db.query_row("PRAGMA temp.page_count",[],|r|r.get(0)).unwrap();let size:i64=c.db.query_row("PRAGMA temp.page_size",[],|r|r.get(0)).unwrap();
                    let cached:usize=c.db.query_row("SELECT count(*) FROM projection_reuse",[],|r|r.get(0)).unwrap();assert!(cached<=projection_reuse::MAX_ROWS);
                    println!("PERF {}",serde_json::json!({"fixture":label,"phase":phase,"mode":if baseline{"oracle"}else{"candidate"},"sample":sample,"ms":ms,"rows":result.0,"hit":c.projection_reuse.hits>hits,"cache_rows":cached,"temp_bytes":pages*size,"working_peak_bytes":working}));
                    assert_eq!(c.projection_reuse.hits>hits,!baseline && tree && phase=="cached-reopen");
                }
            }
        }
    }
    // Replay captured node membership in three growth batches; no filesystem scans,
    // renames or new file corpus. Intermediate Loading trees must use the oracle.
    c.db.execute("DELETE FROM panel",[]).unwrap();c.db.execute("DELETE FROM node",[]).unwrap();
    c.db.execute("INSERT INTO node SELECT * FROM observed.node WHERE id<=7557 ORDER BY id",[]).unwrap();
    c.db.execute("INSERT INTO panel VALUES(1,7557)",[]).unwrap();
    for limit in [57557i64,157557,307887] {
        c.db.execute("INSERT OR IGNORE INTO node SELECT * FROM observed.node WHERE id<=? ORDER BY id",[limit]).unwrap();
        expand_fixture(&c,7557,true);
        c.db.execute("UPDATE node SET state=? WHERE id=7557",[state_text(&LoadState::Loading)]).unwrap();
        for sample in 0..3 {for baseline in [true,false] {
            let hits=c.projection_reuse.hits;let started=Instant::now();let result=project_mode(&mut c,&options,baseline);let ms=started.elapsed().as_secs_f64()*1000.;
            let actual=rows(&c,1);c.projection_reuse.enabled=false;c.project(1,&options,None,0).unwrap();assert_eq!(actual,rows(&c,1));assert_eq!(c.projection_reuse.hits,hits);
            println!("PERF {}",serde_json::json!({"fixture":"tree300330","phase":"growth","limit":limit,"mode":if baseline{"oracle"}else{"candidate"},"sample":sample,"ms":ms,"rows":result.0,"hit":false,"working_peak_bytes":memory()}));
        }}
    }
}
