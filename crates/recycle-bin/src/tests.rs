use crate::*;
use fm_contracts::{Cancel, FileId, LoadState, OperationResult};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

fn ticket() -> RecycleTicket {
    RecycleTicket {
        session: 3,
        generation: 7,
        operation: 91,
    }
}
fn id(number: u64) -> RecycleIdentity {
    RecycleIdentity {
        parsing_name: format!("shell-mock-{number}").encode_utf16().collect(),
        file_id: FileId {
            volume: 1,
            object: number,
        },
        deleted_filetime: 132_000_000_000_000_000 + number,
        original_path: std::path::PathBuf::from("E:\\isolated-mock\\same-name.txt"),
    }
}
fn entry(number: u64) -> RecycleEntry {
    let id = id(number);
    RecycleEntry {
        original_path: Some(id.original_path.clone()),
        deleted_filetime: Some(id.deleted_filetime),
        identity: Some(id),
        name: "same-name.txt".into(),
        size: Some(17),
        directory: Some(false),
        errors: vec![],
    }
}
#[derive(Clone, Default)]
struct State {
    entries: Vec<RecycleEntry>,
    restored: Vec<RecycleIdentity>,
    failures: Vec<(RecycleIdentity, Failure)>,
    after_restore_cancel: Option<Cancel>,
    enum_failure: Option<Failure>,
    emptied: usize,
    enumerated: usize,
}
struct Mock(Arc<Mutex<State>>);
impl Provider for Mock {
    fn enumerate(
        &mut self,
        cancel: &Cancel,
        emit: &mut dyn FnMut(RecycleEntry) -> bool,
    ) -> Result<(), Failure> {
        let state = self.0.lock().unwrap().clone();
        for entry in state.entries {
            if cancel.is_cancelled() {
                return Err(Failure::new(ErrorKind::Cancelled, "Mock cancelled"));
            }
            self.0.lock().unwrap().enumerated += 1;
            if !emit(entry) {
                return Ok(());
            }
        }
        match state.enum_failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
    fn restore(
        &mut self,
        selected: &RecycleIdentity,
        cancel: &Cancel,
        progress: &mut dyn FnMut(),
    ) -> RestoreItemReport {
        progress();
        let mut state = self.0.lock().unwrap();
        let error = if cancel.is_cancelled() {
            Some(Failure::new(ErrorKind::Cancelled, "Mock cancelled"))
        } else if !state
            .entries
            .iter()
            .any(|e| e.identity.as_ref() == Some(selected))
        {
            Some(Failure::new(
                ErrorKind::StaleIdentity,
                "Exact identity not found",
            ))
        } else {
            state
                .failures
                .iter()
                .find(|(id, _)| id == selected)
                .map(|(_, error)| error.clone())
        };
        let result = match &error {
            Some(error) if error.kind == ErrorKind::OutcomeUnknown => {
                OperationResult::OutcomeUnknown {
                    message: error.message.clone(),
                }
            }
            Some(error) => OperationResult::Failed {
                message: error.message.clone(),
                published: None,
                source_retained: true,
            },
            None => {
                state.restored.push(selected.clone());
                state
                    .entries
                    .retain(|e| e.identity.as_ref() != Some(selected));
                if let Some(cancel) = &state.after_restore_cancel {
                    cancel.cancel();
                }
                OperationResult::Complete {
                    destination: selected.original_path.clone(),
                    source_removed: true,
                }
            }
        };
        RestoreItemReport {
            identity: selected.clone(),
            result,
            error,
        }
    }
    fn empty_confirmed(&mut self, _: EmptyScope, cancel: &Cancel) -> Result<(), Failure> {
        if cancel.is_cancelled() {
            return Err(Failure::new(ErrorKind::Cancelled, "Mock cancelled"));
        }
        self.0.lock().unwrap().emptied += 1;
        Ok(())
    }
}
fn service(state: State) -> (RecycleService, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(state));
    let provider = state.clone();
    (
        RecycleService::with_provider(move || Ok(Box::new(Mock(provider.clone()))), || {}),
        state,
    )
}
fn collect(job: &RecycleJob) -> Vec<RecycleEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = vec![];
    loop {
        assert!(Instant::now() < deadline, "worker did not finish");
        if let Some(event) = job.wait_next(Duration::from_millis(20)) {
            assert_eq!(event.ticket(), ticket());
            let terminal = event.terminal();
            events.push(event);
            if terminal {
                return events;
            }
        }
    }
}
fn restore_items(events: &[RecycleEvent]) -> &[RestoreItemReport] {
    match events.last().unwrap() {
        RecycleEvent::Restored { items, .. } => items,
        other => panic!("unexpected {other:?}"),
    }
}
#[test]
fn lists_in_bounded_batches_with_generation_and_shared_progress() {
    let (service, _) = service(State {
        entries: (0..150).map(entry).collect(),
        ..State::default()
    });
    let events = collect(
        &service
            .list(ticket(), &Cancel::default(), MAX_ENTRIES)
            .unwrap(),
    );
    let batches: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            RecycleEvent::Entries { entries, .. } => Some(entries),
            _ => None,
        })
        .collect();
    assert_eq!(batches.iter().map(|b| b.len()).sum::<usize>(), 150);
    assert!(batches.iter().all(|b| b.len() <= 64));
    assert!(events.iter().any(|e| matches!(e, RecycleEvent::Progress {progress, ..} if progress.operation == 91 && progress.total_bytes == 0)));
    assert!(matches!(
        events.last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Complete,
            count: 150,
            ..
        })
    ));
}
#[test]
fn empty_is_distinct_from_failed_or_incomplete_metadata() {
    let (empty, _) = service(State::default());
    assert!(matches!(
        collect(&empty.list(ticket(), &Cancel::default(), 10).unwrap()).last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Empty,
            ..
        })
    ));
    let (denied, _) = service(State {
        enum_failure: Some(Failure::new(ErrorKind::Permission, "Access denied")),
        ..State::default()
    });
    assert!(matches!(
        collect(&denied.list(ticket(), &Cancel::default(), 10).unwrap()).last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Failed(_),
            error: Some(Failure {
                kind: ErrorKind::Permission,
                ..
            }),
            ..
        })
    ));
    let mut row = entry(1);
    row.size = None;
    row.identity = None;
    row.errors.push(Failure::new(
        ErrorKind::Metadata,
        "Missing original location",
    ));
    let (partial, _) = service(State {
        entries: vec![row],
        ..State::default()
    });
    let events = collect(&partial.list(ticket(), &Cancel::default(), 10).unwrap());
    assert!(matches!(
        events.last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Partial(_),
            ..
        })
    ));
    assert!(events.iter().any(|e| matches!(e, RecycleEvent::Entries {entries, ..} if entries[0].identity.is_none() && entries[0].size.is_none())));
}
#[test]
fn reports_partial_enumeration_and_budget_without_claiming_complete() {
    let (partial, _) = service(State {
        entries: vec![entry(1)],
        enum_failure: Some(Failure::new(ErrorKind::Provider, "Provider disconnected")),
        ..State::default()
    });
    assert!(matches!(
        collect(&partial.list(ticket(), &Cancel::default(), 10).unwrap()).last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Partial(_),
            count: 1,
            ..
        })
    ));
    let (limited, _) = service(State {
        entries: (0..12).map(entry).collect(),
        ..State::default()
    });
    assert!(matches!(
        collect(&limited.list(ticket(), &Cancel::default(), 10).unwrap()).last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Partial(_),
            count: 10,
            error: Some(Failure {
                kind: ErrorKind::Limit,
                ..
            }),
            ..
        })
    ));
}
#[test]
fn pre_cancelled_restore_reports_every_selected_identity_without_provider_access() {
    let calls = Arc::new(AtomicUsize::new(0));
    let factory_calls = calls.clone();
    let service = RecycleService::with_provider(
        move || {
            factory_calls.fetch_add(1, Ordering::Relaxed);
            panic!("must not construct provider")
        },
        || {},
    );
    let cancel = Cancel::default();
    cancel.cancel();
    let events = collect(
        &service
            .restore(
                ticket(),
                &cancel,
                RestoreRequest {
                    schema: SCHEMA,
                    selected: vec![id(1), id(2)],
                },
            )
            .unwrap(),
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert!(
        restore_items(&events)
            .iter()
            .all(|r| matches!(r.result, OperationResult::Cancelled))
    );
}
#[test]
fn restores_only_selected_generation_with_duplicate_original_paths() {
    let (service, state) = service(State {
        entries: vec![entry(1), entry(2)],
        ..State::default()
    });
    let events = collect(
        &service
            .restore(
                ticket(),
                &Cancel::default(),
                RestoreRequest {
                    schema: SCHEMA,
                    selected: vec![id(2)],
                },
            )
            .unwrap(),
    );
    assert!(matches!(
        restore_items(&events)[0].result,
        OperationResult::Complete {
            source_removed: true,
            ..
        }
    ));
    assert_eq!(state.lock().unwrap().restored, vec![id(2)]);
    assert_eq!(state.lock().unwrap().entries[0].identity, Some(id(1)));
}
#[test]
fn missing_or_replaced_generation_never_falls_back_to_original_name() {
    let mut replaced = entry(1);
    replaced.identity.as_mut().unwrap().deleted_filetime += 1;
    let (service, state) = service(State {
        entries: vec![replaced],
        ..State::default()
    });
    let events = collect(
        &service
            .restore(
                ticket(),
                &Cancel::default(),
                RestoreRequest {
                    schema: SCHEMA,
                    selected: vec![id(1)],
                },
            )
            .unwrap(),
    );
    assert_eq!(
        restore_items(&events)[0].error.as_ref().unwrap().kind,
        ErrorKind::StaleIdentity
    );
    assert!(state.lock().unwrap().restored.is_empty());
}
#[test]
fn conflict_permission_and_uncertain_outcomes_are_preserved_per_item() {
    let failures = [
        (1, ErrorKind::Conflict),
        (2, ErrorKind::Permission),
        (3, ErrorKind::OutcomeUnknown),
    ]
    .into_iter()
    .map(|(n, kind)| {
        (
            id(n),
            Failure {
                kind,
                message: format!("{kind:?}"),
                hresult: Some(-1),
            },
        )
    })
    .collect();
    let (service, state) = service(State {
        entries: (1..=3).map(entry).collect(),
        failures,
        ..State::default()
    });
    let events = collect(
        &service
            .restore(
                ticket(),
                &Cancel::default(),
                RestoreRequest {
                    schema: SCHEMA,
                    selected: (1..=3).map(id).collect(),
                },
            )
            .unwrap(),
    );
    let items = restore_items(&events);
    assert_eq!(items[0].error.as_ref().unwrap().kind, ErrorKind::Conflict);
    assert_eq!(items[1].error.as_ref().unwrap().kind, ErrorKind::Permission);
    assert!(matches!(
        items[2].result,
        OperationResult::OutcomeUnknown { .. }
    ));
    assert!(
        items
            .iter()
            .all(|r| r.error.as_ref().unwrap().hresult == Some(-1))
    );
    assert!(state.lock().unwrap().restored.is_empty());
}
#[test]
fn cancellation_keeps_completed_item_and_reports_every_unattempted_item() {
    let cancel = Cancel::default();
    let (service, state) = service(State {
        entries: (1..=3).map(entry).collect(),
        after_restore_cancel: Some(cancel.clone()),
        ..State::default()
    });
    let events = collect(
        &service
            .restore(
                ticket(),
                &cancel,
                RestoreRequest {
                    schema: SCHEMA,
                    selected: (1..=3).map(id).collect(),
                },
            )
            .unwrap(),
    );
    let items = restore_items(&events);
    assert_eq!(items.len(), 3);
    assert!(matches!(items[0].result, OperationResult::Complete { .. }));
    assert!(
        items[1..]
            .iter()
            .all(|r| matches!(r.result, OperationResult::Cancelled))
    );
    assert_eq!(state.lock().unwrap().restored.len(), 1);
}
#[test]
fn cancellation_unblocks_full_mailbox_without_dropping_terminal() {
    let (service, state) = service(State {
        entries: (0..10_000).map(entry).collect(),
        ..State::default()
    });
    let job = service
        .list(ticket(), &Cancel::default(), MAX_ENTRIES)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.lock().unwrap().enumerated < 576 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(
        state.lock().unwrap().enumerated,
        576,
        "worker must be blocked at eight queued batches"
    );
    job.cancel();
    assert!(matches!(
        collect(&job).last(),
        Some(RecycleEvent::Listed {
            state: LoadState::Cancelled,
            ..
        })
    ));
}
#[test]
fn busy_gate_serializes_pages_and_factory_panic_has_a_terminal() {
    let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let worker_entered = entered.clone();
    let worker_gate = gate.clone();
    let service = RecycleService::with_provider(
        move || {
            *worker_entered.0.lock().unwrap() = true;
            worker_entered.1.notify_all();
            let _guard = worker_gate
                .1
                .wait_while(worker_gate.0.lock().unwrap(), |ready| !*ready)
                .unwrap();
            panic!("mock factory failure")
        },
        || {},
    );
    let job = service.list(ticket(), &Cancel::default(), 1).unwrap();
    let (_guard, timeout) = entered
        .1
        .wait_timeout_while(entered.0.lock().unwrap(), Duration::from_secs(2), |v| !*v)
        .unwrap();
    assert!(!timeout.timed_out());
    assert!(matches!(
        service.list(ticket(), &Cancel::default(), 1),
        Err(Failure {
            kind: ErrorKind::Busy,
            ..
        })
    ));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert!(matches!(
        collect(&job).last(),
        Some(RecycleEvent::Failed {
            error: Failure {
                kind: ErrorKind::OutcomeUnknown,
                ..
            },
            ..
        })
    ));
}
#[test]
fn rejects_invalid_selection_before_worker_and_serializes_non_unicode_identity() {
    let (service, _) = service(State::default());
    assert!(
        service
            .restore(
                ticket(),
                &Cancel::default(),
                RestoreRequest {
                    schema: SCHEMA,
                    selected: vec![id(1), id(1)]
                }
            )
            .is_err()
    );
    assert!(
        service
            .restore(
                ticket(),
                &Cancel::default(),
                RestoreRequest {
                    schema: 999,
                    selected: vec![id(1)]
                }
            )
            .is_err()
    );
    let mut identity = id(1);
    identity.parsing_name.push(0xd800);
    let roundtrip: RecycleIdentity =
        serde_json::from_str(&serde_json::to_string(&identity).unwrap()).unwrap();
    assert_eq!(identity, roundtrip);
}
#[test]
fn emptying_requires_an_explicit_consumed_token_and_is_only_mocked() {
    assert!(
        EmptyConfirmation::after_explicit_user_confirmation(
            EmptyScope::CurrentUserAllDrives,
            false
        )
        .is_err()
    );
    let (service, state) = service(State::default());
    let confirmation =
        EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives, true)
            .unwrap();
    let events = collect(
        &service
            .empty_after_confirmation(ticket(), &Cancel::default(), confirmation)
            .unwrap(),
    );
    assert!(matches!(
        events.last(),
        Some(RecycleEvent::EmptyFinished { error: None, .. })
    ));
    assert_eq!(state.lock().unwrap().emptied, 1);
}

#[test]
fn empty_host_serializes_mock_job_and_publishes_terminal_refresh() {
    let (service,state)=service(State::default());
    let parent=Cancel::default();let mut host=RecycleBinHost::new(service,41,&parent);
    let token=||EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
    assert_eq!(host.start_empty(true,10,token()).unwrap_err().kind,ErrorKind::Busy);
    let ticket=host.start_empty(false,11,token()).unwrap();
    assert!(host.page().running);assert!(host.is_busy());
    assert_eq!(host.start_empty(false,12,token()).unwrap_err().kind,ErrorKind::Busy);
    let deadline=Instant::now()+Duration::from_secs(3);
    loop {
        let update=host.pump(8);
        if let Some(terminal)=update.terminal {
            assert_eq!(terminal,ticket);assert!(update.refresh.recycle_bin);
            assert!(!update.refresh.outcome_unknown);assert!(update.errors.is_empty());break;
        }
        assert!(Instant::now()<deadline);std::thread::park_timeout(Duration::from_millis(5));
    }
    assert!(!host.page().running);assert_eq!(host.page().load,LoadState::Empty);
    assert_eq!(state.lock().unwrap().emptied,1);
    assert!(host.pump(8).terminal.is_none());
}

#[test]
fn empty_host_cancelled_session_never_invokes_the_mock_provider() {
    let (service,state)=service(State::default());let parent=Cancel::default();parent.cancel();
    let mut host=RecycleBinHost::new(service,42,&parent);
    let token=EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
    assert_eq!(host.start_empty(false,13,token).unwrap_err().kind,ErrorKind::Cancelled);
    assert_eq!(state.lock().unwrap().emptied,0);assert!(host.pump(8).terminal.is_none());
}

#[test]
fn empty_host_running_mock_cancels_then_drains_terminal_and_refresh() {
    use std::sync::atomic::AtomicBool;
    struct BlockingEmpty(Arc<AtomicBool>);
    impl Provider for BlockingEmpty {
        fn enumerate(&mut self,_:&Cancel,_:&mut dyn FnMut(RecycleEntry)->bool)->Result<(),Failure>{Ok(())}
        fn restore(&mut self,_:&RecycleIdentity,_:&Cancel,_:&mut dyn FnMut())->RestoreItemReport{unreachable!("Mock empty test cannot restore")}
        fn empty_confirmed(&mut self,_:EmptyScope,cancel:&Cancel)->Result<(),Failure>{
            self.0.store(true,Ordering::SeqCst);let deadline=Instant::now()+Duration::from_secs(3);
            while !cancel.is_cancelled(){assert!(Instant::now()<deadline);std::thread::park_timeout(Duration::from_millis(5));}
            Err(Failure::new(ErrorKind::Cancelled,"Owned mock cancelled before any deletion"))
        }
    }
    let entered=Arc::new(AtomicBool::new(false));let worker=entered.clone();
    let service=RecycleService::with_provider(move||Ok(Box::new(BlockingEmpty(worker.clone()))),||{});
    let mut host=RecycleBinHost::new(service,43,&Cancel::default());
    let token=EmptyConfirmation::after_explicit_user_confirmation(EmptyScope::CurrentUserAllDrives,true).unwrap();
    let ticket=host.start_empty(false,14,token).unwrap();let deadline=Instant::now()+Duration::from_secs(3);
    while !entered.load(Ordering::SeqCst){assert!(Instant::now()<deadline);std::thread::park_timeout(Duration::from_millis(5));}
    host.cancel();
    loop {
        let update=host.pump(8);
        if update.terminal==Some(ticket){
            assert!(update.refresh.recycle_bin);assert!(update.refresh.outcome_unknown);
            assert_eq!(update.errors[0].kind,ErrorKind::Cancelled);assert!(!host.page().running);break;
        }
        assert!(Instant::now()<deadline);std::thread::park_timeout(Duration::from_millis(5));
    }
}

#[test]
fn page_rejects_old_generation_and_captures_selected_id_in_visible_order() {
    let mut page = RecyclePageState::default();
    page.begin_list(ticket());
    assert!(page.apply(RecycleEvent::Entries {
        ticket: ticket(),
        entries: vec![entry(2), entry(1)]
    }));
    let old = RecycleTicket {
        generation: 6,
        ..ticket()
    };
    assert!(!page.apply(RecycleEvent::Listed {
        ticket: old,
        state: LoadState::Empty,
        count: 0,
        error: None
    }));
    assert!(page.running);
    assert!(!page.select(&id(2), true));
    page.apply(RecycleEvent::Listed {
        ticket: ticket(),
        state: LoadState::Complete,
        count: 2,
        error: None,
    });
    assert!(page.select(&id(1), true));
    assert!(page.select(&id(2), true));
    assert_eq!(page.restore_request().unwrap().selected, vec![id(2), id(1)]);
    page.begin_restore(ticket());
    page.apply(RecycleEvent::Restored {
        ticket: ticket(),
        items: vec![RestoreItemReport {
            identity: id(2),
            result: OperationResult::Complete {
                destination: id(2).original_path,
                source_removed: true,
            },
            error: None,
        }],
    });
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.restore_request().unwrap().selected, vec![id(1)]);
}

#[test]
fn dropping_job_cancels_worker_and_retains_gate_until_provider_returns() {
    let entered = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
    let worker_entered = entered.clone();
    let worker_gate = gate.clone();
    let service = RecycleService::with_provider(
        move || {
            *worker_entered.0.lock().unwrap() = true;
            worker_entered.1.notify_all();
            let _guard = worker_gate
                .1
                .wait_while(worker_gate.0.lock().unwrap(), |ready| !*ready)
                .unwrap();
            Ok(Box::new(Mock(Arc::new(Mutex::new(State::default())))))
        },
        || {},
    );
    let job = service.list(ticket(), &Cancel::default(), 1).unwrap();
    let (_guard, timeout) = entered
        .1
        .wait_timeout_while(entered.0.lock().unwrap(), Duration::from_secs(2), |v| !*v)
        .unwrap();
    assert!(!timeout.timed_out());
    let cancel = job.cancellation();
    let start = Instant::now();
    drop(job);
    assert!(start.elapsed() < Duration::from_millis(100));
    assert!(cancel.is_cancelled());
    assert!(service.is_busy());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let deadline = Instant::now() + Duration::from_secs(2);
    while service.is_busy() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(!service.is_busy());
}

#[test]
fn streaming_100k_mock_rows_keeps_delivery_bounded() {
    struct Generated;
    impl Provider for Generated {
        fn enumerate(
            &mut self,
            cancel: &Cancel,
            emit: &mut dyn FnMut(RecycleEntry) -> bool,
        ) -> Result<(), Failure> {
            for number in 0..100_000 {
                if cancel.is_cancelled() || !emit(entry(number)) {
                    break;
                }
            }
            Ok(())
        }
        fn restore(
            &mut self,
            _: &RecycleIdentity,
            _: &Cancel,
            _: &mut dyn FnMut(),
        ) -> RestoreItemReport {
            panic!("not used")
        }
        fn empty_confirmed(&mut self, _: EmptyScope, _: &Cancel) -> Result<(), Failure> {
            panic!("not used")
        }
    }
    let service = RecycleService::with_provider(|| Ok(Box::new(Generated)), || {});
    let start = Instant::now();
    let job = service
        .list(ticket(), &Cancel::default(), MAX_ENTRIES)
        .unwrap();
    let mut rows = 0;
    loop {
        assert!(start.elapsed() < Duration::from_secs(20));
        match job.wait_next(Duration::from_millis(20)) {
            Some(RecycleEvent::Entries { entries, .. }) => {
                assert!(entries.len() <= 64);
                rows += entries.len();
            }
            Some(RecycleEvent::Listed {
                state: LoadState::Complete,
                count: 100_000,
                ..
            }) => break,
            Some(e) if e.terminal() => panic!("Unexpected {e:?}"),
            _ => (),
        }
    }
    assert_eq!(rows, 100_000);
    println!(
        "mock_stream rows=100000 elapsed_ms={} mailbox_rows_max=512 batch_rows_max=64",
        start.elapsed().as_millis()
    );
}
