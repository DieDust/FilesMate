//! Real Windows continuity controls: bounded new owned roots, never volume indexing.
use super::*;
fn fixture() -> (PathBuf, LocatedFile, LocatedFile, LocatedFile) {
    let root = std::env::temp_dir().join(format!("fm-size-shared-proof-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::write(root.join("a/value.txt"), b"owned").unwrap();
    let parent=fm_platform_windows::locate(&root).unwrap();
    let a=fm_platform_windows::locate(&root.join("a")).unwrap();
    let b=fm_platform_windows::locate(&root.join("b")).unwrap();
    (root,parent,a,b)
}
#[test]
fn automatic_siblings_share_one_admitted_root_proof() {
    let (_root,parent,a,b)=fixture();
    let proofs=CacheProofs::with_coverage(Some(parent));
    proofs.observe(&a);let first=proofs.get(&a).expect("native parent watch must register");
    proofs.observe(&b);let second=proofs.get(&b).expect("second sibling retains native coverage");
    assert!(Arc::ptr_eq(&first.valid,&second.valid), "automatic siblings must not consume one watch each");
    assert!(first.valid() && second.valid());
}
#[test]
fn a_real_descendant_write_invalidates_only_its_shared_sibling_proof() {
    let (root,parent,a,b)=fixture();
    let proofs=CacheProofs::with_coverage(Some(parent));
    proofs.observe(&a);proofs.observe(&b);
    let first=proofs.get(&a).unwrap();let second=proofs.get(&b).unwrap();
    let revision = invalidation_revision();
    std::fs::write(root.join("a/value.txt"),b"owned changed").unwrap();
    let deadline=Instant::now()+Duration::from_secs(3);
    while (first.valid() || invalidation_revision() == revision) && Instant::now()<deadline {
        thread::park_timeout(Duration::from_millis(10));
    }
    assert!(!first.valid() && second.valid(), "shared coverage must invalidate the changed child but retain its unchanged sibling");
    assert_ne!(invalidation_revision(), revision, "the desktop drain must see the native change without a new directory view");
    assert!(proofs.invalidated(&a));
    assert!(!proofs.invalidated(&b));
}
#[test]
fn unrelated_coverage_root_is_refused_before_native_submission() {
    let (_root,_parent,a,b)=fixture();
    let client=crate::folder_size::Client::shared().unwrap();
    let request=crate::folder_size::Request {
        id:1, binding:crate::folder_size::Binding {
            ticket:fm_contracts::Ticket {session:345,lane:fm_contracts::Lane::Directory,generation:1},revision:1,
        }, mode:crate::folder_size::Mode::Single,directories:vec![a],
        limits:crate::folder_size::Limits::default(),cancel:fm_contracts::Cancel::default(),
    };
    let result=client.submit_cached_with_coverage(request,vec![],Some(b));
    assert!(matches!(result,Err(error) if error.stage==crate::folder_size::Stage::Request));
}

#[test]
fn manual_measurements_keep_separate_exact_directory_coverage() {
    let (_root,_parent,a,b)=fixture();
    let proofs=CacheProofs::default();proofs.observe(&a);proofs.observe(&b);
    let first=proofs.get(&a).unwrap();let second=proofs.get(&b).unwrap();
    assert!(!Arc::ptr_eq(&first.valid,&second.valid), "manual requests must not watch an unrequested parent");
}

#[test]
fn changed_sibling_does_not_erase_43_unrelated_folder_sizes() {
    let (root,parent,_,_)=fixture();
    let mut files=Vec::new();
    for n in 0..44 {
        let p=root.join(format!("sibling-{n:02}"));
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("owned.txt"),b"abc").unwrap();
        files.push(fm_platform_windows::locate(&p).unwrap());
    }
    let proofs=CacheProofs::with_coverage(Some(parent));
    for file in &files {proofs.observe(file);}
    let captured=files.iter().map(|f|proofs.get(f).expect("native proof registered")).collect::<Vec<_>>();
    std::fs::write(files[0].path.join("owned.txt"),b"changed").unwrap();
    let end=Instant::now()+Duration::from_secs(3);
    while captured[0].valid() && Instant::now()<end {thread::sleep(Duration::from_millis(5));}
    assert!(!captured[0].valid(),"actual changed sibling must invalidate");
    let retained=captured[1..].iter().filter(|p|p.valid()).count();
    println!("SIZE_SCOPE_44 retained={retained} changed_invalid=true");
    assert_eq!(retained,43,"one sibling write must not erase all unchanged folder sizes");
}
#[test]
fn one_native_root_covers_129_independently_invalidated_siblings() {
    let(root,parent,_,_)=fixture();let proofs=CacheProofs::with_coverage(Some(parent));
    let mut files=Vec::new();
    for n in 0..129 {let p=root.join(format!("wide-{n}"));std::fs::create_dir(&p).unwrap();std::fs::write(p.join("owned.txt"),b"x").unwrap();files.push(fm_platform_windows::locate(&p).unwrap());}
    for f in &files {proofs.observe(f);}
    let all=files.iter().map(|f|proofs.get(f).unwrap()).collect::<Vec<_>>();
    assert!(all.iter().all(|p|Arc::ptr_eq(&p.valid,&all[0].valid)),"129 children must still use one native registration");
    std::fs::rename(files[128].path.join("owned.txt"),files[128].path.join("moved.txt")).unwrap();
    let end=Instant::now()+Duration::from_secs(3);
    while all[128].valid()&&Instant::now()<end {thread::sleep(Duration::from_millis(5));}
    assert!(!all[128].valid());assert!(all[..128].iter().all(CacheProof::valid));
    proofs.observe(&files[128]);let replacement=proofs.get(&files[128]).unwrap();
    assert!(replacement.valid());assert!(!all[128].valid(),"reacquisition cannot revive an old result");
    std::fs::remove_file(files[128].path.join("moved.txt")).unwrap();
    let end=Instant::now()+Duration::from_secs(3);
    while replacement.valid()&&Instant::now()<end {thread::sleep(Duration::from_millis(5));}
    assert!(!replacement.valid());assert!(all[..128].iter().all(CacheProof::valid));
}
#[test]
fn pathless_loss_and_parent_boundary_still_invalidate_all_scoped_proofs() {
    let(_root,parent,a,b)=fixture();
    for event in [notify::Event::new(notify::EventKind::Any).add_path(a.path.clone()),notify::Event::new(notify::EventKind::Other).add_path(a.path.clone()),notify::Event::new(notify::EventKind::Other),notify::Event::new(notify::EventKind::Remove(notify::event::RemoveKind::Folder)).add_path(parent.path.clone())] {
        let guard=Arc::new(AtomicBool::new(true));
        let mut entry=Entry{file:parent.clone(),valid:Arc::downgrade(&guard),born:Instant::now(),reply:None,leases:None,scopes:HashMap::new()};
        let base=CacheProof{valid:guard,scope:None,born:entry.born};
        let first=entry.scoped(base.clone(),&a);let second=entry.scoped(base,&b);
        entry.change(&Ok(event));assert!(!first.valid()&&!second.valid());
    }
}
