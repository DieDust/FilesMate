use super::*;
use crate::capacity_runtime::compact::Limits as DiskLimits;
use crate::compact_usn_reader::Observation;
use fm_platform_windows::ntfs::{Batch, Journal, Record, Volume};
use fm_query::{conditions::SearchQuery, ordering::SearchSort};
use std::{collections::BTreeMap, ffi::OsStr, sync::Mutex};

struct FakeState { observed: Observation, pages: BTreeMap<i64, Batch>, starts: Vec<i64>, observations: usize }
#[derive(Clone)]
struct Fake(Arc<Mutex<FakeState>>);
impl Fake {
    fn new(root: &Entry) -> Self {
        Self(Arc::new(Mutex::new(FakeState {
            observed: Observation { volume: Volume { mount: root.file.path.clone(),
                guid: "\\\\?\\Volume{11111111-2222-3333-4444-555555555555}\\".into(), serial: root.file.id.volume, filesystem: "NTFS".into() },
                journal: Journal { id: 90, first: 0, next: 10, lowest_valid: 0 } }, pages: BTreeMap::new(), starts: vec![], observations: 0,
        })))
    }
    fn page(&self, start: i64, next: i64, records: Vec<Record>) {
        let mut s = self.0.lock().unwrap(); s.observed.journal.next = next;
        s.pages.insert(start, Batch { next: next as u64, records });
    }
    fn endpoint(&self) -> i64 { self.0.lock().unwrap().observed.journal.next }
}
impl JournalReader for Fake {
    fn observe(&mut self) -> Result<Observation, String> { let mut s=self.0.lock().unwrap();s.observations+=1;Ok(s.observed.clone()) }
    fn changes(&mut self, start: i64, journal: u64) -> Result<Batch, String> {
        let mut s=self.0.lock().unwrap();assert_eq!(journal,s.observed.journal.id);s.starts.push(start);
        let page=s.pages.remove(&start).ok_or_else(||format!("Missing injected page at {start}"))?;
        s.observed.journal.next=s.observed.journal.next.max(page.next as i64);Ok(page)
    }
}
struct Fixture { root: Entry, scope: ReadScope, legacy: Store, base: PathBuf, fake: Fake }
impl Fixture {
    fn new(label: &str) -> Self {
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned test root required")).join(label);
        assert!(!base.exists());std::fs::create_dir_all(base.join("source")).unwrap();std::fs::create_dir(base.join("legacy-cache")).unwrap();
        let scope=ReadScope::private(vec![base.join("source")]).unwrap();let root=scope.inspect(&base.join("source")).unwrap();
        let legacy=Store::open_with_scope(&base.join("legacy-cache"),scope.clone()).unwrap();let fake=Fake::new(&root);
        Self{root,scope,legacy,base,fake}
    }
    fn publisher(&self) -> Publisher<Fake> {
        let store=OwnedStore::create(&self.base,OsStr::new("compact"),DiskLimits{capacity:crate::capacity_runtime::compact::Capacity::Explicit(512*1024*1024),max_batch_bytes:1024*1024}).unwrap();
        Publisher::construct(store,1,self.scope.clone(),self.root.clone(),self.legacy.exclusions.clone(),Budgets::default(),self.fake.clone()).unwrap()
    }
    fn create(&self,name:&str,contents:&[u8])->Entry {
        std::fs::write(self.root.file.path.join(name),contents).unwrap();self.scope.inspect(&self.root.file.path.join(name)).unwrap()
    }
    fn record(&self,file:&Entry,usn:i64,reason:u32)->Record {
        Record{file:file.file.id.object,parent:self.root.file.id.object,usn,timestamp:1,reason,attributes:32,name:file.file.path.file_name().unwrap().into()}
    }
    fn batch(&self,epoch:i64,entries:Vec<Entry>)->Scan{Scan::Batch{root:self.root.file.path.clone(),epoch,entries}}
    fn end(&self,epoch:i64)->Scan{Scan::End{root:self.root.file.path.clone(),epoch,state:LoadState::Complete,issues:0}}
    fn request(&self)->QueryRequest {
        QueryRequest{smart:None,calendar:None,query:SearchQuery::default(),scope:Scope::Subtree,directory:self.root.file.path.clone(),filter:String::new(),sort:SearchSort::default(),
            grouping:EntryGrouping::FoldersFirst,show_hidden:true,hidden:vec![],include_executables:true,offset:0,limit:200}
    }
    fn rows(&self,p:&mut Publisher<Fake>)->Vec<Entry>{let t=p.token().unwrap();p.query(&t,&self.request(),Limits::default()).unwrap().entries}
    fn baseline(&self,p:&mut Publisher<Fake>,epoch:i64,entries:Vec<Entry>)->PublishedToken {
        p.begin(epoch,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(p.accept(self.batch(epoch,entries)),Outcome::Staged);
        assert_eq!(p.accept(self.end(epoch)),Outcome::Published);p.token().unwrap()
    }
    fn assert_pointer(&self,p:&mut Publisher<Fake>,token:&PublishedToken) {
        let durable=p.store.durable_state(1).unwrap();assert_eq!(durable.published.as_ref(),Some(token));
        let native=p.store.token(token.token.root).unwrap();assert_eq!(native,token.token);p.store.check().unwrap();
    }
}
#[test]
fn usn_normal_scan_captures_c0_before_children_and_refreshes_before_first_publish() {
    let f=Fixture::new("r8-normal-handoff");let file=f.create("a.txt",b"old");let mut p=f.publisher();
    p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();assert_eq!(f.fake.0.lock().unwrap().observations,1);
    assert_eq!(p.stage.as_ref().unwrap().seed.next_usn,10);
    let(tx,rx)=mpsc::sync_channel(4);let root=f.root.file.clone();let cache=p.cache.clone();let cancel=p.cancel().unwrap();let scope=p.scan_scope();let exclusions=f.legacy.exclusions.clone();
    let worker=thread::spawn(move||scan(root,1,None,tx,cache,cancel,exclusions,scope));let mut changed=false;
    loop {
        let event=rx.recv_timeout(Duration::from_secs(30)).unwrap();let end=matches!(&event,Scan::End{..});
        if let Scan::Batch{entries,..}=&event {
            assert_eq!(entries.len(),1);assert_eq!(entries[0].size,3);assert!(p.token().is_none());
            std::fs::write(&file.file.path,b"actual metadata from fresh handle").unwrap();
            f.fake.page(10,20,vec![f.record(&file,15,1|0x80000000)]);changed=true;
        }
        let outcome=p.accept(event);if end{assert_eq!(outcome,Outcome::Published);break;}assert_ne!(outcome,Outcome::Failed);
    }
    worker.join().unwrap();assert!(changed);let token=p.token().unwrap();assert_eq!(token.token.next_usn,20);
    let rows=f.rows(&mut p);assert_eq!(rows.len(),1);assert_eq!(rows[0],f.scope.inspect(&file.file.path).unwrap());
    assert_eq!(rows[0].details.verification,EntryVerification::HandleVerified);assert_eq!(f.fake.0.lock().unwrap().starts,[10]);
    f.assert_pointer(&mut p,&token);
    println!("R8_INJECTED_HANDOFF scanner=production_private_enumeration native_volume_reads=0 capture_before_enumeration=true metadata_source=fresh_nofollow_handle initial_atomic_chase=true");
}
#[test]
fn usn_post_endpoint_change_is_chased_immediately_and_stale_tokens_reject() {
    let f=Fixture::new("r8-followup");let a=f.create("a.txt",b"a");let b=f.create("b.txt",b"b");let mut p=f.publisher();
    p.begin(1,Start::ExplicitRebuild,Mode::Normal).unwrap();p.accept(f.batch(1,vec![a.clone(),b.clone()]));
    std::fs::write(&a.file.path,b"first updated").unwrap();f.fake.page(10,20,vec![f.record(&a,12,2)]);
    let fake=f.fake.clone();let record=f.record(&b,25,2);let path=b.file.path.clone();
    p.before_commit=Some(Box::new(move||{std::fs::write(path,b"second updated after endpoint").unwrap();fake.page(20,30,vec![record]);}));
    assert_eq!(p.accept(f.end(1)),Outcome::Published);let token=p.token().unwrap();assert_eq!(token.token.next_usn,30);
    assert_eq!(f.fake.0.lock().unwrap().starts,[10,20]);let rows=f.rows(&mut p);assert!(rows.iter().any(|e|e.name=="b.txt"&&e.size==29));
    f.fake.page(30,40,vec![]);assert_eq!(p.chase(&Cancel::default()),Outcome::Published);
    assert!(p.query(&token,&f.request(),Limits::default()).is_err());let next=p.token().unwrap();assert_eq!(next.token.next_usn,40);f.assert_pointer(&mut p,&next);
}
#[test]
fn usn_topology_before_initial_publish_preserves_old_snapshot_and_defers_rebuild() {
    let f=Fixture::new("r8-staged-topology");let file=f.create("old.txt",b"old");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
    p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![file.clone()]));
    f.fake.page(10,20,vec![f.record(&file,11,0x2000)]);assert_eq!(p.accept(f.end(2)),Outcome::Deferred);
    assert_eq!(p.token(),Some(old.clone()));assert!(matches!(p.state(),LoadState::Partial(s) if s.contains("RebuildRequired")));
    assert_eq!(f.rows(&mut p),vec![file.clone()]);f.assert_pointer(&mut p,&old);assert!(p.resume().is_err());
    assert_eq!(p.accept(f.end(2)),Outcome::Ignored);p.begin(3,Start::Automatic,Mode::Normal).unwrap();
    p.accept(f.batch(3,vec![file]));assert_eq!(p.accept(f.end(3)),Outcome::Published);
}
#[test]
fn usn_cursor_only_unknown_records_advance_actual_next_without_metadata_changes() {
    let f=Fixture::new("r8-cursor-only");let file=f.create("known.txt",b"same");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
    let unknown=Record{file:u64::MAX,parent:u64::MAX-1,usn:15,timestamp:0,reason:0x200,attributes:16,name:"outside".into()};
    f.fake.page(10,30,vec![unknown]);f.fake.0.lock().unwrap().observed.journal.next=20;
    assert_eq!(p.chase(&Cancel::default()),Outcome::Published);let token=p.token().unwrap();assert_eq!(token.token.next_usn,30);
    assert_eq!(f.rows(&mut p),vec![file]);assert_ne!(token,old);f.assert_pointer(&mut p,&token);
}
#[test]
fn usn_known_parent_unknown_file_unknown_reason_raw_name_and_parent_mismatch_defer() {
    for (i,mutate) in [0,1,2,3].into_iter().enumerate() {
        let f=Fixture::new(&format!("r8-relevance-{i}"));let file=f.create("known.txt",b"same");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
        let mut record=f.record(&file,12,1);match mutate{0=>record.file^=0x7f00000000000000,1=>record.reason|=0x40,2=>record.name="KNOWN.txt".into(),_=>record.parent^=0x7f00000000000000}
        f.fake.page(10,20,vec![record]);assert_eq!(p.chase(&Cancel::default()),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));
        assert!(p.resume().is_err());f.assert_pointer(&mut p,&old);assert_eq!(f.rows(&mut p),vec![file]);
    }
}
#[test]
fn usn_outside_root_hardlink_and_identity_replacement_are_rejected_by_actual_handles() {
    for alias in [false,true] {
        let f=Fixture::new(if alias{"r8-hardlink"}else{"r8-replacement"});let file=f.create("file.txt",b"old");
        // The storage owner's parent is intentionally pinned against write-open.
        // Put the external alias in a separate, unpinned fixture directory rather
        // than asking CreateHardLinkW to write-open that protected storage parent.
        let outside=f.base.join("outside-source");std::fs::create_dir(&outside).unwrap();
        assert!(outside.starts_with(&f.base)&&!outside.starts_with(&f.root.file.path));
        let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
        if alias {
            let link=outside.join("outside-root-link.txt");
            std::fs::hard_link(&file.file.path,&link).expect("owned external hardlink setup must succeed without releasing any guard");
            assert_eq!(fm_platform_windows::locate(&link).unwrap().id,file.file.id);
            assert_eq!(p.store.published_journal_locations(p.writer.as_ref().unwrap(),object_id(file.file.id.object)).unwrap().len(),1);
            let refusal=f.scope.authorize(&file.file.path).unwrap_err();
            assert!(refusal.contains("hard-link aliases"),"expected actual handle link-count refusal: {refusal}");
        } else {
            let saved=f.root.file.path.join("old-identity.txt");
            std::fs::rename(&file.file.path,&saved).expect("unpinned source leaf must permit the real identity replacement");
            std::fs::write(&file.file.path,b"replacement").unwrap();
            assert_ne!(f.scope.inspect(&file.file.path).unwrap().file.id,file.file.id);
            assert_eq!(f.scope.inspect(&saved).unwrap().file.id,file.file.id);
        }
        f.fake.page(10,20,vec![f.record(&file,12,1)]);assert_eq!(p.chase(&Cancel::default()),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));f.assert_pointer(&mut p,&old);
        assert_eq!(f.rows(&mut p),vec![file]);
    }
}
#[test]
fn usn_queued_cancel_old_epoch_failure_latch_and_policy_resume_mismatch_do_not_resurrect() {
    let f=Fixture::new("r8-state-policy");let file=f.create("file.txt",b"old");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
    p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![file.clone()]));p.cancel().unwrap().cancel();
    assert_eq!(p.accept(f.end(2)),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));
    p.begin(3,Start::Automatic,Mode::Normal).unwrap();assert_eq!(p.accept(f.end(2)),Outcome::Ignored);
    assert_eq!(p.accept(Scan::End{root:f.root.file.path.clone(),epoch:3,state:LoadState::Failed("injected enumeration failure".into()),issues:1}),Outcome::Failed);
    assert!(p.begin(4,Start::Automatic,Mode::Normal).is_err());assert_eq!(p.token(),Some(old.clone()));f.assert_pointer(&mut p,&old);
    let owned=p.into_store();let mut restored=Publisher::construct(owned,1,f.scope.clone(),f.root.clone(),f.legacy.exclusions.clone(),Budgets::default(),f.fake.clone()).unwrap();
    assert!(restored.resume().is_err());assert!(restored.begin(4,Start::Automatic,Mode::Normal).is_err());
    restored.begin(4,Start::ExplicitRebuild,Mode::Normal).unwrap();restored.accept(f.batch(4,vec![file]));assert_eq!(restored.accept(f.end(4)),Outcome::Published);
    let owned=restored.into_store();let mut restored=Publisher::construct(owned,1,f.scope.clone(),f.root.clone(),f.legacy.exclusions.clone(),Budgets::default(),f.fake.clone()).unwrap();
    restored.policy.push(b' ');assert!(restored.resume().is_err());assert!(restored.writer.is_none());
}
#[test]
fn usn_same_revision_different_policy_content_is_distinct_and_recovery_requires_fresh_reader_proof() {
    let f=Fixture::new("r8-resume-proof");let file=f.create("file.txt",b"old");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file]);
    let first=source_policy(&f.legacy.exclusions,&p.cache).unwrap();let other=source_policy(&f.legacy.exclusions,&f.base.join("different-cache")).unwrap();assert_ne!(first,other);
    let owned=p.into_store();let mut p=Publisher::construct(owned,1,f.scope.clone(),f.root.clone(),f.legacy.exclusions.clone(),Budgets::default(),f.fake.clone()).unwrap();
    let durable=p.store.durable_state(1).unwrap();f.fake.0.lock().unwrap().observed.journal.id+=1;assert!(p.resume().is_err());assert!(p.writer.is_none());
    assert_eq!(p.chase(&Cancel::default()),Outcome::Ignored);assert_eq!(p.store.durable_state(1).unwrap(),durable);f.assert_pointer(&mut p,&old);
    let observations=f.fake.0.lock().unwrap().observations;assert!(p.resume().is_err());assert!(f.fake.0.lock().unwrap().observations>observations);
    assert_eq!(p.store.durable_state(1).unwrap(),durable);
    f.fake.0.lock().unwrap().observed.journal.id-=1;p.resume().unwrap();assert!(p.writer.is_some());
    f.fake.0.lock().unwrap().observed.journal.id+=1;assert!(p.resume().is_err());assert!(p.writer.is_none());
    assert_eq!(p.chase(&Cancel::default()),Outcome::Ignored);assert_eq!(p.store.durable_state(1).unwrap(),durable);
    f.fake.0.lock().unwrap().observed.journal.id-=1;p.resume().unwrap();
    let old_revision=f.legacy.exclusions.snapshot.revision;
    let mut changed=f.legacy.exclusions.snapshot.clone();changed.rules.push(exclusions::Rule{id:1,volume:None,kind:exclusions::Kind::NameGlob{pattern:"*.tmp".into(),target:exclusions::NameTarget::Files}});
    f.legacy.db.execute("INSERT INTO index_exclusions(singleton,json) VALUES(1,?) ON CONFLICT(singleton) DO UPDATE SET json=excluded.json",[serde_json::to_string(&changed).unwrap()]).unwrap();
    let changed=exclusions::load(&f.legacy.db).unwrap();assert_eq!(changed.snapshot.revision,old_revision);
    assert_ne!(source_policy(&changed,&p.cache).unwrap(),first);
    let owned=p.into_store();let mut p=Publisher::construct(owned,1,f.scope.clone(),f.root.clone(),changed,Budgets::default(),f.fake.clone()).unwrap();
    assert!(p.resume().is_err());assert!(p.writer.is_none());assert_eq!(p.chase(&Cancel::default()),Outcome::Ignored);
    assert_eq!(p.store.durable_state(1).unwrap(),durable);f.assert_pointer(&mut p,&old);
}
#[test]
fn usn_cancellation_at_commit_preserves_data_cursor_and_provenance() {
    let f=Fixture::new("r8-commit-cancel");let file=f.create("file.txt",b"old");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
    std::fs::write(&file.file.path,b"new metadata should not commit").unwrap();f.fake.page(10,20,vec![f.record(&file,12,1)]);
    let cancel=Cancel::default();let other=cancel.clone();p.before_commit=Some(Box::new(move||other.cancel()));
    assert_eq!(p.chase(&cancel),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.rows(&mut p),vec![file]);f.assert_pointer(&mut p,&old);
}
#[test]
fn usn_journal_change_after_metadata_inspection_cannot_publish_or_advance() {
    for initial in [false,true] {
        let f=Fixture::new(if initial{"r8-late-initial-gap"}else{"r8-late-published-gap"});let file=f.create("file.txt",b"old");let mut p=f.publisher();let old=f.baseline(&mut p,1,vec![file.clone()]);
        if initial {p.begin(2,Start::Automatic,Mode::Normal).unwrap();p.accept(f.batch(2,vec![file.clone()]));}
        std::fs::write(&file.file.path,b"new metadata").unwrap();f.fake.page(10,20,vec![f.record(&file,12,1)]);
        let fake=f.fake.clone();p.before_commit=Some(Box::new(move||{fake.0.lock().unwrap().observed.journal.id+=1;}));
        let result=if initial{p.accept(f.end(2))}else{p.chase(&Cancel::default())};assert_eq!(result,Outcome::Deferred);
        assert_eq!(p.token(),Some(old.clone()));assert_eq!(f.rows(&mut p),vec![file]);f.assert_pointer(&mut p,&old);assert!(p.resume().is_err());
    }
}
#[test]
fn usn_duplicate_indexed_aliases_and_refresh_budget_preserve_exact_publication() {
    for aliases in [true,false] {
        let f=Fixture::new(if aliases{"r8-indexed-alias"}else{"r8-refresh-budget"});let mut p=f.publisher();
        let mut entries=Vec::new();
        if aliases {let a=f.create("a.txt",b"data");let mut b=a.clone();b.file.path=f.root.file.path.join("alias.txt");b.name="alias.txt".into();entries.extend([a,b]);}
        else {for i in 0..129 {entries.push(f.create(&format!("file-{i}.txt"),b"data"));}}
        let old=f.baseline(&mut p,1,entries.clone());
        let records=if aliases{vec![f.record(&entries[0],11,1)]}else{entries.iter().enumerate().map(|(i,e)|f.record(e,11+i as i64,1)).collect()};
        f.fake.page(10,200,records);assert_eq!(p.chase(&Cancel::default()),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));f.assert_pointer(&mut p,&old);
        assert_eq!(f.rows(&mut p).len(),entries.len());
    }
}
#[test]
fn usn_metadata_inspection_rejects_actual_ancestor_junction_without_following_it() {
    use std::os::windows::{fs::{OpenOptionsExt,MetadataExt},io::AsRawHandle};
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(handle:*mut std::ffi::c_void,code:u32,input:*const u8,input_len:u32,
            output:*mut u8,output_len:u32,returned:*mut u32,overlapped:*mut std::ffi::c_void)->i32;
    }
    let f=Fixture::new("r8-junction");let dir=f.root.file.path.join("dir");std::fs::create_dir(&dir).unwrap();
    let file=f.create("dir\\file.txt",b"old");let directory=f.scope.inspect(&dir).unwrap();let mut p=f.publisher();
    let old=f.baseline(&mut p,1,vec![directory.clone(),file.clone()]);
    let saved=f.root.file.path.join("saved-dir");std::fs::rename(&dir,&saved).unwrap();
    let target=f.base.join("owned-outside-root");std::fs::create_dir(&target).unwrap();std::fs::write(target.join("file.txt"),b"never read").unwrap();
    assert!(dir.starts_with(&f.base)&&target.starts_with(&f.base));
    // Reuse the native owned-junction fixture pattern from shell_menu/tests.rs.
    // Only a newly created empty directory is opened, never a source volume.
    // Native errors stay numeric instead of passing through cmd/OEM decoding.
    std::fs::create_dir(&dir).unwrap();
    let canonical=std::fs::canonicalize(&target).unwrap();
    assert!(canonical.starts_with(std::fs::canonicalize(&f.base).unwrap()));
    let mut substitute:Vec<u16>=canonical.as_os_str().encode_wide().collect();
    assert!(substitute.starts_with(&[92,92,63,92]));substitute[1]=63;
    let mut names=substitute.clone();names.push(0);let print_offset=names.len()*2;
    names.extend(&substitute);names.push(0);
    let mut buffer=Vec::new();buffer.extend(0xA0000003u32.to_le_bytes());
    buffer.extend(u16::try_from(8+names.len()*2).unwrap().to_le_bytes());buffer.extend(0u16.to_le_bytes());
    for n in [0,substitute.len()*2,print_offset,substitute.len()*2] {buffer.extend(u16::try_from(n).unwrap().to_le_bytes());}
    for unit in names {buffer.extend(unit.to_le_bytes());}
    let handle=std::fs::OpenOptions::new().access_mode(0x40000000).share_mode(7)
        .custom_flags(0x02000000|0x00200000).open(&dir).expect("fresh owned junction directory must admit its setup writer");
    let mut returned=0;
    let ok=unsafe{DeviceIoControl(handle.as_raw_handle(),0x000900A4,buffer.as_ptr(),u32::try_from(buffer.len()).unwrap(),
        std::ptr::null_mut(),0,&mut returned,std::ptr::null_mut())};
    assert_ne!(ok,0,"owned junction setup failed: {:?}",std::io::Error::last_os_error());drop(handle);
    assert_ne!(std::fs::symlink_metadata(&dir).unwrap().file_attributes()&0x400,0);
    let refusal=f.scope.authorize(&dir).unwrap_err();assert!(refusal.contains("reparse"),"expected actual ancestor reparse refusal: {refusal}");
    let mut record=f.record(&file,12,1);record.parent=directory.file.id.object;f.fake.page(10,20,vec![record]);
    assert_eq!(p.chase(&Cancel::default()),Outcome::Deferred);assert_eq!(p.token(),Some(old.clone()));f.assert_pointer(&mut p,&old);
    assert_eq!(std::fs::read(target.join("file.txt")).unwrap(),b"never read");
}
