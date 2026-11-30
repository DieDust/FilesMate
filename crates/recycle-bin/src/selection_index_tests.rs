//! Deterministic cursor-only mocks: counts describe lookup work, not Windows timings.
use crate::selection_index::resolve_selection;
use crate::*;
use fm_contracts::{Cancel, FileId, OperationResult};
use std::cell::Cell;

fn identity(index: usize) -> RecycleIdentity {
    RecycleIdentity {
        parsing_name: format!("shell:{index}").encode_utf16().collect(),
        file_id: FileId {
            volume: 1,
            object: index as u64 + 1,
        },
        deleted_filetime: index as u64 + 1,
        original_path: std::env::temp_dir().join(format!("mock-{index}.txt")),
    }
}

#[test]
fn streaming_batch_lookup_counts_one_scan_for_all_selection_sizes() {
    for n in [10_000, 100_000] {
        for k in [1, 8, 256] {
            // Only the explicit selection is retained; cursor synthesizes one
            // namespace object at a time, never an N-entry Vec or HashMap.
            let positions: Vec<_> = (0..k).map(|i| n - k + i).collect();
            let selected: Vec<_> = positions.iter().copied().map(identity).collect();
            let cursor = Cell::new(0usize);
            let metadata_calls = Cell::new(0usize);
            let mut index = resolve_selection(
                &selected,
                &Cancel::default(),
                n,
                &mut || {
                    let row = cursor.get();
                    if row == n {
                        return Ok(None);
                    }
                    cursor.set(row + 1);
                    Ok(Some((format!("shell:{row}").encode_utf16().collect(), row)))
                },
                &mut |row| {
                    metadata_calls.set(metadata_calls.get() + 1);
                    Ok((identity(row), row))
                },
                &mut || {},
            )
            .unwrap();
            assert_eq!(index.stats.scans, 1);
            assert_eq!(index.stats.visited, n);
            assert!(index.stats.visited <= n);
            assert_eq!(index.stats.metadata_sets, k);
            assert_eq!(metadata_calls.get(), k);
            assert_eq!(index.stats.selected, k);
            assert_eq!(index.stats.matched, k);
            assert_eq!(index.stats.cache_peak, k);
            assert!(index.stats.cache_peak <= 256);
            let old_visits: usize = positions.iter().map(|position| position + 1).sum();
            assert_eq!(old_visits, k * n - k * (k - 1) / 2);
            println!(
                "mock-count n={n} k={k} batch_scans=1 batch_visits={} metadata_sets={} cache_peak={} old_scans={k} old_visits={old_visits}",
                index.stats.visited, index.stats.metadata_sets, index.stats.cache_peak
            );
            for (id, position) in selected.iter().zip(&positions) {
                assert_eq!(index.take(id).unwrap(), *position);
                assert_eq!(index.take(id).unwrap_err().kind, ErrorKind::InvalidRequest);
            }
            assert_eq!(cursor.get(), n, "consuming candidates must not rescan");
            assert_eq!(metadata_calls.get(), k);
        }
    }
}

#[test]
fn shared_parsing_name_requires_complete_generation_identity() {
    let observed = identity(1);
    let mut file = observed.clone();
    file.file_id.object += 100;
    let mut date = observed.clone();
    date.deleted_filetime += 100;
    let mut path = observed.clone();
    path.original_path = std::env::temp_dir().join("different-original.txt");
    let selected = vec![observed.clone(), file.clone(), date.clone(), path.clone()];
    let mut emitted = false;
    let mut index = resolve_selection(
        &selected,
        &Cancel::default(),
        10,
        &mut || {
            if emitted {
                Ok(None)
            } else {
                emitted = true;
                Ok(Some((observed.parsing_name.clone(), ())))
            }
        },
        &mut |_| Ok((observed.clone(), 42usize)),
        &mut || {},
    )
    .unwrap();
    assert_eq!(index.stats.metadata_sets, 1);
    assert_eq!(index.stats.matched, 1);
    assert_eq!(index.take(&observed).unwrap(), 42);
    for changed in [file, date, path] {
        assert_eq!(
            index.take(&changed).unwrap_err().kind,
            ErrorKind::StaleIdentity
        );
    }
}

#[test]
fn same_original_path_and_filename_never_fall_back_to_a_different_shell_name() {
    let selected = identity(1);
    let mut other = selected.clone();
    other.parsing_name = vec![99];
    let mut emitted = false;
    let metadata_calls = Cell::new(0);
    let mut index = resolve_selection(
        std::slice::from_ref(&selected),
        &Cancel::default(),
        10,
        &mut || {
            if emitted {
                Ok(None)
            } else {
                emitted = true;
                Ok(Some((other.parsing_name.clone(), ())))
            }
        },
        &mut |_| {
            metadata_calls.set(metadata_calls.get() + 1);
            Ok((other.clone(), ()))
        },
        &mut || {},
    )
    .unwrap();
    assert_eq!(metadata_calls.get(), 0);
    assert_eq!(
        index.take(&selected).unwrap_err().kind,
        ErrorKind::StaleIdentity
    );
}

#[test]
fn incomplete_lookup_preserves_verified_match_and_marks_unresolved_item() {
    for expected in [ErrorKind::Limit, ErrorKind::Provider] {
        let selected = vec![identity(0), identity(9)];
        let cursor = Cell::new(0);
        let mut index = resolve_selection(
            &selected,
            &Cancel::default(),
            2,
            &mut || {
                let row = cursor.get();
                if row == 1 && expected == ErrorKind::Provider {
                    return Err(Failure::new(
                        ErrorKind::Provider,
                        "mock partial enumeration",
                    ));
                }
                cursor.set(row + 1);
                Ok(Some((identity(row).parsing_name, row)))
            },
            &mut |row| Ok((identity(row), row)),
            &mut || {},
        )
        .unwrap();
        assert_eq!(index.take(&selected[0]).unwrap(), 0);
        assert_eq!(index.take(&selected[1]).unwrap_err().kind, expected);
        let visits = cursor.get();
        assert_eq!(
            index.take(&selected[1]).unwrap_err().kind,
            ErrorKind::InvalidRequest
        );
        assert_eq!(cursor.get(), visits);
        assert!(index.stats.visited <= 2);
    }
}

#[test]
fn cancellation_invalidates_even_previously_verified_candidates() {
    let selected = vec![identity(0), identity(9)];
    let cancel = Cancel::default();
    let cursor = Cell::new(0usize);
    let mut index = resolve_selection(
        &selected,
        &cancel,
        10,
        &mut || {
            let row = cursor.get();
            cursor.set(row + 1);
            Ok(Some((identity(row).parsing_name, row)))
        },
        &mut |row| {
            cancel.cancel();
            Ok((identity(row), row))
        },
        &mut || {},
    )
    .unwrap();
    assert_eq!(index.stats.matched, 0);
    assert_eq!(cursor.get(), 1);
    for id in &selected {
        assert_eq!(index.take(id).unwrap_err().kind, ErrorKind::Cancelled);
    }
    assert_eq!(cursor.get(), 1);
}

#[test]
fn invalid_limits_reject_before_namespace_or_metadata_access() {
    for limit in [0, MAX_ENTRIES + 1] {
        let result = resolve_selection(
            &[identity(0)],
            &Cancel::default(),
            limit,
            &mut || -> Result<Option<(Vec<u16>, usize)>, Failure> {
                panic!("invalid request scanned")
            },
            &mut |_| -> Result<(RecycleIdentity, usize), Failure> {
                panic!("invalid request read metadata")
            },
            &mut || {},
        );
        assert!(matches!(
            result,
            Err(Failure {
                kind: ErrorKind::InvalidRequest,
                ..
            })
        ));
    }
}

#[test]
fn candidate_metadata_failure_keeps_typed_diagnostic_without_name_fallback() {
    let selected = identity(0);
    let mut emitted = false;
    let mut failure = Failure::new(ErrorKind::Permission, "mock metadata denied");
    failure.hresult = Some(-2147024891);
    let mut index = resolve_selection(
        std::slice::from_ref(&selected),
        &Cancel::default(),
        10,
        &mut || {
            if emitted {
                Ok(None)
            } else {
                emitted = true;
                Ok(Some((selected.parsing_name.clone(), ())))
            }
        },
        &mut |_| -> Result<(RecycleIdentity, usize), Failure> { Err(failure.clone()) },
        &mut || {},
    )
    .unwrap();
    assert_eq!(index.stats.metadata_sets, 1);
    assert_eq!(index.stats.matched, 0);
    assert_eq!(index.take(&selected).unwrap_err(), failure);
    assert_eq!(
        index.take(&selected).unwrap_err().kind,
        ErrorKind::InvalidRequest
    );
}

#[test]
fn typed_cursor_cancellation_invalidates_cached_match_without_cancel_token() {
    let selected = vec![identity(0), identity(1), identity(2)];
    let cancel = Cancel::default();
    let calls = Cell::new(0usize);
    let metadata_calls = Cell::new(0usize);
    let mut cancellation = Failure::new(ErrorKind::Cancelled, "mock cursor cancellation");
    cancellation.hresult = Some(-2147023673);
    let mut index = resolve_selection(
        &selected,
        &cancel,
        10,
        &mut || {
            let call = calls.get();
            calls.set(call + 1);
            if call == 0 {
                Ok(Some((identity(0).parsing_name, 0)))
            } else {
                Err(cancellation.clone())
            }
        },
        &mut |row| {
            metadata_calls.set(metadata_calls.get() + 1);
            Ok((identity(row), row))
        },
        &mut || {},
    )
    .unwrap();
    assert!(!cancel.is_cancelled());
    assert_eq!(calls.get(), 2);
    assert_eq!(metadata_calls.get(), 1);
    assert_eq!(index.stats.visited, 1);
    assert_eq!(index.stats.matched, 0);
    for id in &selected {
        assert_eq!(index.take(id).unwrap_err(), cancellation);
    }
    assert_eq!(calls.get(), 2, "consumption must not restart cursor");
}

#[test]
fn typed_metadata_cancellation_invalidates_all_candidates_and_stops_scan() {
    let selected = vec![identity(0), identity(1), identity(2)];
    let cancel = Cancel::default();
    let cursor = Cell::new(0usize);
    let metadata_calls = Cell::new(0usize);
    let mut cancellation = Failure::new(ErrorKind::Cancelled, "mock metadata cancellation");
    cancellation.hresult = Some(-2147023673);
    let mut index = resolve_selection(
        &selected,
        &cancel,
        10,
        &mut || {
            let row = cursor.get();
            cursor.set(row + 1);
            assert!(row < 2, "typed metadata cancellation must stop enumeration");
            Ok(Some((identity(row).parsing_name, row)))
        },
        &mut |row| {
            metadata_calls.set(metadata_calls.get() + 1);
            if row == 1 {
                Err(cancellation.clone())
            } else {
                Ok((identity(row), row))
            }
        },
        &mut || {},
    )
    .unwrap();
    assert!(!cancel.is_cancelled());
    assert_eq!(cursor.get(), 2);
    assert_eq!(metadata_calls.get(), 2);
    assert_eq!(index.stats.visited, 2);
    assert_eq!(index.stats.matched, 0);
    for id in &selected {
        assert_eq!(index.take(id).unwrap_err(), cancellation);
    }
    assert_eq!(cursor.get(), 2);
}

#[derive(Clone, Copy)]
enum Change {
    Replaced,
    Deleted,
    Permission,
    PrepareFailure,
    PrepareCancelled,
}
struct FreshProvider {
    change: Change,
    prepared: Option<crate::selection_index::SelectionIndex<RecycleIdentity>>,
    current: Option<RecycleIdentity>,
    permission: bool,
    prepares: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    mutations: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl Provider for FreshProvider {
    fn enumerate(
        &mut self,
        _: &Cancel,
        _: &mut dyn FnMut(RecycleEntry) -> bool,
    ) -> Result<(), Failure> {
        panic!("restore test must not enumerate through list API")
    }
    fn prepare_restore(
        &mut self,
        selected: &[RecycleIdentity],
        cancel: &Cancel,
        _: &mut dyn FnMut(),
    ) -> Result<(), Failure> {
        use std::sync::atomic::Ordering;
        self.prepares.fetch_add(1, Ordering::Relaxed);
        match self.change {
            Change::PrepareFailure => {
                return Err(Failure::new(ErrorKind::Permission, "mock batch permission"));
            }
            Change::PrepareCancelled => {
                return Err(Failure::new(ErrorKind::Cancelled, "mock batch cancelled"));
            }
            _ => {}
        }
        let observed = selected[0].clone();
        let mut emitted = false;
        self.prepared = Some(resolve_selection(
            selected,
            cancel,
            10,
            &mut || {
                if emitted {
                    Ok(None)
                } else {
                    emitted = true;
                    Ok(Some((observed.parsing_name.clone(), observed.clone())))
                }
            },
            &mut |id: RecycleIdentity| Ok((id.clone(), id)),
            &mut || {},
        )?);
        self.current = Some(observed);
        // Simulate an external change after preparation and before mutation.
        match self.change {
            Change::Replaced => self.current.as_mut().unwrap().file_id.object += 1,
            Change::Deleted => self.current = None,
            Change::Permission => self.permission = false,
            _ => {}
        }
        Ok(())
    }
    fn restore(
        &mut self,
        selected: &RecycleIdentity,
        _: &Cancel,
        _: &mut dyn FnMut(),
    ) -> RestoreItemReport {
        let cached = self.prepared.as_mut().unwrap().take(selected);
        let error = match cached {
            Err(error) => Some(error),
            Ok(candidate) if self.current.as_ref() != Some(&candidate) => Some(Failure::new(
                ErrorKind::StaleIdentity,
                "mock fresh identity rejected",
            )),
            Ok(_) if !self.permission => Some(Failure::new(
                ErrorKind::Permission,
                "mock fresh permission rejected",
            )),
            Ok(_) => None,
        };
        let result = if let Some(error) = &error {
            OperationResult::OutcomeUnknown {
                message: error.message.clone(),
            }
        } else {
            self.mutations
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            OperationResult::Complete {
                destination: selected.original_path.clone(),
                source_removed: true,
            }
        };
        RestoreItemReport {
            identity: selected.clone(),
            result,
            error,
        }
    }
    fn empty_confirmed(&mut self, _: EmptyScope, _: &Cancel) -> Result<(), Failure> {
        panic!("never empty")
    }
}

fn run_mock_restore(change: Change, count: usize) -> (Vec<RestoreItemReport>, usize, usize) {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::{Duration, Instant},
    };
    let prepares = Arc::new(AtomicUsize::new(0));
    let mutations = Arc::new(AtomicUsize::new(0));
    let worker_prepares = prepares.clone();
    let worker_mutations = mutations.clone();
    let service = RecycleService::with_provider(
        move || {
            Ok(Box::new(FreshProvider {
                change,
                prepared: None,
                current: None,
                permission: true,
                prepares: worker_prepares.clone(),
                mutations: worker_mutations.clone(),
            }))
        },
        || {},
    );
    let selected: Vec<_> = (0..count).map(identity).collect();
    let job = service
        .restore(
            RecycleTicket {
                session: 1,
                generation: 1,
                operation: 1,
            },
            &Cancel::default(),
            RestoreRequest {
                schema: SCHEMA,
                selected,
            },
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        assert!(Instant::now() < deadline, "mock terminal deadline");
        if let Some(event) = job.wait_next(Duration::from_millis(20)) {
            match event {
                RecycleEvent::Restored { items, .. } => {
                    assert!(!service.is_busy());
                    return (
                        items,
                        prepares.load(Ordering::Relaxed),
                        mutations.load(Ordering::Relaxed),
                    );
                }
                event if event.terminal() => panic!("expected per-item terminal, got {event:?}"),
                _ => {}
            }
        }
    }
}

#[test]
fn prepared_candidates_require_fresh_identity_and_permission_before_mutation() {
    for change in [Change::Replaced, Change::Deleted, Change::Permission] {
        let (items, prepares, mutations) = run_mock_restore(change, 1);
        assert_eq!(prepares, 1);
        assert_eq!(mutations, 0);
        assert_eq!(items.len(), 1);
        assert!(matches!(
            items[0].result,
            OperationResult::OutcomeUnknown { .. }
        ));
        let expected = if matches!(change, Change::Permission) {
            ErrorKind::Permission
        } else {
            ErrorKind::StaleIdentity
        };
        assert_eq!(items[0].error.as_ref().unwrap().kind, expected);
    }
}

#[test]
fn batch_prepare_failure_has_typed_terminal_for_every_selected_identity() {
    for count in [1, 8, 256] {
        for change in [Change::PrepareFailure, Change::PrepareCancelled] {
            let (items, prepares, mutations) = run_mock_restore(change, count);
            assert_eq!(prepares, 1);
            assert_eq!(mutations, 0);
            assert_eq!(items.len(), count);
            for (row, item) in items.iter().enumerate() {
                assert_eq!(item.identity, identity(row));
                if matches!(change, Change::PrepareCancelled) {
                    assert!(matches!(item.result, OperationResult::Cancelled));
                    assert_eq!(item.error.as_ref().unwrap().kind, ErrorKind::Cancelled);
                } else {
                    assert!(
                        matches!(&item.result, OperationResult::OutcomeUnknown {message} if message.contains("mock batch permission"))
                    );
                    assert_eq!(item.error.as_ref().unwrap().kind, ErrorKind::Permission);
                }
            }
        }
    }
}
