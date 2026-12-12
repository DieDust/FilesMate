//! Isolated GPUI verification suite for Recycle Bin empty behavior.
//! Exercises all 4 scenarios (two files, slow task with live progress, cancel confirmation,
//! and deletion failure) plus external invalidation and reduce_motion using synthetic Providers.
//! Never touches the real Windows Recycle Bin.
use super::*;
use ::core::prelude::v1::test;
use fm_contracts::{Cancel, FileId, LoadState};
use fm_recycle_bin::{
    EmptyProgress, EmptyScope, ErrorKind, Failure, Provider, RecycleEntry, RecycleIdentity,
    RecycleService, RestoreItemReport,
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

struct TempFixture(PathBuf);
impl TempFixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fm-recycle-empty-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("sample")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join("settings")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        Self(dir)
    }
}
impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockState {
    entries: Mutex<Vec<RecycleEntry>>,
    enumerate_calls: AtomicUsize,
    empty_calls: AtomicUsize,
    empty_entered: AtomicBool,
    empty_release: AtomicBool,
    gate_empty: bool,
    progress_steps: Mutex<Vec<EmptyProgress>>,
    empty_error: Option<Failure>,
}

struct MockProvider(Arc<MockState>);
impl Provider for MockProvider {
    fn enumerate(
        &mut self,
        cancel: &Cancel,
        emit: &mut dyn FnMut(RecycleEntry) -> bool,
    ) -> Result<(), Failure> {
        self.0.enumerate_calls.fetch_add(1, Ordering::SeqCst);
        let entries = self.0.entries.lock().unwrap().clone();
        for entry in entries {
            if cancel.is_cancelled() {
                return Err(Failure::new(ErrorKind::Cancelled, "mock list cancelled"));
            }
            if !emit(entry) {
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
        panic!("not a restore test")
    }

    fn empty_confirmed(&mut self, scope: EmptyScope, cancel: &Cancel) -> Result<(), Failure> {
        self.empty_confirmed_with_progress(scope, cancel, &|_| {})
    }

    fn empty_confirmed_with_progress(
        &mut self,
        scope: EmptyScope,
        cancel: &Cancel,
        progress: &(dyn Fn(EmptyProgress) + Send + Sync),
    ) -> Result<(), Failure> {
        assert!(matches!(scope, EmptyScope::CurrentUserAllDrives));
        self.0.empty_calls.fetch_add(1, Ordering::SeqCst);
        self.0.empty_entered.store(true, Ordering::SeqCst);
        if self.0.gate_empty {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !self.0.empty_release.load(Ordering::SeqCst) {
                let pending: Vec<_> = {
                    let mut guard = self.0.progress_steps.lock().unwrap();
                    std::mem::take(&mut *guard)
                };
                for step in pending {
                    progress(step);
                }
                assert!(Instant::now() < deadline, "gated mock empty timed out");
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        if cancel.is_cancelled() {
            return Err(Failure::new(ErrorKind::Cancelled, "mock empty cancelled"));
        }
        match &self.0.empty_error {
            Some(err) => Err(err.clone()),
            None => {
                self.0.entries.lock().unwrap().clear();
                Ok(())
            }
        }
    }
}

fn make_test_entries(sample_dir: &std::path::Path, count: usize) -> Vec<RecycleEntry> {
    (1..=count)
        .map(|idx| {
            let name = format!("recycle-test-{idx:02}.txt");
            let path = sample_dir.join(&name);
            let body = format!("isolated recycle fixture item {idx}");
            std::fs::write(&path, body.as_bytes()).unwrap();
            let obj = 100 + idx as u64;
            let id = RecycleIdentity {
                parsing_name: format!("mock-recycle-{obj}").encode_utf16().collect(),
                file_id: FileId { volume: 1, object: obj },
                deleted_filetime: 133_500_000_000_000_000 + obj,
                original_path: path.clone(),
            };
            RecycleEntry {
                identity: Some(id.clone()),
                name,
                original_path: Some(id.original_path),
                deleted_filetime: Some(id.deleted_filetime),
                size: Some(body.len() as u64),
                directory: Some(false),
                errors: vec![],
            }
        })
        .collect()
}

fn measure_header_y(browser: &Browser, cx: &App) -> Option<(f32, f32)> {
    let origin = browser.recycle_input.origin.get()?;
    let t = browser.view_presentation_theme(cx);
    let header_h = views::presentation::header_height(&t);
    let origin_y = f32::from(origin.y);
    Some((origin_y - header_h, origin_y))
}

fn ensure_gpui_index(
    data_dir: &std::path::Path,
) -> Option<fm_application::compact_product_owner::Client> {
    let _ = fm_application::configure_index_read_scope(fm_application::ReadScope::ordinary());
    let _ = fm_application::configure_data_directory(data_dir);
    if let Ok(owner) = fm_application::compact_product_owner::Client::start_external_search_only() {
        let _ = fm_application::configure_product_index(owner.clone());
        return Some(owner);
    }
    None
}

async fn draw_and_measure(
    window: WindowHandle<Browser>,
    host: &Entity<Browser>,
    cx: &mut AsyncApp,
) -> Result<(f32, f32), String> {
    let _ = cx.update(|cx| {
        let _ = AnyWindowHandle::from(window).update(cx, |_, w, cx| {
            w.draw(cx).clear();
        });
    });
    host.update(cx, |s, cx| measure_header_y(s, cx))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "missing header bounds".to_owned())
}

async fn wait_initial_load(
    window: WindowHandle<Browser>,
    host: &Entity<Browser>,
    session: u64,
    expected_count: usize,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        Timer::after(Duration::from_millis(12)).await;
        let _ = cx.update(|cx| {
            let _ = AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                w.draw(cx).clear();
            });
        });
        let ready = host
            .update(cx, |s, cx| {
                s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                let hub = s.operations.read(cx);
                hub.recycle.page(session).is_some_and(|p| {
                    !p.running
                        && matches!(p.load, LoadState::Complete)
                        && p.entries.len() == expected_count
                })
            })
            .map_err(|e| e.to_string())?;
        if ready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("timeout waiting for {expected_count} recycle entries"));
        }
    }
}

fn attach_mock_provider(
    host: &Entity<Browser>,
    provider_state: Arc<MockState>,
    cx: &mut AsyncApp,
) -> Result<u64, String> {
    host.update(cx, |s, cx| {
        s.operations.update(cx, |hub, _| {
            let wake = hub.runtime.wake_handle();
            let ps = provider_state.clone();
            hub.recycle = Coordinator::new(RecycleService::with_provider(
                move || Ok(Box::new(MockProvider(ps.clone()))),
                move || wake.notify(),
            ));
        });
        // Close existing recycle tab if any so a fresh session attaches to the new provider.
        if let Some(idx) = s.tabs.iter().position(|t| t.kind == TabKind::Recycle) {
            let was_active = s.active == idx;
            s.tabs.remove(idx);
            if was_active || s.active >= s.tabs.len() {
                s.active = 0;
            }
        }
        assert!(s.open_recycle_page_local(cx));
        s.tabs[s.active].session.id
    })
    .map_err(|e| e.to_string())
}

#[test]
fn verify_four_recycle_empty_scenarios_and_header_stability() {
    let fixture = TempFixture::new("four-scenarios");
    let base = fixture.0.clone();
    let sample = base.join("sample");
    let owner = ensure_gpui_index(&base.join("data"));
    let (store, mut loaded) = fm_settings::Store::open(base.join("settings"), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = false;
    loaded.snapshot.preferences.runtime.background_after_close = false;
    loaded.snapshot.preferences.sidebar.retracted = true;

    let outcome: Rc<RefCell<Option<Result<Vec<String>, String>>>> = Default::default();
    let done = outcome.clone();
    let base_run = base.clone();
    let sample_run = sample.clone();

    Application::new().with_assets(ui_icons::Assets).run(move |cx| {
        let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        let prefs = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
        cx.set_global(settings::Shared(prefs));
        empty_executor::install(cx);

        let ops = cx.new(|cx| OperationHub::new(vec![sample_run.clone()], true, cx));
        let host = cx.new(|cx| {
            Browser::for_tab_gpui_fixture(
                sample_run.clone(),
                base_run.clone(),
                base_run.join("target"),
                theme.clone(),
                ops.clone(),
                None,
                true,
                None,
                None,
                None,
                cx,
            )
        });
        let whost = host.clone();
        let window = cx
            .open_window(
                WindowOptions {
                    focus: false,
                    show: false,
                    kind: WindowKind::Normal,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(40.), px(40.)),
                        size(px(1120.), px(740.)),
                    ))),
                    ..Default::default()
                },
                move |_, _| whost,
            )
            .unwrap();
        window
            .update(cx, |s, w, _| {
                s.native_handle = host_search::native_window_handle(w);
                s.session_window = Some(w.window_handle());
            })
            .unwrap();

        cx.spawn(async move |cx| {
            let result: Result<Vec<String>, String> = (async {
                let mut logs = Vec::new();

                // =========================================================
                // Scenario 1: Two files (fast empty) + external notice check
                // =========================================================
                let s1 = Arc::new(MockState {
                    entries: Mutex::new(make_test_entries(&sample_run, 2)),
                    enumerate_calls: AtomicUsize::new(0),
                    empty_calls: AtomicUsize::new(0),
                    empty_entered: AtomicBool::new(false),
                    empty_release: AtomicBool::new(false),
                    gate_empty: false,
                    progress_steps: Mutex::new(Vec::new()),
                    empty_error: None,
                });
                let sess1 = attach_mock_provider(&host, s1.clone(), cx)?;
                wait_initial_load(window, &host, sess1, 2, cx).await?;
                let (s1_before_hdr, s1_before_orig) = draw_and_measure(window, &host, cx).await?;

                let fast_start = Instant::now();
                host.update(cx, |s, cx| {
                    s.recycle_toolbar_command("recycle-empty", cx);
                    let pending = empty_entry::pending(s, cx).expect("confirm dialog open");
                    empty_entry::decide(s, pending, true, cx);
                })
                .map_err(|e| e.to_string())?;

                // Wait for terminal
                let deadline = Instant::now() + Duration::from_secs(5);
                let (s1_refresh_after_empty, s1_completed, s1_load_empty) = loop {
                    Timer::after(Duration::from_millis(8)).await;
                    let state = host
                        .update(cx, |s, cx| {
                            s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                            let hub = s.operations.read(cx);
                            let page = hub.recycle.page(sess1).unwrap();
                            (!hub.recycle.is_busy() && !page.running).then(|| {
                                (
                                    hub.recycle.refresh_required(sess1),
                                    hub.recycle
                                        .empty_feedback(sess1)
                                        .is_some_and(empty_motion::EmptyFeedback::is_completed),
                                    matches!(page.load, LoadState::Empty) && page.entries.is_empty(),
                                )
                            })
                        })
                        .map_err(|e| e.to_string())?;
                    if let Some(done_state) = state {
                        break done_state;
                    }
                    if Instant::now() >= deadline {
                        return Err("scenario 1 timeout".into());
                    }
                };
                let fast_elapsed_ms = fast_start.elapsed().as_millis();
                let (s1_mid_hdr, _) = draw_and_measure(window, &host, cx).await?;

                // Run refresh_visible_recycle and verify NO extra enumerate and NO jump
                host.update(cx, |s, cx| s.refresh_visible_recycle(cx))
                    .map_err(|e| e.to_string())?;
                for _ in 0..5 {
                    Timer::after(Duration::from_millis(12)).await;
                    let _ = draw_and_measure(window, &host, cx).await?;
                    let _ = host.update(cx, |s, cx| {
                        s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                    });
                }
                let (s1_after_hdr, s1_after_orig) = draw_and_measure(window, &host, cx).await?;
                let s1_enum_calls = s1.enumerate_calls.load(Ordering::SeqCst);

                // Also verify external invalidation notice stays fixed and does NOT shift header!
                host.update(cx, |s, cx| {
                    s.operations.update(cx, |hub, cx| {
                        hub.recycle.invalidate();
                        cx.notify();
                    });
                })
                .map_err(|e| e.to_string())?;
                let (s1_ext_notice_hdr, _) = draw_and_measure(window, &host, cx).await?;

                if s1_refresh_after_empty {
                    return Err("scenario 1 failed: current emptied page was marked refresh_required".into());
                }
                if !s1_completed || !s1_load_empty {
                    return Err("scenario 1 failed: did not transition directly to completed empty state".into());
                }
                if s1_enum_calls != 1 {
                    return Err(format!("scenario 1 failed: unexpected auto re-read enum_calls={s1_enum_calls}"));
                }
                if (s1_before_hdr - s1_mid_hdr).abs() > 0.01
                    || (s1_before_hdr - s1_after_hdr).abs() > 0.01
                    || (s1_before_hdr - s1_ext_notice_hdr).abs() > 0.01
                {
                    return Err(format!(
                        "scenario 1 header moved: before={s1_before_hdr} mid={s1_mid_hdr} after={s1_after_hdr} ext={s1_ext_notice_hdr}"
                    ));
                }
                logs.push(format!(
                    "SCENARIO_1_TWO_FILES PASS | header_y before={s1_before_hdr:.2} mid={s1_mid_hdr:.2} after={s1_after_hdr:.2} ext_notice={s1_ext_notice_hdr:.2} orig_y={s1_before_orig:.2}->{s1_after_orig:.2} | refresh_req={s1_refresh_after_empty} enum_calls={s1_enum_calls} completed={s1_completed} fast_ms={fast_elapsed_ms}"
                ));

                // =========================================================
                // Scenario 2: Slow task (continuous progress + reduce_motion + real system completion)
                // =========================================================
                let s2 = Arc::new(MockState {
                    entries: Mutex::new(make_test_entries(&sample_run, 20)),
                    enumerate_calls: AtomicUsize::new(0),
                    empty_calls: AtomicUsize::new(0),
                    empty_entered: AtomicBool::new(false),
                    empty_release: AtomicBool::new(false),
                    gate_empty: true,
                    progress_steps: Mutex::new(vec![EmptyProgress {
                        completed_items: 5,
                        total_items: 20,
                        completed_bytes: 160,
                        total_bytes: 640,
                    }]),
                    empty_error: None,
                });
                let sess2 = attach_mock_provider(&host, s2.clone(), cx)?;
                wait_initial_load(window, &host, sess2, 20, cx).await?;
                let (s2_before_hdr, _) = draw_and_measure(window, &host, cx).await?;

                host.update(cx, |s, cx| {
                    s.recycle_toolbar_command("recycle-empty", cx);
                    let pending = empty_entry::pending(s, cx).expect("confirm dialog open");
                    empty_entry::decide(s, pending, true, cx);
                })
                .map_err(|e| e.to_string())?;

                // Wait for worker entry and verify continuous progress state while gated
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut saw_step1 = false;
                while !saw_step1 {
                    Timer::after(Duration::from_millis(12)).await;
                    let _ = draw_and_measure(window, &host, cx).await?;
                    saw_step1 = host
                        .update(cx, |s, cx| {
                            s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                            matches!(
                                s.operations.read(cx).recycle.empty_feedback(sess2),
                                Some(empty_motion::EmptyFeedback::Emptying {
                                    progress: Some(p),
                                    ..
                                }) if p.completed_items == 5 && p.total_items == 20
                            )
                        })
                        .map_err(|e| e.to_string())?;
                    if Instant::now() >= deadline {
                        return Err("scenario 2 timeout waiting for first progress update".into());
                    }
                }
                let (s2_during_hdr, _) = draw_and_measure(window, &host, cx).await?;

                // Push second progress update + test reduce_motion = true while running!
                s2.progress_steps.lock().unwrap().push(EmptyProgress {
                    completed_items: 14,
                    total_items: 20,
                    completed_bytes: 448,
                    total_bytes: 640,
                });
                let _ = theme.update(cx, |t, cx| {
                    t.reduce_motion = true;
                    cx.notify();
                });
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut saw_step2 = false;
                while !saw_step2 {
                    Timer::after(Duration::from_millis(12)).await;
                    let _ = draw_and_measure(window, &host, cx).await?;
                    saw_step2 = host
                        .update(cx, |s, cx| {
                            s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                            matches!(
                                s.operations.read(cx).recycle.empty_feedback(sess2),
                                Some(empty_motion::EmptyFeedback::Emptying {
                                    progress: Some(p),
                                    ..
                                }) if p.completed_items == 14 && p.total_items == 20
                            )
                        })
                        .map_err(|e| e.to_string())?;
                    if Instant::now() >= deadline {
                        return Err("scenario 2 timeout waiting for second progress update".into());
                    }
                }
                let (s2_reduced_hdr, _) = draw_and_measure(window, &host, cx).await?;
                let _ = theme.update(cx, |t, cx| {
                    t.reduce_motion = false;
                    cx.notify();
                });

                // Confirm still NOT completed before worker releases
                let still_running = host
                    .update(cx, |s, cx| {
                        let hub = s.operations.read(cx);
                        hub.recycle.emptying(sess2)
                            && hub
                                .recycle
                                .empty_feedback(sess2)
                                .is_some_and(empty_motion::EmptyFeedback::is_emptying)
                    })
                    .map_err(|e| e.to_string())?;
                if !still_running {
                    return Err("scenario 2 failed: completed prematurely before system result".into());
                }

                // Release slow worker -> completion driven strictly by system terminal
                s2.empty_release.store(true, Ordering::SeqCst);
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut s2_done = false;
                while !s2_done {
                    Timer::after(Duration::from_millis(10)).await;
                    s2_done = host
                        .update(cx, |s, cx| {
                            s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                            let hub = s.operations.read(cx);
                            !hub.recycle.is_busy()
                                && hub
                                    .recycle
                                    .empty_feedback(sess2)
                                    .is_some_and(empty_motion::EmptyFeedback::is_completed)
                                && !hub.recycle.refresh_required(sess2)
                        })
                        .map_err(|e| e.to_string())?;
                    if Instant::now() >= deadline {
                        return Err("scenario 2 timeout waiting for slow completion".into());
                    }
                }
                let (s2_after_hdr, _) = draw_and_measure(window, &host, cx).await?;
                if (s2_before_hdr - s2_during_hdr).abs() > 0.01
                    || (s2_before_hdr - s2_reduced_hdr).abs() > 0.01
                    || (s2_before_hdr - s2_after_hdr).abs() > 0.01
                {
                    return Err(format!(
                        "scenario 2 header moved: before={s2_before_hdr} during={s2_during_hdr} reduced={s2_reduced_hdr} after={s2_after_hdr}"
                    ));
                }
                logs.push(format!(
                    "SCENARIO_2_SLOW_TASK PASS | header_y before={s2_before_hdr:.2} during={s2_during_hdr:.2} reduced_motion={s2_reduced_hdr:.2} after={s2_after_hdr:.2} | progress=5/20->14/20->completed enum_calls={}",
                    s2.enumerate_calls.load(Ordering::SeqCst)
                ));

                // =========================================================
                // Scenario 3: Cancel confirmation
                // =========================================================
                let s3 = Arc::new(MockState {
                    entries: Mutex::new(make_test_entries(&sample_run, 2)),
                    enumerate_calls: AtomicUsize::new(0),
                    empty_calls: AtomicUsize::new(0),
                    empty_entered: AtomicBool::new(false),
                    empty_release: AtomicBool::new(false),
                    gate_empty: false,
                    progress_steps: Mutex::new(Vec::new()),
                    empty_error: None,
                });
                let sess3 = attach_mock_provider(&host, s3.clone(), cx)?;
                wait_initial_load(window, &host, sess3, 2, cx).await?;
                let (s3_before_hdr, _) = draw_and_measure(window, &host, cx).await?;

                host.update(cx, |s, cx| {
                    s.recycle_toolbar_command("recycle-empty", cx);
                })
                .map_err(|e| e.to_string())?;
                let (s3_dialog_hdr, _) = draw_and_measure(window, &host, cx).await?;

                let (s3_cancelled_notice, s3_entries_left, s3_refresh_req) = host
                    .update(cx, |s, cx| {
                        let pending = empty_entry::pending(s, cx).expect("confirm dialog open");
                        empty_entry::decide(s, pending, false, cx);
                        let hub = s.operations.read(cx);
                        (
                            hub.recycle.empty_feedback(sess3).is_some_and(
                                empty_motion::EmptyFeedback::is_confirmation_cancelled,
                            ),
                            hub.recycle.page(sess3).unwrap().entries.len(),
                            hub.recycle.refresh_required(sess3),
                        )
                    })
                    .map_err(|e| e.to_string())?;
                let (s3_after_hdr, _) = draw_and_measure(window, &host, cx).await?;
                if s3.empty_calls.load(Ordering::SeqCst) != 0
                    || s3_entries_left != 2
                    || !s3_cancelled_notice
                    || s3_refresh_req
                {
                    return Err("scenario 3 cancel confirmation invariant failed".into());
                }
                if (s3_before_hdr - s3_dialog_hdr).abs() > 0.01
                    || (s3_before_hdr - s3_after_hdr).abs() > 0.01
                {
                    return Err(format!(
                        "scenario 3 header moved: before={s3_before_hdr} dialog={s3_dialog_hdr} after={s3_after_hdr}"
                    ));
                }
                logs.push(format!(
                    "SCENARIO_3_CANCEL_CONFIRM PASS | header_y before={s3_before_hdr:.2} dialog={s3_dialog_hdr:.2} after={s3_after_hdr:.2} | empty_calls=0 entries_left={s3_entries_left} cancel_notice={s3_cancelled_notice}"
                ));

                // =========================================================
                // Scenario 4: Deletion failure (error visible across auto-refresh, header stationary)
                // =========================================================
                let mut deny = Failure::new(ErrorKind::Permission, "mock shell access denied");
                deny.hresult = Some(0x80070005u32 as i32);
                let s4 = Arc::new(MockState {
                    entries: Mutex::new(make_test_entries(&sample_run, 2)),
                    enumerate_calls: AtomicUsize::new(0),
                    empty_calls: AtomicUsize::new(0),
                    empty_entered: AtomicBool::new(false),
                    empty_release: AtomicBool::new(false),
                    gate_empty: false,
                    progress_steps: Mutex::new(Vec::new()),
                    empty_error: Some(deny.clone()),
                });
                let sess4 = attach_mock_provider(&host, s4.clone(), cx)?;
                wait_initial_load(window, &host, sess4, 2, cx).await?;
                let (s4_before_hdr, _) = draw_and_measure(window, &host, cx).await?;

                host.update(cx, |s, cx| {
                    s.recycle_toolbar_command("recycle-empty", cx);
                    let pending = empty_entry::pending(s, cx).expect("confirm dialog open");
                    empty_entry::decide(s, pending, true, cx);
                })
                .map_err(|e| e.to_string())?;

                // Wait for failed terminal
                let deadline = Instant::now() + Duration::from_secs(5);
                let (s4_refresh_req_on_fail, s4_reads_on_fail, s4_err_visible_on_fail) = loop {
                    Timer::after(Duration::from_millis(10)).await;
                    let state = host
                        .update(cx, |s, cx| {
                            s.operations.update(cx, |hub, cx| hub.pump_recycle(cx));
                            let hub = s.operations.read(cx);
                            let page = hub.recycle.page(sess4).unwrap();
                            (!hub.recycle.is_busy() && !page.running).then(|| {
                                (
                                    hub.recycle.refresh_required(sess4),
                                    s4.enumerate_calls.load(Ordering::SeqCst),
                                    hub.recycle
                                        .empty_feedback(sess4)
                                        .and_then(empty_motion::EmptyFeedback::failure)
                                        .is_some_and(|f| f.hresult == Some(0x80070005u32 as i32)),
                                )
                            })
                        })
                        .map_err(|e| e.to_string())?;
                    if let Some(done_state) = state {
                        break done_state;
                    }
                    if Instant::now() >= deadline {
                        return Err("scenario 4 timeout waiting for failure terminal".into());
                    }
                };
                let (s4_fail_hdr, _) = draw_and_measure(window, &host, cx).await?;

                // Trigger refresh_visible_recycle (auto-refresh after failure!) and wait for re-read
                host.update(cx, |s, cx| s.refresh_visible_recycle(cx))
                    .map_err(|e| e.to_string())?;
                wait_initial_load(window, &host, sess4, 2, cx).await?;
                let (s4_after_refresh_hdr, _) = draw_and_measure(window, &host, cx).await?;

                let s4_err_still_visible = host
                    .update(cx, |s, cx| {
                        s.operations
                            .read(cx)
                            .recycle
                            .empty_feedback(sess4)
                            .and_then(empty_motion::EmptyFeedback::failure)
                            .is_some_and(|f| f.hresult == Some(0x80070005u32 as i32))
                    })
                    .map_err(|e| e.to_string())?;
                let s4_enum_calls = s4.enumerate_calls.load(Ordering::SeqCst);

                // Dismiss error and verify header still stationary
                host.update(cx, |s, cx| {
                    s.operations.update(cx, |hub, cx| {
                        hub.recycle.dismiss_empty_feedback(sess4);
                        cx.notify();
                    });
                })
                .map_err(|e| e.to_string())?;
                let (s4_dismiss_hdr, _) = draw_and_measure(window, &host, cx).await?;

                // The normal UI drain may consume the refresh before we observe
                // the terminal state. Require one pending or one completed re-read.
                let refresh_accounted_for = matches!((s4_refresh_req_on_fail, s4_reads_on_fail), (true, 1) | (false, 2));
                if !refresh_accounted_for || s4_enum_calls != 2 {
                    return Err(format!(
                        "scenario 4 failed: expected exactly one refresh (pending={s4_refresh_req_on_fail}, before={s4_reads_on_fail}, after={s4_enum_calls})"
                    ));
                }
                if !s4_err_visible_on_fail || !s4_err_still_visible {
                    return Err("scenario 4 failed: error did not stay visible across auto-refresh".into());
                }
                if (s4_before_hdr - s4_fail_hdr).abs() > 0.01
                    || (s4_before_hdr - s4_after_refresh_hdr).abs() > 0.01
                    || (s4_before_hdr - s4_dismiss_hdr).abs() > 0.01
                {
                    return Err(format!(
                        "scenario 4 header moved: before={s4_before_hdr} fail={s4_fail_hdr} after_refresh={s4_after_refresh_hdr} dismiss={s4_dismiss_hdr}"
                    ));
                }
                logs.push(format!(
                    "SCENARIO_4_FAILURE PASS | header_y before={s4_before_hdr:.2} fail={s4_fail_hdr:.2} after_refresh={s4_after_refresh_hdr:.2} dismiss={s4_dismiss_hdr:.2} | refresh_req={s4_refresh_req_on_fail} enum_calls={s4_enum_calls} err_visible_after_refresh={s4_err_still_visible}"
                ));

                Ok(logs)
            })
            .await;

            *done.borrow_mut() = Some(result);
            let _ = cx.update(|cx| {
                let _ = AnyWindowHandle::from(window).update(cx, |_, w, _| w.remove_window());
                cx.quit();
            });
        })
        .detach();
    });

    let logs = outcome.borrow_mut().take().expect("gpui test completed").unwrap();
    if let Some(owner) = owner {
        let _ = owner.shutdown(Duration::from_secs(5));
    }
    for line in logs {
        eprintln!("{line}");
    }
}
