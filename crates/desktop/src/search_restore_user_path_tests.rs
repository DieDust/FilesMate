//! Real Browser -> application -> worker -> Browser::drain regression input.
//! SOURCE ONLY / NOT_RUN. Ignored by default; one filtered test in a fresh process.
//! Requires separate native authorization, FM_INDEX_WORKER_EXE (same-version worker)
//! and FM_SEARCH_TEST_BASE (existing private child of temp_dir). No env mutation.
//! Uses a new private Store, no real profile/GUI window, no Shell/clipboard/delete.
//! Browser construction still starts native services and a GPUI application loop.
use crate::*;
use std::{path::Path, rc::Rc, cell::RefCell, sync::mpsc, time::SystemTime};
use fm_settings::{SavedPageKind, SavedTab};

macro_rules! require {
    ($condition:expr, $message:expr) => {
        if !$condition { return Err($message.to_string()); }
    };
}
type TestResult<T = ()> = Result<T, String>;

fn saved(root: &LocatedFile, scope: fm_settings::SearchScope, query: Option<&str>) -> SavedTab {
    SavedTab {
        page_kind: SavedPageKind::Directory, panes: None,
        pinned: false,
        custom_title: None,
        directory: SavedRoot { id: Some(root.id), path: root.path.clone() },
        options: ViewOptions { query: query.map(str::to_owned),
            search: query.map(|_| SearchSnapshot { sort: "name".into(), ..Default::default() }),
            ..Default::default() },
        scope, depth: 1, recursive: Some(false), sleeping: false, view: None,
        unavailable: None, back: vec![], forward: vec![],
    }
}
fn kind(tab: &SavedTab) -> TabKind {
    if tab.page_kind == SavedPageKind::Search { TabKind::Search } else { TabKind::Directory }
}
fn append(host: &Entity<Browser>, tab: &SavedTab, cx: &mut AsyncApp) -> TestResult<usize> {
    host.update(cx, |s, cx| {
        s.add_tab_saved(tab.directory.path.clone(),kind(tab),Some(tab),cx).expect("test tab admission")
    }).map_err(|e| e.to_string())
}
async fn terminal(host: &Entity<Browser>, index: usize, failed: bool, cx: &mut AsyncApp) -> TestResult<Option<ViewSummary>> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        Timer::after(Duration::from_millis(20)).await;
        let outcome = host.update(cx, |s, cx| -> TestResult<Option<Option<ViewSummary>>> {
            s.drain(cx); // Production ticket/query/expected-root and View consumers.
            let t = &s.tabs[index];
            if let LoadState::Failed(message) = &t.session.state {
                require!(failed && !message.is_empty(), format!("unexpected failure: {message}"));
                return Ok(Some(None));
            }
            if let Some(view) = &t.view {
                // Refresh intentionally retains the old View until a new generation
                // arrives. It is not a terminal result of the pending request.
                if !t.session.accepts(view.ticket) || t.directory_ticket != Some(view.ticket)
                    || t.query_generation != view.query_generation { return Ok(None); }
                let ready = match &view.state {
                    LoadState::Complete | LoadState::Empty => true,
                    LoadState::Partial(reason) if t.search_scope == SearchScope::Global
                        && reason == "PROGRAM_CATALOG_INCOMPLETE" => {
                            require!(view.issues > 0, "catalog incompleteness must remain visible"); true
                        },
                    _ => false,
                };
                if ready {
                    require!(!failed, "invalid captured root/query unexpectedly succeeded");
                    require!(t.session.accepts(view.ticket) && t.directory_ticket == Some(view.ticket)
                        && t.query_generation == view.query_generation && !t.unavailable,
                        "view did not pass the real current host consumer");
                    return Ok(Some(Some(view.clone())));
                }
            }
            Ok(None)
        }).map_err(|e| e.to_string())??;
        if let Some(outcome) = outcome { return Ok(outcome); }
        require!(Instant::now() < deadline, "bounded Browser terminal wait expired");
    }
}
fn only_anchor(host: &Entity<Browser>, cx: &mut AsyncApp) -> TestResult {
    host.update(cx, |s, cx| {
        while s.tabs.len() > 1 {
            let tab = s.tabs.pop().unwrap(); tab.task.cancel();
            s.directories.client.send(DirectoryCommand::Close(tab.session.id))?;
        }
        s.active = 0; s.closed_tabs.clear(); s.update_path(cx);
        Ok(())
    }).map_err(|e| e.to_string())?
}
async fn run_paths(host: &Entity<Browser>, root: &LocatedFile, other: &LocatedFile,
                   token: &str, settings_path: &Path, cx: &mut AsyncApp) -> TestResult {
    terminal(host, 0, false, cx).await?;
    let legacy = saved(root, fm_settings::SearchScope::Global, Some(token));
    let first = append(host, &legacy, cx)?;
    let view = terminal(host, first, false, cx).await?.ok_or("legacy view missing")?;
    require!(view.total == 3 && view.root_file.is_none(), "legacy query must use all indexed roots, not its context");
    let snapshot = host.update(cx, |s, cx| -> TestResult<SavedTab> {
        require!(s.tabs[first].root_file.as_ref() == Some(root), "successful Global erased Directory navigation identity (R1)");
        let saved = s.saved_tab(first).ok_or("production saved_tab missing")?;
        require!(saved.page_kind == SavedPageKind::Directory && saved.directory.id == Some(root.id)
            && saved.directory.path == root.path && saved.unavailable.is_none() && !saved.sleeping,
            "successful legacy query became an unavailable/rootless Directory (R1)");
        s.remember_closed_tab(first, cx); // Same serializer used by real close history.
        require!(s.closed_tabs.back().is_some_and(|c| c.saved.as_ref() == Some(&saved)), "close history changed the saved query");
        let bytes = serde_json::to_vec(&saved).map_err(|e| e.to_string())?;
        let decoded: SavedTab = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        require!(decoded == saved, "SavedTab production serde lost identity/options");
        let closed = s.tabs.remove(first); closed.task.cancel();
        s.directories.client.send(DirectoryCommand::Close(closed.session.id))?;
        s.active = 0;
        s.reopen_closed_tab(cx); // Production add_tab_saved gate + activation/resume.
        require!(s.tabs.len() == 2 && s.tabs[1].directory_ticket.is_some(), "legacy reopen skipped reload (R1)");
        Ok(decoded)
    }).map_err(|e| e.to_string())??;
    let reopened = terminal(host, 1, false, cx).await?.ok_or("reopened view missing")?;
    require!(reopened.total == 3 && reopened.root_file.is_none(), "legacy reopen did not execute rootless Global");
    // Refresh follows the real root-rebind entry, not just the query helper.
    host.update(cx, |s, cx| s.refresh_active(cx)).map_err(|e| e.to_string())?;
    terminal(host, 1, false, cx).await?;
    let revision = host.update(cx, |s, cx| {
        s.persist_workspace(cx); s.preferences.read(cx).revision
    }).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        Timer::after(Duration::from_millis(20)).await;
        let durable = host.update(cx, |s, cx| -> TestResult<bool> {
            s.preferences.update(cx, |p, cx| p.poll(cx));
            let p = s.preferences.read(cx);
            require!(p.last_save_failure.is_none(), "private production settings writer failed");
            Ok(p.saved >= revision)
        }).map_err(|e| e.to_string())??;
        if durable { break; }
        require!(Instant::now() < deadline, "private settings receipt timed out");
    }
    let bytes = std::fs::read(settings_path.join("settings.json")).map_err(|e| e.to_string())?;
    let stored: fm_settings::Snapshot = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    stored.preferences.validate()?;
    let persisted = stored.preferences.navigation.tabs.get(1).ok_or("persisted legacy tab missing")?;
    require!(stored.revision >= revision && persisted.page_kind == snapshot.page_kind
        && persisted.directory == snapshot.directory && persisted.options == snapshot.options
        && persisted.scope == snapshot.scope && persisted.unavailable.is_none() && !persisted.sleeping,
        "production persisted record lost the successful legacy identity/options");
    host.update(cx, |s, cx| {
        // Feed the real serialized navigation snapshot to the production startup consumer.
        s.preferences.update(cx, |p, _| p.prefs.navigation = stored.preferences.navigation.clone());
        s.initialize_navigation(true, cx);
        require!(s.tabs.len() == 2 && s.tabs[1].directory_ticket.is_some(), "startup restore skipped legacy reload (R1)");
        Ok(())
    }).map_err(|e| e.to_string())??;
    terminal(host, 1, false, cx).await?;
    host.update(cx, |s, cx| {
        s.active = 1; s.clear_search(cx);
        require!(s.tabs[1].options.query.is_none(), "Clear did not return to Directory");
        Ok(())
    }).map_err(|e| e.to_string())??;
    let cleared = terminal(host, 1, false, cx).await?.ok_or("cleared view missing")?;
    require!(cleared.root_file.as_ref() == Some(root), "Clear failed to use the original directory identity");
    only_anchor(host, cx)?;

    // Real ordinary/Directory/Subtree success, followed by mismatched-identity failure.
    for (scope, query, count) in [
        (fm_settings::SearchScope::Directory, None, None),
        (fm_settings::SearchScope::Directory, Some(token), Some(1)),
        (fm_settings::SearchScope::Subtree, Some(token), Some(2)),
    ] {
        let good = saved(root, scope, query);
        let index = append(host, &good, cx)?;
        let view = terminal(host, index, false, cx).await?.ok_or("local view missing")?;
        require!(view.root_file.as_ref() == Some(root), "local query lost captured root");
        if let Some(count) = count { require!(view.total == count, "local scope widened or lost nested rows"); }
        only_anchor(host, cx)?;
        let mut bad = good; bad.directory.id = Some(other.id);
        let index = append(host, &bad, cx)?;
        terminal(host, index, true, cx).await?;
        only_anchor(host, cx)?;
    }
    // Rootless dedicated Search Global still uses the existing restore exception.
    let mut dedicated = legacy.clone(); dedicated.page_kind = SavedPageKind::Search;
    dedicated.directory.id = None; dedicated.unavailable = Some("rootless search context".into());
    let index = append(host, &dedicated, cx)?;
    let view = terminal(host, index, false, cx).await?.ok_or("Search Global missing")?;
    require!(view.total == 3 && view.root_file.is_none(), "dedicated Global restoration regressed");
    only_anchor(host, cx)?;
    dedicated.options.query = Some("[".into()); dedicated.options.query_regex = true;
    let index = append(host, &dedicated, cx)?;
    terminal(host, index, true, cx).await?;
    only_anchor(host, cx)?;

    // Global query ignores a stale incidental identity, but Clear must NOT adopt
    // the current directory at that path. No real replacement/delete is performed.
    let mut stale = legacy; stale.directory.id = Some(other.id);
    let index = append(host, &stale, cx)?;
    let view = terminal(host, index, false, cx).await?.ok_or("stale-context Global missing")?;
    require!(view.total == 3 && view.root_file.is_none(), "incidental Global identity still constrains query");
    host.update(cx, |s, cx| {
        require!(s.saved_tab(index).is_some_and(|v| v.directory.id == Some(other.id)), "query silently changed navigation identity");
        s.active = index; s.clear_search(cx);
        Ok(())
    }).map_err(|e| e.to_string())??;
    terminal(host, index, true, cx).await?;
    only_anchor(host, cx)?;

    // A successful context relocation still follows the production metadata
    // resolver; only the Global worker refresh is unbound. All paths are fixtures.
    let moving = saved(root, fm_settings::SearchScope::Global, Some(token));
    let index = append(host, &moving, cx)?;
    terminal(host, index, false, cx).await?;
    let moved_path = root.path.with_file_name("资料-已移动");
    std::fs::rename(&root.path, &moved_path).map_err(|e| e.to_string())?;
    let moved = fm_platform_windows::locate(&moved_path).map_err(|e| e.to_string())?;
    require!(moved.id == root.id, "same-volume fixture move changed identity");
    let changes = vec![fm_application::LocationChange { source: root.clone(), destination: Some(moved.clone()) }];
    host.update(cx, |s, cx| -> TestResult {
        s.active = index;
        s.directories.client.locations(changes.clone())?;
        s.rebind_roots(changes, cx);
        Ok(())
    }).map_err(|e| e.to_string())??;
    terminal(host, index, false, cx).await?;
    host.update(cx, |s, cx| -> TestResult {
        let record = s.saved_tab(index).ok_or("moved Global saved record missing")?;
        require!(record.directory.located().as_ref() == Some(&moved), "Global lost Directory context location-following");
        s.clear_search(cx); Ok(())
    }).map_err(|e| e.to_string())??;
    let view = terminal(host, index, false, cx).await?.ok_or("moved Clear view missing")?;
    require!(view.root_file.as_ref() == Some(&moved), "Clear failed after valid context relocation");
    only_anchor(host, cx)?;

    // The old path now does not exist. Context-only RootBinding failure on
    // Refresh must not kill Global, but Clear must still fail closed.
    let missing = saved(root, fm_settings::SearchScope::Global, Some(token));
    let index = append(host, &missing, cx)?;
    terminal(host, index, false, cx).await?;
    host.update(cx, |s, cx| { s.active = index; s.refresh_active(cx); }).map_err(|e| e.to_string())?;
    terminal(host, index, false, cx).await?;
    host.update(cx, |s, cx| s.clear_search(cx)).map_err(|e| e.to_string())?;
    terminal(host, index, true, cx).await?;
    only_anchor(host, cx)?;
    Ok(())
}

#[test]
#[ignore = "Requires separate native authorization; fresh process, same-version FM_INDEX_WORKER_EXE and private FM_SEARCH_TEST_BASE"]
fn legacy_global_success_save_reopen_startup_restore_and_local_identity_controls() {
    // Fail closed instead of redirecting an existing cache/profile with environment writes.
    assert!(std::env::var_os("FM_INDEX_CACHE_DIR").is_none());
    let worker = PathBuf::from(std::env::var_os("FM_INDEX_WORKER_EXE").expect("explicit same-version worker"));
    assert!(worker.is_absolute() && worker.is_file());
    let base = PathBuf::from(std::env::var_os("FM_SEARCH_TEST_BASE").expect("private temp base" )).canonicalize().unwrap();
    let temp = std::env::temp_dir().canonicalize().unwrap();
    assert!(base.starts_with(&temp) && base != temp);
    let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
    let fixture = base.join(format!("fm-search-restore-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&fixture).unwrap(); // No cleanup: preserve evidence, never remove source.
    let path = fixture.join("资料"); let child = path.join("下层"); let neighbor = fixture.join("资料-邻居");
    std::fs::create_dir_all(&child).unwrap(); std::fs::create_dir(&neighbor).unwrap();
    let token = format!("fmrestore{nonce}-报告");
    for (parent, name) in [(&path, "direct"), (&child, "nested"), (&neighbor, "outside")] {
        std::fs::write(parent.join(format!("{token}-{name}.txt")), b"fixture").unwrap();
    }
    let root = fm_platform_windows::locate(&path).unwrap();
    let other = fm_platform_windows::locate(&neighbor).unwrap();
    let data = fixture.join("data"); std::fs::create_dir(&data).unwrap();
    fm_application::configure_data_directory(&data).unwrap();
    let directories = DirectoryRuntime::new().unwrap();
    for (request, file) in [(1, root.clone()), (2, other.clone())] {
        let (tx, rx) = mpsc::sync_channel(4);
        directories.client.manage_index(request, fm_application::IndexAction::Register(file), tx).unwrap();
        rx.recv_timeout(Duration::from_secs(15)).unwrap().result.unwrap();
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut request = 3;
    loop {
        let (tx, rx) = mpsc::sync_channel(4);
        directories.client.manage_index(request, fm_application::IndexAction::Inspect, tx).unwrap(); request += 1;
        let status = rx.recv_timeout(Duration::from_secs(15)).unwrap().result.unwrap();
        if status.roots.len() == 2 && status.roots.iter().all(|r| !r.work_pending
            && matches!(r.state, LoadState::Complete | LoadState::Empty)) { break; }
        assert!(Instant::now() < deadline, "private index did not become ready: {status:?}");
        std::thread::park_timeout(Duration::from_millis(20));
    }
    let settings_path = fixture.join("settings");
    let (store, mut loaded) = fm_settings::Store::open(settings_path.clone(), None).unwrap();
    loaded.snapshot.preferences.navigation.initialized = true;
    loaded.snapshot.preferences.navigation.restore = true;
    loaded.snapshot.preferences.use_system_file_icons = false;
    loaded.snapshot.preferences.validate().unwrap();
    let outcome: Rc<RefCell<Option<TestResult>>> = Default::default();
    let recorded = outcome.clone();
    Application::new().with_assets(ui_icons::Assets).run(move |cx| {
        let theme = cx.new(|_| loaded.snapshot.preferences.theme(loaded.snapshot.revision));
        let preferences = cx.new(|_| settings::State::new(store, loaded, theme.clone()));
        cx.set_global(settings::Shared(preferences));
        let ops = cx.new(|cx| OperationHub::new(vec![fixture.clone()], false, cx));
        let host = cx.new(|cx| Browser::new(root.path.clone(), fixture.clone(), neighbor,
            theme, ops, None, true, None, Some(directories), Some(root.clone()), cx));
        cx.spawn(async move |cx| {
            let result = run_paths(&host, &root, &other, &token, &settings_path, cx).await;
            *recorded.borrow_mut() = Some(result);
            let _ = cx.update(|cx| cx.quit());
        }).detach();
    });
    fm_application::shutdown_index_background();
    assert_eq!(outcome.borrow_mut().take().expect("GPUI test must reach its terminal marker"), Ok(()));
}
