//! Owned SQLite/VFS selection tests. Synthetic source identities, no volume
//! reader, USN authority or physical power-loss claim. Recovery never rebuilds
//! an Owner/SelectionCap from persisted nonce bytes: it audits orphan rows only.
use super::*;
use filesmate_compact_index_slice::{selection::{Owner,SelectionCap,SelectionBudget,SelectionAction,RebasePlan},sorted_query::{Plan,Column,Grouping,SymbolicSelection},durable_journal::{JournalSeed,NativeVolumeBinding,JournalAdvance,JournalWriteToken,MetadataRefresh}};
use std::sync::Arc;
type Tuple=Vec<Vec<String>>;
const ENTRY:&str="compact_durable_recovery_tests::selection::persistent_selection_child";
fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|p.iter().flat_map(|u|u.to_le_bytes()).collect()),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:32}}
fn selected(all:bool)->SymbolicSelection{SymbolicSelection{default_selected:all,ranges:vec![],overrides:vec![]}}
fn budget()->SelectionBudget{SelectionBudget{max_new_members:128,max_old_members:128,max_sets:2,max_aux_bytes:16*1024*1024}}
fn rows(t:&Tuple,table:&str)->Tuple{t.iter().filter(|r|r[0]==table).cloned().collect()}
fn integer(n:i64)->String{format!("I{n}")}
fn num(s:&str)->i64{s.strip_prefix('I').unwrap().parse().unwrap()}
fn blob(b:&[u8])->String{format!("B{}",b.iter().map(|b|format!("{b:02x}")).collect::<String>())}
fn sorted(mut t:Tuple)->Tuple{t.sort();t}
fn tuple(store:&mut OwnedStore)->Tuple{sorted(store.test_selection_tuple().unwrap())}
fn change_selection(store:&mut OwnedStore,owner:&Owner,old:Option<&SelectionCap>,token:&PublishedToken,panel:u8,all:bool)->Result<SelectionCap,Failure>{store.mutate_published_selection(owner,[panel;16],old,token,plan(),selected(all),SelectionAction::Replace,budget())}
fn initial(root:&Path,journal:bool)->(OwnedStore,PublishedToken,Option<JournalWriteToken>,Owner,SelectionCap){
 let mut store=create(root);
 let (published,writer)=if journal{
  let seed=JournalSeed{volume:NativeVolumeBinding{guid:"\\\\?\\Volume{10203040-5060-7080-90a0-b0c0d0e0f001}\\".into(),serial:0x1020304050607080,filesystem:"NTFS".into()},journal_id:71,next_usn:100,source_policy:b"S2 synthetic DB tuple fixture; no native reader".to_vec()};
  let cap=store.begin_journal_generation(LOGICAL,OLD_EPOCH,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild,seed).unwrap();let cap=store.append_generation(&cap,&entries(&OLD_NAMES,100)).unwrap();
  let(state,writer)=store.finish_journal_generation(&cap,&JournalAdvance{journal_id:71,from_usn:100,next_usn:100},&[],Terminal::Complete,0).unwrap();(state.published.unwrap(),writer)
 }else{let cap=store.begin_generation(LOGICAL,OLD_EPOCH,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let cap=store.append_generation(&cap,&entries(&OLD_NAMES,100)).unwrap();(store.finish_generation(&cap,Terminal::Complete,0).unwrap().published.unwrap(),None)};
 let owner=store.new_selection_owner().unwrap();let cap=change_selection(&mut store,&owner,None,&published,1,true).unwrap();assert_eq!(cap.count(),3);
 (store,published,writer,owner,cap)
}
fn replacement_tuple(before:&Tuple,target:i64,epoch:i64,revision:i64,kept:Vec<i64>)->Tuple{
 let sets=rows(before,"selection_sets");assert_eq!(sets.len(),1);let mut header=sets[0].clone();assert_eq!(header.len(),12);
 let id=num(&header[1])+1;header[1]=integer(id);header[4]="NEW_INCARNATION16".into();header[6]=integer(target);header[7]=integer(epoch);header[8]=integer(revision);header[9]=integer(num(&header[9])+1);header[10]=integer(kept.len() as i64);
 let mut out:Tuple=before.iter().filter(|r|!matches!(r[0].as_str(),"selection_sets"|"selection_roots"|"selection_members")).cloned().collect();
 out.push(header);out.push(vec!["selection_roots".into(),integer(id),integer(target),integer(epoch),integer(revision)]);
 for location in kept{out.push(vec!["selection_members".into(),integer(id),integer(target),integer(location)]);}sorted(out)
}
fn object<'a>(t:&'a Tuple,id:&str)->&'a Vec<String>{t.iter().find(|r|r[0]=="objects"&&r[1]==id).unwrap()}
fn retained_locations(before:&Tuple,target:i64)->Vec<i64>{
 let old:Vec<_>=rows(before,"selection_members").iter().map(|m|{let l=before.iter().find(|r|r[0]=="locations"&&r[1]==m[3]).unwrap();(l[5].clone(),object(before,&l[4])[3].clone())}).collect();
 rows(before,"locations").into_iter().filter(|l|num(&l[2])==target&&old.contains(&(l[5].clone(),object(before,&l[4])[3].clone()))).map(|l|num(&l[1])).collect()
}
fn expected_publish(before:&Tuple,target:&Token)->Tuple{
 let kept=retained_locations(before,target.root);assert_eq!(kept.len(),2);
 let mut after=replacement_tuple(before,target.root,target.epoch,target.revision,kept);
 for row in &mut after{match row[0].as_str(){
  "logical_roots"=>{assert_eq!(row.len(),15);row[6]="N".into();row[7]=integer(target.root);row[8]="N".into();row[10]="I2".into();row[11]="N".into();row[12]="I0".into();row[13]=integer(num(&row[13])+1);row[14]=integer(num(&row[14])+1);},
  "generations" if num(&row[1])==target.root=>{row[4]="I2".into();row[5]="N".into();row[7]=integer(target.revision);},_=>{}}
 }sorted(after)
}
fn refresh(store:&mut OwnedStore,w:&JournalWriteToken)->MetadataRefresh{
 let first=input(OLD_NAMES[0],100);let list=store.published_journal_locations(w,first.file_id).unwrap();assert_eq!(list.len(),1);let e=&list[0].entry;
 MetadataRefresh{location:e.location,parent:e.parent.unwrap(),file_id:e.file_id,parent_file_id:[0x53;16],name:e.name.clone(),metadata:Metadata{is_dir:false,is_link:false,size:7000,modified:555,created:None,accessed:Some(9),attributes:Some(32)},verification:Verification::HandleVerified}
}
fn expected_journal(before:&Tuple,token:&Token,refresh:&MetadataRefresh)->Tuple{
 let kept:Vec<_>=rows(before,"selection_members").iter().map(|r|num(&r[3])).filter(|id|*id!=refresh.location).collect();assert_eq!(kept.len(),2);
 let object_id=before.iter().find(|r|r[0]=="locations"&&num(&r[1])==refresh.location).unwrap()[4].clone();
 let mut after=replacement_tuple(before,token.root,token.epoch,token.revision+1,kept);
 for r in &mut after{match r[0].as_str(){
  "roots" if num(&r[1])==token.root=>{r[5]="I110".into();r[7]=integer(token.revision+1);},
  "generations" if num(&r[1])==token.root=>r[7]=integer(token.revision+1),
  "objects" if r[1]==object_id=>{r[6]=blob(&7000u64.to_be_bytes());r[7]=blob(&555u64.to_be_bytes());r[8]="N".into();r[9]=blob(&9u64.to_be_bytes());r[10]="I32".into();},
  "locations" if num(&r[1])==refresh.location=>{r[7]="I0".into();r[8]="N".into();},_=>{}}
 }sorted(after)
}
fn expected_transfer(before:&Tuple)->Tuple{let mut out=before.clone();assert_eq!(rows(before,"selection_sets").len(),2);for r in &mut out{if r[0]=="selection_sets"{r[2]="NEW_OWNER16".into();r[9]=integer(num(&r[9])+1);}}sorted(out)}
fn exact_old_or_new(actual:&Tuple,before:&Tuple,after:&Tuple)->&'static str{
 if actual==before{return "old";}
 assert_eq!(actual.len(),after.len(),"partial tuple row count");let mut normalized=actual.clone();let old_headers=rows(before,"selection_sets");let mut owner=None;
 for (a,e) in normalized.iter_mut().zip(after){assert_eq!(a.len(),e.len());for i in 0..e.len(){if matches!(e[i].as_str(),"NEW_INCARNATION16"|"NEW_OWNER16"){
  assert_eq!(a[0],"selection_sets");let value=&a[i];assert_eq!(value.len(),33);assert!(value.starts_with('B')&&value[1..].bytes().all(|b|b.is_ascii_hexdigit()));assert!(old_headers.iter().all(|h|h[i]!=*value));
  if e[i]=="NEW_OWNER16"{if let Some(ref old)=owner{assert_eq!(old,value);}else{owner=Some(value.clone());}}
  a[i]=e[i].clone();
 }}}
 assert_eq!(&normalized,after,"commit Unknown exposed neither complete old nor complete new state");"new"
}
#[test]
fn guarded_selection_body_rollback_after_writes_restores_complete_old_tuple(){
 let root=fixture("selection-body");let(mut store,published,_,owner,cap)=initial(&root,false);let before=tuple(&mut store);
 let hook=store.test_selection_before_activate().unwrap();let error=change_selection(&mut store,&owner,Some(&cap),&published,1,false).unwrap_err();drop(hook);
 match error{Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Body);assert_eq!(f.end,TransactionEnd::RolledBack);assert_eq!(f.native.unwrap().phase,crate::guarded_sql::Phase::Admission);},other=>panic!("expected body admission rollback: {other:?}")}
 assert!(!store.stopped());assert_eq!(tuple(&mut store),before);assert_eq!(store.selection_summary(&cap,None).unwrap().files,3);
 let changed=change_selection(&mut store,&owner,Some(&cap),&published,1,false).unwrap();assert_eq!(changed.count(),0);store.check().unwrap();
 println!("SELECTION_BODY executed_write_prefix=true failed_before_activate=true native_IO=false rollback_confirmed=true");
}
fn run(root:&Path,mode:&str,scenario:u8)->Output{
 let out=Command::new(std::env::current_exe().unwrap()).creation_flags(0x08000000).args(["--exact",ENTRY,"--ignored","--nocapture","--test-threads=1"])
  .env("FM_R7_CHILD_ROOT",root).env("FM_S2_SELECTION_MODE",mode).env("FM_S2_SELECTION_SCENARIO",scenario.to_string()).output().unwrap();
 eprintln!("S2_SELECTION_CHILD {mode} {scenario}: {}\n{}\n{}",out.status,String::from_utf8_lossy(&out.stdout),String::from_utf8_lossy(&out.stderr));out
}
fn unknown(error:Failure){match error{Failure::Core(core::Error::Transaction(f))=>{assert_eq!(f.phase,TransactionPhase::Commit);assert_eq!(f.end,TransactionEnd::Unknown);let n=f.native.unwrap();assert_eq!(n.phase,crate::guarded_sql::Phase::Commit);assert_eq!(n.end,crate::guarded_sql::End::Unknown);assert_eq!(n.extended_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));},other=>panic!("not native COMMIT Unknown: {other:?}")}}
fn writer(root:&Path,scenario:u8){
 assert!((1..=8).contains(&scenario));let family=(scenario-1)/2;let after_delegate=scenario%2==0;
 let(mut store,published,writer,owner,cap)=initial(root,family==2);
 let mut transfer=None;let mut active_owner=owner.clone();
 if family==3{
  let second=change_selection(&mut store,&owner,None,&published,2,true).unwrap();assert_eq!(second.count(),3);
  let(receipt,moving)=store.close_with_selection_receipt(&owner).unwrap();store=OwnedStore::recover(receipt,limits()).unwrap();active_owner=store.new_selection_owner().unwrap();transfer=Some(moving);
 }
 let mut generation=None;
 if family==1{let next=store.begin_generation(LOGICAL,NEW_EPOCH,metadata(true,0),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let next=store.append_generation(&next,&[input(OLD_NAMES[0],100),input(OLD_NAMES[1],101),input("brand-new-not-selected",900)]).unwrap();generation=Some(next);}
 let refresh=if family==2{Some(refresh(&mut store,writer.as_ref().unwrap()))}else{None};
 let before=tuple(&mut store);
 let after=match family{0=>replacement_tuple(&before,published.generation,published.token.epoch,published.token.revision,vec![]),1=>expected_publish(&before,generation.as_ref().unwrap().token()),2=>expected_journal(&before,&published.token,refresh.as_ref().unwrap()),3=>expected_transfer(&before),_=>unreachable!()};
 let capture=store.receipt_capture().unwrap();let point=if after_delegate{faults::Point::SyncAfter}else{faults::Point::SyncBefore};let target=store.path().join(format!("{MAIN}-wal"));
 let guard=faults::arm(faults::FaultSpec{owned_root:store.path().to_path_buf(),target:target.clone(),point,phase:IoPhase::Commit,nth:1}).unwrap();
 let error=match family{
  0=>change_selection(&mut store,&active_owner,Some(&cap),&published,1,false).unwrap_err(),
  1=>store.finish_generation_with_selections(generation.as_ref().unwrap(),Terminal::Complete,0,vec![RebasePlan{cap:cap.clone(),plan:plan()}],budget()).unwrap_err(),
  2=>{let mut predicate=plan();predicate.candidate=Arc::new(|c|Ok(c.size<1000));store.apply_published_journal_with_selections(writer.as_ref().unwrap(),&JournalAdvance{journal_id:71,from_usn:100,next_usn:110},&[refresh.unwrap()],vec![RebasePlan{cap:cap.clone(),plan:predicate}],budget()).unwrap_err()},
  3=>store.consume_selection_transfer(transfer.take().unwrap(),&active_owner,None).unwrap_err(),_=>unreachable!()};
 unknown(error);let evidence=guard.receipt();assert_eq!(evidence.injected_errors,1);assert_eq!(evidence.selected_calls,1);assert_eq!(evidence.point,point);assert_eq!(evidence.phase,"Commit");assert_eq!(evidence.target,target.canonicalize().unwrap());assert_eq!(evidence.actual_path.as_ref(),Some(&evidence.target));assert_eq!(evidence.delegate_called,after_delegate);assert_eq!(evidence.returned_code,Some(rusqlite::ffi::SQLITE_IOERR_FSYNC));
 assert!(store.stopped());assert!(store.test_selection_tuple().is_err());assert!(store.selection_summary(&cap,None).is_err());assert!(store.new_selection_owner().is_err());assert!(store.drop_selection(&cap,budget()).is_err());assert!(store.durable_state(LOGICAL).is_err());assert!(store.reopen().is_err());assert!(store.checkpoint().is_err());
 assert_eq!(serde_json::to_value(guard.receipt()).unwrap(),serde_json::to_value(&evidence).unwrap(),"quarantined owner reached further matching native IO");
 // Transfer Unknown must not mint a replacement live-transfer capability.
 // Close is allowed to tear down native handles but cannot sign a clean receipt.
 let close_rejected=if family==3{assert!(store.close_with_selection_receipt(&active_owner).is_err());true}else{false};
 let receipt=capture.capture().unwrap();write_synced(&root.join("selection-writer.json"),&json!({"writer_pid":std::process::id(),"scenario":scenario,"before":before,"after":after,"receipt":receipt,"fault":evidence,"unknown_stopped":true,"no_new_cap_returned":true,"close_transfer_rejected":close_rejected,"skip_rust_drop":family!=3,"controlled_exit_not_power_loss":true}));
 write_synced(&root.join("selection-exit.json"),&json!({"writer_pid":std::process::id(),"scenario":scenario,"code":120+scenario,"proof_flushed":true}));std::io::stdout().flush().unwrap();std::process::exit(i32::from(120+scenario));
}
fn recover(root:&Path,scenario:u8){
 let proof=read_json(&root.join("selection-supervisor.json"));assert_ne!(proof["writer_pid"],json!(std::process::id()));let receipt:RecoveryReceipt=serde_json::from_value(proof["receipt"].clone()).unwrap();
 let mut store=OwnedStore::recover(receipt,limits()).unwrap();let actual=tuple(&mut store);let before:Tuple=serde_json::from_value(proof["before"].clone()).unwrap();let after:Tuple=serde_json::from_value(proof["after"].clone()).unwrap();let outcome=exact_old_or_new(&actual,&before,&after);store.check().unwrap();
 let owner=store.new_selection_owner().unwrap();let footprint=store.selection_footprint(&owner).unwrap();assert_eq!(footprint.sets,0);assert_eq!(footprint.members,0);assert!(store.selection_orphan(&owner).unwrap().is_some());assert_eq!(tuple(&mut store),actual,"fresh process must not silently adopt/cleanup old nonce");
 write_synced(&root.join("selection-recovered.json"),&json!({"writer_pid":proof["writer_pid"],"recover_pid":std::process::id(),"scenario":scenario,"outcome":outcome,"complete_atomic_tuple":true,"integrity_check":true,"fresh_owner_has_no_sets":true,"old_nonce_not_reconstituted":true,"tuple":actual}));
}
#[test]
#[ignore="owned supervisor child only, never an independently selected product test"]
fn persistent_selection_child(){let root=child_root();let scenario=std::env::var("FM_S2_SELECTION_SCENARIO").unwrap().parse().unwrap();match std::env::var("FM_S2_SELECTION_MODE").unwrap().as_str(){"write"=>writer(&root,scenario),"recover"=>recover(&root,scenario),other=>panic!("unknown selection child mode {other}")}}
fn case(scenario:u8){let root=fixture(&format!("selection-native-{scenario}"));let out=run(&root,"write",scenario);assert_eq!(out.status.code(),Some(i32::from(120+scenario)),"fault hook must actually fire; panic/admission failure is not evidence");
 let proof=read_json(&root.join("selection-writer.json"));let marker=read_json(&root.join("selection-exit.json"));assert_eq!(proof["scenario"],json!(scenario));assert_eq!(proof["writer_pid"],marker["writer_pid"]);assert_ne!(proof["writer_pid"],json!(std::process::id()));assert_eq!(marker["proof_flushed"],json!(true));assert_eq!(marker["code"],json!(120+scenario));assert_eq!(proof["unknown_stopped"],json!(true));assert_eq!(proof["no_new_cap_returned"],json!(true));if scenario>=7{assert_eq!(proof["close_transfer_rejected"],json!(true));}
 let receipt:RecoveryReceipt=serde_json::from_value(proof["receipt"].clone()).unwrap();let value=serde_json::to_value(receipt).unwrap();assert_eq!(value["format_version"],json!(6));assert_eq!(PathBuf::from(value["cache"]["path"].as_str().unwrap()).canonicalize().unwrap(),root.join("owned").canonicalize().unwrap());
 write_synced(&root.join("selection-supervisor.json"),&proof);assert!(run(&root,"recover",scenario).status.success());let result=read_json(&root.join("selection-recovered.json"));assert_eq!(result["complete_atomic_tuple"],json!(true));assert_eq!(result["old_nonce_not_reconstituted"],json!(true));assert_ne!(result["recover_pid"],proof["writer_pid"]);assert_ne!(result["recover_pid"],json!(std::process::id()));assert_eq!(fs::read(root.join("unrelated-sentinel")).unwrap(),b"retained, never adopted");}
#[test]fn guarded_selection_native_unknown_preserves_whole_old_or_new_set(){for s in 1..=2{case(s)}}
#[test]fn guarded_selection_native_publish_and_metadata_are_atomic_with_members(){for s in 3..=6{case(s)}}
#[test]fn guarded_selection_native_transfer_unknown_keeps_refs_and_cannot_mint_cap(){for s in 7..=8{case(s)}}

#[path="compact_capacity_gc_comparison_tests.rs"]
mod capacity_gc;
