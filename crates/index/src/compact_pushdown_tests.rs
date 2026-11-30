use super::*;
use crate::compact_contract_adapter::pushed_plan;
use crate::compact_store_bridge::{metadata,verification,object_id,relative_parts,project_entry};
use filesmate_compact_index_slice as core;
use core::durable::{Namespace,Start,Terminal};
use std::os::windows::ffi::OsStrExt;
fn compact(f:&Fixture)->(core::Store,core::durable::PublishedToken){
 let mut s=core::Store::memory().unwrap();
 s.register_namespace(1,Namespace{anchor:f.root.as_os_str().encode_wide().collect(),volume:7,file_id:object_id(1)}).unwrap();
 let root=core::Metadata{is_dir:true,is_link:false,size:0,modified:0,created:None,accessed:None,attributes:Some(16)};
 let mut cap=s.begin_generation(1,1,root,core::Verification::DirectorySnapshot,Start::ExplicitRebuild).unwrap();
 let mut entries=f.rows.iter().filter(|r|r.epoch==1&&r.refresh==0).map(|r|{let e=&r.entry;core::SnapshotEntry{components:relative_parts(&f.root,&e.file.path).unwrap(),display_name:e.name.clone(),file_id:object_id(e.file.id.object),metadata:metadata(e),verification:verification(&e.details.verification)}}).collect::<Vec<_>>();
 entries.sort_by_key(|e|e.components.len());for chunk in entries.chunks(128){cap=s.append_generation(&cap,chunk).unwrap()}
 let p=s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();(s,p)
}
fn compare(f:&Fixture,s:&mut core::Store,t:&core::durable::PublishedToken,r:&QueryRequest)->usize{
 let mut r=r.clone();r.capture_calendar().unwrap();let mut n=0;
 loop{let expected=f.oracle(&r);let actual=s.published_sorted(t,pushed_plan(&r,&f.root,7).unwrap()).unwrap();
  assert_eq!(actual.total,expected.total,"{r:?}");let entries=actual.entries.into_iter().map(|e|project_entry(e,7).unwrap()).collect::<Vec<_>>();assert_eq!(entries,expected.entries,"{r:?}");n+=1;
  if r.offset.saturating_add(r.limit)>=actual.total{break}r.offset+=r.limit;
 }n
}
#[test]
fn q1_pushed_matches_real_projection_all_pages(){
 let mut f=Fixture::new("q1-sql-projection");f.seed_with_hardlink_path("plain\\hard-b.txt");f.add("CaseFolder",true,Some(18),0);f.add("casefolder",true,Some(16),0);f.add("casefolder\\collision-child.txt",false,Some(32),3);let(mut s,t)=compact(&f);let mut pages=0;
 for text in ["","Report","k","?","stra?e","中文","100%_","*.txt","??.txt","absent-unique"]{
  for(scope,dir)in[(Scope::Directory,f.root.clone()),(Scope::Subtree,f.root.clone()),(Scope::Subtree,f.root.join("hidden")),(Scope::Directory,f.root.join("hidden"))]{
   for hidden in [false,true]{for column in [SortColumn::Name,SortColumn::Size,SortColumn::Modified]{for descending in [false,true]{
    let mut r=f.request();r.query=query(text,Flags::default());r.scope=scope;r.directory=dir.clone();r.show_hidden=hidden;r.sort=SearchSort{column,descending};r.limit=37;
    pages+=compare(&f,&mut s,&t,&r);
   }}}
  }
 }
 for text in ["(ext:txt OR ext:md) NOT type:dir","size:>=9223372036854775807","date:>=2023-01-01","^report[0-9]+"]{
  let mut r=f.request();r.query=query(text,Flags{extended:true,regex:text.starts_with('^'),..Default::default()});r.limit=19;
  for grouping in [EntryGrouping::Mixed,EntryGrouping::FilesFirst,EntryGrouping::FoldersFirst]{r.grouping=grouping;pages+=compare(&f,&mut s,&t,&r)}
 }
 let mut r=f.request();r.hidden=vec![FileId{volume:7,object:777}];r.include_executables=false;r.filter="t".into();pages+=compare(&f,&mut s,&t,&r);
 for offset in [1,49,199,200,1000]{r=f.request();r.offset=offset;r.limit=37;pages+=compare(&f,&mut s,&t,&r)}
 let mut stale=t.clone();stale.publication_revision+=1;assert!(s.published_sorted(&stale,pushed_plan(&r,&f.root,7).unwrap()).is_err());
 println!("Q1_PROJECTION pages={pages} source_rows={} full_entry_projection=page_only count_and_page=same_read_tx",f.rows.len());
}
#[test]
fn q1_unsupported_rejected_before_query(){
 let f=Fixture::new("q1-unsupported");let mut r=f.request();r.scope=Scope::Global;assert!(pushed_plan(&r,&f.root,7).is_err());r=f.request();r.sort.column=SortColumn::Tags;assert!(pushed_plan(&r,&f.root,7).is_err());r=f.request();r.sort.column=SortColumn::Priority;assert!(pushed_plan(&r,&f.root,7).is_err());
}

#[test]
fn q1_rebuild_ties_follow_new_stable_location_ids_not_old_projection_ids(){
 let mut f=Fixture::new("q1-rebuilt-tie");f.add("A.txt",false,Some(32),1);f.add("a.txt",false,Some(32),1);
 let r=f.request();let old=f.oracle(&r);f.rows.reverse();let(mut s,t)=compact(&f);
 let result=s.published_sorted(&t,pushed_plan(&r,&f.root,7).unwrap()).unwrap();
 let actual=result.entries.into_iter().map(|e|{let id=e.location;CandidateRow{id,entry:project_entry(e,7).unwrap(),root:f.root.clone(),epoch:1,refresh:0}}).collect::<Vec<_>>();
 assert_ne!(actual.iter().map(|r|&r.entry).collect::<Vec<_>>(),old.entries.iter().collect::<Vec<_>>(),"fixture must expose changed rebuilt-ID tie order");
 let reference=evaluate(&actual,&[(f.root.clone(),1)],&r).unwrap();assert_eq!(reference.ids,actual.iter().map(|r|r.id).collect::<Vec<_>>());
 assert_eq!(reference.entries,actual.into_iter().map(|r|r.entry).collect::<Vec<_>>());
 println!("Q1_TIE_CONTRACT same_snapshot_location_id_order=true old_index_retained_id_order=false rebuild_assigns_new_ids=true");
}

mod coverage { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/compact_query_coverage_tests.rs")); }
