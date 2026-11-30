// Component controls invoke the actual extracted poll/submit and production Controller.
fn refusal_controls(){
    let cases=["connected-before-deadline","bare-pid","new-generation","new-client","retired","missing","other-page","new-view","closing","category","write-intent","picker-intent","external-intent","snapshot"];
    for case in cases {
        let(mut b,mut cx)=fixture();
        if case=="snapshot"{b.index_management.status=success(0).result.ok();b.index_management.read_phase=ReadPhase::Ready;}
        retire_cold(&mut b,&mut cx);b.directories.client.ready_after_deadline();
        match case {
            "connected-before-deadline"=>{let mut t=b.directories.client.0.borrow_mut();let deadline=t.sent[0].deadline.unwrap();let s=t.startup.as_mut().unwrap();s.phase=IndexStartupPhase::Connected{started:deadline-Duration::from_secs(10),at:deadline-Duration::from_secs(1)};},
            "bare-pid"|"missing"=>b.directories.client.0.borrow_mut().startup=None,
            "new-generation"=>b.directories.client.0.borrow_mut().startup.as_mut().unwrap().key.generation+=1,
            "new-client"=>b.directories.client.0.borrow_mut().startup.as_mut().unwrap().key.client+=1,
            "retired"=>b.directories.client.0.borrow_mut().startup.as_mut().unwrap().phase=IndexStartupPhase::Retired,
            "other-page"=>b.tabs[0].kind=TabKind::Directory,
            "new-view"=>b.tabs[0].session.id+=1,
            "closing"=>b.session_closing=Some(()),
            "category"=>b.preferences.category=3,
            "write-intent"=>{let file=LocatedFile{id:FileId{volume:1,object:1},path:"C:/owned-inert".into()};assert!(b.index_management.flow.enqueue(vec![IndexAction::Register(file)]).is_err());},
            "picker-intent"=>{assert!(b.index_management.flow.begin_picker().is_err());},
            "external-intent"=>{assert!(b.index_management.flow.begin_external(900,true).is_err());},
            "snapshot"=>{},_=>unreachable!(),
        }
        b.poll_index_management(&mut cx);assert_eq!(b.directories.client.0.borrow().sent.len(),1,"{case}");
        b.tabs[0].kind=TabKind::Settings;b.tabs[0].session.id=39501;b.session_closing=None;b.preferences.category=2;
        b.poll_index_management(&mut cx);assert_eq!(b.directories.client.0.borrow().sent.len(),1,"revoked plan revived: {case}");
        println!("PASS control::{case}");
    }
    {
        let(mut b,mut cx)=fixture();b.submit_index_request(IndexAction::Inspect,false,&mut cx);
        let t=b.directories.client.0.borrow();let first=&t.sent[0];first.tx.send(success(first.id)).unwrap();drop(t);
        b.poll_index_management(&mut cx);b.directories.client.ready_after_deadline();
        for _ in 0..3{b.poll_index_management(&mut cx);}
        assert_eq!(b.index_management.read_phase,ReadPhase::Ready);assert_eq!(b.directories.client.0.borrow().sent.len(),1);
        println!("PASS control::first-success-no-reconciliation");
    }
    {
        let(mut b,mut cx)=fixture();let file=LocatedFile{id:FileId{volume:1,object:1},path:"C:/owned-inert".into()};
        b.index_management.flow.enqueue(vec![IndexAction::Register(file)]).unwrap();retire_cold(&mut b,&mut cx);
        b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
        assert!(b.index_management.queue.is_empty());assert_eq!(b.directories.client.0.borrow().sent.len(),1);
        println!("PASS control::queued-mutation-not-replayed");
    }
    {
        let(mut b,mut cx)=fixture();let picker=b.index_management.flow.begin_picker().unwrap();retire_cold(&mut b,&mut cx);
        b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);assert_eq!(b.directories.client.0.borrow().sent.len(),1);
        b.submit_index_request(IndexAction::Inspect,false,&mut cx);let t=b.directories.client.0.borrow();let fresh=&t.sent[1];fresh.tx.send(success(fresh.id)).unwrap();drop(t);b.poll_index_management(&mut cx);
        let file=LocatedFile{id:FileId{volume:1,object:1},path:"C:/owned-inert".into()};
        assert!(b.index_management.flow.finish_picker(picker,vec![IndexAction::Register(file)]).is_err());assert!(b.index_management.queue.is_empty());
        println!("PASS control::old-picker-not-revived");
    }
    let(mut b,mut cx)=fixture();let old=retire_cold(&mut b,&mut cx);b.directories.client.ready_after_deadline();b.poll_index_management(&mut cx);
    let id=b.directories.client.0.borrow().sent[1].id;
    b.directories.client.0.borrow().sent[0].tx.send(success(old)).unwrap();b.poll_index_management(&mut cx);
    assert!(b.index_management.pending.contains_key(&id));assert!(!b.index_management.flow.can_write());
    b.directories.client.0.borrow().sent[1].tx.send(IndexReply{request:id,result:Err("inert reconciliation failure".into())}).unwrap();
    for _ in 0..4{b.poll_index_management(&mut cx);}
    assert_eq!(b.directories.client.0.borrow().sent.len(),2);assert_eq!(b.index_management.read_phase,ReadPhase::Failed);
    b.submit_index_request(IndexAction::Inspect,false,&mut cx);let t=b.directories.client.0.borrow();let fresh=&t.sent[2];fresh.tx.send(success(fresh.id)).unwrap();drop(t);b.poll_index_management(&mut cx);
    assert_eq!(b.index_management.read_phase,ReadPhase::Ready);assert!(b.index_management.queue.is_empty());println!("PASS control::no-third-old-cleanup-explicit-recovery");
}
fn native_journey(){
    use std::path::PathBuf;
    let args:Vec<_>=std::env::args_os().collect();assert_eq!(args.len(),4);
    let cache=PathBuf::from(&args[2]);let worker=PathBuf::from(&args[3]);assert!(cache.is_absolute()&&worker.is_absolute());
    assert_eq!(std::fs::read(cache.join("395-owned.marker")).unwrap(),b"FilesMate395 owned no-volume Store\n");
    std::fs::OpenOptions::new().create_new(true).write(true).open(cache.join("395-consumed.marker")).unwrap();
    let captured=serde_json::to_value(fm_index::read_scope::ReadScope::private(vec![cache.clone()]).unwrap().binding()).unwrap();
    let binding=serde_json::from_value(serde_json::json!({"InspectStore":{"version":1,"cache":captured["Private"]["roots"][0]}})).unwrap();
    let scope=fm_index::read_scope::ReadScope::from_binding(binding).unwrap();assert!(scope.inspect_only()&&!scope.volume_allowed());
    native::init();let client=native::Client::start_with_read_scope(cache,worker,None,scope).unwrap();
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let(mut b,mut cx)=fixture();b.directories.client.0.borrow_mut().real=Some(client.clone());
        let start=Instant::now();b.submit_index_request(IndexAction::Inspect,false,&mut cx);
        let old=b.directories.client.0.borrow().sent[0].id;
        while b.index_management.read_phase!=ReadPhase::Failed {assert!(start.elapsed()<Duration::from_secs(12));b.poll_index_management(&mut cx);std::thread::park_timeout(Duration::from_millis(10));}
        assert_eq!(b.directories.client.0.borrow().sent.len(),1);assert!(b.index_management.pending.is_empty());
        let opening=native::startup(&client).unwrap();assert!(matches!(opening.phase,IndexStartupPhase::Opening{..}));assert_eq!(client.metrics().pid,0);
        native::event("first_retired_in_actual_caller",serde_json::json!({"id":old,"phase":"Failed","pending":0,"seconds":start.elapsed().as_secs_f64()}));
        while start.elapsed()<Duration::from_millis(10250){std::thread::park_timeout(Duration::from_millis(2));}
        native::release();let mut protected=false;
        while b.index_management.read_phase!=ReadPhase::Ready {
            assert!(start.elapsed()<Duration::from_secs(15));b.poll_index_management(&mut cx);
            if b.directories.client.0.borrow().sent.len()==2&&b.index_management.read_phase==ReadPhase::Reading {
                assert!(!b.index_management.flow.can_write());protected=true;
                native::event("connected_only_new_read_pending",serde_json::json!({"phase":"Reading","writes_allowed":false,"pending":b.index_management.pending.len()}));
            }
            std::thread::park_timeout(Duration::from_millis(5));
        }
        assert!(protected);assert_eq!(b.directories.client.0.borrow().sent.len(),2);assert_eq!(b.index_management.status.as_ref().unwrap().schema,fm_index::INDEX_SCHEMA);
        let current=native::startup(&client).unwrap();assert_eq!(current.key,opening.key);
        let IndexStartupPhase::Connected{at,..}=current.phase else{panic!("strict connection missing")};
        let t=b.directories.client.0.borrow();assert!(at>=t.sent[0].deadline.unwrap());assert!(t.sent[1].deadline.unwrap()>at);let fresh=t.sent[1].id;assert_ne!(old,fresh);drop(t);
        for _ in 0..4{b.poll_index_management(&mut cx);std::thread::park_timeout(Duration::from_millis(5));}
        let events=native::events();let manages=events.iter().filter(|e|e["event"]=="wire_written"&&e["value"]["Manage"].is_object()).collect::<Vec<_>>();
        assert_eq!(manages.len(),1);assert_eq!(manages[0]["value"]["Manage"]["request"],fresh);assert_eq!(manages[0]["value"]["Manage"]["action"],"Inspect");
        native::event("actual_caller_ready",serde_json::json!({"first_failed_id":old,"new_id":fresh,"submissions":2,"wire_manages":1,"phase":"Ready","seconds":start.elapsed().as_secs_f64()}));
        // The exact admission witness becomes invalid immediately on owner shutdown.
        client.shutdown();let(tx,_)=mpsc::sync_channel(1);assert!(native::bound(&client,39599,tx,Instant::now()+Duration::from_secs(10),current.key).is_err());
        native::event("retired_witness_refused",serde_json::json!({"request":39599,"no_new_launch":true}));
    }));
    native::release();client.shutdown();let end=Instant::now()+Duration::from_secs(4);
    while client.metrics().pid!=0||client.metrics().opening {assert!(Instant::now()<end);std::thread::park_timeout(Duration::from_millis(5));}
    std::thread::park_timeout(Duration::from_millis(100));native::event("closed",serde_json::json!({"pid":client.metrics().pid,"opening":client.metrics().opening,"business_panicked":result.is_err()}));
    if let Err(e)=result{std::panic::resume_unwind(e);}
}
