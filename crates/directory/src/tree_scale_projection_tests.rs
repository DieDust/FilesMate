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
#[test] fn tree_scale_directory_hierarchy_matches_full_sql_order_and_depth() {
    let (mut c,root,directory)=fixture(160);
    let nested=insert(&c,directory,70001,"nested-02",true,false);
    let hidden=insert(&c,root,70002,"hidden-parent",true,true);
    let leaf=insert(&c,nested,70003,"file-0002.txt",false,false);
    insert(&c,nested,70004,"file-2.txt",false,true);
    insert(&c,hidden,70005,"must-hide-with-parent.txt",false,false);
    c.db.execute("INSERT INTO selection VALUES(1,?)",[leaf.0]).unwrap();
    for mask in 0..8 {
        c.db.execute("DELETE FROM expanded WHERE panel=1",[]).unwrap();
        for (bit,id) in [(1,directory),(2,nested),(4,hidden)] {if mask&bit!=0 {c.db.execute("INSERT INTO expanded VALUES(1,?)",[id.0]).unwrap();}}
        for sort in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Type,SortKey::Extension,SortKey::Created,SortKey::Accessed,SortKey::Attributes,SortKey::Location,SortKey::FullPath,SortKey::Tags] {
            for grouping in [EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst] {
                for descending in [false,true] {for show_hidden in [false,true] {
                    let options=ViewOptions{sort,grouping,descending,show_hidden,..Default::default()};
                    let result=c.project(1,&options,Some(leaf),0).unwrap();
                    assert_eq!(actual(&c),reference(&c,root,&options),"mask={mask} {sort:?} {grouping:?} descending={descending} hidden={show_hidden}");
                    assert_eq!(result.2,1);
                }}
            }
        }
    }
}

#[test] fn tree_scale_directory_projection_interrupts_atomically_and_retries() {
    use std::sync::atomic::{AtomicBool,AtomicU64};
    for mode in 0..3 {
        let (mut c,root,directory)=fixture(1200);
        c.db.execute("INSERT INTO expanded VALUES(1,?)",[directory.0]).unwrap();
        c.project(1,&ViewOptions::default(),None,0).unwrap();
        let before=actual(&c); let anchor=RowId(before[100].1);
        c.db.execute("INSERT INTO selection VALUES(1,?)",[anchor.0]).unwrap();
        let epoch=Arc::new(AtomicU64::new(7)); let page=Arc::new(AtomicBool::new(false)); let cancel=Cancel::default();
        let counter=Arc::new(AtomicUsize::new(0));
        let e=epoch.clone();let p=page.clone();let token=cancel.clone();let n=counter.clone();
        c.db.create_collation("FM_NATURAL",move|a,b|{
            if n.fetch_add(1,AtomicOrdering::Relaxed)==100 {match mode {0=>{e.fetch_add(1,AtomicOrdering::Release);},1=>token.cancel(),_=>p.store(true,AtomicOrdering::Release)}}
            natural(a,b)
        }).unwrap();
        let options=ViewOptions{descending:true,..Default::default()};
        let control=projection_control::Control{epoch,expected:7,cancel:Some(cancel),page:Some(page)};
        assert_eq!(c.project_interruptible(1,&options,Some(anchor),0,Some(control)).unwrap(),None);
        assert_eq!(actual(&c),before);assert!(c.db.is_autocommit());
        let result=c.project(1,&options,Some(anchor),0).unwrap();
        assert_eq!(actual(&c),reference(&c,root,&options));assert_eq!(result.2,1);
        assert_eq!(actual(&c)[result.3].1,anchor.0);
    }
}