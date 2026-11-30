//! Real broker pending transitions with inert times/receipts, not native latency evidence.
use super::*;
fn add(m:&mut Management,id:u64)->mpsc::Receiver<crate::management::Reply> {
    let(tx,rx)=mpsc::sync_channel(1);
    let mut routes=HashMap::new();let mut requests=HashMap::new();
    assert!(matches!(convert(Command::Manage{request:id,action:crate::management::Action::Inspect,reply:tx},&mut routes,&mut requests,m),Ok(Some(Request::Manage{..}))));rx
}
fn success(id:u64)->crate::management::Reply {crate::management::Reply{request:id,result:Ok(crate::management::Status{schema:crate::INDEX_SCHEMA,database_bytes:409493504,budget_bytes:536870912,automatic_capacity:false,configured_budget_bytes:None,startup_recovery:None,storage:None,roots:vec![],exclusions:Default::default()})}}
#[test]
fn cold_read_is_nonterminal_until_same_generation_hello_and_real_status() {
    let now=Instant::now();let mut m=Management::new();let rx=add(&mut m,1);
    defer_inspect(&mut m,1,7,now+Duration::from_secs(10),now+Duration::from_secs(5)).unwrap();
    assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Empty)));
    assert_eq!(take_ready_inspects(&mut m,7,now+Duration::from_secs(6)),[1]);
    assert!(take_ready_inspects(&mut m,7,now+Duration::from_secs(6)).is_empty());
    assert!(matches!(rx.try_recv(),Err(mpsc::TryRecvError::Empty)),"Hello is not a management result");
    finish_management(&mut m,success(1));assert!(rx.try_recv().unwrap().result.is_ok());assert!(m.is_empty());
}
#[test]
fn expired_or_wrong_generation_hello_never_dispatches_old_read() {
    for wrong in [false,true] {
        let now=Instant::now();let mut m=Management::new();let rx=add(&mut m,1);
        defer_inspect(&mut m,1,7,now+Duration::from_secs(10),now).unwrap();
        let ready=take_ready_inspects(&mut m,if wrong{8}else{7},if wrong{now}else{now+Duration::from_secs(10)});
        assert!(ready.is_empty());assert!(rx.try_recv().unwrap().result.is_err());
        finish_management(&mut m,success(1));assert!(m.is_empty());assert!(rx.try_recv().is_err());
    }
}
#[test]
fn failure_retirement_and_deadline_expiry_do_not_revive_on_late_hello() {
    for expire in [false,true] {
        let now=Instant::now();let mut m=Management::new();let rx=add(&mut m,1);
        defer_inspect(&mut m,1,7,now+Duration::from_secs(10),now).unwrap();
        if expire{expire_inspects(&mut m,now+Duration::from_secs(10));}else{fail_management(&mut m,"original failure");}
        let terminal=rx.try_recv().unwrap();assert!(terminal.result.is_err());
        assert!(take_ready_inspects(&mut m,7,now+Duration::from_secs(11)).is_empty());
        assert!(defer_inspect(&mut m,1,7,now+Duration::from_secs(20),now).is_err());
        finish_management(&mut m,success(1));assert!(m.is_empty());assert!(rx.try_recv().is_err());
    }
}
#[test]
fn second_cold_read_refusal_preserves_the_first_waiter() {
    let now=Instant::now();let mut m=Management::new();let first=add(&mut m,1);let second=add(&mut m,2);
    defer_inspect(&mut m,1,7,now+Duration::from_secs(10),now).unwrap();
    let error=defer_inspect(&mut m,2,7,now+Duration::from_secs(10),now).unwrap_err();
    finish_management(&mut m,crate::management::Reply{request:2,result:Err(error)});
    assert!(second.try_recv().unwrap().result.is_err());assert!(matches!(first.try_recv(),Err(mpsc::TryRecvError::Empty)));
    assert_eq!(take_ready_inspects(&mut m,7,now),[1]);finish_management(&mut m,success(1));assert!(first.try_recv().unwrap().result.is_ok());
}
#[test]
fn late_status_at_real_pending_boundary_is_refused_and_fresh_read_recovers() {
    let now=Instant::now();let mut m=Management::new();let first=add(&mut m,1);
    defer_inspect(&mut m,1,7,now+Duration::from_secs(10),now).unwrap();
    assert_eq!(take_ready_inspects(&mut m,7,now),[1]);
    m.get_mut(&1).unwrap().deadline=Some(now-Duration::from_secs(1));
    finish_management(&mut m,success(1));assert_eq!(first.try_recv().unwrap().result.unwrap_err(),INSPECT_EXPIRED);
    let fresh=add(&mut m,2);finish_management(&mut m,success(2));assert!(fresh.try_recv().unwrap().result.is_ok());
    finish_management(&mut m,success(1));assert!(first.try_recv().is_err());
}
#[test]
fn original_expired_deadline_is_rejected_before_queue_or_worker() {
    let(tx,queued)=mpsc::sync_channel(1);
    let identity=NEXT_CLIENT.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|v|v.checked_add(1)).unwrap();
        let witness=StartupWitness{key:StartupKey{client:identity,generation:0},phase:StartupPhase::Dormant};
        let client=Client{tx,pid:Arc::new(AtomicU32::new(0)),opening:Arc::new(AtomicBool::new(false)),next:Arc::new(AtomicU64::new(1)),read_scope:crate::read_scope::ReadScope::ordinary(),startup:Arc::new(Mutex::new(witness)),stop_requested:Arc::new(AtomicBool::new(false)),pause_slots:Arc::new(PauseSlots::default())};
    let(reply,_)=mpsc::sync_channel(1);
    assert!(client.inspect_before(1,reply,Instant::now()-Duration::from_secs(1)).is_err());
    assert!(matches!(queued.try_recv(),Err(mpsc::TryRecvError::Empty)));assert_eq!(client.metrics().pid,0);assert!(!client.metrics().opening);
        assert_eq!(client.startup(),Some(witness));
}
