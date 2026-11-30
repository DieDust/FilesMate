//! Actual Projection + catalog replacement, synthetic Entries only. No discovery.
use super::*;
use crate::search_features::programs::{self,Ids};
use fm_contracts::{Entry,FileId,LocatedFile,SearchRanking,SearchUsageScore,SearchResultType};
use fm_platform_windows::program_catalog::{Candidate,LaunchIdentity,Report,Source,WorkingDirectory};
use crate::guarded_sql::Connection;
fn item(path:&str,id:u64)->Entry {
    Entry {file:LocatedFile {id:FileId {volume:1,object:id},path:path.into()},name:path.rsplit(['\\','/']).next().unwrap().into(),
        is_dir:false,is_link:false,size:64,modified_ms:100,details:Default::default()}
}
fn launch()->LaunchIdentity {
    LaunchIdentity {merge_policy:fm_platform_windows::program_catalog::MergePolicy::Verified,target:FileId {volume:1,object:1},target_path:r"C:\Apps\QQ.exe".into(),arguments:String::new(),
        working_directory:WorkingDirectory::Inherited,show_command:1,hotkey:0}
}
fn candidate(e:Entry,source:Source,launch:Option<LaunchIdentity>)->Candidate {Candidate {entry:e,source,launch,aliases:vec![],hidden_parent:false}}
fn fixture()->(Connection,Ids,Report) {
    let db=Connection::open_in_memory().unwrap();
    db.create_collation("FM_NATURAL",fm_directory::catalog::natural).unwrap();crate::search_features::register_functions(&db).unwrap();
    db.execute_batch("CREATE TABLE entry(id INTEGER PRIMARY KEY AUTOINCREMENT,path BLOB UNIQUE,parent BLOB,root BLOB,epoch INTEGER,json TEXT,namekey TEXT,pathkey TEXT,scopepath TEXT,ext TEXT,dir INTEGER,size INTEGER,modified INTEGER,identity TEXT,refresh INTEGER DEFAULT 0,pathtext TEXT);CREATE TABLE roots(path BLOB PRIMARY KEY,epoch INTEGER);CREATE TEMP TABLE results(session INTEGER,ordinal INTEGER,id INTEGER,PRIMARY KEY(session,ordinal));CREATE TEMP TABLE selected(session INTEGER,id INTEGER,PRIMARY KEY(session,id));").unwrap();
    let root=Path::new(r"C:\");db.execute("INSERT INTO roots VALUES(?,1)",[crate::raw(root)]).unwrap();
    let exe=item(r"C:\Apps\QQ.exe",1);let desktop=item(r"C:\Desktop\QQ.lnk",2);
    let personal=item(r"C:\Desktop\QQ personal.lnk",3);let work=item(r"C:\Desktop\QQ work.lnk",4);
    let opaque=item(r"C:\Desktop\QQ opaque.lnk",8);
    let tx=db.unchecked_transaction().unwrap();
    for e in [&exe,&desktop,&personal,&work,&opaque,&item(r"C:\Apps\QQ helper.exe",5),&item(r"C:\Apps\Mail.exe",6),&item(r"C:\Docs\QQ.txt",7)] {
        crate::entry_ingest::entry(&tx,e,root,1).unwrap();
    }
    tx.commit().unwrap();programs::install(&db).unwrap();
    let mut personal_launch=launch();personal_launch.arguments="--profile personal".into();
    let mut work_launch=launch();work_launch.working_directory=WorkingDirectory::Verified {id:FileId {volume:1,object:50},path:r"C:\Work".into()};
    let mut alias=candidate(item(r"C:\Programs\Chat.lnk",101),Source::UserPrograms,Some(LaunchIdentity {merge_policy:fm_platform_windows::program_catalog::MergePolicy::Verified,target:FileId {volume:1,object:77},target_path:r"C:\Apps\QQAlt.exe".into(),..launch()}));alias.aliases=vec!["QQAlt.exe".into()];
    let report=Report {entries:vec![candidate(item(r"C:\Programs\QQ.lnk",100),Source::UserPrograms,Some(launch())),candidate(exe,Source::UserAppPaths,Some(launch())),candidate(desktop,Source::Indexed,Some(launch())),candidate(personal,Source::Indexed,Some(personal_launch)),candidate(work,Source::Indexed,Some(work_launch)),candidate(opaque,Source::Indexed,None),alias],..Default::default()};
    let mut ids=Ids::default();programs::replace(&db,&mut ids,&report).unwrap();(db,ids,report)
}
fn features(smart:bool)->SearchFeatures {SearchFeatures {programs:true,ranking:SearchRanking {smart_enabled:smart,..Default::default()},..Default::default()}}
fn project(db:&Connection,query:&SearchQuery,apps:bool,features:&SearchFeatures)->Vec<(i64,Entry)> {
    let kind=if apps {fm_query::categories::Builtin::Applications}else{fm_query::categories::Builtin::All};
    let category=Category::defaults().into_iter().find(|c|c.builtin==Some(kind)).unwrap();
    let p=Projection::compile(query,&category,SearchSort::default(),"",Scope::Global,Path::new(""),"",features).unwrap();
    db.execute("DELETE FROM results",[]).unwrap();db.execute(&p.insert_sql(),rusqlite::params_from_iter(p.bound_values(9).unwrap())).unwrap();
    let mut stmt=db.prepare("SELECT e.id,e.json FROM results r JOIN search_entry e ON e.id=r.id WHERE r.session=9 ORDER BY r.ordinal").unwrap();
    stmt.query_map([],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,String>(1)?))).unwrap().map(|row|{let (id,json)=row.unwrap();(id,serde_json::from_str(&json).unwrap())}).collect()
}
#[test]
fn program_projection_deduplicates_before_paging_and_retains_launch_variants() {
    let (db,_,_)=fixture();let query=SearchQuery {text:"QQ".into(),..Default::default()};let rows=project(&db,&query,false,&features(true));
    assert!(rows.iter().any(|(_,e)|e.file.path==Path::new(r"C:\Programs\QQ.lnk")));
    assert!(!rows.iter().any(|(_,e)|e.file.path==Path::new(r"C:\Apps\QQ.exe") || e.file.path==Path::new(r"C:\Desktop\QQ.lnk")));
    for name in ["QQ personal.lnk","QQ work.lnk","QQ opaque.lnk"] {assert!(rows.iter().any(|(_,e)|e.name==name));}
    let ordinals:Vec<i64>=db.prepare("SELECT ordinal FROM results ORDER BY ordinal").unwrap().query_map([],|r|r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(ordinals,(0..rows.len() as i64).collect::<Vec<_>>());
}
#[test]
fn program_usage_and_explicit_type_priority_stay_inside_relevance() {
    let (db,_,_)=fixture();let query=SearchQuery {text:"QQ".into(),..Default::default()};let mut f=features(true);
    f.usage=vec![(2,8),(5,100),(6,9999)].into_iter().map(|(object,opens)|SearchUsageScore {file:FileId {volume:1,object},opens}).collect();
    let rows=project(&db,&query,false,&f);assert_eq!(rows[0].1.file.path,Path::new(r"C:\Desktop\QQ.lnk"));assert!(!rows.iter().any(|(_,e)|e.name=="Mail.exe"));
    f.ranking.smart_enabled=false;let off=project(&db,&query,false,&f);f.usage.clear();assert_eq!(off,project(&db,&query,false,&f));
    f.ranking.type_priority=vec![SearchResultType::Application,SearchResultType::Shortcut];
    assert!(project(&db,&query,false,&f).iter().any(|(_,e)|e.file.path==Path::new(r"C:\Apps\QQ.exe")));
}
#[test]
fn program_alias_respects_conditions_and_apps_requires_catalog_membership() {
    let (db,_,_)=fixture();let mut query=SearchQuery {text:"QQAlt".into(),..Default::default()};
    assert_eq!(project(&db,&query,true,&features(true))[0].1.name,"Chat.lnk");
    query.conditions.extensions="txt".into();assert!(project(&db,&query,true,&features(true)).is_empty());
    query.conditions.extensions.clear();query.conditions.size=">1mb".into();
    assert!(project(&db,&query,true,&features(true)).is_empty());
    query.conditions.size.clear();query.conditions.folder=r"C:\Elsewhere".into();
    assert!(project(&db,&query,true,&features(true)).is_empty());
    query.conditions.folder.clear();query.text="QQ".into();
    assert!(project(&db,&query,true,&features(true)).iter().all(|(_,e)|e.file.path.starts_with(r"C:\Programs")));
}
#[test]
fn program_row_ids_do_not_rebind_when_sources_reorder_or_refresh() {
    let (db,mut ids,mut report)=fixture();let query=SearchQuery {text:"QQ".into(),..Default::default()};let before=project(&db,&query,false,&features(true));
    report.entries.reverse();programs::replace(&db,&mut ids,&report).unwrap();assert_eq!(before,project(&db,&query,false,&features(true)));
    let (id,entry)=before.iter().find(|(id,_)|*id<0).unwrap();db.execute("INSERT INTO selected VALUES(9,?)",[id]).unwrap();
    let json:String=db.query_row("SELECT e.json FROM selected s JOIN search_entry e ON e.id=s.id WHERE s.session=9",[],|r|r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Entry>(&json).unwrap().file,entry.file);
}
#[test]
fn program_entry_only_links_remain_distinct_from_each_other_and_verified_executables() {
    use fm_platform_windows::program_catalog::MergePolicy;
    let (db,mut ids,mut report)=fixture();
    let mut observed=launch();observed.target=FileId {volume:1,object:88};observed.target_path=r"C:\Apps\Separate.exe".into();
    let verified=observed.clone();observed.merge_policy=MergePolicy::EntryOnly;
    for (path,id,metadata) in [(r"C:\Programs\Separate one.lnk",201,observed.clone()),
        (r"C:\Programs\Separate two.lnk",202,observed),(r"C:\Apps\Separate.exe",88,verified)] {
        report.entries.push(candidate(item(path,id),Source::UserPrograms,Some(metadata)));
    }
    programs::replace(&db,&mut ids,&report).unwrap();
    let query=SearchQuery {text:"Separate".into(),..Default::default()};
    let before=project(&db,&query,false,&features(true));assert_eq!(before.len(),3);
    report.entries.reverse();programs::replace(&db,&mut ids,&report).unwrap();
    assert_eq!(before,project(&db,&query,false,&features(true)));
}
