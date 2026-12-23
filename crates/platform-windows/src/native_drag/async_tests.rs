//! Controlled protocol/fixture tests. These do not drive a physical drag or
//! establish Explorer/third-party interoperability acceptance.
use super::*;

struct Ole;
impl Ole { fn new() -> Self { unsafe { OleInitialize(None).unwrap(); } Self } }
impl Drop for Ole { fn drop(&mut self) { unsafe { OleUninitialize(); } } }

fn object() -> (IDataObject, IDataObjectAsyncCapability, std::rc::Rc<Effects>) {
    let (object, effects) = data(vec![0; 22], None);
    let asynchronous = object.cast().unwrap();
    (object, asynchronous, effects)
}
fn start(asynchronous: &IDataObjectAsyncCapability) {
    unsafe {
        asynchronous.SetAsyncMode(true).unwrap();
        assert!(asynchronous.GetAsyncMode().unwrap().as_bool());
        asynchronous.StartOperation(None).unwrap();
        assert!(asynchronous.InOperation().unwrap().as_bool());
    }
}
fn receipt(object: &IDataObject, name: &str, effect: u32) -> WResult<()> {
    unsafe {
        let h = GlobalAlloc(2, 4);
        assert!(!h.is_null());
        let p = GlobalLock(h);
        assert!(!p.is_null());
        std::ptr::write_unaligned(p as *mut u32, effect);
        GlobalUnlock(h);
        let mut medium = STGMEDIUM { tymed: 1, u: STGMEDIUM_0 { hGlobal: HGLOBAL(h) },
            pUnkForRelease: std::mem::ManuallyDrop::new(None) };
        let result = object.SetData(&etc(format(name)), &medium, true);
        // On rejection ownership remains with the caller.
        if result.is_err() { ReleaseStgMedium(&mut medium); }
        result
    }
}
fn outcome(effects: &Effects, completion: Completion, files: Vec<LocatedFile>, effect: u32) -> Outcome {
    Outcome { returned: 0x40100, effect, performed: effects.performed.get(),
        logical: effects.logical.get(), paste_succeeded: effects.paste.get(),
        completion, feedback_conflict: effects.feedback_conflict.get(),
        source_cleanup_rejected: effects.source_cleanup_rejected.get(), sources: observe_sources(files) }
}
fn wait(effects: &Effects) -> Completion {
    wait_completion(effects, &Cancel::default(), None, Instant::now() + Duration::from_secs(2), || None)
}
struct Fixture { root: PathBuf, parent: PathBuf }
impl Fixture {
    fn new() -> Self {
        static NEXT_FIXTURE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let root = parent.join(format!("fm-v45-async-{}-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT_FIXTURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir(&root).unwrap();
        let fixture = Self { root, parent };
        std::fs::write(fixture.path("a"), b"original A").unwrap();
        std::fs::write(fixture.path("b"), b"original B").unwrap();
        fixture
    }
    fn path(&self, name: &str) -> PathBuf {
        assert!(["a", "b", "a-target", "b-target", "a-original"].contains(&name));
        self.root.join(name)
    }
    fn files(&self) -> Vec<LocatedFile> {
        vec![locate(&self.path("a")).unwrap(), locate(&self.path("b")).unwrap()]
    }
    fn unchanged(&self) {
        assert_eq!(std::fs::read(self.path("a")).unwrap(), b"original A");
        assert_eq!(std::fs::read(self.path("b")).unwrap(), b"original B");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(self.root.canonicalize().unwrap().parent(), Some(self.parent.as_path()));
        assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("fm-v45-async-"));
        for name in ["a", "b", "a-target", "b-target", "a-original"] {
            let path = self.path(name);
            if path.exists() { std::fs::remove_file(path).unwrap(); }
        }
        std::fs::remove_dir(&self.root).unwrap();
    }
}

#[test]
fn v45_same_com_identity_and_async_negotiation_keep_shell_defaults() {
    let _ole = Ole::new();
    let (object, asynchronous, effects) = object();
    assert_eq!(object.cast::<windows::core::IUnknown>().unwrap(),
        asynchronous.cast::<windows::core::IUnknown>().unwrap());
    assert!(object.cast::<windows::core::imp::IAgileObject>().is_err());
    assert!(asynchronous.cast::<windows::core::imp::IAgileObject>().is_err());
    assert!(unsafe { object.EnumFormatEtc(1).unwrap() }
        .cast::<windows::core::imp::IAgileObject>().is_err());
    assert!(!unsafe { asynchronous.GetAsyncMode().unwrap() }.as_bool());
    assert!(!unsafe { asynchronous.InOperation().unwrap() }.as_bool());
    unsafe { asynchronous.SetAsyncMode(true).unwrap(); }
    assert_eq!(wait(&effects), Completion::Synchronous); // target did not opt in
    assert_ne!(unsafe { object.QueryGetData(&etc(format("Preferred DropEffect"))) }, S_OK_);
}

#[test]
fn v45_end_before_drop_returns_is_not_lost_and_is_one_shot() {
    let _ole = Ole::new();
    let (object, asynchronous, effects) = object();
    start(&asynchronous);
    assert!(unsafe { asynchronous.SetAsyncMode(false) }.is_err());
    receipt(&object, "Performed DropEffect", 1).unwrap();
    unsafe { asynchronous.EndOperation(S_OK_, None, 1).unwrap(); }
    assert!(!unsafe { asynchronous.InOperation().unwrap() }.as_bool());
    assert_eq!(wait_completion(&effects, &Cancel::default(), None, Instant::now(), || None),
        Completion::Ended { result: 0, effect: 1 });
    assert!(unsafe { asynchronous.EndOperation(HRESULT(-1), None, 2) }.is_err());
    assert!(unsafe { asynchronous.StartOperation(None) }.is_err());
    assert!(receipt(&object, "Performed DropEffect", 2).is_err());
    assert!(!effects.source_cleanup_rejected.get()); // late callback cannot rewrite state
    assert_eq!(effects.performed.get(), Some(1));
    assert_eq!(wait(&effects), Completion::Ended { result: 0, effect: 1 });
}

#[test]
fn v45_protocol_rejects_end_without_start_duplicate_start_and_invalid_effect() {
    let _ole = Ole::new();
    for scenario in 0..4 {
        let (_, asynchronous, effects) = object();
        match scenario {
            0 => assert!(unsafe { asynchronous.EndOperation(S_OK_, None, 2) }.is_err()),
            1 => assert!(unsafe { asynchronous.StartOperation(None) }.is_err()),
            2 => { start(&asynchronous); assert!(unsafe { asynchronous.StartOperation(None) }.is_err()); },
            _ => { start(&asynchronous); assert!(unsafe { asynchronous.EndOperation(S_OK_, None, 3) }.is_err()); },
        }
        assert_eq!(wait(&effects), Completion::ProtocolError);
    }
}

#[test]
fn v45_async_copy_waits_for_target_completion_and_keeps_sources() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    let (object, asynchronous, effects) = object(); start(&asynchronous);
    let files = fixture.files();
    // Controlled target action, not FilesMate's source implementation.
    std::fs::copy(fixture.path("a"), fixture.path("a-target")).unwrap();
    std::fs::copy(fixture.path("b"), fixture.path("b-target")).unwrap();
    receipt(&object, "Performed DropEffect", 1).unwrap();
    let pending = outcome(&effects, Completion::TimedOut, files.clone(), 1);
    assert_eq!(pending.confirmed_effect(), None);
    unsafe { asynchronous.EndOperation(S_OK_, None, 1).unwrap(); }
    assert_eq!(outcome(&effects, wait(&effects), files, 1).confirmed_effect(), Some(1));
    fixture.unchanged();
    assert_eq!(std::fs::read(fixture.path("a-target")).unwrap(), b"original A");
    assert_eq!(std::fs::read(fixture.path("b-target")).unwrap(), b"original B");
}

#[test]
fn v45_optimized_move_confirms_only_after_target_moved_all_sources_and_ended() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    let (object, asynchronous, effects) = object(); start(&asynchronous);
    let files = fixture.files();
    // Only this controlled target simulation renames the fixture files.
    std::fs::rename(fixture.path("a"), fixture.path("a-target")).unwrap();
    std::fs::rename(fixture.path("b"), fixture.path("b-target")).unwrap();
    receipt(&object, "Performed DropEffect", 0).unwrap();
    receipt(&object, "Logical Performed DropEffect", 2).unwrap();
    assert_eq!(outcome(&effects, Completion::TimedOut, files.clone(), 0).confirmed_effect(), None);
    unsafe { asynchronous.EndOperation(S_OK_, None, 0).unwrap(); }
    assert_eq!(outcome(&effects, wait(&effects), files, 0).confirmed_effect(), Some(2));
    assert_eq!(std::fs::read(fixture.path("a-target")).unwrap(), b"original A");
    assert_eq!(std::fs::read(fixture.path("b-target")).unwrap(), b"original B");
}

#[test]
fn v45_move_receipts_and_success_never_delete_present_sources() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    let (object, asynchronous, effects) = object(); start(&asynchronous);
    assert_eq!(receipt(&object, "Performed DropEffect", 2).unwrap_err().code(), NOT_IMPL);
    assert!(effects.performed.get().is_none());
    assert_eq!(unsafe { asynchronous.EndOperation(S_OK_, None, 2) }.unwrap_err().code(), NOT_IMPL);
    let result = outcome(&effects, wait(&effects), fixture.files(), 2);
    assert_eq!(result.confirmed_effect(), None);
    assert!(result.source_cleanup_rejected);
    assert!(result.pending_reason().unwrap().contains("暂不支持"));
    assert!(result.pending_reason().unwrap().contains("来源已保留"));
    fixture.unchanged();
}

#[test]
fn v45_target_failure_cancellation_and_non_s_ok_never_confirm_even_missing_sources() {
    let _ole = Ole::new(); let fixture = Fixture::new(); let files = fixture.files();
    for result in [0x80004005u32 as i32, 0x80004004u32 as i32, 0x800704c7u32 as i32,
        0x800703e3u32 as i32, 0x40101, 1] {
        let (object, asynchronous, effects) = object(); start(&asynchronous);
        receipt(&object, "Performed DropEffect", 1).unwrap();
        unsafe { asynchronous.EndOperation(HRESULT(result), None, 1).unwrap(); }
        let mut observed = outcome(&effects, wait(&effects), files.clone(), 1);
        assert_eq!(observed.confirmed_effect(), None);
        assert!(observed.pending_reason().unwrap().contains(
            if async_state::cancelled(result) { "取消" } else if result<0 { "失败" } else { "未返回明确" }));
        for (_, state) in &mut observed.sources { *state = "Missing".into(); }
        assert_eq!(observed.confirmed_effect(), None);
        fixture.unchanged();
    }
}

#[test]
fn v45_timeout_local_cancel_owner_close_and_late_callbacks_are_unconfirmed() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    for scenario in 0..3 {
        let (object, asynchronous, effects) = object(); start(&asynchronous);
        let cancel = Cancel::default();
        if scenario == 1 { cancel.cancel(); }
        let started = Instant::now();
        let completion = wait_completion(&effects, &cancel,
            if scenario == 2 { Some(0) } else { None }, started + Duration::from_millis(35), || None);
        assert_eq!(completion, if scenario == 0 { Completion::TimedOut } else { Completion::WaitingCancelled });
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(unsafe { asynchronous.EndOperation(S_OK_, None, 2) }.is_err());
        assert!(receipt(&object, "Performed DropEffect", 2).is_err());
        assert!(unsafe { object.GetData(&etc(15)) }.is_err());
        assert_eq!(wait(&effects), completion);
        assert_eq!(outcome(&effects, completion, fixture.files(), 2).confirmed_effect(), None);
        fixture.unchanged();
    }
}

#[test]
fn desktop_copy_does_not_confirm_a_move_but_same_identity_relocation_does() {
    let _ole = Ole::new();
    let fixture = Fixture::new();
    let desktop_path = fixture.root.join("Desktop");
    std::fs::create_dir(&desktop_path).unwrap();
    struct TestDesktop(PathBuf);
    impl Drop for TestDesktop {
        fn drop(&mut self) {
            for name in ["a", "b"] {
                let _ = std::fs::remove_file(self.0.join(name));
            }
            std::fs::remove_dir(&self.0).unwrap();
        }
    }
    let _cleanup = TestDesktop(desktop_path.clone());
    let desktop = locate(&desktop_path).unwrap();
    let items = fixture.files();
    let (_object, asynchronous, effects) = object();
    start(&asynchronous);
    for item in &items {
        let destination = desktop.path.join(item.path.file_name().unwrap());
        std::fs::copy(&item.path, destination).unwrap();
    }
    assert!(!moved_to_desktop(&items, &desktop));
    let pending = outcome(&effects, Completion::TimedOut, items.clone(), 1);
    assert_eq!(pending.confirmed_effect(), None);
    for item in &items {
        let destination = desktop.path.join(item.path.file_name().unwrap());
        std::fs::remove_file(&destination).unwrap();
        std::fs::rename(&item.path, destination).unwrap();
    }
    let completed = wait_completion(&effects, &Cancel::default(), None, Instant::now(),
        || moved_to_desktop(&items, &desktop).then_some(Completion::DesktopMoveVerified));
    assert_eq!(completed, Completion::DesktopMoveVerified);
    let verified = outcome(&effects, completed, items, 1).assessment();
    assert_eq!(verified.confirmed_effect, Some(2));
    assert!(!verified.target_end_received && !verified.source_cleanup_supported);
}

#[test]
fn v45_partial_move_replaced_and_unreadable_sources_do_not_confirm() {
    let _ole = Ole::new(); let fixture = Fixture::new(); let files = fixture.files();
    let (_, asynchronous, effects) = object(); start(&asynchronous);
    std::fs::rename(fixture.path("a"), fixture.path("a-target")).unwrap();
    assert!(unsafe { asynchronous.EndOperation(S_OK_, None, 2) }.is_err());
    assert_eq!(outcome(&effects, wait(&effects), files.clone(), 2).confirmed_effect(), None);
    std::fs::rename(fixture.path("a-target"), fixture.path("a-original")).unwrap();
    std::fs::write(fixture.path("a"), b"replacement A").unwrap();
    let mut replaced = outcome(&effects, wait(&effects), files, 1);
    assert_eq!(replaced.sources[0].1, "Replaced");
    assert_eq!(replaced.confirmed_effect(), None);
    replaced.sources[0].1 = "Unreadable: controlled test".into();
    assert_eq!(replaced.confirmed_effect(), None);
    assert_eq!(std::fs::read(fixture.path("a-original")).unwrap(), b"original A");
    assert_eq!(std::fs::read(fixture.path("a")).unwrap(), b"replacement A");
}

#[test]
fn v45_contradictory_and_malformed_receipts_cannot_confirm() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    for scenario in 0..4 {
        let (object, asynchronous, effects) = object(); start(&asynchronous);
        receipt(&object, "Performed DropEffect", 1).unwrap();
        match scenario {
            0 => { assert!(receipt(&object, "Performed DropEffect", 2).is_err()); },
            1 => receipt(&object, "Logical Performed DropEffect", 2).unwrap(),
            2 => receipt(&object, "Paste Succeeded", 0).unwrap(),
            _ => { assert!(receipt(&object, "Performed DropEffect", 3).is_err()); },
        }
        let end_effect = if scenario == 3 { 2 } else { 1 };
        let ended = unsafe { asynchronous.EndOperation(S_OK_, None, end_effect) };
        if scenario == 0 || scenario == 3 { assert!(ended.is_err()); } else { ended.unwrap(); }
        assert_eq!(outcome(&effects, wait(&effects), fixture.files(), 1).confirmed_effect(), None);
        fixture.unchanged();
    }
}

#[test]
fn v46_optimized_move_none_receipt_supports_shell_copy_or_none_drop_without_logical_format() {
    let _ole = Ole::new(); let fixture = Fixture::new(); let files = fixture.files();
    std::fs::rename(fixture.path("a"), fixture.path("a-target")).unwrap();
    std::fs::rename(fixture.path("b"), fixture.path("b-target")).unwrap();
    for asynchronous_target in [false, true] {
        for drop_effect in [0, 1, 2] {
          for performed_receipt in [false, true] {
            if !asynchronous_target && !performed_receipt { continue; }
            let (object, asynchronous, effects) = object();
            if asynchronous_target { start(&asynchronous); }
            if performed_receipt { receipt(&object, "Performed DropEffect", 0).unwrap(); }
            if asynchronous_target { unsafe { asynchronous.EndOperation(S_OK_, None, 0).unwrap(); } }
            let result = outcome(&effects, wait(&effects), files.clone(), drop_effect);
            assert_eq!(result.confirmed_effect(), Some(2));
            assert!(!result.source_cleanup_rejected);
            assert!(result.pending_reason().is_none());
            let mut conflicting = result.clone();
            conflicting.effect = 4; // Never relabel LINK feedback as MOVE.
            assert_eq!(conflicting.confirmed_effect(), None);
            conflicting.effect = drop_effect;
            for logical in [1, 4] {
                conflicting.logical = Some(logical);
                assert_eq!(conflicting.confirmed_effect(), None);
            }
          }
        }
    }
    assert_eq!(std::fs::read(fixture.path("a-target")).unwrap(), b"original A");
    assert_eq!(std::fs::read(fixture.path("b-target")).unwrap(), b"original B");
}

#[test]
fn v46_optimized_move_receipt_with_present_sources_is_never_reported_as_copy_success() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    let (object, asynchronous, effects) = object(); start(&asynchronous);
    std::fs::copy(fixture.path("a"), fixture.path("a-target")).unwrap();
    receipt(&object, "Performed DropEffect", 0).unwrap();
    unsafe { asynchronous.EndOperation(S_OK_, None, 0).unwrap(); }
    let result = outcome(&effects, wait(&effects), fixture.files(), 1);
    assert_eq!(result.confirmed_effect(), None);
    assert!(!result.source_cleanup_rejected);
    assert!(result.pending_reason().unwrap().contains("未完成"));
    fixture.unchanged();
}

#[test]
fn v46_cleanup_rejection_is_sticky_and_cannot_be_relabelled_as_success() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    for format in ["Performed DropEffect", "Paste Succeeded"] {
        let (object, asynchronous, effects) = object(); start(&asynchronous);
        assert_eq!(receipt(&object, format, 2).unwrap_err().code(), NOT_IMPL);
        receipt(&object, "Performed DropEffect", 1).unwrap();
        assert_eq!(unsafe { asynchronous.EndOperation(S_OK_, None, 1) }.unwrap_err().code(), NOT_IMPL);
        let mut result = outcome(&effects, wait(&effects), fixture.files(), 1);
        assert!(result.source_cleanup_rejected);
        assert_eq!(result.confirmed_effect(), None);
        assert!(result.pending_reason().unwrap().contains("暂不支持"));
        for (_, state) in &mut result.sources { *state = "Missing".into(); }
        assert_eq!(result.confirmed_effect(), None);
        assert!(result.pending_reason().unwrap().contains("清理已拒绝"));
        assert!(!result.pending_reason().unwrap().contains("来源已保留"));
        fixture.unchanged();
    }
}

#[test]
fn v46_async_move_cleanup_is_rejected_even_without_setdata_and_late_calls_do_not_change_it() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    let (object, asynchronous, effects) = object(); start(&asynchronous);
    assert_eq!(unsafe { asynchronous.EndOperation(S_OK_, None, 2) }.unwrap_err().code(), NOT_IMPL);
    assert!(!unsafe { asynchronous.InOperation().unwrap() }.as_bool());
    assert!(receipt(&object, "Performed DropEffect", 0).is_err());
    assert!(unsafe { asynchronous.EndOperation(S_OK_, None, 0) }.is_err());
    let result = outcome(&effects, wait(&effects), fixture.files(), 2);
    assert_eq!(result.confirmed_effect(), None);
    assert!(result.source_cleanup_rejected);
    assert!(result.pending_reason().unwrap().contains("暂不支持"));
    fixture.unchanged();
}

#[test]
fn v46_refused_setdata_leaves_medium_owned_by_the_caller_for_both_release_flags() {
    let _ole = Ole::new();
    for release in [false, true] {
        let (object, _, effects) = object();
        unsafe {
            let h = GlobalAlloc(2, 4); assert!(!h.is_null());
            let p = GlobalLock(h); assert!(!p.is_null());
            std::ptr::write_unaligned(p as *mut u32, 2); GlobalUnlock(h);
            let mut medium = STGMEDIUM { tymed: 1, u: STGMEDIUM_0 { hGlobal: HGLOBAL(h) },
                pUnkForRelease: std::mem::ManuallyDrop::new(None) };
            assert_eq!(object.SetData(&etc(format("Performed DropEffect")), &medium, release)
                .unwrap_err().code(), NOT_IMPL);
            assert!(GlobalSize(h) >= 4);
            let p = GlobalLock(h); assert!(!p.is_null());
            assert_eq!(std::ptr::read_unaligned(p as *const u32), 2); GlobalUnlock(h);
            ReleaseStgMedium(&mut medium);
        }
        assert!(effects.source_cleanup_rejected.get());
        assert!(effects.performed.get().is_none());
    }
}

#[test]
fn v46_cleanup_refusal_stays_explicit_when_target_returns_cancel_or_failure() {
    let _ole = Ole::new(); let fixture = Fixture::new();
    for asynchronous_target in [false, true] {
        for target_result in [0x80004004u32 as i32, 0x80004005u32 as i32] {
            let (object, asynchronous, effects) = object();
            if asynchronous_target { start(&asynchronous); }
            assert_eq!(receipt(&object, "Performed DropEffect", 2).unwrap_err().code(), NOT_IMPL);
            if asynchronous_target {
                unsafe { asynchronous.EndOperation(HRESULT(target_result), None, 2).unwrap(); }
            }
            let completion = wait(&effects);
            if asynchronous_target {
                assert_eq!(completion, Completion::Ended { result: target_result, effect: 2 });
            }
            for returned in [0x40100, 0x40101, 0x80004005u32 as i32] {
                let mut result = outcome(&effects, completion, fixture.files(), 2);
                result.returned = returned;
                assert_eq!(result.confirmed_effect(), None);
                let reason = result.pending_reason().unwrap();
                assert!(reason.contains("暂不支持") && reason.contains("来源已保留"));
                assert!(reason.contains("可能已有副本"));
                fixture.unchanged();
            }
        }
    }
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoMarshalInterThreadInterfaceInStream(iid: *const windows::core::GUID, object: Raw, stream: *mut Raw) -> HRESULT;
    fn CoGetInterfaceAndReleaseStream(stream: Raw, iid: *const windows::core::GUID, object: *mut Raw) -> HRESULT;
}

#[test]
fn v45_source_sta_pump_receives_real_marshalled_end_operation_from_another_thread() {
    let _ole = Ole::new();
    let source_thread = unsafe { GetCurrentThreadId() };
    let (_object, asynchronous, effects) = object(); start(&asynchronous);
    let mut stream = std::ptr::null_mut();
    unsafe { CoMarshalInterThreadInterfaceInStream(&IDataObjectAsyncCapability::IID,
        asynchronous.as_raw(), &mut stream).ok().unwrap(); }
    let stream = stream as usize;
    let (sent, received) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let _ole = Ole::new();
        assert_ne!(unsafe { GetCurrentThreadId() }, source_thread);
        let mut raw = std::ptr::null_mut();
        unsafe { CoGetInterfaceAndReleaseStream(stream as Raw, &IDataObjectAsyncCapability::IID,
            &mut raw).ok().unwrap(); }
        let proxy = unsafe { IDataObjectAsyncCapability::from_raw(raw) };
        let mode = unsafe { proxy.GetAsyncMode().unwrap() }.as_bool();
        let in_operation = unsafe { proxy.InOperation().unwrap() }.as_bool();
        let end = unsafe { proxy.EndOperation(S_OK_, None, 1) };
        sent.send((mode, in_operation, end.is_ok())).unwrap();
    });
    let completion = wait(&effects);
    assert_eq!(completion, Completion::Ended { result: 0, effect: 1 });
    assert_eq!(effects.callback_thread.get(), source_thread);
    // Keep pumping until the proxy has released its references on the target STA.
    let deadline = Instant::now() + Duration::from_secs(2);
    while !worker.is_finished() && Instant::now() < deadline {
        let mut message = MSG::default();
        unsafe {
            if PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&message); }
            MsgWaitForMultipleObjectsEx(None, 5, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    assert!(worker.is_finished());
    worker.join().unwrap();
    assert_eq!(received.try_recv().unwrap(), (true, true, true));
}

#[test]
fn two_path_drop_succeeds_before_a_previous_target_calls_end_operation() {
    let _ole = Ole::new();
    let original = Fixture::new();
    let files = original.files();
    let bytes = payload(&files).unwrap();
    let first = data(bytes.clone(), Some((files.clone(), None)));
    let asynchronous: IDataObjectAsyncCapability = first.0.cast().unwrap();
    start(&asynchronous);
    let mut queue = Handoffs::default();
    let mut track = |phase| {
        let (tx, rx) = mpsc::channel();
        queue.push(Handoff { rx, thread: Arc::new(AtomicU32::new(0)), cancel: Cancel::default(),
            phase: Arc::new(AtomicU32::new(phase)) });
        tx
    };
    let slow = track(receipts::WAITING);
    let fast = track(receipts::RELEASED);

    // A separate consumer requests a CF_HDROP while the first still holds the object.
    let (chat, effects) = data(bytes.clone(), Some((files.clone(), None)));
    let mut medium = unsafe { chat.GetData(&etc(15)) }.unwrap();
    unsafe {
        let h = medium.u.hGlobal.0;
        assert!(GlobalSize(h) >= bytes.len());
        let ptr = GlobalLock(h);
        assert!(!ptr.is_null());
        let paths = std::slice::from_raw_parts(ptr as *const u8, bytes.len()).to_vec();
        GlobalUnlock(h);
        ReleaseStgMedium(&mut medium);
        assert_eq!(paths, bytes);
        assert!(asynchronous.InOperation().unwrap().as_bool());
    }
    fast.send(Ok(outcome(&effects, wait(&effects), files.clone(), 1))).unwrap();
    let done = queue.drain_ready();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].as_ref().unwrap().assessment().status, TransferStatus::ConfirmedCopy);
    assert!(queue.waiting() && !queue.dragging());
    unsafe { asynchronous.EndOperation(S_OK_, None, 1).unwrap(); }
    slow.send(Ok(outcome(&first.1, wait(&first.1), files, 1))).unwrap();
    assert_eq!(queue.drain_ready()[0].as_ref().unwrap().assessment().status, TransferStatus::ConfirmedCopy);
    assert!(queue.is_empty());
    original.unchanged();
}

#[test]
fn synchronous_fallback_keeps_file_data_available_when_async_slots_are_full() {
    let _ole = Ole::new();
    let (object, asynchronous, effects) = object();
    effects.synchronous_only.set(true);
    unsafe {
        asynchronous.SetAsyncMode(false).unwrap();
        assert!(!asynchronous.GetAsyncMode().unwrap().as_bool());
        assert!(asynchronous.SetAsyncMode(true).is_err());
        let mut medium = object.GetData(&etc(15)).unwrap();
        ReleaseStgMedium(&mut medium);
    }
    assert_eq!(wait(&effects), Completion::Synchronous);
}
