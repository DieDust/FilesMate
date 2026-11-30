use super::*;
struct NoSample;
impl Sampler for NoSample{
 fn bind(&mut self,_:&Path)->Result<space::Binding,space::Error>{Err(space::Error::Invalid("policy test must not sample"))}
 fn available(&mut self,_:&space::Volume)->Result<u64,space::Error>{Err(space::Error::Invalid("policy test must not sample"))}
}
fn policy()->Arc<CompactPolicy>{let p=Arc::new(CompactPolicy{
 path:PathBuf::from("selection-policy.sqlite"),binding:space::Binding{canonical:PathBuf::from("selection-policy.sqlite"),volume:space::Volume("selection-policy".into())},
 vfs:"selection-policy".into(),temp:PathBuf::from("selection-temp"),sampler:SharedSampler(Arc::new(Mutex::new(Box::new(NoSample)))),native_capacity:false,mode:OpenMode::Existing,recovery:None,
 limits:Limits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(256*1024*1024),max_batch_bytes:MAX_BATCH_BYTES},state:Mutex::new(State{next:0,startup_issued:false,scope:None}),
});drop(p.scope_work(Work::Reopen).unwrap());p}
fn budget()->SelectionBudget{SelectionBudget{max_new_members:3,max_old_members:3,max_sets:1,max_aux_bytes:65536}}
fn req<'a>(p:&'a CompactPolicy,sql:&'a str,expanded:Option<&'a str>,kind:OperationKind)->WriteRequest<'a>{WriteRequest{database:Some(&p.path),sql,expanded_sql:expanded,kind,transaction_active:true,readonly:if kind==OperationKind::Statement{Some(false)}else{None},state:crate::guarded_sql::DbState{page_count:16,page_size:4096,freelist_count:0,max_page_count:1024,journal_mode:"wal".into()}}}
fn admit(p:&CompactPolicy){let mut s=p.state.lock().unwrap();let s=s.scope.as_mut().unwrap();s.began=true;s.admitted=true;}
fn materialize()->String{selection::materialize_sql("cq_lower(display_name) COLLATE CQ_NATURAL ASC,cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id",selection::MaterializeKind::Replace,false)}
fn auth(p:&CompactPolicy,c:Context,a:A<'_>)->Auth{p.state.lock().unwrap().scope.as_mut().unwrap().context=c;p.authorize_action(AuthContext{action:a,database_name:Some("main"),accessor:None})}
#[test]fn exact_selection_family_foreign_work_and_unregistered_sql_are_rejected(){
 let p=policy();let sql=materialize();assert!(selection::is_materialize_sql(&sql));
 for w in [Work::Read,Work::Append{rows:1,encoded_bytes:32},Work::ReclaimGeneration{rows:1},Work::ApplyPublishedJournal{rows:1,encoded_bytes:32},Work::TransferSelection{sets:1}]{
  let lease=p.scope_work(w).unwrap();admit(&p);
  for q in [selection::INSERT_SET,selection::INSERT_REF,selection::DELETE_MEMBERS,selection::DELETE_REFS,selection::DELETE_SET,selection::ACTIVATE_SET,selection::UPDATE_ORPHAN_COUNT,sql.as_str()]{assert!(p.before(&req(&p,q,None,OperationKind::Prepare)).is_err(),"{w:?}: {q}");}drop(lease);
 }
 let _l=p.scope_work(Work::Selection{budget:budget()}).unwrap();admit(&p);
 assert!(p.before(&req(&p,&sql,None,OperationKind::Prepare)).is_ok());
 assert!(selection_mutation(&(sql+" RETURNING location")).is_none());
 assert!(p.before(&req(&p,"DELETE FROM selection_members",None,OperationKind::Prepare)).is_err());
 for q in MUTATIONS{assert!(p.before(&req(&p,q,None,OperationKind::Prepare)).is_err());}
}
#[test]fn bounded_alias_delete_and_prepared_before_exhaustion_share_limits(){
 let p=policy();let _l=p.scope_work(Work::Selection{budget:budget()}).unwrap();admit(&p);
 assert_eq!(selection::DELETE_MEMBERS,selection::DELETE_ORPHAN_MEMBERS);
 for _ in 0..2{assert!(p.before(&req(&p,selection::DELETE_MEMBERS,None,OperationKind::Prepare)).is_ok());}
 let too=selection::DELETE_MEMBERS.replace("?1","7").replace("?2","4");assert!(p.before(&req(&p,selection::DELETE_MEMBERS,Some(&too),OperationKind::Statement)).is_err());
 let exact=selection::DELETE_MEMBERS.replace("?1","7").replace("?2","3");assert!(p.before(&req(&p,selection::DELETE_MEMBERS,Some(&exact),OperationKind::Statement)).is_ok());
 assert!(p.before(&req(&p,selection::DELETE_ORPHAN_MEMBERS,Some(&exact),OperationKind::Statement)).is_err());
 assert!(p.before(&req(&p,selection::DELETE_MEMBERS,None,OperationKind::Prepare)).is_err());
 for bad in ["x LIMIT -1)","x LIMIT NULL)","x LIMIT 3.0)","x LIMIT 0x10)","x LIMIT 3;", "x LIMIT 18446744073709551616)"]{assert!(selection_limit(bad).is_err());}
}
#[test]fn materialize_sentinels_and_cross_table_total_are_bounded(){
 let mut q=SelectionQuota::new(budget()).unwrap();assert_eq!(q.new_members,5);
 q.consume(7,4).unwrap();assert!(q.consume(7,2).is_err());q.consume(7,1).unwrap();assert!(q.consume(7,1).is_err());
 let mut q=SelectionQuota::new(budget()).unwrap();q.rows_left=2;q.consume(3,1).unwrap();q.consume(0,1).unwrap();assert!(q.consume(1,1).is_err());assert!(q.consume(4,1).is_err());
 let mut q=SelectionQuota::new(budget()).unwrap();assert!(q.consume(4,17).is_err());q.consume(4,16).unwrap();assert!(q.consume(4,1).is_err());
}
#[test]fn selection_functions_ctes_and_schema_do_not_expand_unrelated_writes(){
 let p=policy();let _l=p.scope_work(Work::Selection{budget:budget()}).unwrap();
 for f in ["cq_match","cq_join","cq_path","cq_blocks_any","cq_key","cq_lower","cq_number","cq_located_match","cq_optional_number","cq_sort_text","cq_rank","cq_selected","row_number"]{
  for c in [Context::Read,Context::SelectionMembers]{assert_eq!(auth(&p,c,A::Function{function_name:f}),Auth::Allow);}
  for c in [Context::Settings,Context::MainSchema,Context::Object,Context::Location,Context::JournalMetadata,Context::ReclaimLocation,Context::SelectionSet,Context::SelectionTransfer,Context::Checkpoint]{assert_eq!(auth(&p,c,A::Function{function_name:f}),Auth::Deny);}
 }
 for f in ["cq_located_match_extra","cq_optional_number_extra","cq_sort_text_extra","cq_rank_extra","row_number_extra","load_extension"]{assert_eq!(auth(&p,Context::SelectionMembers,A::Function{function_name:f}),Auth::Deny);}
 assert_eq!(auth(&p,Context::Read,A::Insert{table_name:"selection_members"}),Auth::Deny);
 assert_eq!(auth(&p,Context::SelectionMembers,A::Insert{table_name:"selection_members"}),Auth::Allow);
 for accessor in ["evil_trigger","action_new"]{assert_eq!(p.authorize_action(AuthContext{action:A::Insert{table_name:"selection_members"},database_name:Some("main"),accessor:Some(accessor)}),Auth::Deny);}
 assert_eq!(p.authorize_action(AuthContext{action:A::Read{table_name:"locations",column_name:"id"},database_name:Some("main"),accessor:Some("paths")}),Auth::Allow);
 assert_eq!(p.authorize_action(AuthContext{action:A::Read{table_name:"locations",column_name:"id"},database_name:Some("main"),accessor:Some("evil_trigger")}),Auth::Deny);
 assert_eq!(auth(&p,Context::SelectionMembers,A::Update{table_name:"locations",column_name:"name"}),Auth::Deny);
}
#[test]fn compound_leases_retain_exact_old_mutations(){
 let p=policy();for (w,allowed) in [
  (Work::FinishGenerationSelection{publish:true,failure_bytes:0,budget:budget()},vec![FINISH_GENERATION,PUBLISH_GENERATION]),
  (Work::FinishObservedSelection{failure_bytes:1,budget:budget()},vec![FINISH_OBSERVED,OBSERVE_GENERATION]),
  (Work::ApplyPublishedJournalSelection{rows:1,encoded_bytes:32,budget:budget()},vec![UPDATE_JOURNAL_METADATA,UPDATE_JOURNAL_PROVENANCE,ADVANCE_JOURNAL_CURSOR,SEAL_JOURNAL_REVISION])]{
  let l=p.scope_work(w).unwrap();admit(&p);for sql in MUTATIONS{assert_eq!(p.before(&req(&p,sql,None,OperationKind::Prepare)).is_ok(),allowed.contains(&sql),"{w:?}: {sql}");}drop(l);
 }
 for w in [Work::FinishObservedSelection{failure_bytes:1,budget:budget()},Work::FinishGenerationSelection{publish:false,failure_bytes:1,budget:budget()},Work::FinishJournalGenerationSelection{rows:0,encoded_bytes:32,publish:false,failure_bytes:1,budget:budget()}]{let l=p.scope_work(w).unwrap();admit(&p);for sql in [selection::INSERT_SET,selection::DELETE_MEMBERS,selection::INSERT_REF]{assert!(p.before(&req(&p,sql,None,OperationKind::Prepare)).is_err());}drop(l);}
 assert!(p.scope_work(Work::FinishJournalGenerationSelection{rows:1,encoded_bytes:32,publish:false,failure_bytes:0,budget:budget()}).is_err());
}
#[test]fn transfer_and_nonce_are_narrow_and_not_member_capabilities(){
 let p=policy();assert!(p.scope_work(Work::TransferSelection{sets:33}).is_err());
 let l=p.scope_work(Work::TransferSelection{sets:1}).unwrap();admit(&p);
 for _ in 0..2{assert!(p.before(&req(&p,selection::UPDATE_OWNER,None,OperationKind::Prepare)).is_ok());}
 assert!(p.before(&req(&p,selection::UPDATE_OWNER,Some(selection::UPDATE_OWNER),OperationKind::Statement)).is_ok());
 assert!(p.before(&req(&p,selection::UPDATE_OWNER,Some(selection::UPDATE_OWNER),OperationKind::Statement)).is_err());
 assert_eq!(auth(&p,Context::SelectionTransfer,A::Update{table_name:"selection_sets",column_name:"owner"}),Auth::Allow);
 assert_eq!(auth(&p,Context::SelectionTransfer,A::Update{table_name:"selection_sets",column_name:"count"}),Auth::Deny);drop(l);
 let l=p.scope_work(Work::Read).unwrap();assert!(p.before(&req(&p,selection::NEW_OWNER,None,OperationKind::Prepare)).is_err());assert_eq!(auth(&p,Context::Read,A::Function{function_name:"randomblob"}),Auth::Deny);drop(l);
 let _l=p.scope_work(Work::Selection{budget:SelectionBudget::none()}).unwrap();admit(&p);assert!(p.before(&req(&p,selection::NEW_OWNER,None,OperationKind::Prepare)).is_ok());let mut r=req(&p,selection::NEW_OWNER,Some(selection::NEW_OWNER),OperationKind::Statement);r.readonly=Some(true);assert!(p.before(&r).is_ok());assert!(p.before(&r).is_err());assert!(p.before(&req(&p,selection::INSERT_SET,None,OperationKind::Prepare)).is_err());
}
#[test]fn narrow_large_selection_counts_old_new_refs_headers_and_overflow(){
 let b=SelectionBudget{max_new_members:1_000_000,max_old_members:1_000_000,max_sets:32,max_aux_bytes:256*1024*1024};
 let q=SelectionQuota::new(b).unwrap();let(new,old,rows)=q.payload().unwrap();assert_eq!(new,(1_000_000+64)*96+512*96+32*1024);assert_eq!(old,1_000_000*96+512*96+32*1024);assert_eq!(rows,2_000_000+64+1024+128);assert!(new+old<256*1024*1024);
 assert!(SelectionQuota::new(SelectionBudget{max_new_members:i64::MAX as u64-1,..b}).is_err());assert!(SelectionQuota::new(SelectionBudget{max_sets:33,..b}).is_err());assert!(SelectionQuota::new(SelectionBudget{max_sets:0,..b}).is_err());
 let p=policy();assert!(p.scope_work(Work::Selection{budget:b}).is_ok());
}

#[test]
fn selection_cte_names_never_grant_empty_column_or_foreign_table_reads(){
 let p=policy();let _lease=p.scope_work(Work::Read).unwrap();
 for context in [Context::Read,Context::SelectionMembers,Context::Object,Context::Settings,Context::JournalMetadata,Context::ReclaimLocation]{
  p.state.lock().unwrap().scope.as_mut().unwrap().context=context;
  for name in ["binding","old_tree","old_complete","old_files","candidates","paths","matched","ranked","chosen","action_new","action_old"]{
   for database_name in [None,Some("main"),Some("temp"),Some("foreign")]{
    for column_name in ["","id"]{assert_eq!(p.authorize_action(AuthContext{action:A::Read{table_name:name,column_name},database_name,accessor:None}),Auth::Deny,"{context:?} {database_name:?} {name} {column_name}");}
   }
  }
  assert_eq!(p.authorize_action(AuthContext{action:A::Read{table_name:"locations",column_name:"id"},database_name:Some("foreign"),accessor:None}),Auth::Deny);
 }
 // The SQL rewrite, not a whitelist addition, repairs CTE count authorization.
}

#[test]fn smart_rank_function_is_exact_and_only_read_or_selection_members(){
 let p=policy();
 assert_eq!(p.authorize_action(AuthContext{action:A::Function{function_name:"cq_rank"},database_name:None,accessor:None}),Auth::Deny);
 let _lease=p.scope_work(Work::Read).unwrap();
 for context in [Context::Read,Context::SelectionMembers]{assert_eq!(auth(&p,context,A::Function{function_name:"cq_rank"}),Auth::Allow);}
 for context in [Context::Settings,Context::MainSchema,Context::TempSchema,Context::Root,Context::Object,Context::RootLocation,Context::Location,Context::Revision,Context::Logical,Context::Generation,
 Context::JournalBinding,Context::JournalMetadata,Context::JournalProvenance,Context::JournalCursor,Context::JournalSeal,Context::JournalDefer,Context::ReclaimLocation,Context::ReclaimObject,Context::ReclaimJournal,Context::ReclaimGeneration,Context::ReclaimRoot,Context::ObservedFinish,Context::ObservedPointer,Context::SelectionOwner,Context::SelectionSet,Context::SelectionActivate,Context::SelectionRef,Context::SelectionDeleteMembers,Context::SelectionDeleteRefs,Context::SelectionDeleteSet,Context::SelectionCount,Context::SelectionTransfer,Context::Checkpoint]{assert_eq!(auth(&p,context,A::Function{function_name:"cq_rank"}),Auth::Deny);}
 for name in ["cq_rank_extra","cq_rank_write","load_extension"]{for context in [Context::Read,Context::SelectionMembers]{assert_eq!(auth(&p,context,A::Function{function_name:name}),Auth::Deny);}}
}
