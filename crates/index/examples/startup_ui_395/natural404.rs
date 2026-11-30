// Single natural background capture; no GUI and no business deadline alteration.
fn natural404_time(at:Instant,origin:Instant)->f64 {
    if at>=origin {(at-origin).as_secs_f64()}else{-(origin-at).as_secs_f64()}
}
fn natural404_snapshot(b:&Browser,cx:&Context<Browser>,origin:Instant)->serde_json::Value {
    let t=b.directories.client.0.borrow();
    let mut pending=b.index_management.pending.iter().map(|(id,at)|serde_json::json!({"id":id,"started":natural404_time(*at,origin)})).collect::<Vec<_>>();
    pending.sort_by_key(|v|v["id"].as_u64());
    let sent=t.sent.iter().map(|s|serde_json::json!({"id":s.id,"action":s.action,"deadline":s.deadline.map(|at|natural404_time(at,origin))})).collect::<Vec<_>>();
    let startup=b.directories.client.index_startup().map(|s|{
        let phase=match s.phase {
            IndexStartupPhase::Dormant=>serde_json::json!({"phase":"Dormant"}),
            IndexStartupPhase::Opening{started}=>serde_json::json!({"phase":"Opening","started":natural404_time(started,origin)}),
            IndexStartupPhase::Connected{started,at}=>serde_json::json!({"phase":"Connected","started":natural404_time(started,origin),"at":natural404_time(at,origin)}),
            IndexStartupPhase::Retired=>serde_json::json!({"phase":"Retired"}),
        };serde_json::json!({"client":s.key.client,"generation":s.key.generation,"state":phase})
    });
    serde_json::json!({"phase":format!("{:?}",b.index_management.read_phase),"pending":pending,"sent":sent,"notice":b.index_management.notice.0,"status":b.index_management.status,"can_write":b.index_management.can_write(),"startup":startup,"public_pid":b.directories.client.index_pid(),"opening":b.directories.client.index_opening(),"view":b.index_recovery_view(cx),"settings_category":b.settings_category(cx),"tab_is_settings":b.tabs[0].kind==TabKind::Settings,"notifies":cx.notifies})
}
fn natural_entry404(){
    use std::path::PathBuf;
    native::init();let origin=Instant::now();
    // Existing observer retains its historical hold/release event names, but its
    // wait loop is disabled BEFORE client creation, not after a timed sleep.
    native::release();
    native::event("observer_policy404",serde_json::json!({"natural_new_process":true,"physical_cold_cache_claim":false,"hello_pre_released":true,"injected_delivery_delay_seconds":0,"unix_seconds":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64(),"clock":"real Instant; snapshot times relative to capture origin"}));
    let args:Vec<_>=std::env::args_os().collect();assert_eq!(args.len(),4);
    let cache=PathBuf::from(&args[2]);let worker=PathBuf::from(&args[3]);assert!(cache.is_absolute()&&worker.is_absolute());
    assert_eq!(std::fs::read(cache.join("404-owned.marker")).unwrap(),b"FilesMate404 single natural no-volume Store\n");
    std::fs::OpenOptions::new().create_new(true).write(true).open(cache.join("404-consumed.marker")).unwrap();
    let captured=fm_index::read_scope::ReadScope::private(vec![cache.clone()]).unwrap().binding();
    let fm_index::read_scope::ReadBinding::Private{roots,..}=captured else{unreachable!()};
    let scope=fm_index::read_scope::ReadScope::from_binding(fm_index::read_scope::ReadBinding::InspectStore{version:1,cache:roots[0].clone()}).unwrap();
    native::event("scope404",serde_json::json!({"binding":scope.binding(),"inspect_only":scope.inspect_only(),"volume_allowed":scope.volume_allowed()}));
    assert!(scope.inspect_only()&&!scope.volume_allowed());
    let client=native::Client::start_with_read_scope(cache,worker,None,scope).unwrap();
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let(mut b,mut cx)=fixture();b.directories.client.0.borrow_mut().real=Some(client.clone());
        b.tabs[0].kind=TabKind::Directory;b.index_management.was_visible=false;
        native::event("before_navigation404",natural404_snapshot(&b,&cx,origin));
        b.before_page_activation(&mut cx);
        native::event("after_page_hook404",natural404_snapshot(&b,&cx,origin));
        b.tabs[0].kind=TabKind::Settings;b.tabs[0].workspace_settings=Some(WorkspaceSettings{category:0});
        b.set_settings_category(2,&mut cx);
        native::event("after_category_hook404",natural404_snapshot(&b,&cx,origin));
        b.poll_index_management(&mut cx);
        let mut previous=natural404_snapshot(&b,&cx,origin);
        native::event("first_poll404",previous.clone());
        let first=b.directories.client.0.borrow().sent.first().map(|s|s.id);
        let mut first_terminal=None;let mut observations=0usize;let mut reason="capture_budget_unknown";
        loop {
            observations+=1;let before=previous.clone();
            b.poll_index_management(&mut cx);
            let after=natural404_snapshot(&b,&cx,origin);
            if after!=previous {native::event("caller_state404",serde_json::json!({"sample":observations,"state":after}));}
            if first_terminal.is_none()&&first.is_some_and(|id|!b.index_management.pending.contains_key(&id)) {
                let receipt=serde_json::json!({"first_id":first,"at":origin.elapsed().as_secs_f64(),"before":before,"after":after,"note":"Exact before/after caller state; actor/broker/expiry classification belongs to the recorded streams, not a Ready assumption"});
                native::event("first_terminal404",receipt.clone());first_terminal=Some(receipt);
            }
            previous=after;
            if first_terminal.is_some()&&b.index_management.read_phase==ReadPhase::Ready&&b.index_management.pending.is_empty(){reason="caller_ready";break;}
            if first_terminal.is_some()&&matches!(native::startup(&client).map(|s|s.phase),Some(IndexStartupPhase::Retired)){reason="retired_after_first_terminal";break;}
            if origin.elapsed()>=Duration::from_secs(32){break;}
            std::thread::park_timeout(Duration::from_millis(5));
        }
        // Short unchanged-state observation, not a new Inspect or a retry.
        for _ in 0..4 {b.poll_index_management(&mut cx);std::thread::park_timeout(Duration::from_millis(5));}
        let final_state=natural404_snapshot(&b,&cx,origin);
        native::event("capture_end404",serde_json::json!({"reason":reason,"first_id":first,"first_terminal":first_terminal,"state":final_state,"samples":observations,"at":origin.elapsed().as_secs_f64(),"no_manual_recovery":true}));
        let t=b.directories.client.0.borrow();
        (t.sent.len(),t.sent.iter().all(|s|matches!(s.action,IndexAction::Inspect)))
    }));
    native::event("business_return404",serde_json::json!({"panicked":result.is_err(),"at":origin.elapsed().as_secs_f64()}));
    client.shutdown();let closing=Instant::now();
    while (client.metrics().pid!=0||client.metrics().opening)&&closing.elapsed()<Duration::from_secs(4){std::thread::park_timeout(Duration::from_millis(5));}
    std::thread::park_timeout(Duration::from_millis(100));
    native::event("closed404",serde_json::json!({"public_pid":client.metrics().pid,"opening":client.metrics().opening,"startup":format!("{:?}",native::startup(&client)),"business_panicked":result.is_err(),"at":origin.elapsed().as_secs_f64(),"retained_worker_exit":"independently captured by outer owned Job runner"}));
    let (submissions,only_inspect)=match result{Ok(v)=>v,Err(e)=>std::panic::resume_unwind(e)};
    // These check diagnostic scope, not a requirement that natural startup be slow
    // or successful. Failed/unknown capture remains a truthful permitted outcome.
    assert!((1..=2).contains(&submissions),"unexpected submission count");assert!(only_inspect,"mutation was submitted");
}
