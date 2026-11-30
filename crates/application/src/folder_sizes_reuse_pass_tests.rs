
use super::*;
fn binding(session:u64,generation:u64)->Binding {
    Binding{ticket:fm_contracts::Ticket{session,lane:fm_contracts::Lane::Directory,generation},revision:generation}
}
fn seeded(name:&str,count:usize)->(Controller,Binding,LocatedFile,Vec<LocatedFile>) {
    let p=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join(name);
    std::fs::create_dir(&p).unwrap();let mut files=Vec::new();
    for i in 0..count {let d=p.join(format!("D{i}"));std::fs::create_dir(&d).unwrap();std::fs::write(d.join("one.bin"),b"x").unwrap();files.push(fm_platform_windows::locate(&d).unwrap());}
    let root=fm_platform_windows::locate(&p).unwrap();let b=binding(3920,1);let mut c=Controller::default();
    for f in &files {
        c.begin_automatic(b,f.clone(),root.clone(),Limits::default()).unwrap();let end=Instant::now()+Duration::from_secs(5);
        while !c.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
    }
    assert_eq!(c.reusable.len(),count);assert!(c.reusable.values().all(|x|x.3.valid()));
    c.close(b.ticket.session);let b=binding(3920,3);c.synchronize(b).unwrap();(c,b,root,files)
}
#[test]
fn pass_preserves_native_deadline_and_rejects_real_change() {
    let(mut c,b,root,f)=seeded("reuse-pass-invalidation",3);
    let original=c.reusable[&key(&f[1])].clone();
    let changed_proof=c.reusable[&key(&f[2])].3.clone();
    c.prepare_reuse_pass(b,10,&root);
    assert!(c.retain_pass_reusable(b,10,&root,&f[0]));
    // Snapshot survives ordinary LRU removal but shares the same native proof.
    c.reusable.clear();assert!(c.retain_pass_reusable(b,10,&root,&f[1]));
    assert_eq!(c.states[&3920].completed[&key(&f[1])].1,original.1);
    assert_eq!(c.states[&3920].continuity[&key(&f[1])].deadline(),original.3.deadline());
    assert!(c.measurement_at(b,&f[1],original.3.deadline()).is_none());
    std::fs::write(f[2].path.join("one.bin"),b"changed").unwrap();
    let end=Instant::now()+Duration::from_secs(5);
    while changed_proof.valid(){assert!(Instant::now()<end,"target native change notification missing");std::thread::sleep(Duration::from_millis(5));}
    assert!(!c.retain_pass_reusable(b,10,&root,&f[2]));
    assert!(original.3.valid(),"sibling write must not invalidate unchanged target proof");
    assert_eq!(c.measurement(b,&f[1]).unwrap().bytes,1);assert!(c.measurement(b,&f[2]).is_none());
}
#[test]
fn pass_has_one_controller_budget_and_releases_exact_owner() {
    let(mut c,b,root,f)=seeded("reuse-pass-budget",128);
    c.prepare_reuse_pass(b,10,&root);
    assert!(c.retain_pass_reusable(b,10,&root,&f[0]));
    assert_eq!(c.reuse_pass.as_ref().unwrap().entries.len(),127);
    let other=binding(3921,1);c.synchronize(other).unwrap();
    // A real competing pass may replace the optimization, not multiply the budget.
    c.prepare_reuse_pass(other,11,&root);
    assert!(c.retain_pass_reusable(other,11,&root,&f[0]));
    assert!(c.reuse_pass.as_ref().unwrap().entries.len()<=REUSE_PASS_LIMIT);
    c.finish_reuse_pass(b,10);assert_eq!(c.reuse_pass.as_ref().unwrap().binding,other);
    c.close(b.ticket.session);assert!(c.reuse_pass.is_some());
    c.cancel(other.ticket.session);assert!(c.reuse_pass.is_none());
    c.prepare_reuse_pass(other,12,&root);
    assert!(c.retain_pass_reusable(other,12,&root,&f[1]));
    c.synchronize(binding(3921,2)).unwrap();assert!(c.reuse_pass.is_none());
    assert!(!c.retain_pass_reusable(other,12,&root,&f[2]),"obsolete binding rejected");
    assert!(!c.retain_pass_reusable(binding(3921,2),13,&f[0],&f[1]),"wrong parent/root rejected");
}
#[test]
fn pass_rejects_expired_completion_and_changed_identity() {
    let(mut c,b,root,f)=seeded("reuse-pass-expired",3);
    c.prepare_reuse_pass(b,10,&root);
    assert!(c.retain_pass_reusable(b,10,&root,&f[0]));
    c.reusable.clear();
    c.reuse_pass.as_mut().unwrap().entries.get_mut(&key(&f[1])).unwrap().1=Instant::now()-RESULT_TTL;
    assert!(!c.retain_pass_reusable(b,10,&root,&f[1]));
    let mut wrong=f[2].clone();wrong.id.object^=1;
    assert!(!c.retain_pass_reusable(b,10,&root,&wrong));
    assert!(c.retain_pass_reusable(b,10,&root,&f[2]));
    c.finish_reuse_pass(b,9);assert!(c.reuse_pass.is_some());
    c.finish_reuse_pass(b,10);assert!(c.reuse_pass.is_none());
}

#[test]
fn partial_retry_reset_cannot_resurrect_old_reusable_complete(){
 let(mut c,b,root,files)=seeded("retry-reset-old-reusable",1);let target=&files[0];
 let old=c.reusable[&key(target)].clone();assert!(old.3.valid());assert_eq!(c.measurement(b,target).unwrap().status,Status::Complete);
 let mut newer=old.2.clone();newer.status=Status::Partial;newer.bytes=0;newer.issues=1;newer.problems=vec![Failure::product(Stage::Response,None,"owned newer partial")];
 Controller::terminal_observed(&mut c.terminal_history,&mut c.terminal_overflow,false,b,&root,&newer);store(c.states.get_mut(&b.ticket.session).unwrap(),90,newer.clone());
 assert_eq!(c.measurement(b,target).unwrap().status,Status::Partial);assert!(c.reusable.contains_key(&key(target)));
 c.reset_terminal_backoff(b.ticket.session);
 assert!(!c.reusable.contains_key(&key(target)));assert!(c.measurement(b,target).is_none());assert!(c.ordering_values(b,&root).is_empty());
 let (shown,stale)=c.display_measurement(b,target).unwrap();assert_eq!(shown.status,Status::Partial);assert_eq!(shown.bytes,0);assert!(stale);
 // Explicit per-target retry and cooldown use the same no-resurrection boundary.
 c.reusable.insert(key(target),old.clone());c.reset_terminal_target(b.ticket.session,target);assert!(!c.reusable.contains_key(&key(target)));
 c.reusable.insert(key(target),old);store(c.states.get_mut(&b.ticket.session).unwrap(),91,newer);assert!(!c.automatic_terminal_suppressed(b,&root,target));assert!(!c.reusable.contains_key(&key(target)));assert!(c.ordering_values(b,&root).is_empty());assert_eq!(c.display_measurement(b,target).unwrap().0.status,Status::Partial);
}
