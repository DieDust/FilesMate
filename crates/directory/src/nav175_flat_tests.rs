//! Compare the plain-directory fast path with the previous recursive SQL.
use super::*;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering as AtomicOrdering}};

fn insert(c:&Catalog, parent:RowId, id:u64, name:&str, directory:bool, hidden:bool) -> RowId {
    let mut e=sort_metadata_tests::entry(id, PathBuf::from(format!("E:/owned/{id}/{name}")),directory);
    e.name=name.into(); e.details.attributes=Some(if hidden {2}else{32});
    c.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![parent.0,raw(&e.file.path),raw(Path::new(name)),name,name.to_lowercase(),if directory{""}else{"txt"},1,id as i64,directory,false,e.size as i64,e.modified_ms as i64,serde_json::to_string(&e.details).unwrap(),state_text(&LoadState::Complete)]).unwrap();
    RowId(c.db.last_insert_rowid())
}
fn fixture(descendants:usize)->(Catalog,RowId,RowId) {
    let tag_root=std::env::temp_dir().join(format!("nav175-absent-tags-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    assert!(!tag_root.exists());
    let c=Catalog::open_with_tag_catalog(Path::new(":memory:"),Some(tag_root)).unwrap();
    let root=sort_metadata_tests::seed(&c,Path::new("E:/owned"),&[]);
    let directory=insert(&c,root,2,"folder",true,false);
    for (id,name,hidden) in [(3,"a10.txt",false),(4,"a2.txt",false),(5,"中文02.txt",false),(6,"中文2.txt",false),(7,"a01.txt",false),(8,"hidden.txt",true)] {insert(&c,root,id,name,false,hidden);}
    c.db.execute_batch("BEGIN").unwrap();
    for i in 0..descendants {insert(&c,directory,100+i as u64,&format!("cached-{}.txt",descendants-i),false,false);}
    c.db.execute_batch("COMMIT").unwrap();
    (c,root,directory)
}
// Frozen pre-175 SQL oracle. It deliberately ranks the whole cached subtree.
fn reference(c:&Catalog, root:RowId, options:&ViewOptions)->Vec<(i64,i64,i64)> {
    // Compare the two traversal plans with the same ordering policy. An
    // unmeasured folder must not sort as if its directory stream were file data.
    let order=crate::view_projection::order_clause_with_folder_sizes(options.sort,options.descending,options.grouping);
    let sql=format!("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id WHERE (?4 OR (coalesce(json_extract(n.details,'$.attributes'),0)&2)=0)),
        keep(id) AS(SELECT id FROM node WHERE id IN(SELECT id FROM scope) AND instr(key,?3)>0 UNION SELECT n.parent FROM node n JOIN keep k ON n.id=k.id WHERE n.parent IS NOT NULL),
        ranked AS(SELECT n.id,n.parent,row_number() OVER(PARTITION BY parent ORDER BY {order}) rn FROM node n WHERE id IN(SELECT id FROM scope)),
        tree(id,depth,ord) AS(SELECT id,0,printf('%012d',rn) FROM ranked WHERE parent=?1 AND (?3='' OR id IN(SELECT id FROM keep))
        UNION ALL SELECT n.id,t.depth+1,t.ord||'/'||printf('%012d',n.rn) FROM ranked n JOIN tree t ON n.parent=t.id
        WHERE (EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=t.id) OR ?3!='') AND (?3='' OR n.id IN(SELECT id FROM keep)))
        SELECT row_number() OVER(ORDER BY ord)-1,id,depth FROM tree ORDER BY ord");
    c.db.prepare(&sql).unwrap().query_map(params![root.0,1,options.filter.to_lowercase(),options.show_hidden],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
}
fn actual(c:&Catalog)->Vec<(i64,i64,i64)> {
    c.db.prepare("SELECT seq,node,depth FROM visible WHERE panel=1 ORDER BY seq").unwrap().query_map([],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
}
#[test] fn nav175_partial_tree_skips_collapsed_siblings_but_filter_retains_them() {
    let (mut c,root,collapsed)=fixture(3000);
    let expanded=insert(&c,root,90001,"open-folder",true,false);
    let leaf=insert(&c,expanded,90002,"visible.txt",false,false);
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[expanded.0]).unwrap();
    c.db.execute("INSERT INTO selection VALUES(1,?)",[leaf.0]).unwrap();
    let touched=Arc::new(AtomicUsize::new(0));let count=touched.clone();
    c.db.create_collation("FM_NATURAL",move|a,b|{
        if a.starts_with("cached-")||b.starts_with("cached-"){count.fetch_add(1,AtomicOrdering::Relaxed);}
        natural(a,b)
    }).unwrap();
    let options=ViewOptions::default();
    let expected=reference(&c,root,&options);
    let previous=touched.swap(0,AtomicOrdering::Relaxed);
    assert!(previous>1000,"oracle must exercise the formerly sorted collapsed subtree");
    let result=c.project(1,&options,Some(leaf),0).unwrap();
    assert_eq!(actual(&c),expected);
    assert_eq!(touched.load(AtomicOrdering::Relaxed),0);
    assert_eq!(result.2,1);assert_eq!(actual(&c)[result.3].1,leaf.0);
    println!("partial-tree collapsed comparisons: old={previous}, new=0; cached descendants=3000");
    for sort in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Type,SortKey::Extension,SortKey::Created,SortKey::Accessed,SortKey::Attributes,SortKey::Location,SortKey::FullPath,SortKey::Tags] {
        for grouping in [EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst] {
            for descending in [false,true] {for show_hidden in [false,true] {
                let options=ViewOptions{sort,grouping,descending,show_hidden,..Default::default()};
                c.project(1,&options,Some(leaf),0).unwrap();
                assert_eq!(actual(&c),reference(&c,root,&options),"partial tree {sort:?} {grouping:?} {descending} {show_hidden}");
            }}
        }
    }
    for filter in ["cached-3","visible","missing"] {
        let options=ViewOptions{filter:filter.into(),..Default::default()};
        c.project(1,&options,None,0).unwrap();assert_eq!(actual(&c),reference(&c,root,&options));
    }
    c.db.execute("INSERT INTO expanded VALUES(1,?)",[collapsed.0]).unwrap();
    for descending in [false,true] {for show_hidden in [false,true] {
        let options=ViewOptions{descending,show_hidden,..Default::default()};
        c.project(1,&options,None,0).unwrap();assert_eq!(actual(&c),reference(&c,root,&options));
    }}
}
#[test] fn nav175_plain_directory_does_not_rank_collapsed_cached_descendants() {
    let (mut c,_,_)=fixture(3000);let touched=Arc::new(AtomicUsize::new(0));let count=touched.clone();
    c.db.create_collation("FM_NATURAL",move|a,b|{if a.starts_with("cached-")||b.starts_with("cached-"){count.fetch_add(1,AtomicOrdering::Relaxed);}natural(a,b)}).unwrap();
    let result=c.project(1,&ViewOptions::default(),None,0).unwrap();
    assert_eq!(result.0,7);assert_eq!(touched.load(AtomicOrdering::Relaxed),0,"collapsed cached descendants were needlessly sorted");
}
#[test] fn nav175_plain_all_sort_group_hidden_orders_equal_old_recursive_sql() {
    let (mut c,root,_)=fixture(31);let mut cases=0;
    for sort in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Type,SortKey::Extension,SortKey::Created,SortKey::Accessed,SortKey::Attributes,SortKey::Location,SortKey::FullPath,SortKey::Tags] {
      for grouping in [EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst] {for descending in [false,true] {for show_hidden in [false,true] {
        let options=ViewOptions{sort,grouping,descending,show_hidden,..Default::default()};
        let result=c.project(1,&options,None,0).unwrap();let expected=reference(&c,root,&options);
        assert_eq!(actual(&c),expected,"{sort:?} {grouping:?} {descending} {show_hidden}");assert_eq!(result.0,expected.len());assert_eq!(result.1,expected.len());cases+=1;
      }}}
    }
    assert_eq!(cases,132);
}
#[test] fn nav175_expansion_filter_and_query_keep_existing_semantics() {
    let (mut c,root,directory)=fixture(37);c.db.execute("INSERT INTO expanded VALUES(1,?)",[directory.0]).unwrap();
    for options in [ViewOptions::default(),ViewOptions{filter:"cached-3".into(),..Default::default()},ViewOptions{show_hidden:false,..Default::default()}] {
      c.project(1,&options,None,0).unwrap();assert_eq!(actual(&c),reference(&c,root,&options));
    }
    c.db.execute("DELETE FROM expanded WHERE node=?",[directory.0]).unwrap();
    let filtered=ViewOptions{filter:"cached-3".into(),..Default::default()};
    c.project(1,&filtered,None,0).unwrap();assert_eq!(actual(&c),reference(&c,root,&filtered));assert!(actual(&c).len()>1);
    let query=ViewOptions{query:Some("a".into()),..Default::default()};
    let count=c.project(1,&query,None,0).unwrap().0;assert_eq!(count,3);assert!(actual(&c).iter().all(|r|r.2==0));
}
#[test] fn nav175_anchor_selection_empty_refresh_and_real_errors_are_preserved() {
    let (mut c,root,directory)=fixture(20);c.project(1,&ViewOptions::default(),None,0).unwrap();let id=RowId(actual(&c)[3].1);
    c.db.execute("INSERT INTO selection VALUES(1,?)",[id.0]).unwrap();
    let options=ViewOptions{descending:true,..Default::default()};let result=c.project(1,&options,Some(id),0).unwrap();
    assert_eq!(actual(&c),reference(&c,root,&options));assert_eq!(result.2,1);assert_eq!(actual(&c)[result.3].1,id.0);
    let added=insert(&c,root,90000,"new-1.txt",false,false);c.project(1,&options,Some(id),0).unwrap();assert!(actual(&c).iter().any(|r|r.1==added.0));
    c.db.execute("DELETE FROM node WHERE id=?",[added.0]).unwrap();c.project(1,&options,Some(id),0).unwrap();assert!(!actual(&c).iter().any(|r|r.1==added.0));
    c.db.execute("DELETE FROM node WHERE parent=?",[root.0]).unwrap();assert_eq!(c.project(1,&options,Some(directory),10).unwrap(),(0,0,0,0));
    c.db.execute_batch("DROP TABLE expanded").unwrap();assert!(c.project(1,&options,None,0).unwrap_err().contains("expanded"));assert!(c.db.is_autocommit());
}
