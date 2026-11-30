use super::*;
fn metadata(dir:bool)->Metadata {Metadata{is_dir:dir,is_link:false,size:u64::MAX,modified:9,created:Some(0),accessed:None,attributes:Some(if dir{16}else{32})}}
fn fixture()->(Store,Token){
    let mut store=Store::memory().unwrap();
    let token=store.create_root(Root{id:1,root_location:i64::MAX,anchor:"C:\\owned".encode_utf16().collect(),volume:7,file_id:[1;16],epoch:1,journal:0,next_usn:0,metadata:metadata(true),verification:Verification::HandleVerified}).unwrap();
    (store,token)
}
fn entry(name:Vec<u16>,id:u64)->SnapshotEntry {
    let mut file_id=[0;16];file_id[..8].copy_from_slice(&id.to_le_bytes());
    SnapshotEntry{components:vec![name],display_name:format!("file{id}"),file_id,metadata:metadata(false),verification:Verification::DirectorySnapshot}
}
#[test]
fn guarded_raw_openers_and_memory_admission_cannot_bypass_owner(){
    assert!(GUARDED);
    let path=Path::new("guarded-opener-must-never-create.sqlite");
    assert!(matches!(Store::create(path),Err(Error::Invalid(_))));
    assert!(matches!(Store::open(path),Err(Error::Invalid(_))));
    assert!(matches!(Store::create_admitted(Connection::open_in_memory().unwrap()),Err(Error::Invalid(_))));
    assert!(matches!(Store::open_admitted(Connection::open_in_memory().unwrap()),Err(Error::Invalid(_))));
}
#[test]
fn guarded_projection_paging_and_predicate_calls_preserve_full_sequence(){
    let(mut store,token)=fixture();
    let mut batch:Vec<_>=(0..300).map(|i|entry(format!("file{i:03}").encode_utf16().collect(),i+100)).collect();
    batch[7].components[0]=vec![0xd800,0x61,0xdc00];
    let next=store.append_snapshot(&token,&batch).unwrap();
    let expected:Vec<_>=(1..=300).filter(|id|id%3==0).collect();
    let mut after=0;let mut observed=Vec::new();let mut calls=0;
    loop {
        let page=store.page(&next,Scope::All,after,7,19,true,|display,_|{calls+=1;display[4..].parse::<u64>().unwrap()%3==0}).unwrap();
        assert_eq!(page.token,next);
        observed.extend(page.entries.into_iter().map(|e|e.location));
        if page.done {break;}
        assert!(page.after_id>after);after=page.after_id;
    }
    assert_eq!(observed,expected);assert_eq!(calls,300);
    let native=store.get(&next,8).unwrap();assert_eq!(native.name,vec![0xd800,0x61,0xdc00]);assert_eq!(native.metadata.size,u64::MAX);
    assert!(store.get(&token,1).is_err());assert!(!store.must_close());store.check().unwrap();
}
#[test]
fn guarded_payload_page_boundary_neither_loses_nor_repeats_rows(){
    let(mut store,token)=fixture();
    let mut batch:Vec<_>=(0..100).map(|i|entry(format!("a{i}").encode_utf16().collect(),i+100)).collect();
    for item in &mut batch {item.display_name="x".repeat(60000);}
    let token=store.append_snapshot(&token,&batch).unwrap();
    let mut after=0;let mut ids=Vec::new();let mut pages=0;
    loop {
        let page=store.page(&token,Scope::All,after,256,8192,true,|_,_|true).unwrap();
        pages+=1;ids.extend(page.entries.into_iter().map(|e|e.location));
        if page.done{break;}assert!(page.after_id>after);after=page.after_id;
    }
    assert_eq!(pages,2);assert_eq!(ids,(1..=100).collect::<Vec<_>>());
}
#[test]
fn guarded_domain_failure_rolls_back_whole_batch_with_original_error(){
    let(mut store,token)=fixture();let a=entry(vec![97],100);let mut b=entry(vec![98],100);b.metadata.size-=1;
    let error=store.append_snapshot(&token,&[a,b]).unwrap_err();
    assert!(!error.must_close());
    let Error::Transaction(f)=error else{panic!("missing structured transaction result")};
    assert_eq!(f.phase,TransactionPhase::Body);assert_eq!(f.end,TransactionEnd::RolledBack);
    assert!(matches!(*f.primary,Error::Invalid("conflicting hardlink metadata/provenance")));
    assert!(f.rollback.is_none()&&f.native.is_none());
    assert_eq!(store.token(1).unwrap(),token);assert_eq!(store.counts(1).unwrap(),(1,1));
    let next=store.append_snapshot(&token,&[entry(vec![99],101)]).unwrap();assert_eq!(next.revision,1);
}
#[test]
fn guarded_native_constraint_preserves_extended_code_and_explicit_rollback(){
    let(mut store,token)=fixture();
    let result:Result<()>=run(&mut store.db,true,|db|{
        db.execute("UPDATE roots SET revision=9 WHERE id=1",[])?;
        db.execute("UPDATE roots SET revision=-1 WHERE id=1",[])?;
        Ok(())
    });
    let error=result.unwrap_err();assert!(!error.must_close());
    let Error::Transaction(f)=error else{panic!("missing structured result")};
    assert_eq!(f.end,TransactionEnd::RolledBack);
    assert!(matches!(*f.primary,Error::Sql(rusqlite::Error::SqliteFailure(code,_)) if code.extended_code==rusqlite::ffi::SQLITE_CONSTRAINT_CHECK));
    let native=f.native.unwrap();assert_eq!(native.phase,fm_guarded_sql::Phase::Dml);assert_eq!(native.extended_code,Some(rusqlite::ffi::SQLITE_CONSTRAINT_CHECK));
    assert_eq!(store.token(1).unwrap(),token);assert!(!store.must_close());store.check().unwrap();
}

#[test]
fn guarded_admission_refusal_is_not_started_and_has_no_mutation(){
    struct DenyBegin;
    impl fm_guarded_sql::Admission for DenyBegin {
        fn before(&self,r:&fm_guarded_sql::WriteRequest<'_>)->std::result::Result<(),String>{
            if r.kind==fm_guarded_sql::OperationKind::Begin {Err("test admission refusal".into())}else{Ok(())}
        }
    }
    let mut db=Connection::open_in_memory_with_admission(std::sync::Arc::new(DenyBegin)).unwrap();
    let mut invoked=false;
    let result:Result<()>=run(&mut db,true,|_|{invoked=true;Ok(())});
    assert!(!invoked);
    let error=result.unwrap_err();assert!(!error.must_close());
    let Error::Transaction(f)=error else{panic!("missing admission evidence")};
    assert_eq!(f.phase,TransactionPhase::Begin);assert_eq!(f.end,TransactionEnd::NotStarted);
    let native=f.native.unwrap();assert_eq!(native.phase,fm_guarded_sql::Phase::Admission);
    assert_eq!(native.end,fm_guarded_sql::End::NotStarted);
    assert!(!db.must_close());assert_eq!(db.query_row("SELECT 1",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn guarded_store_identity_is_stable_and_separate_before_root_creation(){
    let first=Store::memory().unwrap();let second=Store::memory().unwrap();
    let identity=first.identity().unwrap();
    assert_eq!(identity,first.identity().unwrap());
    assert_ne!(identity,second.identity().unwrap());
}
