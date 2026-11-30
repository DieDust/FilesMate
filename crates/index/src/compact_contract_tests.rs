//! Windows production AST/projection characterization for a candidate evaluator.
//! These tests do not yet read the compact R2 store; that bridge is a separate step.
use super::*;
use super::compact_contract_adapter::*;
use fm_query::{conditions::{SearchQuery,Conditions},syntax::Flags,ordering::{SearchSort,SortColumn},categories::Category};
use std::os::windows::ffi::OsStringExt;

struct Fixture{root:PathBuf,store:Store,rows:Vec<CandidateRow>}
impl Fixture{
 fn new(label:&str)->Self{
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required"));
    let root=base.join(label);assert!(!root.exists());std::fs::create_dir_all(root.join("cache")).unwrap();
    let scope=ReadScope::private(vec![root.clone()]).unwrap();assert!(!scope.volume_allowed());
    let store=Store::open_with_scope(&root.join("cache"),scope).unwrap();
    assert!(store.capacity.is_none()&&store._storage_lease.is_none()&&store._owner.is_none());
    assert!(!root.join("cache/index-v4.sqlite").exists());
    let bound=fm_platform_windows::locate(&root).unwrap();
    store.db.execute("INSERT INTO roots(path,entry,epoch,state) VALUES(?,?,1,'Complete')",params![raw(&root),serde_json::to_string(&bound).unwrap()]).unwrap();
    Self{root,store,rows:Vec::new()}
 }
 fn add_path(&mut self,path:PathBuf,name:&str,dir:bool,attrs:Option<u32>,size:u64,epoch:i64,refresh:i64,object:Option<u64>){
    let number=self.rows.len() as u64+100;
    let e=Entry{file:LocatedFile{id:FileId{volume:7,object:object.unwrap_or(number)},path},name:name.into(),is_dir:dir,is_link:false,size,modified_ms:1700000000000+object.unwrap_or(number)*86400000,
        details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:Some(1600000000000+object.unwrap_or(number)),accessed_ms:None,attributes:attrs}};
    let tx=self.store.db.unchecked_transaction().unwrap();entry_ingest::entry(&tx,&e,&self.root,epoch).unwrap();tx.commit().unwrap();
    let id:i64=self.store.db.query_row("SELECT id FROM entry WHERE path=?",[raw(&e.file.path)],|r|r.get(0)).unwrap();
    if refresh!=0{self.store.db.execute("UPDATE entry SET refresh=? WHERE id=?",params![refresh,id]).unwrap();}
    self.rows.push(CandidateRow{id,entry:e,root:self.root.clone(),epoch,refresh});
 }
 fn add(&mut self,relative:&str,dir:bool,attrs:Option<u32>,size:u64){let p=self.root.join(relative);let name=p.file_name().unwrap().to_string_lossy().into_owned();self.add_path(p,&name,dir,attrs,size,1,0,None)}
 fn seed(&mut self){self.seed_with_hardlink_path("plain/hard-b.txt")}
 fn seed_with_hardlink_path(&mut self,hardlink_path:&str){
    self.add("hidden",true,Some(18),0);self.add("plain",true,Some(16),0);
    self.add("Case",true,Some(18),0);self.add("case",true,Some(16),0);
    self.add("Case\\a.txt",false,Some(32),2);self.add("case\\b.txt",false,Some(32),2);
    for name in ["Report2.txt","Report10.txt","report1.TXT","kilo.txt","Kilo.txt","Straße.md","STRAẞE.md","中文一.txt","100%_literal.txt","😀.txt","line\nname.txt","hidden\\visible-child.txt","plain\\Report2.txt","tool.exe"]{self.add(name,false,Some(32),2000+self.rows.len() as u64);}
    self.add("plain\\hidden-file.txt",false,Some(34),3);self.add("directory.exe",true,Some(16),0);
    self.add("unknown.bin",false,None,4);
    self.add_path(self.root.join("hard-a.txt"),"hard-a.txt",false,Some(32),17,1,0,Some(777));
    self.add_path(self.root.join(hardlink_path),"hard-b.txt",false,Some(32),17,1,0,Some(777));
    self.add_path(self.root.join("stale.txt"),"stale.txt",false,Some(32),8,2,0,None);
    self.add_path(self.root.join("refresh-negative.txt"),"refresh-negative.txt",false,Some(32),8,1,-1,None);
    self.add("u64-max.dat",false,Some(32),u64::MAX);self.add("i64-max.dat",false,Some(32),i64::MAX as u64);
    let native=std::ffi::OsString::from_wide(&[0xD800,0x0061,0xDC00,0x002E,0x0074,0x0078,0x0074]);
    self.add_path(self.root.join(native),"surrogate-display.txt",false,Some(32),9,1,0,None);
    for i in 0..240{self.add(&format!("file-{i}.dat"),false,Some(32),i*13);}
 }
 fn request(&self)->QueryRequest{QueryRequest{smart:None,calendar:None,query:SearchQuery::default(),scope:Scope::Subtree,directory:self.root.clone(),filter:String::new(),sort:SearchSort::default(),grouping:EntryGrouping::FoldersFirst,show_hidden:true,hidden:vec![],include_executables:true,offset:0,limit:MAX_PAGE}}
 fn oracle(&self,r:&QueryRequest)->CandidatePage{
    let group=match r.grouping{EntryGrouping::FoldersFirst=>"dir DESC,",EntryGrouping::FilesFirst=>"dir ASC,",EntryGrouping::Mixed=>""};
    let features=search_features::SearchFeatures{show_hidden:r.show_hidden,hidden:r.hidden.clone(),include_executables:r.include_executables,..Default::default()};
    let projection=query_projection::Projection::compile(&r.query,&Category::defaults().remove(0),r.sort,group,r.scope,&r.directory,&r.filter,&features).unwrap();
    self.store.db.execute("DELETE FROM results WHERE session=99091",[]).unwrap();
    self.store.db.execute(&projection.insert_sql(),rusqlite::params_from_iter(projection.bound_values(99091).unwrap())).unwrap();
    let total:usize=self.store.db.query_row("SELECT count(*) FROM results WHERE session=99091",[],|r|r.get(0)).unwrap();
    let mut q=self.store.db.prepare("SELECT e.id,e.json FROM results r JOIN entry e ON r.id=e.id WHERE r.session=99091 ORDER BY r.ordinal LIMIT ? OFFSET ?").unwrap();
    let rows=q.query_map(params![r.limit,r.offset],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).unwrap().map(Result::unwrap).collect::<Vec<_>>();
    CandidatePage{total,ids:rows.iter().map(|x|x.0).collect(),entries:rows.into_iter().map(|x|serde_json::from_str(&x.1).unwrap()).collect()}
 }
 fn compare(&self,r:&QueryRequest)->usize{
    let mut page=r.clone();page.offset=0;let mut comparisons=0;
    loop {
        let expected=self.oracle(&page);let actual=evaluate(&self.rows,&[(self.root.clone(),1)],&page).unwrap();
        assert_eq!(actual,expected,"request={page:?}");comparisons+=1;
        if page.offset.saturating_add(page.limit)>=expected.total{break}
        page.offset+=page.limit;
    }
    if r.offset!=0 {let expected=self.oracle(r);let actual=evaluate(&self.rows,&[(self.root.clone(),1)],r).unwrap();assert_eq!(actual,expected,"offset request={r:?}");comparisons+=1;}
    comparisons
 }
}
fn query(text:&str,flags:Flags)->SearchQuery{SearchQuery{text:text.into(),flags,..Default::default()}}
#[test]
fn compact_query_contract_supported_ast_scope_sort_full_results_and_pages(){
 let mut f=Fixture::new("compact-query-matrix");f.seed();let mut cases=vec![query("",Flags::default()),query("Report",Flags::default()),query("k",Flags::default()),query("K",Flags::default()),query("straße",Flags::default()),query("中文",Flags::default()),query("100%_",Flags::default()),query("*.txt",Flags::default()),query("??.txt",Flags::default()),query("REPORT",Flags{match_case:true,..Default::default()}),query("^report[0-9]+",Flags{regex:true,extended:true,..Default::default()}),query("(ext:txt OR ext:md) NOT type:dir",Flags{extended:true,..Default::default()}),query("file:*.dat | folder:plain",Flags{extended:true,..Default::default()}),query("size:>=1KiB",Flags{extended:true,..Default::default()}),query("date:>=2023-01-01",Flags{extended:true,..Default::default()})];
 cases.push(SearchQuery{conditions:Conditions{extensions:"txt,md".into(),..Default::default()},..Default::default()});
 cases.push(SearchQuery{conditions:Conditions{size:">1kb".into(),..Default::default()},..Default::default()});
 let mut comparisons=0;
 for q in cases{for(scope,dir)in[(Scope::Directory,f.root.clone()),(Scope::Subtree,f.root.clone()),(Scope::Subtree,f.root.join("hidden")),(Scope::Directory,f.root.join("hidden"))]{for hidden in[false,true]{for column in[SortColumn::Name,SortColumn::Size,SortColumn::Modified]{for descending in[false,true]{for grouping in[EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst]{
  let mut r=f.request();r.query=q.clone();r.scope=scope;r.directory=dir.clone();r.show_hidden=hidden;r.sort=SearchSort{column,descending};r.grouping=grouping;comparisons+=f.compare(&r);
 }}}}}
 }
 for offset in[0,1,49,199,200,239,1000]{let mut r=f.request();r.query=query("file",Flags::default());r.offset=offset;r.limit=37;r.sort=SearchSort{column:SortColumn::Size,descending:true};comparisons+=f.compare(&r);}
 let mut r=f.request();r.hidden=vec![FileId{volume:7,object:777}];r.include_executables=false;r.filter="t".into();comparisons+=f.compare(&r);
 println!("COMPACT_QUERY_CONTRACT comparisons={comparisons} rows={} oracle=production_Projection candidate=AST_evaluator compact_store_connected=false windows_raw_paths=true",f.rows.len());
}
#[test]
fn compact_query_contract_root_epoch_hidden_boundary_and_u64_parity(){
 let mut f=Fixture::new("compact-query-boundaries");f.seed();
 let mut r=f.request();r.show_hidden=false;r.directory=f.root.join("hidden");r.scope=Scope::Subtree;
 let actual=evaluate(&f.rows,&[(f.root.clone(),1)],&r).unwrap();assert!(actual.entries.iter().any(|e|e.name=="visible-child.txt"));f.compare(&r);
 r=f.request();r.query=query("surrogate-display",Flags::default());let p=evaluate(&f.rows,&[(f.root.clone(),1)],&r).unwrap();assert_eq!(p.total,1);assert_eq!(raw(&p.entries[0].file.path),raw(&f.oracle(&r).entries[0].file.path));
 assert!(evaluate(&f.rows,&[(f.root.clone(),99)],&r).unwrap().entries.is_empty());
 r.query=query("size:>=9223372036854775807",Flags{extended:true,..Default::default()});f.compare(&r);let p=evaluate(&f.rows,&[(f.root.clone(),1)],&r).unwrap();assert!(p.entries.iter().any(|e|e.size==u64::MAX));
}
#[test]
fn compact_query_contract_unsupported_features_fail_explicitly(){
 let f=Fixture::new("compact-query-unsupported");let mut r=f.request();r.scope=Scope::Global;assert!(evaluate(&[],&[],&r).unwrap_err().contains("Global"));r=f.request();r.sort.column=SortColumn::Tags;assert!(evaluate(&[],&[],&r).unwrap_err().contains("sort"));r=f.request();r.query=query("folder",Flags{match_path:true,..Default::default()});assert!(evaluate(&[],&[],&r).is_ok());r=f.request();r.query.conditions.modified="today".into();r.capture_calendar().unwrap();assert!(evaluate(&[],&[],&r).is_ok());r=f.request();r.limit=MAX_PAGE+1;assert!(evaluate(&[],&[],&r).unwrap_err().contains("MAX_PAGE"));r=f.request();r.query=query("[",Flags{regex:true,..Default::default()});assert!(evaluate(&[],&[],&r).is_err());
}
mod compact_store_integration_tests {
 include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/compact_store_integration_tests.rs"));
}

mod compact_pushdown_tests { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/compact_pushdown_tests.rs")); }
