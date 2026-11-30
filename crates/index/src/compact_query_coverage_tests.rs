// Q3 oracle is the real wide Store/Projection, never fm_query::search.
use super::*;
fn rewrite(f:&mut Fixture,mut change:impl FnMut(&mut Entry)){
 for row in &mut f.rows{
  change(&mut row.entry);
  let tx=f.store.db.unchecked_transaction().unwrap();entry_ingest::entry(&tx,&row.entry,&f.root,row.epoch).unwrap();tx.commit().unwrap();
  if row.refresh!=0{f.store.db.execute("UPDATE entry SET refresh=? WHERE path=?",params![row.refresh,raw(&row.entry.file.path)]).unwrap();}
 }
}
fn expanded(f:&mut Fixture){
 f.seed_with_hardlink_path("plain\\hard-b.txt");
 f.add("ancestor-only",true,Some(16),0);f.add("ancestor-only\\unrelated-name.md",false,Some(32),17);
 f.add("plain-sibling",true,Some(16),0);f.add("plain-sibling\\sibling.txt",false,Some(32),5);
 f.add("display-mismatch.bin",false,Some(32),1);
 f.rows.last_mut().unwrap().entry.name="visible display differs.long-ext".into();
 rewrite(f,|_|{});
}
#[test]
fn q3_full_path_text_wildcard_regex_and_boolean_sets_match_projection(){
 let mut f=Fixture::new("q3-paths");expanded(&mut f);let(mut s,t)=compact(&f);let mut pages=0;
 let mut cases=vec![];
 for text in ["ancestor-only","plain\\Report","Report","100%_","K","k","中文","�","*.txt","*plain*\\*.TXT"]{
  for match_case in [false,true]{cases.push(query(text,Flags{match_path:true,match_case,..Default::default()}));}
 }
 for text in [r"ancestor-only\\unrelated",r"plain\\Report[0-9]+",r"(?i)plain\\.*[.]txt$",r"�.*[.]txt$"]{
  cases.push(query(text,Flags{match_path:true,regex:true,extended:true,..Default::default()}));
 }
 for text in ["path:ancestor-only OR name:Report2", "NOT path:plain AND (ext:txt OR ext:md)","NOT (path:absent OR name:absent)","path:plain*", "path:ancestor-only size:>=1"]{
  cases.push(query(text,Flags{extended:true,..Default::default()}));
 }
 for q in cases{
  for scope in [Scope::Directory,Scope::Subtree]{for show_hidden in [false,true]{
   let mut r=f.request();r.query=q.clone();r.scope=scope;r.show_hidden=show_hidden;r.limit=11;pages+=compare(&f,&mut s,&t,&r);
  }}
 }
 let mut r=f.request();r.query=query("ancestor-only",Flags{match_path:true,..Default::default()});
 let p=s.published_sorted(&t,pushed_plan(&r,&f.root,7).unwrap()).unwrap();
 assert!(p.entries.iter().any(|e|e.display_name=="unrelated-name.md"),"must match ancestor path, not just leaf");
 println!("Q3_PATH_PROJECTION pages={pages} all_members_order_total_pages=true raw_utf16_identity=true text_lossy_matches_wide=true");
}
#[test]
fn q3_ast_scope_or_not_and_hidden_boundaries_match_projection(){
 let mut f=Fixture::new("q3-scopes");expanded(&mut f);let(mut s,t)=compact(&f);let mut pages=0;
 let plain=f.root.join("plain").display().to_string();let hidden=f.root.join("hidden").display().to_string();let outside=f.root.with_file_name("q3-other-namespace").display().to_string();
 let expressions=[format!("parent:\"{plain}\""),format!("\"{plain}\""),format!("parent:\"{plain}\" OR name:Report2"),format!("NOT parent:\"{plain}\""),format!("NOT (\"{hidden}\" OR \"{outside}\")"),format!("\"{outside}\""),format!("(\"{plain}\" OR \"{hidden}\") NOT name:absent")];
 for text in expressions{for(scope,dir)in[(Scope::Directory,f.root.clone()),(Scope::Subtree,f.root.clone()),(Scope::Subtree,f.root.join("hidden")),(Scope::Directory,f.root.join("plain"))]{for hidden in[false,true]{
  let mut r=f.request();r.query=query(&text,Flags{extended:true,..Default::default()});r.scope=scope;r.directory=dir.clone();r.show_hidden=hidden;r.limit=7;pages+=compare(&f,&mut s,&t,&r);
 }}}
 let mut r=f.request();r.query.conditions.folder=plain;pages+=compare(&f,&mut s,&t,&r);
 // A term outside the source is merely nonmatching; it never broadens the
 // captured query directory or authorizes filesystem access there.
 r.directory=f.root.with_file_name("q3-other-namespace");assert!(pushed_plan(&r,&f.root,7).is_err());
 println!("Q3_SCOPE_PROJECTION pages={pages} directory_and_subtree_intersection=true OR_NOT_not_leaf_prefiltered=true");
}
fn local_bounds(value:&str,today:&str)->(u64,u64){
 let(a,b)=fm_query::syntax::local_window(value,today).unwrap();
 let midnight=|day|{let(y,m,d)=fm_query::syntax::civil_date(day);u64::try_from(fm_platform_windows::local_midnight_utc(y,m,d).unwrap()).unwrap()};
 (midnight(a),midnight(b))
}
#[test]
fn q3_local_modified_uses_actual_local_midnights_and_half_open_edges(){
 let mut f=Fixture::new("q3-local-calendar");let today=fm_platform_windows::local_today();let text=format!("{:04}-{:02}-{:02}",today.0,today.1,today.2);
 let values=["today","yesterday","7days","2024-03-10","2024-11-03","2024-03-09..2024-03-11"];
 for (v,value) in values.iter().enumerate(){let(a,b)=local_bounds(value,&text);assert!(a<b);
  for (edge,ms) in [a-1,a,a+1,b-1,b,b+1].into_iter().enumerate(){f.add(&format!("day-{v}-edge-{edge}.txt"),false,Some(32),1);f.rows.last_mut().unwrap().entry.modified_ms=ms;}
 }
 rewrite(&mut f,|_|{});let(mut s,t)=compact(&f);let mut pages=0;
 for value in values{
  let(a,b)=local_bounds(value,&text);let mut r=f.request();r.query.conditions.modified=value.into();r.sort=SearchSort{column:SortColumn::Modified,descending:false};r.limit=3;
  assert!(f.oracle(&r).total>=3);pages+=compare(&f,&mut s,&t,&r);
  let mut all=r.clone();all.limit=MAX_PAGE;assert!(f.oracle(&all).entries.iter().all(|e|e.modified_ms>=a&&e.modified_ms<b));
  r.query= query(&format!("dm:{value} OR name:day-0-edge-0"),Flags{extended:true,..Default::default()});pages+=compare(&f,&mut s,&t,&r);
 }
 for bad in ["0days","36501days","2024-03-12..2024-03-10","9999-12-31"]{let mut r=f.request();r.query.conditions.modified=bad.into();assert!(pushed_plan(&r,&f.root,7).is_err());}
 assert_eq!(fm_platform_windows::local_today(),today,"local day changed during test; do not reinterpret mismatch as success");
 println!("Q3_LOCAL_CALENDAR pages={pages} native_timezone=true UTC_24h_not_assumed=true DST_dates_tested_without_changing_timezone=true");
}
#[test]
fn q3_all_non_catalog_sort_columns_match_projection_nulls_ties_and_pages(){
 let mut f=Fixture::new("q3-sorts");expanded(&mut f);
 rewrite(&mut f,|e|{let n=e.file.id.object;
  e.details.created_ms=match n%6{0=>None,1=>Some(0),2=>Some(i64::MAX as u64),3=>Some(i64::MAX as u64+1),4=>Some(u64::MAX),_=>Some(17)};
  e.details.accessed_ms=match n%5{0=>None,1=>Some(0),2=>Some(u64::MAX-1),_=>Some(n%7)};
  e.details.attributes=if n%4==0{None}else{Some((n%3) as u32)};
 });
 let(mut s,t)=compact(&f);let mut pages=0;
 for column in [SortColumn::Name,SortColumn::Location,SortColumn::Type,SortColumn::Size,SortColumn::Modified,SortColumn::Created,SortColumn::Extension,SortColumn::Attributes,SortColumn::Accessed,SortColumn::FullPath]{
  for descending in [false,true]{for grouping in [EntryGrouping::Mixed,EntryGrouping::FoldersFirst,EntryGrouping::FilesFirst]{for scope in [Scope::Directory,Scope::Subtree]{
   let mut r=f.request();r.sort=SearchSort{column,descending};r.grouping=grouping;r.scope=scope;r.limit=29;pages+=compare(&f,&mut s,&t,&r);
  }}}
 }
 let mut r=f.request();r.sort=SearchSort{column:SortColumn::Created,descending:true};r.grouping=EntryGrouping::Mixed;r.limit=MAX_PAGE;
 let mut all=Vec::new();loop{let p=s.published_sorted(&t,pushed_plan(&r,&f.root,7).unwrap()).unwrap();let total=p.total;all.extend(p.entries);if all.len()>=total{break}r.offset+=r.limit;}let first_null=all.iter().position(|e|e.metadata.created.is_none()).unwrap();assert!(all[first_null..].iter().all(|e|e.metadata.created.is_none()));
 println!("Q3_SORT_PROJECTION pages={pages} supported_columns=10 NULL_last_both_directions=true optional_u64_JSON_numeric_parity=true");
}
#[test]
fn q3_resolver_and_observed_queries_share_the_new_predicates_and_sort_order(){
 let mut f=Fixture::new("q3-resolver-observed");expanded(&mut f);let(mut s,t)=compact(&f);
 let mut r=f.request();r.query=query("path:plain OR name:Report2",Flags{extended:true,..Default::default()});r.sort=SearchSort{column:SortColumn::Location,descending:true};r.limit=2;
 let mut full=r.clone();full.limit=MAX_PAGE;let expected=f.oracle(&full);assert!(expected.total>2);
 let result=s.published_resolve(&t,pushed_plan(&r,&f.root,7).unwrap(),core::sorted_query::Selector::Ordinals{start:0,end:expected.total},core::sorted_query::ResolveBudget{max_entries:MAX_PAGE,max_bytes:1024*1024}).unwrap();
 assert_eq!(result.total,expected.total);assert_eq!(result.entries.iter().map(|e|e.ordinal).collect::<Vec<_>>(),(0..expected.total).collect::<Vec<_>>());assert_eq!(result.entries.into_iter().map(|e|project_entry(e.entry,7).unwrap()).collect::<Vec<_>>(),expected.entries);
 // Separate logical namespace: Observed is not Published and retains its own capability.
 let(mut observed,ot)=observation(&f);let mut offset=0;
 loop{r.offset=offset;let expected=f.oracle(&r);let actual=observed.observed_sorted(&ot,pushed_plan(&r,&f.root,7).unwrap()).unwrap();assert_eq!(actual.total,expected.total);assert_eq!(actual.entries.into_iter().map(|e|project_entry(e,7).unwrap()).collect::<Vec<_>>(),expected.entries);if offset+r.limit>=expected.total{break}offset+=r.limit;}
}
fn observation(f:&Fixture)->(core::Store,core::durable::observed::ObservedToken){
 let mut s=core::Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:f.root.as_os_str().encode_wide().collect(),volume:7,file_id:object_id(1)}).unwrap();
 let mut cap=s.begin_generation(1,1,core::Metadata{is_dir:true,is_link:false,size:0,modified:0,created:None,accessed:None,attributes:Some(16)},core::Verification::DirectorySnapshot,Start::ExplicitRebuild).unwrap();
 let mut entries=f.rows.iter().filter(|r|r.epoch==1&&r.refresh==0).map(|r|core::SnapshotEntry{components:relative_parts(&f.root,&r.entry.file.path).unwrap(),display_name:r.entry.name.clone(),file_id:object_id(r.entry.file.id.object),metadata:metadata(&r.entry),verification:verification(&r.entry.details.verification)}).collect::<Vec<_>>();
 entries.sort_by_key(|e|e.components.len());for chunk in entries.chunks(128){cap=s.append_generation(&cap,chunk).unwrap()}
 s.finish_observed_partial(&cap,"normal exhausted fixture with child issue".into(),1).unwrap();let token=s.observed_token(1).unwrap().unwrap();(s,token)
}
#[test]
fn q3_real_guarded_publisher_matches_projection_and_keeps_cancel_and_stale_gates(){
 use crate::compact_durable_publisher::{Publisher,PushedQueryFailure};use crate::compact_persistent_store::OwnedStore;use crate::compact_scan_publisher::{Mode,Outcome,Budgets};
 use crate::capacity_runtime::compact::Limits as DiskLimits;
 let mut f=Fixture::new("q3-guarded-publisher");expanded(&mut f);
 let scope=ReadScope::private(vec![f.root.clone()]).unwrap();let root=scope.authorize(&f.root).unwrap().inspect(&f.root).unwrap();let volume=root.file.id.volume;
 rewrite(&mut f,|e|e.file.id.volume=volume);
 let owned=OwnedStore::create(f.root.parent().unwrap(),std::ffi::OsStr::new("q3-guarded-publisher-owned"),DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();
 let mut publisher=Publisher::new(owned,1,scope,root,f.store.exclusions.clone(),Budgets::default()).unwrap();publisher.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();
 let mut entries=f.rows.iter().filter(|r|r.epoch==1&&r.refresh==0).map(|r|r.entry.clone()).collect::<Vec<_>>();entries.sort_by_key(|e|relative_parts(&f.root,&e.file.path).unwrap().len());
 for chunk in entries.chunks(128){assert_eq!(publisher.accept(Scan::Batch{root:f.root.clone(),epoch:1,entries:chunk.to_vec()}),Outcome::Staged)}
 assert_eq!(publisher.accept(Scan::End{root:f.root.clone(),epoch:1,state:LoadState::Complete,issues:0}),Outcome::Published);let token=publisher.token().unwrap();
 let mut queries=vec![query("ancestor-only",Flags{match_path:true,..Default::default()}),query("path:plain OR name:Report2",Flags{extended:true,..Default::default()}),query(r"plain\\.*[.]txt$",Flags{match_path:true,regex:true,extended:true,..Default::default()})];
 queries.push(SearchQuery{conditions:Conditions{modified:"2023-01-01..2025-12-31".into(),..Default::default()},..Default::default()});let mut pages=0;
 for q in queries{for column in [SortColumn::Location,SortColumn::Extension,SortColumn::Created,SortColumn::Accessed,SortColumn::Attributes,SortColumn::FullPath]{let mut r=f.request();r.query=q.clone();r.capture_calendar().unwrap();r.sort=SearchSort{column,descending:true};r.limit=13;loop{
  let expected=f.oracle(&r);let actual=publisher.query_pushed(&token,&r).unwrap();assert_eq!(actual.total,expected.total);assert_eq!(actual.entries,expected.entries);pages+=1;if r.offset+r.limit>=actual.total{break}r.offset+=r.limit;
 }}}
 let mut r=f.request();r.query=query("plain",Flags{match_path:true,..Default::default()});r.sort.column=SortColumn::Created;
 assert!(matches!(publisher.query_pushed_cancellable(&token,&r,Arc::new(||true)),Err(PushedQueryFailure::Cancelled)));assert!(!publisher.closed());
 let mut stale=token.clone();stale.publication_revision+=1;assert!(publisher.query_pushed(&stale,&r).is_err());assert!(!publisher.closed());assert!(publisher.query_pushed(&token,&r).unwrap().total>0);
 drop(publisher);
 println!("Q3_GUARDED_PROJECTION pages={pages} actual_owned_store_Read_policy=true synthetic_metadata_no_user_files=true native_USN=false");
}

#[test]
fn q3_calendar_anchor_survives_page_resolver_clones_and_rejects_changed_query(){
 let mut f=Fixture::new("q3-calendar-binding");let(a,b)=local_bounds("2024-03-10","2024-03-10");let(_,c)=local_bounds("2024-03-11","2024-03-11");
 for (name,ms) in [("before.txt",a-1),("day-a.txt",a),("day-a-end.txt",b-1),("day-b.txt",b),("day-b-end.txt",c-1)]{
  f.add(name,false,Some(32),1);f.rows.last_mut().unwrap().entry.modified_ms=ms;
 }
 rewrite(&mut f,|_|{});let(mut s,t)=compact(&f);let mut issued=f.request();issued.query.conditions.modified="today".into();
 assert!(pushed_plan(&issued,&f.root,7).is_err(),"an uncaptured relative calendar must not read a clock during Plan construction");
 issued.capture_calendar_at_for_test("2024-03-10").unwrap();let before=issued.clone();
 let mut next=issued.clone();next.capture_calendar_at_for_test("2024-03-11").unwrap();
 let oracle_for=|date:&str|{let mut r=f.request();r.query.conditions.modified=date.into();f.oracle(&r)};
 let expected_a=oracle_for("2024-03-10");let expected_b=oracle_for("2024-03-11");assert_eq!((expected_a.total,expected_b.total),(2,2));assert_ne!(expected_a.entries,expected_b.entries);
 for(r,expected)in[(&issued,&expected_a),(&next,&expected_b),(&before,&expected_a)]{
  let page=s.published_sorted(&t,pushed_plan(r,&f.root,7).unwrap()).unwrap();assert_eq!(page.total,expected.total);assert_eq!(page.entries.into_iter().map(|e|project_entry(e,7).unwrap()).collect::<Vec<_>>(),expected.entries);
  let result=s.published_resolve(&t,pushed_plan(r,&f.root,7).unwrap(),core::sorted_query::Selector::Ordinals{start:0,end:2},core::sorted_query::ResolveBudget{max_entries:2,max_bytes:1024*1024}).unwrap();
  assert_eq!(result.entries.into_iter().map(|e|project_entry(e.entry,7).unwrap()).collect::<Vec<_>>(),expected.entries);
 }
 let mut changed=issued.clone();changed.query.conditions.modified="yesterday".into();assert!(pushed_plan(&changed,&f.root,7).is_err());
 let mut page=issued.clone();page.offset=1;page.limit=1;let actual=s.published_sorted(&t,pushed_plan(&page,&f.root,7).unwrap()).unwrap();assert_eq!(actual.total,2);assert_eq!(project_entry(actual.entries.into_iter().next().unwrap(),7).unwrap(),expected_a.entries[1]);
 println!("Q3_CALENDAR_BINDING artificial_day_A_B=true system_clock_unchanged=true page_resolver_clones_keep_UTC_windows=true changed_query_requires_new_binding=true");
}
