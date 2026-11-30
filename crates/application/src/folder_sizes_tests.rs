use super::*;
use fm_contracts::{Lane, Ticket};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
struct Fixture {
    root: PathBuf,
    base: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            "fm-folder-size-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        Self { root, base }
    }
    fn directory(&self, name: &str) -> LocatedFile {
        let path = self.root.join(name);
        fs::create_dir_all(&path).unwrap();
        fm_platform_windows::locate(&path).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        use std::os::windows::fs::MetadataExt;
        assert_eq!(self.root.parent(), Some(self.base.as_path()));
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-folder-size-")
        );
        if fs::symlink_metadata(&self.root)
            .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
        {
            fs::remove_dir_all(&self.root).unwrap();
        }
    }
}
fn binding(session: u64, generation: u64, revision: u64) -> Binding {
    Binding {
        ticket: Ticket {
            session,
            lane: Lane::Directory,
            generation,
        },
        revision,
    }
}
fn wait(controller: &mut Controller, binding: Binding) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controller.poll(binding).unwrap() {
        assert!(Instant::now() < deadline, "measurement did not finish");
        std::thread::park_timeout(Duration::from_millis(5));
    }
}
#[test]
fn invalidated_automatic_result_retires_expiry_on_the_same_binding() {
    let f = Fixture::new();
    let root = f.directory("automatic-root");
    let path = root.path.join("child"); fs::create_dir(&path).unwrap();
    let file = fm_platform_windows::locate(&path).unwrap();
    fs::write(path.join("owned.txt"), b"abc").unwrap();
    let mut c = Controller::default(); let bound = binding(349, 1, 10);
    c.begin_automatic(bound, file.clone(), root.clone(), Limits::default()).unwrap(); wait(&mut c, bound);
    assert_eq!(c.measurement(bound, &file).and_then(Measurement::known_bytes), Some(3));
    assert!(!c.expire(bound), "unchanged results must remain cached");
    fs::write(path.join("owned.txt"), b"abcdef").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while c.measurement(bound, &file).is_some() {
        assert!(Instant::now() < deadline, "real recursive proof must observe the owned change");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(c.expire(bound), "invalid continuity must retire completed state and unlock one new pump");
    assert!(!c.expire(bound), "repeated renders must not retire the same result twice");
    assert!(!c.busy(bound));
    assert_eq!(c.next_id, 1, "retirement must not secretly start a scan");
    c.begin_automatic(bound, file.clone(), root, Limits::default()).unwrap(); wait(&mut c, bound);
    assert_eq!(c.measurement(bound, &file).and_then(Measurement::known_bytes), Some(6));
    for _ in 0..20 { c.synchronize(bound).unwrap(); assert!(!c.expire(bound)); }
    assert_eq!(c.next_id, 2, "valid replacement must not be requeued on every render");
}
#[test]
fn unchanged_measured_directory_reopens_in_another_session_without_scanning() {
    let f=Fixture::new();let directory=f.directory("cached");
    fs::write(directory.path.join("owned.txt"),b"1234567").unwrap();
    let mut c=Controller::default();let old=binding(1,1,10);
    c.begin(old,Mode::Single,vec![directory.clone()],Limits::default()).unwrap();wait(&mut c,old);
    assert_eq!(c.measurement(old,&directory).map(|m|m.bytes),Some(7));
    c.close(1);let reopened=binding(2,8,500);c.synchronize(reopened).unwrap();
    assert_eq!(c.measurement(reopened,&directory).map(|m|m.bytes),Some(7));
    assert!(!c.busy(reopened));assert!(!c.poll(reopened).unwrap());
}
#[test]
fn a_deep_write_while_no_view_exists_invalidates_the_cached_total() {
    let f=Fixture::new();let directory=f.directory("changed");
    fs::create_dir(directory.path.join("deep")).unwrap();
    fs::write(directory.path.join("deep/owned.txt"),b"123").unwrap();
    let mut c=Controller::default();let old=binding(1,1,10);
    c.begin(old,Mode::Single,vec![directory.clone()],Limits::default()).unwrap();wait(&mut c,old);
    c.close(1);let reopened=binding(2,8,500);c.synchronize(reopened).unwrap();
    assert_eq!(c.measurement(reopened,&directory).map(|m|m.bytes),Some(3));assert_eq!(c.next_id,1);
    fs::write(directory.path.join("deep/owned.txt"),b"123456789").unwrap();
    let deadline=Instant::now()+Duration::from_secs(3);
    while c.measurement(reopened,&directory).is_some(){assert!(Instant::now()<deadline,"deep write retained a stale complete total");std::thread::sleep(Duration::from_millis(5));}
    assert_eq!(c.next_id,1,"invalidation must not secretly recompute");
    c.begin(reopened,Mode::Single,vec![directory.clone()],Limits::default()).unwrap();wait(&mut c,reopened);
    assert_eq!(c.measurement(reopened,&directory).map(|m|m.bytes),Some(9));assert_eq!(c.next_id,2);
}
#[test]
fn a_file_operation_pause_invalidates_cache_and_releases_native_read_ownership() {
    let f=Fixture::new();let directory=f.directory("paused");fs::write(directory.path.join("owned.txt"),b"123").unwrap();
    let mut c=Controller::default();let old=binding(1,1,10);c.begin(old,Mode::Single,vec![directory.clone()],Limits::default()).unwrap();wait(&mut c,old);
    c.close(1);let reopened=binding(2,8,500);c.synchronize(reopened).unwrap();assert!(c.measurement(reopened,&directory).is_some());
    let pause=fm_contracts::file_reads().pause(std::slice::from_ref(&directory.path),&Cancel::default()).unwrap();
    let deadline=Instant::now()+Duration::from_secs(3);
    while c.measurement(reopened,&directory).is_some(){assert!(Instant::now()<deadline,"cancelled monitor proof remained reusable");std::thread::sleep(Duration::from_millis(5));}
    fs::write(directory.path.join("owned.txt"),b"12345").unwrap();drop(pause);
    assert_eq!(c.next_id,1);c.begin(reopened,Mode::Single,vec![directory.clone()],Limits::default()).unwrap();wait(&mut c,reopened);
    assert_eq!(c.measurement(reopened,&directory).map(|m|m.bytes),Some(5));
}
#[test]
fn isolated_nested_and_empty_directories_single_and_batch_flow() {
    let f = Fixture::new();
    let a = f.directory("a");
    let b = f.directory("empty");
    fs::create_dir(a.path.join("nested")).unwrap();
    fs::write(a.path.join("one.txt"), b"123").unwrap();
    fs::write(a.path.join("nested/two.txt"), b"45678").unwrap();
    let mut controller = Controller::default();
    let bound = binding(1, 1, 1);
    controller.synchronize(bound).unwrap();
    assert!(matches!(controller.snapshot(bound), Some(Snapshot::Idle)));
    controller
        .begin(bound, Mode::Single, vec![a.clone()], Limits::default())
        .unwrap();
    wait(&mut controller, bound);
    let Some(Snapshot::Ready { measurements, .. }) = controller.snapshot(bound) else {
        panic!("no terminal snapshot")
    };
    assert_eq!(
        (
            measurements[0].bytes,
            measurements[0].files,
            measurements[0].directories
        ),
        (8, 2, 2)
    );
    assert_eq!(measurements[0].status, Status::Complete);
    controller
        .begin(bound, Mode::Batch, vec![a, b], Limits::default())
        .unwrap();
    wait(&mut controller, bound);
    let Some(Snapshot::Ready { measurements, .. }) = controller.snapshot(bound) else {
        panic!("no batch snapshot")
    };
    assert_eq!(measurements.len(), 2);
    assert_eq!(measurements[1].bytes, 0);
    assert_eq!(measurements[1].status, Status::Complete);
}
#[test]
fn navigation_revision_cancellation_and_close_drop_old_results() {
    let f = Fixture::new();
    let directory = f.directory("one");
    fs::write(directory.path.join("one"), b"content").unwrap();
    let mut controller = Controller::default();
    let a = binding(1, 1, 1);
    let b = binding(1, 2, 1);
    controller
        .begin(a, Mode::Single, vec![directory.clone()], Limits::default())
        .unwrap();
    controller.synchronize(b).unwrap();
    assert!(controller.snapshot(a).is_none());
    assert!(matches!(controller.snapshot(b), Some(Snapshot::Idle)));
    assert!(!controller.poll(b).unwrap());
    controller
        .begin(b, Mode::Single, vec![directory.clone()], Limits::default())
        .unwrap();
    controller.cancel(1);
    assert!(controller.busy(b));assert!(controller.cancellation_requested(b));
    assert!(matches!(controller.snapshot(b), Some(Snapshot::Measuring{..})));
    assert!(controller.begin(b,Mode::Single,vec![directory.clone()],Limits::default()).is_err(),"stopping request retains its receiver");
    wait(&mut controller,b);
    assert!(!controller.busy(b));
    assert!(matches!(controller.snapshot(b),Some(Snapshot::Ready{..})),"only an actual worker response finishes cancellation");
    // A tiny real directory may have completed before the cancel flag was seen.
    let status=&controller.measurement(b,&directory).unwrap().status;
    assert!(matches!(status,Status::Cancelled|Status::Complete),"unexpected terminal: {status:?}");
    controller
        .begin(b, Mode::Single, vec![directory], Limits::default())
        .unwrap();
    wait(&mut controller, b);
    let revision = binding(1, 2, 2);
    controller.synchronize(revision).unwrap();
    assert!(controller.snapshot(b).is_none());
    assert!(matches!(
        controller.snapshot(revision),
        Some(Snapshot::Idle)
    ));
    controller.close(1);
    assert!(controller.snapshot(revision).is_none());
}
#[test]
fn failures_partial_budgets_and_duplicate_batch_remain_explicit() {
    let f = Fixture::new();
    let mut directory = f.directory("one");
    fs::write(directory.path.join("first"), b"123").unwrap();
    fs::write(directory.path.join("second"), b"456").unwrap();
    let limited = fm_directory::folder_size::measure(
        &directory,
        &Cancel::default(),
        Limits {
            entries: 1,
            ..Default::default()
        },
    );
    assert_eq!(limited.status, Status::Partial);
    assert_eq!(limited.files, 1);
    assert_eq!(limited.issues, 1);
    let cancel = Cancel::default();
    cancel.cancel();
    assert_eq!(
        fm_directory::folder_size::measure(&directory, &cancel, Limits::default()).status,
        Status::Cancelled
    );
    let mut controller = Controller::default();
    let bound = binding(1, 1, 1);
    assert!(
        controller
            .begin(
                bound,
                Mode::Single,
                vec![directory.clone(), directory.clone()],
                Limits::default()
            )
            .is_err()
    );
    assert!(
        controller
            .begin(
                bound,
                Mode::Batch,
                vec![directory.clone(), directory.clone()],
                Limits::default()
            )
            .is_err()
    );
    directory.id.object ^= 1;
    assert!(matches!(
        fm_directory::folder_size::measure(&directory, &Cancel::default(), Limits::default())
            .status,
        Status::Failed(_)
    ));
}
#[test]
fn directory_junction_is_reported_and_not_traversed() {
    let f = Fixture::new();
    let root = f.directory("root");
    let outside = f.directory("outside");
    fs::write(outside.path.join("outside"), b"must-not-count").unwrap();
    let link = root.path.join("link");
    let created = std::os::windows::fs::symlink_dir(&outside.path, &link);
    if created.is_err() {
        eprintln!("SKIP reparse fixture: symlink privilege unavailable");
        return;
    }
    let measured = fm_directory::folder_size::measure(&root, &Cancel::default(), Limits::default());
    fs::remove_dir(&link).unwrap();
    assert_eq!(measured.bytes, 0);
    assert_eq!(measured.skipped_links, 1);
    assert_eq!(measured.status, Status::Complete);
    assert!(matches!(
        fm_directory::folder_size::measure(
            &LocatedFile {
                path: link,
                id: outside.id
            },
            &Cancel::default(),
            Limits::default()
        )
        .status,
        Status::Failed(_)
    ));
}

#[test]
fn folder_size_native_missing_path_and_product_identity_failures_remain_distinct() {
    let f = Fixture::new();
    let mut directory = f.directory("one");
    directory.id.object ^= 1;
    let value = fm_directory::folder_size::measure(&directory, &Cancel::default(), Limits::default());
    let Status::Failed(error) = value.status else { panic!("expected identity failure"); };
    assert_eq!(error.kind, FailureKind::Product);
    assert_eq!(error.stage, Stage::Identity);
    assert_eq!(error.os_code, None);
    assert_eq!(error.path, Some(directory.path.clone()));
    directory.path = f.root.join("missing-owned-directory");
    let value = fm_directory::folder_size::measure(&directory, &Cancel::default(), Limits::default());
    assert_eq!(value.known_bytes(), None);
    let Status::Failed(error) = value.status else { panic!("expected native open failure"); };
    assert_eq!(error.kind, FailureKind::NativeIo);
    assert_eq!(error.stage, Stage::DirectoryLease);
    assert!(matches!(error.os_code, Some(2 | 3)));
    assert_eq!(error.path, Some(directory.path));
}

#[test]
fn folder_size_real_empty_directory_and_budget_limited_zero_are_distinct() {
    let f = Fixture::new();
    let empty = f.directory("empty");
    let measured = fm_directory::folder_size::measure(&empty, &Cancel::default(), Limits::default());
    assert_eq!(measured.status, Status::Complete);
    assert_eq!(measured.known_bytes(), Some(0));
    let nested = f.directory("one/nested");
    fs::write(nested.path.join("payload"), b"not-yet-counted").unwrap();
    let directory = fm_platform_windows::locate(&f.root.join("one")).unwrap();
    let measured = fm_directory::folder_size::measure(&directory, &Cancel::default(),
        Limits { entries: 1, ..Default::default() });
    assert_eq!(measured.status, Status::Partial);
    assert_eq!(measured.bytes, 0);
    assert_eq!(measured.known_bytes(), None);
    assert_eq!(measured.problems[0].kind, FailureKind::Product);
    assert_eq!(measured.problems[0].stage, Stage::EntryBudget);
    assert_eq!(measured.problems[0].path, Some(directory.path));
}

#[test]
fn cache_monitor_requires_the_requested_directory_identity_before_native_registration() {
    use fm_directory::folder_size::{Client,Request,Binding,Mode,Limits,Status};
    use fm_contracts::{Cancel,Ticket,Lane};
    use std::{fs,time::{SystemTime,UNIX_EPOCH,Duration}};
    let base=std::env::temp_dir().canonicalize().unwrap();
    let root=base.join(format!("fm-cache-identity-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {fn drop(&mut self){if self.0.is_dir(){let _=std::fs::remove_dir(&self.0);}}}
    let _cleanup=Cleanup(root.clone());
    let file=fm_platform_windows::locate(&root).unwrap();let mut wrong=file.clone();wrong.id.object^=1;
    let binding=Binding{ticket:Ticket{session:99,lane:Lane::Directory,generation:1},revision:1};
    let client=Client::shared().unwrap();
    let(rx,normal_proofs)=client.submit_cached(Request{id:1,binding,mode:Mode::Single,directories:vec![file.clone()],limits:Limits::default(),cancel:Cancel::default()},vec![]).unwrap();
    let normal=rx.recv_timeout(Duration::from_secs(4)).unwrap();assert_eq!(normal.measurements[0].status,Status::Complete);
    let normal_proof=normal_proofs.get(&file).expect("normal cache continuity control");
    let(rx,proofs)=client.submit_cached(Request{id:2,binding,mode:Mode::Single,directories:vec![wrong.clone()],limits:Limits::default(),cancel:Cancel::default()},vec![]).unwrap();
    let result=rx.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(matches!(result.measurements[0].status,Status::Failed(_)),"wrong identity must not measure");
    assert!(proofs.get(&wrong).is_none(),"cache monitor admitted a native path before verifying the requested identity");
    assert!(normal_proof.valid(),"a rejected identity must not retire an unrelated valid cache owner");
}
