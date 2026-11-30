use super::*;
fn ns()->Namespace{Namespace{anchor:r"C:\journal-fixture".encode_utf16().collect(),volume:u64::MAX,file_id:[1;16]}}
fn metadata(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:11,created:None,accessed:Some(0),attributes:Some(if dir{16}else{32})}}
fn seed()->JournalSeed{JournalSeed{volume:NativeVolumeBinding{guid:r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\".into(),serial:u64::MAX,filesystem:"NTFS".into()},journal_id:u64::MAX,next_usn:100,source_policy:b"canonical-policy-v1\0exclude=tmp\0own-cache=C:\\cache".to_vec()}}
fn fixture()->Store{let mut s=Store::memory().unwrap();s.register_namespace(1,ns()).unwrap();s}
fn entry(name:&str,id:u8)->SnapshotEntry{SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id:[id;16],metadata:metadata(false),verification:Verification::DirectorySnapshot}}
fn begin(s:&mut Store,epoch:i64)->GenerationToken{s.begin_journal_generation(1,epoch,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild,seed()).unwrap()}
fn advance(from:i64,to:i64)->JournalAdvance{JournalAdvance{journal_id:u64::MAX,from_usn:from,next_usn:to}}
fn staged()->(Store,GenerationToken){let mut s=fixture();let cap=begin(&mut s,1);let cap=s.append_generation(&cap,&[entry("file",2)]).unwrap();(s,cap)}
fn published()->(Store,JournalWriteToken){let(mut s,cap)=staged();let(_,writer)=s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Complete,0).unwrap();(s,writer.unwrap())}
fn refresh(location:&JournalLocation)->MetadataRefresh{
 let e=&location.entry;
 MetadataRefresh{location:e.location,parent:e.parent.unwrap(),file_id:e.file_id,parent_file_id:location.parent_file_id.unwrap(),name:e.name.clone(),metadata:Metadata{size:u64::MAX,modified:u64::MAX-1,created:Some(u64::MAX),accessed:None,attributes:None,..e.metadata.clone()},verification:Verification::HandleVerified}
}
fn staged_refresh(s:&mut Store,cap:&GenerationToken)->MetadataRefresh{refresh(&s.journal_generation_locations(cap,[2;16]).unwrap()[0])}
fn published_refresh(s:&mut Store,cap:&JournalWriteToken)->MetadataRefresh{refresh(&s.published_journal_locations(cap,[2;16]).unwrap()[0])}
fn unchanged(s:&mut Store,cap:&JournalWriteToken,entry:&Entry){
 assert_eq!(s.published_journal_token(1).unwrap().as_ref(),Some(cap.expected()));
 assert_eq!(s.published_get(&cap.expected().published,entry.location).unwrap(),*entry);
}

#[test]
fn journal_finish_atomically_publishes_metadata_provenance_cursor_and_seal(){
 let(mut s,cap)=staged();let r=staged_refresh(&mut s,&cap);let initial=cap.token().clone();
 assert_eq!(cap.journal_seed(),Some(&seed()));
 let(state,writer)=s.finish_journal_generation(&cap,&advance(100,140),&[r.clone()],Terminal::Complete,0).unwrap();let writer=writer.unwrap();
 assert_eq!(state.state,State::Complete);assert_eq!(state.publication_revision,1);
 let p=&writer.expected().published;assert_eq!(p.token.next_usn,140);assert_eq!(p.token.revision,initial.revision+1);
 assert_eq!(writer.expected().scan_start_usn,100);assert_eq!(writer.expected().source_policy,seed().source_policy);
 let e=s.published_get(p,r.location).unwrap();assert_eq!(e.metadata,r.metadata);assert_eq!(e.verification,Verification::HandleVerified);
 let sealed:i64=s.db.query_row("SELECT sealed_revision FROM generations WHERE root=?",[p.generation],|r|r.get(0)).unwrap();assert_eq!(sealed,p.token.revision);
 assert_eq!(s.published_journal_token(1).unwrap(),Some(writer.expected().clone()));s.check().unwrap();
}
#[test]
fn journal_incremental_invalidates_old_reader_and_writer_without_publication_switch(){
 let(mut s,writer)=published();let old=writer.clone();let r=published_refresh(&mut s,&writer);
 let next=s.apply_published_journal(&writer,&advance(100,160),&[r.clone()]).unwrap();
 assert_eq!(next.expected().published.publication_revision,old.expected().published.publication_revision);
 assert_eq!(next.expected().published.generation,old.expected().published.generation);
 assert_eq!(next.expected().published.token.revision,old.expected().published.token.revision+1);
 assert!(s.published_get(&old.expected().published,r.location).is_err());
 assert!(s.published_page(&old.expected().published,Scope::All,0,2,3,true,|_,_|true).is_err());
 assert!(s.apply_published_journal(&old,&advance(100,160),&[r.clone()]).is_err());
 assert!(s.resume_journal_writer(old.expected()).is_err());
 assert_eq!(s.published_get(&next.expected().published,r.location).unwrap().metadata,r.metadata);s.check().unwrap();
}
#[test]
fn journal_empty_interval_advances_but_true_noop_does_not_invent_revision(){
 let(mut s,writer)=published();let before=s.changed_rows_since_open();
 let same=s.apply_published_journal(&writer,&advance(100,100),&[]).unwrap();
 assert_eq!(same.expected(),writer.expected());assert_eq!(s.changed_rows_since_open(),before);
 let r=published_refresh(&mut s,&writer);assert!(s.apply_published_journal(&writer,&advance(100,100),&[r]).is_err());
 let next=s.apply_published_journal(&writer,&advance(100,200),&[]).unwrap();
 assert_eq!(next.expected().published.token.next_usn,200);assert_eq!(next.expected().published.token.revision,writer.expected().published.token.revision+1);
 assert!(s.apply_published_journal(&writer,&advance(100,200),&[]).is_err());
 assert!(s.apply_published_journal(&next,&advance(200,199),&[]).is_err());
}
#[test]
fn journal_tokens_bind_every_diagnostic_identity_field(){
 let(mut s,writer)=published();let expected=writer.expected().clone();
 for field in 0..15 {
  let mut wrong=expected.clone();match field {
   0=>wrong.published.token.store_identity[15]^=1,1=>wrong.published.logical_id+=1,2=>wrong.published.generation+=1,
   3=>wrong.published.publication_revision+=1,4=>wrong.published.token.root+=1,5=>wrong.published.token.epoch+=1,
   6=>wrong.published.token.revision+=1,7=>wrong.published.token.journal-=1,8=>wrong.published.token.next_usn+=1,
   9=>wrong.namespace.anchor.push(97),10=>wrong.namespace.file_id[15]^=1,11=>wrong.namespace.volume-=1,
   12=>wrong.volume.guid=wrong.volume.guid.replace("01234567","11234567"),13=>wrong.volume.serial-=1,
   14=>wrong.source_policy.push(0),_=>unreachable!(),
  }
  assert!(s.resume_journal_writer(&wrong).is_err(),"field {field}");
 }
 let mut wrong=expected.clone();wrong.volume.filesystem="ReFS".into();assert!(s.resume_journal_writer(&wrong).is_err());
 wrong=expected.clone();wrong.scan_start_usn+=1;assert!(s.resume_journal_writer(&wrong).is_err());
 let good=s.resume_journal_writer(&expected).unwrap();assert_eq!(good.expected(),&expected);
}
#[test]
fn journal_foreign_and_expired_session_caps_cannot_resume_building_or_write(){
 let(mut s,cap)=staged();let mut other=fixture();
 assert!(other.journal_generation_locations(&cap,[2;16]).is_err());
 s.session=Arc::new(());
 assert!(s.append_generation(&cap,&[]).is_err());
 assert!(s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Complete,0).is_err());
 assert!(s.journal_generation_locations(&cap,[2;16]).is_err());
 let(mut s,writer)=published();let diagnostic=writer.expected().clone();
 assert!(other.apply_published_journal(&writer,&advance(100,110),&[]).is_err());
 assert!(other.resume_journal_writer(&diagnostic).is_err());
 s.session=Arc::new(());assert!(s.apply_published_journal(&writer,&advance(100,110),&[]).is_err());
 let fresh=s.resume_journal_writer(&diagnostic).unwrap();assert_eq!(fresh.expected(),&diagnostic);
}
#[test]
fn journal_seed_rejects_wrong_volume_filesystem_guid_cursor_and_policy_atomically(){
 for case in 0..8 {
  let mut s=fixture();let mut value=seed();match case {
   0=>value.volume.serial-=1,1=>value.volume.filesystem="ReFS".into(),2=>value.volume.guid="C:".into(),
   3=>value.volume.guid="x".repeat(1025),4=>value.next_usn=-1,5=>value.journal_id=0,
   6=>value.source_policy.clear(),7=>value.source_policy=vec![0;MAX_SOURCE_POLICY_BYTES+1],_=>unreachable!(),
  }
  assert!(s.begin_journal_generation(1,1,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild,value).is_err(),"case {case}");
  assert_eq!(s.durable_state(1).unwrap().state,State::Unknown);
  let count:i64=s.db.query_row("SELECT count(*) FROM roots",[],|r|r.get(0)).unwrap();assert_eq!(count,0);
 }
 let mut s=fixture();let mut value=seed();value.source_policy=vec![255;MAX_SOURCE_POLICY_BYTES];
 let cap=s.begin_journal_generation(1,1,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild,value.clone()).unwrap();
 assert_eq!(cap.journal_seed(),Some(&value));
}
#[test]
fn journal_binding_changes_are_detected_before_staging_or_published_writes(){
 let(mut s,cap)=staged();let root=cap.token.root;
 s.db.execute("UPDATE generation_journal SET source_policy=X'01' WHERE root=?",[root]).unwrap();
 assert!(s.append_generation(&cap,&[]).is_err());
 assert!(s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Complete,0).is_err());
 let(mut s,cap)=staged();let root=cap.token.root;
 s.db.execute("UPDATE logical_roots SET anchor=? WHERE id=1",params![pack(&[65])]).unwrap();
 s.db.execute("UPDATE roots SET anchor=? WHERE id=?",params![pack(&[65]),root]).unwrap();
 assert!(s.append_generation(&cap,&[]).is_err());
 assert!(s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Complete,0).is_err());
 let(mut s,writer)=published();let root=writer.expected().published.generation;
 s.db.execute("UPDATE roots SET anchor=? WHERE id=?",params![pack(&[65]),root]).unwrap();
 assert!(s.apply_published_journal(&writer,&advance(100,110),&[]).is_err());
 assert!(s.published_journal_token(1).is_err());
}
#[test]
fn journal_refresh_rejects_all_identity_kind_and_provenance_changes(){
 let(mut s,writer)=published();let r=published_refresh(&mut s,&writer);let old=s.published_get(&writer.expected().published,r.location).unwrap();
 for case in 0..12 {
  let mut bad=r.clone();match case {
   0=>bad.location+=1,1=>bad.parent-=1,2=>bad.file_id[15]^=1,3=>bad.parent_file_id[15]^=1,
   4=>bad.name.push(98),5=>bad.metadata.is_dir=true,6=>bad.metadata.is_link=true,
   7=>bad.metadata.attributes=Some(0x400),8=>bad.verification=Verification::DirectorySnapshot,
   9=>bad.verification=Verification::Failed("unverified".into()),10=>bad.name=vec![0],11=>bad.metadata.attributes=Some(16),_=>unreachable!(),
  }
  assert!(s.apply_published_journal(&writer,&advance(100,110),&[bad]).is_err(),"case {case}");unchanged(&mut s,&writer,&old);
 }
 assert!(s.apply_published_journal(&writer,&advance(100,110),&[r.clone(),r]).is_err());unchanged(&mut s,&writer,&old);
}
#[test]
fn journal_lookup_is_bounded_and_alias_objects_never_refresh(){
 let mut s=fixture();let cap=begin(&mut s,1);
 let cap=s.append_generation(&cap,&[entry("a",2),entry("b",2),entry("c",2)]).unwrap();
 let locations=s.journal_generation_locations(&cap,[2;16]).unwrap();assert_eq!(locations.len(),2);
 let r=refresh(&locations[0]);assert!(s.finish_journal_generation(&cap,&advance(100,110),&[r],Terminal::Complete,0).is_err());
 let(_,writer)=s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Complete,0).unwrap();let writer=writer.unwrap();
 let locations=s.published_journal_locations(&writer,[2;16]).unwrap();assert_eq!(locations.len(),2);
 assert!(s.apply_published_journal(&writer,&advance(100,110),&[refresh(&locations[0])]).is_err());
 assert!(s.published_journal_locations(&writer,[9;16]).unwrap().is_empty());
}
#[test]
fn journal_stored_root_directory_link_and_reparse_are_never_ordinary_refreshes(){
 for kind in 0..4 {
  let mut s=fixture();let cap=begin(&mut s,1);let mut item=entry("special",2);
  match kind{0=>item.metadata.is_dir=true,1=>item.metadata.is_link=true,2=>item.metadata.attributes=Some(0x400),3=>item.metadata.attributes=Some(16),_=>unreachable!()}
  let cap=s.append_generation(&cap,&[item]).unwrap();let location=s.journal_generation_locations(&cap,[2;16]).unwrap().remove(0);
  let mut r=refresh(&location);r.metadata=metadata(false);
  assert!(s.finish_journal_generation(&cap,&advance(100,110),&[r],Terminal::Complete,0).is_err());
 }
 let(mut s,cap)=staged();let root=s.journal_generation_locations(&cap,[1;16]).unwrap().remove(0);
 assert!(root.entry.parent.is_none());assert!(root.parent_file_id.is_none());
 let mut r=staged_refresh(&mut s,&cap);r.location=root.entry.location;r.file_id=[1;16];
 assert!(s.finish_journal_generation(&cap,&advance(100,110),&[r],Terminal::Complete,0).is_err());
}
#[test]
fn journal_failed_batch_before_first_publish_preserves_previous_generation(){
 let(mut s,old)=published();let cap=begin(&mut s,2);let cap=s.append_generation(&cap,&[entry("new",3),entry("second",4)]).unwrap();
 let first=s.journal_generation_locations(&cap,[3;16]).unwrap().remove(0);let second=s.journal_generation_locations(&cap,[4;16]).unwrap().remove(0);
 let good=refresh(&first);let mut bad=refresh(&second);bad.parent_file_id=[9;16];
 assert!(s.finish_journal_generation(&cap,&advance(100,140),&[good,bad],Terminal::Complete,0).is_err());
 assert_eq!(s.durable_state(1).unwrap().published,Some(old.expected().published.clone()));
 assert_eq!(s.token(cap.token.root).unwrap(),cap.token);assert_eq!(s.journal_generation_locations(&cap,[3;16]).unwrap()[0],first);
 let(state,writer)=s.finish_journal_generation(&cap,&advance(100,100),&[],Terminal::Failed("scan failure".into()),1).unwrap();
 assert!(writer.is_none());assert_eq!(state.state,State::Failed);assert_eq!(state.published,Some(old.expected().published.clone()));
}
#[test]
fn journal_sql_failure_after_metadata_and_cursor_rolls_everything_back(){
 let(mut s,writer)=published();let r=published_refresh(&mut s,&writer);let old=s.published_get(&writer.expected().published,r.location).unwrap();
 s.db.execute_batch("CREATE TRIGGER refuse_journal_seal BEFORE UPDATE OF sealed_revision ON generations BEGIN SELECT RAISE(ABORT,'injected seal failure'); END;").unwrap();
 let error=s.apply_published_journal(&writer,&advance(100,140),&[r]).unwrap_err();
 #[cfg(feature="guarded")] {assert!(!error.must_close());assert!(!s.must_close());}
 #[cfg(not(feature="guarded"))] let _=error;
 unchanged(&mut s,&writer,&old);s.check().unwrap();
 let(mut s,cap)=staged();let r=staged_refresh(&mut s,&cap);let old=s.journal_generation_locations(&cap,[2;16]).unwrap().remove(0);
 s.db.execute_batch("CREATE TRIGGER refuse_first_publication BEFORE UPDATE OF published_root ON logical_roots BEGIN SELECT RAISE(ABORT,'injected publish failure'); END;").unwrap();
 let error=s.finish_journal_generation(&cap,&advance(100,140),&[r],Terminal::Complete,0).unwrap_err();
 #[cfg(feature="guarded")] assert!(!error.must_close());
 #[cfg(not(feature="guarded"))] let _=error;
 assert_eq!(s.token(cap.token.root).unwrap(),cap.token);assert_eq!(s.durable_state(1).unwrap().state,State::Building);
 assert_eq!(s.journal_generation_locations(&cap,[2;16]).unwrap()[0],old);s.check().unwrap();
}
#[test]
fn journal_nonjournal_and_generic_apis_cannot_circumvent_atomic_path(){
 let(mut s,cap)=staged();let t=cap.token().clone();
 assert!(s.finish_generation(&cap,Terminal::Complete,0).is_err());
 assert!(s.apply(&t,200,&[]).is_err());assert!(s.append_snapshot(&t,&[]).is_err());assert!(s.remove_snapshot_paths(&t,&[]).is_err());
 let mut other=fixture();let plain=other.begin_generation(1,1,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();
 assert_eq!(plain.token().journal,0);assert_eq!(plain.token().next_usn,0);assert!(plain.journal_seed().is_none());
 assert!(other.journal_generation_locations(&plain,[1;16]).is_err());
 assert!(other.finish_journal_generation(&plain,&JournalAdvance{journal_id:0,from_usn:0,next_usn:0},&[],Terminal::Empty,0).is_err());
 let state=other.finish_generation(&plain,Terminal::Empty,0).unwrap();assert!(state.published.is_some());assert!(other.published_journal_token(1).unwrap().is_none());
}
#[test]
fn journal_defer_preserves_snapshot_and_distinguishes_partial_from_failed(){
 for failed in [false,true] {
  let(mut s,writer)=published();let old=writer.expected().clone();
  let terminal=if failed{Terminal::Failed("first reason".into())}else{Terminal::Partial("topology requires rebuild".into())};
  let state=s.defer_published_journal(&writer,terminal,1).unwrap();
  assert_eq!(state.published,Some(old.published.clone()));assert_eq!(s.published_journal_token(1).unwrap(),Some(old.clone()));
  assert!(s.resume_journal_writer(&old).is_err());assert!(s.apply_published_journal(&writer,&advance(100,120),&[]).is_err());
  assert!(s.defer_published_journal(&writer,Terminal::Failed("overwrite".into()),1).is_err());assert_eq!(s.durable_state(1).unwrap(),state);
  assert!(s.published_get(&old.published,1).is_ok());
  let next=s.begin_journal_generation(1,2,metadata(true),Verification::HandleVerified,Start::Automatic,seed());
  assert_eq!(next.is_err(),failed);
  if failed{assert!(s.begin_journal_generation(1,2,metadata(true),Verification::HandleVerified,Start::ExplicitRebuild,seed()).is_ok());}
 }
}
#[test]
fn journal_old_writer_cannot_mutate_or_defer_during_replacement_building(){
 let(mut s,old)=published();let _new=begin(&mut s,2);
 assert!(s.apply_published_journal(&old,&advance(100,120),&[]).is_err());
 assert!(s.resume_journal_writer(old.expected()).is_err());
 assert!(s.defer_published_journal(&old,Terminal::Partial("old".into()),1).is_err());
 assert_eq!(s.durable_state(1).unwrap().state,State::Building);
 assert!(s.published_get(&old.expected().published,1).is_ok());
}
#[test]
fn journal_limits_unsigned_metadata_options_and_raw_utf16_remain_exact(){
 let(mut s,writer)=published();let mut rows=vec![published_refresh(&mut s,&writer);129];
 assert!(s.apply_published_journal(&writer,&advance(100,120),&rows).is_err());
 rows.truncate(17);for (n,r) in rows.iter_mut().enumerate(){r.file_id=[n as u8;16];r.location=n as i64+1;r.name=vec![97;32767];}
 assert!(s.apply_published_journal(&writer,&advance(100,120),&rows).is_err());
 let mut s=fixture();let cap=begin(&mut s,1);let mut item=entry("raw",2);item.components[0]=vec![0xd800,97,0xdc00];
 let cap=s.append_generation(&cap,&[item]).unwrap();let r=staged_refresh(&mut s,&cap);
 let(_,writer)=s.finish_journal_generation(&cap,&advance(100,120),&[r.clone()],Terminal::Complete,0).unwrap();let writer=writer.unwrap();
 let e=s.published_get(&writer.expected().published,r.location).unwrap();assert_eq!(e.name,vec![0xd800,97,0xdc00]);assert_eq!(e.metadata,r.metadata);
 let mut reserved=r;reserved.metadata.attributes=Some(u32::MAX&!1040);
 let writer=s.apply_published_journal(&writer,&advance(120,i64::MAX),&[reserved.clone()]).unwrap();
 assert_eq!(s.published_get(&writer.expected().published,reserved.location).unwrap().metadata,reserved.metadata);
 let same=s.apply_published_journal(&writer,&advance(i64::MAX,i64::MAX),&[]).unwrap();assert_eq!(same.expected(),writer.expected());
}
#[test]
fn journal_revision_exhaustion_rejects_advance_but_allows_exact_noop(){
 let(mut s,writer)=published();let root=writer.expected().published.generation;
 s.db.execute("UPDATE roots SET revision=? WHERE id=?",params![i64::MAX,root]).unwrap();
 s.db.execute("UPDATE generations SET sealed_revision=? WHERE root=?",params![i64::MAX,root]).unwrap();
 let expected=s.published_journal_token(1).unwrap().unwrap();let writer=s.resume_journal_writer(&expected).unwrap();
 assert!(s.apply_published_journal(&writer,&advance(100,101),&[]).is_err());
 assert_eq!(s.apply_published_journal(&writer,&advance(100,100),&[]).unwrap().expected(),&expected);
}
#[test]
fn journal_format_six_and_durable_four_are_required_without_migration(){
 let s=Store::memory().unwrap();validate_header(&s.db).unwrap();
 assert_eq!(s.db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),6);
 assert_eq!(s.db.query_row("SELECT version FROM durable_format",[],|r|r.get::<_,i64>(0)).unwrap(),4);
 s.db.execute_batch("PRAGMA user_version=3").unwrap();assert!(validate_header(&s.db).is_err());
 s.db.execute_batch("PRAGMA user_version=6; PRAGMA ignore_check_constraints=ON; UPDATE durable_format SET version=1").unwrap();assert!(validate_header(&s.db).is_err());
}
#[cfg(not(feature="guarded"))]
#[test]
fn journal_raw_reopen_requires_new_writer_and_never_resumes_old_building(){
 let path=std::env::temp_dir().join(format!("compact-r8-journal-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
 std::fs::create_dir(&path).unwrap();let db=path.join("journal.sqlite");
 let mut s=Store::create(&db).unwrap();s.register_namespace(1,ns()).unwrap();
 let cap=begin(&mut s,1);let cap=s.append_generation(&cap,&[entry("file",2)]).unwrap();
 let(_,old_writer)=s.finish_journal_generation(&cap,&advance(100,120),&[],Terminal::Complete,0).unwrap();let old_writer=old_writer.unwrap();let diagnostic=old_writer.expected().clone();
 s.checkpoint().unwrap();s.close().unwrap();
 let mut s=Store::open(&db).unwrap();assert_eq!(s.published_journal_token(1).unwrap(),Some(diagnostic.clone()));
 assert!(s.apply_published_journal(&old_writer,&advance(120,140),&[]).is_err());
 let writer=s.resume_journal_writer(&diagnostic).unwrap();let writer=s.apply_published_journal(&writer,&advance(120,140),&[]).unwrap();
 let building=begin(&mut s,2);s.checkpoint().unwrap();s.close().unwrap();
 let mut s=Store::open(&db).unwrap();assert_eq!(s.durable_state(1).unwrap().state,State::Building);
 assert!(s.append_generation(&building,&[]).is_err());
 assert!(s.finish_journal_generation(&building,&advance(100,100),&[],Terminal::Empty,0).is_err());
 assert!(s.resume_journal_writer(writer.expected()).is_err());
 assert!(s.published_get(&writer.expected().published,1).is_ok());s.close().unwrap();
 eprintln!("RAW_JOURNAL_FIXTURE_RETAINED {}",path.display());
}
#[cfg(feature="fault-injection")]
#[test]
fn journal_fault_hooks_bracket_publication_and_incremental_commit(){
 use std::{cell::RefCell,rc::Rc};
 let(mut s,cap)=staged();let seen=Rc::new(RefCell::new(Vec::new()));let captured=seen.clone();
 let hook=fault_injection::install(move|p|captured.borrow_mut().push(p)).unwrap();
 let(_,writer)=s.finish_journal_generation(&cap,&advance(100,120),&[],Terminal::Complete,0).unwrap();
 let writer=writer.unwrap();s.apply_published_journal(&writer,&advance(120,150),&[]).unwrap();drop(hook);
 use fault_injection::Point::*;
 assert_eq!(*seen.borrow(),[JournalAfterCursor,JournalBeforeCommit,PublishBeforeCommit,JournalAfterCommit,PublishAfterCommit,JournalAfterCursor,JournalBeforeCommit,JournalAfterCommit]);
}
