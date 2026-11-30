use super::*;
use crate::durable::{Start,Terminal};
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:17,modified:19,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:2}}
fn budget()->ResolveBudget{ResolveBudget{max_entries:4096,max_bytes:1024*1024}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:r"C:\resolver".encode_utf16().collect(),volume:u64::MAX-1,file_id:[1;16]}).unwrap();s}
fn input(name:&str,n:u64)->SnapshotEntry{let mut file_id=[0;16];file_id[..8].copy_from_slice(&n.to_le_bytes());SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id,metadata:meta(false),verification:Verification::DirectorySnapshot}}
fn stage(s:&mut Store,epoch:i64,n:usize)->GenerationToken{
 let mut cap=s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 for start in (0..n).step_by(128){let v=(start..(start+128).min(n)).map(|i|input(&format!("row-{i:04}"),i as u64+2)).collect::<Vec<_>>();cap=s.append_generation(&cap,&v).unwrap()}cap
}
fn publish(s:&mut Store,epoch:i64,n:usize)->PublishedToken{let cap=stage(s,epoch,n);s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap()}
fn all(s:&mut Store,t:&PublishedToken,n:usize)->Resolved{s.published_resolve(t,plan(),Selector::Ordinals{start:0,end:n},budget()).unwrap()}
#[test]
fn resolver_range_uses_full_query_order_and_exceeds_page_256_without_truncation(){
 let mut s=fixture();let t=publish(&mut s,1,600);let mut p=plan();p.offset=500;p.limit=0;p.descending=true;
 let r=s.published_resolve(&t,p,Selector::Ordinals{start:100,end:500},budget()).unwrap();
 assert_eq!(r.total,600);assert_eq!(r.entries.len(),400);
 for (i,row) in r.entries.iter().enumerate(){assert_eq!(row.ordinal,100+i);assert_eq!(row.entry.display_name,format!("row-{:04}",499-i));}
 let tail=s.published_resolve(&t,plan(),Selector::Ordinals{start:590,end:620},budget()).unwrap();
 assert_eq!(tail.total,600);assert_eq!(tail.entries.len(),10);assert_eq!(tail.entries.first().unwrap().ordinal,590);assert_eq!(tail.entries.last().unwrap().ordinal,599);
 for (start,end) in [(600,620),(700,700),(i64::MAX as usize,i64::MAX as usize)]{let r=s.published_resolve(&t,plan(),Selector::Ordinals{start,end},budget()).unwrap();assert_eq!(r.total,600);assert!(r.entries.is_empty());}
 // Existing page contracts remain unchanged, including the 256-row page limit.
 let mut p=plan();p.limit=257;assert!(s.published_sorted(&t,p).is_err());
}
#[test]
fn resolver_ids_are_query_members_not_arbitrary_generation_rows(){
 let mut s=fixture();let t=publish(&mut s,1,8);let rows=all(&mut s,&t,8);
 let mut p=plan();p.candidate=Arc::new(|c|Ok(c.name=="row-0001"||c.name=="row-0006"));
 let ids=vec![rows.entries[6].entry.location,rows.entries[0].entry.location,rows.entries[1].entry.location,i64::MAX];
 let r=s.published_resolve(&t,p,Selector::Locations(ids),budget()).unwrap();
 assert_eq!(r.total,2);assert_eq!(r.entries.iter().map(|r|(r.ordinal,r.entry.display_name.as_str())).collect::<Vec<_>>(),vec![(0,"row-0001"),(1,"row-0006")]);
 let mut p=plan();p.path=Arc::new(|_,_,_|false);assert!(s.published_resolve(&t,p,Selector::Locations(vec![rows.entries[0].entry.location]),budget()).unwrap().entries.is_empty());
 assert!(s.published_resolve(&t,plan(),Selector::Locations(vec![1,1]),budget()).is_err());
 assert_eq!(all(&mut s,&t,8).total,8);
}
#[test]
fn resolver_located_identity_is_raw_path_volume_and_full_fileid_including_hardlinks(){
 let mut s=fixture();let cap=stage(&mut s,1,0);let a=input("hard-a",2);let mut b=input("hard-b",2);b.verification=Verification::HandleVerified;
 let mut raw=input("surrogate",3);raw.components=vec![vec![0xd800,97]];
 let cap=s.append_generation(&cap,&[a,b,raw]).unwrap();let t=s.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap();let rows=all(&mut s,&t,3);
 let identities=rows.entries.iter().map(|r|LocatedIdentity{path:r.entry.path.clone(),volume:r.entry.volume,file_id:r.entry.file_id}).collect::<Vec<_>>();
 let r=s.published_resolve(&t,plan(),Selector::Located(identities.clone()),budget()).unwrap();assert_eq!(r.entries.len(),3);assert_eq!(r.entries[2].entry.name,vec![0xd800,97]);
 let mut wrong=identities.clone();wrong[0].volume^=1;wrong[1].file_id[15]^=1;wrong[2].path.push(92);
 assert!(s.published_resolve(&t,plan(),Selector::Located(wrong),budget()).unwrap().entries.is_empty());
 assert!(s.published_resolve(&t,plan(),Selector::Located(vec![identities[0].clone(),identities[0].clone()]),budget()).is_err());
}
#[test]
fn resolver_input_and_output_budget_errors_are_all_or_nothing_and_not_cancellation(){
 let mut s=fixture();let t=publish(&mut s,1,300);let before=s.durable_state(1).unwrap();
 let e=s.published_resolve(&t,plan(),Selector::Ordinals{start:0,end:300},ResolveBudget{max_entries:299,..budget()}).unwrap_err();assert!(is_budget_error(&e));assert!(!e.is_cancelled());assert!(!e.must_close());
 let e=s.published_resolve(&t,plan(),Selector::Ordinals{start:0,end:300},ResolveBudget{max_bytes:500,..budget()}).unwrap_err();assert!(is_budget_error(&e));assert!(!e.is_cancelled());assert!(!e.must_close());
 let e=s.published_resolve(&t,plan(),Selector::Located(vec![LocatedIdentity{path:vec![65;64],volume:1,file_id:[0;16]}]),ResolveBudget{max_bytes:100,..budget()}).unwrap_err();assert!(is_budget_error(&e));
 assert_eq!(s.durable_state(1).unwrap(),before);assert_eq!(all(&mut s,&t,300).entries.len(),300);
}
#[test]
fn resolver_complete_token_is_current_and_full_scope_not_latest_fallback(){
 let mut s=fixture();let old=publish(&mut s,1,3);let newer=publish(&mut s,2,4);
 assert!(s.published_resolve(&old,plan(),Selector::Ordinals{start:0,end:3},budget()).is_err());
 let mut wrong=newer.clone();wrong.logical_id=2;assert!(s.published_resolve(&wrong,plan(),Selector::Locations(vec![]),budget()).is_err());
 let mut wrong=newer.clone();wrong.token.epoch+=1;assert!(s.published_resolve(&wrong,plan(),Selector::Locations(vec![]),budget()).is_err());
 let mut other=fixture();let _=publish(&mut other,2,4);assert!(other.published_resolve(&newer,plan(),Selector::Locations(vec![]),budget()).is_err());
 assert_eq!(all(&mut s,&newer,4).total,4);
}
#[test]
fn resolver_observed_token_requires_same_session_current_seal_and_is_revoked_by_complete(){
 let mut s=fixture();let cap=stage(&mut s,1,300);s.finish_observed_partial(&cap,"unreadable child".into(),1).unwrap();let t=s.observed_token(1).unwrap().unwrap();
 assert_eq!(s.observed_resolve(&t,plan(),Selector::Ordinals{start:0,end:300},budget()).unwrap().entries.len(),300);
 s.session=Arc::new(());assert!(s.observed_resolve(&t,plan(),Selector::Locations(vec![]),budget()).is_err());let fresh=s.observed_token(1).unwrap().unwrap();
 assert_eq!(s.observed_resolve(&fresh,plan(),Selector::Ordinals{start:0,end:300},budget()).unwrap().total,300);
 let new=publish(&mut s,2,1);assert!(s.observed_resolve(&fresh,plan(),Selector::Locations(vec![]),budget()).is_err());assert_eq!(all(&mut s,&new,1).total,1);
}
#[test]
fn resolver_progress_cancellation_returns_no_subset_and_does_not_poison_next_query(){
 use std::sync::atomic::AtomicUsize;
 let mut s=fixture();let t=publish(&mut s,1,600);let flag=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicUsize::new(0));let mut p=plan();let f=flag.clone();p.cancellation=Some(Arc::new(move||f.load(Ordering::Acquire)));let f=flag.clone();let c=calls.clone();
 p.candidate=Arc::new(move|_|{if c.fetch_add(1,Ordering::Relaxed)==7{f.store(true,Ordering::Release)}Ok(true)});
 let e=s.published_resolve(&t,p,Selector::Ordinals{start:0,end:400},budget()).unwrap_err();assert!(e.is_cancelled());assert!(!e.must_close());assert!(!is_budget_error(&e));assert!(calls.load(Ordering::Relaxed)<600);assert_eq!(all(&mut s,&t,600).entries.len(),600);
}
#[cfg(feature="guarded")]
#[test]
fn resolver_budget_primary_never_masks_unknown_rollback(){
 let e=Error::Transaction(Box::new(TransactionFailure{phase:TransactionPhase::Body,end:TransactionEnd::Unknown,primary:Box::new(Error::Invalid(RESOLVE_BUDGET_EXCEEDED)),rollback:Some(rusqlite::Error::InvalidQuery),native:None}));
 assert!(e.must_close());assert!(!is_budget_error(&e));assert!(!e.is_cancelled());
}

#[test]
fn resolver_small_ordinal_page_matches_old_page_and_cancels_inside_ordering(){
 use std::sync::atomic::AtomicUsize;
 let mut s=fixture();let t=publish(&mut s,1,600);let mut p=plan();p.offset=190;p.limit=200;
 let old=s.published_sorted(&t,p).unwrap();let r=s.published_resolve(&t,plan(),Selector::Ordinals{start:190,end:390},budget()).unwrap();
 assert_eq!(old.total,r.total);assert_eq!(old.entries,r.entries.into_iter().map(|r|r.entry).collect::<Vec<_>>());
 let flag=Arc::new(AtomicBool::new(false));let calls=Arc::new(AtomicUsize::new(0));let mut p=plan();let f=flag.clone();p.cancellation=Some(Arc::new(move||f.load(Ordering::Acquire)));let f=flag.clone();let c=calls.clone();
 // Count evaluates 600 candidates; cancel during the second ordered SELECT,
 // not the count, with a page-sized ordinal request.
 p.candidate=Arc::new(move|_|{if c.fetch_add(1,Ordering::Relaxed)==607{f.store(true,Ordering::Release)}Ok(true)});
 let e=s.published_resolve(&t,p,Selector::Ordinals{start:190,end:390},budget()).unwrap_err();assert!(e.is_cancelled());assert!(!e.must_close());assert!(calls.load(Ordering::Relaxed)>=608);assert!(calls.load(Ordering::Relaxed)<1200);
 assert_eq!(s.published_resolve(&t,plan(),Selector::Ordinals{start:190,end:390},budget()).unwrap().entries.len(),200);
}
