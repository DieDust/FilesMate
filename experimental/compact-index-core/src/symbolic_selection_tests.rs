use super::*;
use crate::durable::{Start,Terminal};
fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:11,created:None,accessed:Some(0),attributes:None}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:r"C:\symbolic".encode_utf16().collect(),volume:7,file_id:[1;16]}).unwrap();s}
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,descending:false,grouping:Grouping::Mixed,offset:0,limit:1}}
fn stage(s:&mut Store,epoch:i64,n:usize)->GenerationToken{
 let mut t=s.begin_generation(1,epoch,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 for start in (0..n).step_by(128){let values=(start..(start+128).min(n)).map(|i|{let name=format!("row-{i:05}");let mut file_id=[0;16];file_id[..8].copy_from_slice(&(i as u64+2).to_le_bytes());SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name,file_id,metadata:meta(false),verification:Verification::DirectorySnapshot}}).collect::<Vec<_>>();t=s.append_generation(&t,&values).unwrap()}t
}
fn publish(s:&mut Store,epoch:i64,n:usize)->PublishedToken{let t=stage(s,epoch,n);s.finish_generation(&t,Terminal::Complete,0).unwrap().published.unwrap()}
fn all()->SymbolicSelection{SymbolicSelection{default_selected:true,..Default::default()}}
fn budget(n:usize)->ResolveBudget{ResolveBudget{max_entries:n,max_bytes:1024*1024}}
fn projected()->usize{TEST_PROJECTED.with(|n|n.get())}
fn reset(){TEST_PROJECTED.with(|n|n.set(0))}
#[test]
fn symbolic_all_count_exceeds_4096_and_capture_limits_reject_before_any_entry_projection(){
 let mut s=fixture();let t=publish(&mut s,1,5000);reset();
 let r=s.published_selection(&t,plan(),all(),None).unwrap();assert_eq!((r.total,r.selected),(5000,5000));assert!(r.entries.is_empty());assert_eq!(projected(),0);
 for limit in [1024,4096]{reset();let e=s.published_selection(&t,plan(),all(),Some(budget(limit))).unwrap_err();assert!(is_budget_error(&e));assert!(!e.must_close());assert_eq!(projected(),0,"row budget must fail before projection");}
 reset();let r=s.published_selection(&t,plan(),SymbolicSelection{ranges:vec![(0,1024)],..Default::default()},Some(budget(1024))).unwrap();assert_eq!(r.selected,1024);assert_eq!(r.entries.len(),1024);assert_eq!(projected(),1024);
}
#[test]
fn symbolic_ranges_union_inversion_and_id_overrides_have_exact_ordered_membership(){
 let mut s=fixture();let t=publish(&mut s,1,30);let rows=s.published_selection(&t,plan(),all(),Some(budget(30))).unwrap().entries;
 for inverse in [false,true]{
  let symbol=SymbolicSelection{default_selected:inverse,ranges:vec![(8,16),(2,10),(4,7),(25,25)],overrides:vec![(rows[3].entry.location,false),(rows[22].entry.location,true),(i64::MAX,true)]};
  let expected=(0..30).filter(|i|if *i==3{false}else if *i==22{true}else{inverse^((2..16).contains(i))}).collect::<Vec<_>>();
  reset();let count=s.published_selection(&t,plan(),symbol.clone(),None).unwrap();assert_eq!(count.selected,expected.len());assert!(count.entries.is_empty());assert_eq!(projected(),0);
  let actual=s.published_selection(&t,plan(),symbol,Some(budget(30))).unwrap();assert_eq!(actual.entries.iter().map(|e|e.ordinal).collect::<Vec<_>>(),expected);assert_eq!(actual.selected,expected.len());
 }
}
#[test]
fn symbolic_selection_is_within_filtered_sorted_query_not_unfiltered_locations(){
 let mut s=fixture();let t=publish(&mut s,1,20);let rows=s.published_selection(&t,plan(),all(),Some(budget(20))).unwrap().entries;
 let mut p=plan();p.descending=true;p.candidate=Arc::new(|c|Ok(c.name.ends_with('0')||c.name.ends_with('2')));
 let selection=SymbolicSelection{default_selected:false,ranges:vec![(1,3)],overrides:vec![(rows[1].entry.location,true)]};
 let r=s.published_selection(&t,p,selection,Some(budget(10))).unwrap();assert_eq!((r.total,r.selected),(4,2));assert_eq!(r.entries.iter().map(|e|e.entry.display_name.as_str()).collect::<Vec<_>>(),vec!["row-00010","row-00002"]);
}
#[test]
fn symbolic_invalid_overflow_and_part_budgets_refuse_without_changing_publication(){
 let mut s=fixture();let t=publish(&mut s,1,1);let before=s.durable_state(1).unwrap();
 for symbol in [SymbolicSelection{ranges:vec![(2,1)],..Default::default()},SymbolicSelection{ranges:vec![(0,usize::MAX)],..Default::default()},SymbolicSelection{overrides:vec![(7,true),(7,false)],..Default::default()},SymbolicSelection{overrides:vec![(0,true)],..Default::default()},SymbolicSelection{ranges:vec![(0,1);MAX_SYMBOLIC_PARTS+1],..Default::default()}]{assert!(s.published_selection(&t,plan(),symbol,None).is_err());}
 assert!(is_budget_error(&s.published_selection(&t,plan(),all(),Some(budget(0))).unwrap_err()));
 let r=s.published_selection(&t,plan(),SymbolicSelection{ranges:vec![(i64::MAX as usize,i64::MAX as usize)],..Default::default()},None).unwrap();assert_eq!(r.selected,0);assert_eq!(s.durable_state(1).unwrap(),before);
}
#[test]
fn symbolic_complete_and_observed_tokens_never_reinterpret_ranges_after_replacement(){
 let mut s=fixture();let old=publish(&mut s,1,5);let fresh=publish(&mut s,2,7);assert!(s.published_selection(&old,plan(),all(),None).is_err());assert_eq!(s.published_selection(&fresh,plan(),all(),None).unwrap().selected,7);
 let mut other=fixture();let _=publish(&mut other,2,7);assert!(other.published_selection(&fresh,plan(),all(),None).is_err());
 let mut s=fixture();let cap=stage(&mut s,1,5);s.finish_observed_partial(&cap,"child inaccessible".into(),1).unwrap();let t=s.observed_token(1).unwrap().unwrap();assert_eq!(s.observed_selection(&t,plan(),all(),None).unwrap().selected,5);
 s.session=Arc::new(());assert!(s.observed_selection(&t,plan(),all(),None).is_err());let new=s.observed_token(1).unwrap().unwrap();let _=publish(&mut s,2,6);assert!(s.observed_selection(&new,plan(),all(),None).is_err());
}
#[test]
fn symbolic_count_cancellation_and_original_udf_failure_keep_existing_classification(){
 use std::sync::atomic::AtomicUsize;
 let mut s=fixture();let t=publish(&mut s,1,600);let calls=Arc::new(AtomicUsize::new(0));let flag=Arc::new(AtomicBool::new(false));let mut p=plan();let f=flag.clone();p.cancellation=Some(Arc::new(move||f.load(Ordering::Acquire)));let f=flag.clone();let c=calls.clone();p.candidate=Arc::new(move|_|{if c.fetch_add(1,Ordering::Relaxed)==607{f.store(true,Ordering::Release)}Ok(true)});
 reset();let e=s.published_selection(&t,p,all(),None).unwrap_err();assert!(e.is_cancelled());assert!(!e.must_close());assert_eq!(projected(),0);
 let mut p=plan();p.candidate=Arc::new(|_|Err("original symbolic predicate error".into()));p.cancellation=Some(Arc::new(||false));let e=s.published_selection(&t,p,all(),None).unwrap_err();assert!(!e.is_cancelled());assert!(!is_budget_error(&e));assert!(e.to_string().contains("original symbolic predicate error"));
 assert_eq!(s.published_selection(&t,plan(),all(),None).unwrap().selected,600);
}
