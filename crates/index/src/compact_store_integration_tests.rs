// Real compact Store tests. Original R3 slash-path fixture and tests remain intact.
use super::*;
use crate::compact_store_bridge::{PublishedSnapshot,Limits,object_id,project_entry};
use filesmate_compact_index_slice as core;
fn root_entry(f:&Fixture)->Entry{
 Entry{file:LocatedFile{path:f.root.clone(),id:FileId{volume:7,object:1}},name:"synthetic-root".into(),is_dir:true,is_link:false,size:0,modified_ms:0,
  details:EntryDetails{verification:EntryVerification::DirectorySnapshot,created_ms:None,accessed_ms:None,attributes:Some(16)}}
}
// Explicitly select a settled published snapshot. This is not R2 implementing the
// original actor's per-row refresh, loading, failed, or published-root lifecycle.
fn settled(f:&Fixture)->Vec<CandidateRow>{f.rows.iter().filter(|r|r.epoch==1&&r.refresh==0).cloned().collect()}
fn fixture(name:&str)->Fixture{
 let mut f=Fixture::new(name);
 // This new fixture admits native single backslash separators. The original
 // slash spelling remains a mandatory rejection case below, never silently fixed.
 f.seed_with_hardlink_path("plain\\hard-b.txt");f
}
fn compare_all(f:&Fixture,b:&mut PublishedSnapshot,r:&QueryRequest)->usize{
 let token=b.token();let mut page=r.clone();page.offset=0;let mut count=0;
 loop{
  let expected=f.oracle(&page);let actual=b.query(&token,&page,Limits::default()).unwrap();
  assert_eq!(actual,expected,"real compact request={page:?}");count+=1;
  if page.offset.saturating_add(page.limit)>=expected.total{break}page.offset+=page.limit;
 }
 count
}
#[test]
fn compact_store_real_windows_snapshot_queries_match_original_projection(){
 let f=fixture("r4-real-query");let published=settled(&f);let mut b=PublishedSnapshot::memory(&root_entry(&f),1,&published).unwrap();let token=b.token();
 let read=b.read(&token,Limits::default()).unwrap();assert_eq!(read.len(),published.len());
 for actual in &read {let original=published.iter().find(|r|r.id==actual.id).unwrap();assert_eq!(actual.entry,original.entry);}
 let queries=vec![query("",Flags::default()),query("Report",Flags::default()),query("k",Flags::default()),query("K",Flags::default()),query("straße",Flags::default()),query("中文",Flags::default()),query("100%_",Flags::default()),query("*.txt",Flags::default()),query("??.txt",Flags::default()),query("REPORT",Flags{match_case:true,..Default::default()}),query("^report[0-9]+",Flags{regex:true,extended:true,..Default::default()}),query("(ext:txt OR ext:md) NOT type:dir",Flags{extended:true,..Default::default()}),query("file:*.dat | folder:plain",Flags{extended:true,..Default::default()}),query("size:>=1KiB",Flags{extended:true,..Default::default()}),query("date:>=2023-01-01",Flags{extended:true,..Default::default()}),SearchQuery{conditions:Conditions{extensions:"txt,md".into(),..Default::default()},..Default::default()},SearchQuery{conditions:Conditions{size:">1kb".into(),..Default::default()},..Default::default()}];
 let mut comparisons=0;
 for q in queries {for(scope,dir)in[(Scope::Directory,f.root.clone()),(Scope::Subtree,f.root.clone()),(Scope::Subtree,f.root.join("hidden")),(Scope::Directory,f.root.join("hidden"))]{for show_hidden in[false,true]{for column in[SortColumn::Name,SortColumn::Size,SortColumn::Modified]{for descending in[false,true]{for grouping in[EntryGrouping::FoldersFirst,EntryGrouping::Mixed,EntryGrouping::FilesFirst]{
  let mut r=f.request();r.query=q.clone();r.scope=scope;r.directory=dir.clone();r.show_hidden=show_hidden;r.sort=SearchSort{column,descending};r.grouping=grouping;comparisons+=compare_all(&f,&mut b,&r);
 }}}}}}
 for offset in[0,1,49,199,200,239,1000]{let mut r=f.request();r.query=query("file",Flags::default());r.offset=offset;r.limit=37;r.sort=SearchSort{column:SortColumn::Size,descending:true};assert_eq!(b.query(&token,&r,Limits::default()).unwrap(),f.oracle(&r));comparisons+=1;}
 let mut r=f.request();r.hidden=vec![FileId{volume:7,object:777}];r.include_executables=false;r.filter="t".into();comparisons+=compare_all(&f,&mut b,&r);
 println!("R4_REAL_COMPACT comparisons={comparisons} published_rows={} source_rows={} source=R2_object_location_parent_chain production_oracle=original_Projection raw_utf16=true lifecycle_bridge=false",read.len(),f.rows.len());
}
#[test]
fn compact_store_rejects_unsettled_identity_spelling_and_hardlink_provenance_conflicts(){
 let mut f=Fixture::new("r4-rejections");f.seed();let root=root_entry(&f);
 assert!(PublishedSnapshot::memory(&root,1,&f.rows).err().unwrap().contains("settled"));
 let mut rows=settled(&f);assert!(PublishedSnapshot::memory(&root,1,&rows).err().unwrap().contains("spelling"));
 let hard=rows.iter_mut().find(|r|r.entry.name=="hard-b.txt").unwrap();hard.entry.file.path=f.root.join("plain\\hard-b.txt");
 // Mixed observations must not upgrade A's new fields under stale HandleVerified.
 rows.iter_mut().find(|r|r.entry.name=="hard-a.txt").unwrap().entry.details.verification=EntryVerification::HandleVerified;
 rows.iter_mut().find(|r|r.entry.name=="hard-b.txt").unwrap().entry.size+=1;
 assert!(PublishedSnapshot::memory(&root,1,&rows).err().unwrap().contains("hardlink metadata/provenance"));
 rows.iter_mut().find(|r|r.entry.name=="hard-b.txt").unwrap().entry.size-=1;
 rows[0].entry.file.id.volume=8;assert!(PublishedSnapshot::memory(&root,1,&rows).err().unwrap().contains("volume"));
 rows[0].entry.file.id.volume=7;rows[0].id=i64::MAX;assert!(PublishedSnapshot::memory(&root,1,&rows).err().unwrap().contains("location ID"));
}
#[test]
fn compact_store_roundtrip_u64_options_per_location_verification_and_budgets(){
 let f=fixture("r4-values");let mut rows=settled(&f);let mut root=root_entry(&f);root.file.id.volume=u64::MAX;
 for r in &mut rows{r.entry.file.id.volume=u64::MAX;}
 let high=rows.iter_mut().find(|r|r.entry.name=="u64-max.dat").unwrap();high.entry.file.id.object=u64::MAX;high.entry.modified_ms=u64::MAX;high.entry.details.created_ms=Some(0);high.entry.details.accessed_ms=Some(u64::MAX);high.entry.details.attributes=Some(u32::MAX);high.entry.details.verification=EntryVerification::Failed("retained failure text 中文".into());
 rows.iter_mut().find(|r|r.entry.name=="hard-a.txt").unwrap().entry.details.verification=EntryVerification::HandleVerified;
 rows.iter_mut().find(|r|r.entry.name=="hard-b.txt").unwrap().entry.details.verification=EntryVerification::Failed("location-specific failure".into());
 let mut b=PublishedSnapshot::memory(&root,1,&rows).unwrap();let token=b.token();let actual=b.read(&token,Limits::default()).unwrap();
 for row in &rows{assert_eq!(actual.iter().find(|r|r.id==row.id).unwrap().entry,row.entry);}
 let counts=b.counts().unwrap();assert_eq!(counts.1,rows.len() as i64+1);assert_eq!(counts.0,counts.1-1,"exactly one hardlink pair shares an object");
 assert!(b.read(&token,Limits{rows:1,logical_bytes:usize::MAX}).unwrap_err().contains("row budget"));
 assert!(b.read(&token,Limits{rows:usize::MAX,logical_bytes:1}).unwrap_err().contains("payload budget"));
 assert_eq!(b.read(&token,Limits::default()).unwrap().len(),rows.len(),"failed bounded reads publish nothing and do not mutate");
 b.advance_revision_for_test().unwrap();assert!(b.read(&token,Limits::default()).is_err(),"stale snapshot must fail rather than splice revisions");
}
#[test]
fn compact_store_projection_refuses_high_identity_bits_and_wrong_volume(){
 let e=core::Entry{location:2,parent:Some(1),volume:u64::MAX,file_id:object_id(u64::MAX),name:vec![97],display_name:"a".into(),path:vec![67,58,92,97],metadata:core::Metadata{is_dir:false,is_link:false,size:u64::MAX,modified:u64::MAX,created:None,accessed:Some(0),attributes:None},verification:core::Verification::DirectorySnapshot,ancestor_hidden:false};
 assert_eq!(project_entry(e.clone(),u64::MAX).unwrap().file.id.object,u64::MAX);
 assert!(project_entry(e.clone(),7).unwrap_err().contains("volume"));let mut high=e;high.file_id[15]=1;assert!(project_entry(high,u64::MAX).unwrap_err().contains("exceeds production u64"));
}