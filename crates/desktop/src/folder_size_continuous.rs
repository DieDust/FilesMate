//! Continuous mode owns one finite discovery/poll task per accepted directory content epoch.
use crate::*;
use fm_application::folder_sizes::{Binding as SizeBinding, Stage as SizeStage, Mode, Limits};
use std::sync::mpsc::{Receiver, TryRecvError};
#[path="folder_size_request_feedback.rs"]
mod request_feedback;

type PageResult = Result<fm_application::FolderSizePage, String>;
// A discovery failure has no Controller result/expiry to wake it. Keep its
// bounded recovery separate from successful scan markers and file terminals.
pub(super) struct DiscoveryRetry {
    binding: SizeBinding,
    failures: u8,
    nonce: u64,
    retry_at: Option<Instant>, // None is the explicit exhausted/paused terminal.
}
#[cfg(test)]
mod retirement_tests {
    use super::*;
    use ::core::prelude::v1::test;
    fn binding() -> SizeBinding {
        SizeBinding { ticket: fm_contracts::Ticket {session:353,lane:fm_contracts::Lane::Directory,generation:1},revision:10 }
    }
    fn state() -> super::super::State {
        let mut s=super::super::State::default();s.auto_sizes=true;s
    }
    fn finish(s:&mut super::super::State,b:SizeBinding,n:u64)->bool {
        s.finish_folder_size_pump(b,n,Some(b),1,None)
    }
    // Actual Controller + native recursive proof + actual production host transitions.
    // The finite test owns the interleaving at the last-candidate/finish boundary;
    // it does not claim to run a GPUI future or stress the cross-parent monitor cap.
    fn invalidation_order(retire_first:bool) {
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let path=base.join(if retire_first {"retire-first"} else {"finish-first"});
        std::fs::create_dir(&path).unwrap();
        let child=path.join("A");std::fs::create_dir(&child).unwrap();
        let payload=child.join("owned.txt");std::fs::write(&payload,b"abc").unwrap();
        let root=fm_platform_windows::locate(&path).unwrap();let a=fm_platform_windows::locate(&child).unwrap();
        let b=binding();let mut s=state();
        assert!(s.start_folder_size_pump(b,1));
        s.sizes.begin_automatic(b,a.clone(),root.clone(),Limits::default()).unwrap();
        wait(&mut s.sizes,b);
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(3));
        assert!(!s.retire_folder_size_results(b));
        // A has passed its final candidate; the old finite pump still owns nonce1.
        if !retire_first {assert!(finish(&mut s,b,1));}
        std::fs::write(&payload,b"abcdef").unwrap();
        let deadline=Instant::now()+Duration::from_secs(3);
        while s.sizes.measurement(b,&a).is_some() {
            assert!(Instant::now()<deadline,"native proof did not invalidate");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(s.retire_folder_size_results(b));
        assert!(!s.retire_folder_size_results(b),"retirement is one-shot");
        if retire_first {
            assert!(!s.start_folder_size_pump(b,2),"old owner must stay exclusive");
            assert_eq!(s.size_pumps.get(&353),Some(&(b,1)));
            assert!(finish(&mut s,b,1));
        }
        let mut replacements=0;
        for nonce in 2..22 {
            if s.start_folder_size_pump(b,nonce) {
                replacements+=1;
                s.sizes.begin_automatic(b,a.clone(),root.clone(),Limits::default()).unwrap();
                wait(&mut s.sizes,b);
                assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(6));
                assert!(finish(&mut s,b,nonce));
            }
            assert!(!s.retire_folder_size_results(b));
        }
        assert_eq!(replacements,1,"retirement must survive old completion and admit exactly one replacement");
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(6));
    }
    fn wait(c:&mut fm_application::folder_sizes::Controller,b:SizeBinding) {
        let deadline=Instant::now()+Duration::from_secs(5);
        while !c.poll(b).unwrap() {
            assert!(Instant::now()<deadline,"owned measurement did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    #[test] fn retire_before_finish_requeues_once() {invalidation_order(true);}
    #[test] fn finish_before_retire_requeues_once() {invalidation_order(false);}
    #[test] fn discovery_failure_recovers_without_user_toggle() {
        let b=binding(); let mut s=state();
        assert!(s.start_folder_size_pump(b,1));
        assert!(s.finish_folder_size_pump(b,1,Some(b),0,Some("candidate queue refused".into())));
        assert!(s.sizes.next_expiry(b).is_none(),"no measurement exists to wake this pass");
        assert!(!s.start_folder_size_pump(b,2),"failure must not spin in the same render");
        let deadline=Instant::now()+Duration::from_secs(2);
        let mut recovered=false;
        while Instant::now()<deadline {
            if s.start_folder_size_pump(b,3) {recovered=true;break;}
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(recovered,"transient discovery failure permanently blocked same-binding automatic recovery");
        // Recovery reaches the real Controller/owned native reader, not just an empty admission.
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let root=base.join("discovery-recovered");std::fs::create_dir(&root).unwrap();
        let child=root.join("A");std::fs::create_dir(&child).unwrap();std::fs::write(child.join("owned.txt"),b"abc").unwrap();
        let root=fm_platform_windows::locate(&root).unwrap();let a=fm_platform_windows::locate(&child).unwrap();
        s.sizes.begin_automatic(b,a.clone(),root,Limits::default()).unwrap();wait(&mut s.sizes,b);
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(3));
        assert!(s.finish_folder_size_pump(b,3,Some(b),1,None));
        for n in 4..104 {assert!(!s.start_folder_size_pump(b,n),"normal completion must not spin");}
        assert!(s.auto_sizes,"recovery must not require toggling automatic mode");
    }
    #[test] fn operations_pause_recovers_same_candidate_without_toggle() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let root=base.join("operations-recovered");std::fs::create_dir(&root).unwrap();
        let child=root.join("A");std::fs::create_dir(&child).unwrap();std::fs::write(child.join("owned.txt"),b"abc").unwrap();
        let root=fm_platform_windows::locate(&root).unwrap();let a=fm_platform_windows::locate(&child).unwrap();
        let id=s.sizes.begin_automatic(b,a.clone(),root.clone(),Limits::default()).unwrap();
        assert!(s.sizes.pending(b,&a));
        // Same production busy gate as the pump. Cancellation precedes poll even if
        // the native reader has already replied; Controller still owns this request.
        assert!(s.folder_size_operations_paused(b,Some(id),true));
        assert!(!s.sizes.busy(b));
        for nonce in 2..102 {
            assert!(s.folder_size_operations_paused(b,Some(id),true));
            assert!(!s.start_folder_size_pump(b,nonce),"busy retains exactly the original pump");
        }
        assert!(!s.folder_size_operations_paused(b,Some(id),false));
        // This is the real pump's next candidate admission predicate, not manual retry.
        assert!(s.sizes.measurement(b,&a).is_none(),"internal operations cancellation permanently cached as a result; automatic pump skips its interrupted candidate");
        let replacement=s.sizes.begin_automatic(b,a.clone(),root,Limits::default()).unwrap();
        assert_ne!(replacement,id);wait(&mut s.sizes,b);
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(3));
        assert!(finish(&mut s,b,1));
        for nonce in 102..202 {assert!(!s.start_folder_size_pump(b,nonce));}
        assert!(s.auto_sizes);assert_eq!(s.size_scanned.get(&353),Some(&b));
    }
    #[test] fn operations_pause_does_not_cancel_an_unowned_manual_request() {
        let b=binding();let mut s=state();
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let path=base.join("operations-manual");std::fs::create_dir(&path).unwrap();std::fs::write(path.join("owned.txt"),b"manual").unwrap();
        let a=fm_platform_windows::locate(&path).unwrap();
        let id=s.sizes.begin(b,Mode::Single,vec![a.clone()],Limits::default()).unwrap();
        for _ in 0..100 {
            assert!(s.folder_size_operations_paused(b,None,true));
            assert!(s.folder_size_operations_paused(b,Some(id+1),true));
            assert!(s.sizes.pending(b,&a));
            assert!(matches!(s.sizes.snapshot(b),Some(fm_application::folder_sizes::Snapshot::Measuring{id:current,..}) if *current==id));
        }
        assert!(!s.folder_size_operations_paused(b,None,false));wait(&mut s.sizes,b);
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(6));
    }
    #[test] fn operations_pause_preserves_other_completed_measurements() {
        let b=binding();let mut s=state();
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let path=base.join("operations-completed");std::fs::create_dir(&path).unwrap();
        let ap=path.join("A");let bp=path.join("B");std::fs::create_dir(&ap).unwrap();std::fs::create_dir(&bp).unwrap();
        std::fs::write(ap.join("owned.txt"),b"abc").unwrap();std::fs::write(bp.join("owned.txt"),b"xyz").unwrap();
        let root=fm_platform_windows::locate(&path).unwrap();let a=fm_platform_windows::locate(&ap).unwrap();let other=fm_platform_windows::locate(&bp).unwrap();
        s.sizes.begin_automatic(b,a.clone(),root.clone(),Limits::default()).unwrap();wait(&mut s.sizes,b);
        let id=s.sizes.begin_automatic(b,other.clone(),root,Limits::default()).unwrap();
        assert!(s.folder_size_operations_paused(b,Some(id),true));
        for _ in 0..100 {
            assert!(s.folder_size_operations_paused(b,Some(id),true));
            assert!(!s.sizes.busy(b));
            assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(3));
            assert!(s.sizes.measurement(b,&other).is_none());
        }
        assert!(!s.folder_size_operations_paused(b,Some(id),false));
        assert_eq!(s.sizes.measurement(b,&a).and_then(|m|m.known_bytes()),Some(3));
    }
    #[test] fn operations_pause_keeps_explicit_cancellation_terminal() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let path=base.join("operations-explicit");std::fs::create_dir(&path).unwrap();std::fs::write(path.join("owned.txt"),b"abc").unwrap();
        let a=fm_platform_windows::locate(&path).unwrap();
        let id=s.sizes.begin(b,Mode::Single,vec![a.clone()],Limits::default()).unwrap();
        // The explicit Browser command turns automatic mode Off and cancels;
        // these Controller terminals must not become internally resumable.
        s.auto_sizes=false;s.size_pumps.clear();s.size_scanned.clear();s.sizes.cancel(353);
        assert!(!s.finish_folder_size_pump(b,1,None,1,None));
        // Follow the production ownership gate. A retired pump must never
        // pause the pending request while explicit cancellation is in flight.
        let root=fm_platform_windows::locate(&base).unwrap();
        let mut retries=0;
        let mut published=false;
        for paused in [true,false] {
            assert!(s.folder_size_candidate_step(b,1,Some(b),Some(id),&a,&root,paused,1,
                &mut retries,&mut published).is_none());
            assert!(s.sizes.cancellation_requested(b));
        }
        wait(&mut s.sizes,b);
        assert_eq!(retries,0);assert!(!published);
        for _ in 0..100 {
            assert!(s.folder_size_operations_paused(b,Some(id),true));
            assert!(!s.folder_size_operations_paused(b,Some(id),false));
            s.sizes.synchronize(b).unwrap();assert!(!s.sizes.poll(b).unwrap());
            assert!(!s.sizes.busy(b));
            assert!(matches!(s.sizes.measurement(b,&a).map(|m|&m.status),Some(fm_application::folder_sizes::Status::Cancelled)));
        }
        assert!(!s.auto_sizes);assert!(s.size_pumps.is_empty());
    }
    #[test] fn operations_pause_cannot_touch_a_rebound_or_closed_controller() {
        let old=binding();let mut new=old;new.ticket.generation+=1;new.revision+=1;let mut s=state();
        let base=std::path::PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
        let path=base.join("operations-rebound");std::fs::create_dir(&path).unwrap();std::fs::write(path.join("owned.txt"),b"abc").unwrap();
        let a=fm_platform_windows::locate(&path).unwrap();
        let id=s.sizes.begin(old,Mode::Single,vec![a.clone()],Limits::default()).unwrap();
        s.sizes.synchronize(new).unwrap();let next=s.sizes.begin(new,Mode::Single,vec![a.clone()],Limits::default()).unwrap();
        assert!(s.folder_size_operations_paused(old,Some(id),true));
        assert!(s.folder_size_operations_paused(new,Some(id),true));
        assert!(s.sizes.pending(new,&a));
        assert!(matches!(s.sizes.snapshot(new),Some(fm_application::folder_sizes::Snapshot::Measuring{id:current,..}) if *current==next));
        wait(&mut s.sizes,new);assert_eq!(s.sizes.measurement(new,&a).and_then(|m|m.known_bytes()),Some(3));
        s.sizes.close(353);assert!(s.folder_size_operations_paused(new,Some(next),true));
        assert!(s.sizes.snapshot(new).is_none());assert!(!s.sizes.busy(new));
    }
    #[test] fn persistent_discovery_failure_stops_after_three_backed_off_retries() {
        let b=binding();let mut s=state();let mut nonce=1;
        assert!(s.start_folder_size_pump(b,nonce));
        for failures in 1..=4 {
            assert!(s.finish_folder_size_pump(b,nonce,Some(b),0,Some("candidate failure".into())));
            for n in 20..120 {assert!(!s.start_folder_size_pump(b,n),"no render-time retry spin");}
            let delay=s.folder_size_discovery_retry_delay(b,nonce);
            if failures<=3 {
                assert!(delay.is_some_and(|d|d>Duration::ZERO && d<=Duration::from_millis(250 << (failures-1))));
                // Advance only this real State deadline; no production sleep/timeout is changed.
                s.size_discovery_retries.get_mut(&b.ticket.session).unwrap().retry_at=Some(Instant::now());
                nonce+=1;assert!(s.start_folder_size_pump(b,nonce));
            } else {
                assert!(delay.is_none(),"permanent error must have no further timer");
                assert!(s.size_auto_status[&b.ticket.session].contains("自动统计暂停"));
            }
        }
        assert!(s.auto_sizes);assert!(s.sizes.next_expiry(b).is_none());
    }
    #[test] fn discovery_retry_ignores_stale_nonce_new_binding_and_disabled_mode() {
        let old=binding();let mut new=old;new.revision+=1;
        let mut s=state();assert!(s.start_folder_size_pump(old,1));
        assert!(s.finish_folder_size_pump(old,1,Some(old),0,Some("candidate failure".into())));
        assert!(s.folder_size_discovery_retry_delay(old,1).is_some());
        assert!(s.folder_size_discovery_retry_delay(old,99).is_none());
        assert!(s.start_folder_size_pump(new,2));
        assert!(s.folder_size_discovery_retry_delay(old,1).is_none());
        assert!(!s.finish_folder_size_pump(old,1,Some(new),0,Some("late".into())));
        assert!(s.finish_folder_size_pump(new,2,Some(new),0,Some("new failure".into())));
        assert!(s.folder_size_discovery_retry_delay(new,2).is_some());
        s.auto_sizes=false;
        assert!(s.folder_size_discovery_retry_delay(new,2).is_none());
    }
    #[test] fn successful_discovery_clears_its_retry_budget_but_stays_scanned() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        assert!(s.finish_folder_size_pump(b,1,Some(b),0,Some("candidate failure".into())));
        s.size_discovery_retries.get_mut(&b.ticket.session).unwrap().retry_at=Some(Instant::now());
        assert!(s.start_folder_size_pump(b,2));
        assert!(s.folder_size_discovery_retry_delay(b,1).is_none(),"active replacement rejects old timer");
        assert!(s.finish_folder_size_pump(b,2,Some(b),0,None));
        assert!(!s.size_discovery_retries.contains_key(&b.ticket.session));
        assert!(s.folder_size_discovery_retry_delay(b,1).is_none());
        for n in 3..103 {assert!(!s.start_folder_size_pump(b,n));}
    }
    #[test] fn stale_or_disabled_failure_does_not_schedule_recovery() {
        let old=binding();let mut new=old;new.ticket.generation+=1;
        let mut s=state();assert!(s.start_folder_size_pump(old,1));
        assert!(s.finish_folder_size_pump(old,1,Some(new),0,Some("stale current".into())));
        assert!(s.size_discovery_retries.is_empty());
        assert!(s.start_folder_size_pump(new,2));s.auto_sizes=false;
        assert!(s.finish_folder_size_pump(new,2,None,0,Some("disabled".into())));
        assert!(s.size_discovery_retries.is_empty());
    }
    #[test] fn unchanged_completion_does_not_spin() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        for n in 2..22 {assert!(!s.start_folder_size_pump(b,n));}
        assert!(finish(&mut s,b,1));
        for n in 22..42 {assert!(!s.retire_folder_size_results(b));assert!(!s.start_folder_size_pump(b,n));}
    }
    #[test] fn old_nonce_completion_cannot_retire_replacement_owner() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        s.size_pumps.clear();s.size_scanned.clear(); // existing toggle-off/on ownership retirement
        assert!(s.start_folder_size_pump(b,2));s.size_auto_status.insert(353,"replacement".into());
        assert!(!finish(&mut s,b,1));
        assert_eq!(s.size_pumps.get(&353),Some(&(b,2)));
        assert_eq!(s.size_auto_status.get(&353).map(String::as_str),Some("replacement"));
        assert!(finish(&mut s,b,2));assert!(!s.start_folder_size_pump(b,3));
    }
    #[test] fn old_binding_completion_cannot_pollute_new_binding() {
        let old=binding();let mut new=old;new.ticket.generation+=1;new.revision+=1;
        let mut s=state();assert!(s.start_folder_size_pump(old,1));assert!(s.start_folder_size_pump(new,2));
        s.size_auto_status.insert(353,"new root".into());
        assert!(!s.finish_folder_size_pump(old,1,Some(new),1,None));
        assert_eq!(s.size_pumps.get(&353),Some(&(new,2)));
        assert_eq!(s.size_auto_status.get(&353).map(String::as_str),Some("new root"));
        assert!(finish(&mut s,new,2));assert_eq!(s.size_scanned.get(&353),Some(&new));
        assert!(!s.finish_folder_size_pump(old,1,Some(new),1,None));
        assert_eq!(s.size_scanned.get(&353),Some(&new));
    }
    #[test] fn closed_or_disabled_owner_cannot_be_marked_scanned_by_late_finish() {
        let b=binding();let mut s=state();assert!(s.start_folder_size_pump(b,1));
        s.size_pumps.clear();s.size_scanned.clear();s.auto_sizes=false;
        assert!(!s.finish_folder_size_pump(b,1,None,1,None));
        assert!(s.size_scanned.is_empty());assert!(s.size_auto_status.is_empty());
    }
}
#[cfg(all(test,windows))]
mod native_cancel_tests {
    use super::*;
    use ::core::prelude::v1::test;
    use fm_contracts::{Cancel,FileRequest,FileCommand,OperationIntent,OperationKind,CommandOrigin,OPERATION_SCHEMA};
    use fm_application::folder_sizes::{Snapshot,Status};
    struct Drive {
        state: super::super::State,
        binding: SizeBinding,
        root: LocatedFile,
        file: LocatedFile,
        base: PathBuf,
        request: Option<u64>,
        submitted: usize,
        retries: usize,
        sample: Instant,
        copy_number: std::cell::Cell<u64>,
    }
    impl Drive {
        fn new(name:&str)->Self {
            let parent=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"));
            let base=parent.join(name);std::fs::create_dir(&base).unwrap();
            let root=base.join("measured");std::fs::create_dir(&root).unwrap();
            let file=root.join("A");std::fs::create_dir(&file).unwrap();
            for n in 0..8192 {std::fs::write(file.join(format!("owned-{n:04}.txt")),b"abc").unwrap();}
            std::fs::create_dir(base.join("copy-target")).unwrap();
            let binding=SizeBinding{ticket:fm_contracts::Ticket{session:368,lane:fm_contracts::Lane::Directory,generation:1},revision:10};
            let mut state=super::super::State::default();state.auto_sizes=true;
            assert!(state.start_folder_size_pump(binding,1));
            Self{state,binding,root:fm_platform_windows::locate(&root).unwrap(),file:fm_platform_windows::locate(&file).unwrap(),base,request:None,submitted:0,retries:0,sample:Instant::now(),copy_number:std::cell::Cell::new(0)}
        }
        fn step(&mut self,paused:bool)->Option<(bool,Option<u64>)> {
            let mut published=false;
            let a=self.state.folder_size_candidate_step(self.binding,1,Some(self.binding),self.request,&self.file,&self.root,paused,self.submitted,&mut self.retries,&mut published);
            self.sample=Instant::now();
            let a=a.map(|r|r.expect("real candidate step failed"));
            if let Some((_,Some(id)))=a {self.request=Some(id);self.submitted+=1;}
            a
        }
        fn start_and_wait_for_native_walk(&mut self) {
            assert!(matches!(self.step(false),Some((false,Some(_)))));
            self.wait_for_native_walk();
        }
        fn wait_for_native_walk(&mut self) {
            let target=PathBuf::from(std::env::var_os("FM_DIRECTORY_TIMING").expect("owned diagnostics required"));
            let mut leaf=target.file_name().unwrap().to_os_string();leaf.push(".bounded-v1");
            let trace=target.with_file_name(leaf);
            assert!(fm_contracts::directory_timing::enabled(),"real finite diagnostics not enabled");
            let end=Instant::now()+Duration::from_secs(3);
            loop {
                let seen=(0..4).any(|slot|std::fs::read_to_string(trace.join(format!("directory-{slot:02}.jsonl"))).ok()
                    .is_some_and(|s|s.lines().filter_map(|l|serde_json::from_str::<serde_json::Value>(l).ok()).any(|r|
                        r["phase"]=="folder_size_walk" && r["root"].as_str()==self.file.path.to_str()
                            && r["detail"]["request"].as_u64()==self.request)));
                if seen {break;}
                assert!(Instant::now()<end,"real worker walk boundary not observed");
                std::thread::yield_now();
            }
            // Existing diagnostic boundary precedes native registration. The
            // actual Ready Cancelled assertion below, not this timing observation,
            // proves that the real reader registered and was interrupted.
            std::thread::sleep(Duration::from_millis(2));
        }
        fn copy_through_real_policy_and_coordinator(&self) {
            let source=fm_platform_windows::locate(&self.file.path.join("owned-0000.txt")).unwrap();
            let number=self.copy_number.get();self.copy_number.set(number+1);
            let target_path=if number==0 {self.base.join("copy-target")} else {let p=self.base.join(format!("copy-target-{number}"));std::fs::create_dir(&p).unwrap();p};
            let target=fm_platform_windows::locate(&target_path).unwrap();
            let request=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Transfer(OperationKind::Copy),captured:OperationIntent{id:368,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![source.clone()],target}};
            let mut gate=fm_application::operation_policy::Gate::default();
            let admitted=gate.prepare(request).unwrap().expect("Copy must not require delete confirmation");
            let mut coordinator=fm_operations::coordinator::Coordinator::new(vec![self.base.clone()],&self.base.join(format!("copy-journal-{number}.jsonl"))).unwrap();
            let start=Instant::now();
            let result=coordinator.run_with_preferences(&admitted.request,&admitted.preferences,admitted.approval.as_ref(),&Cancel::default(),|_|{},|_|panic!("unexpected Copy conflict"));
            assert_eq!(result.report.items.len(),1);
            assert!(result.report.items.iter().all(|r|matches!(r.state,fm_contracts::ItemState::Complete)),"owned Copy did not really complete");
            assert_eq!(std::fs::read(target_path.join("owned-0000.txt")).unwrap(),b"abc");
            assert_eq!(std::fs::read(&source.path).unwrap(),b"abc");
            assert!(!fm_contracts::file_reads().paused(&self.file.path,true));
            println!("NATIVE368 {}",serde_json::json!({"phase":"actual-copy-terminal","copy_elapsed_ms":start.elapsed().as_secs_f64()*1000.,"last_sample_to_copy_end_ms":self.sample.elapsed().as_secs_f64()*1000.,"copy_ordinal":number,"copy_complete":true,"pause_released":true}));
        }
        fn publish_native_cancelled(&mut self) {
            // Real100ms production sampling interval, not a shortened polling oracle.
            std::thread::sleep(Duration::from_millis(100).saturating_sub(self.sample.elapsed()));
            let end=Instant::now()+Duration::from_secs(5);
            while self.state.sizes.busy(self.binding) {
                // Observe the terminal result before the next candidate step.
                // The full step can consume Cancelled and resubmit in the same call.
                self.state.sizes.poll(self.binding).expect("native result polling failed");
                assert!(Instant::now()<end,"native cancellation did not reach Controller");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(matches!(self.state.sizes.snapshot(self.binding),Some(Snapshot::Ready{id,measurements}) if Some(*id)==self.request && measurements.len()==1 && measurements[0].status==Status::Cancelled),"real reader did not publish Cancelled; precondition not reached");
            assert_eq!(self.state.sizes.measurement(self.binding,&self.file).map(|m|&m.status),Some(&Status::Cancelled));
            println!("NATIVE368 {}",serde_json::json!({"phase":"published-cancelled","request":self.request,"submissions":self.submitted,"auto_on":self.state.auto_sizes}));
            // The following measurement gate is the next production sample.
            std::thread::sleep(Duration::from_millis(100));
        }
        fn finish_normally_once(&mut self) {self.complete(2);}
        fn complete(&mut self,expected_submissions:usize) {
            let end=Instant::now()+Duration::from_secs(5);
            loop {
                if matches!(self.step(false),Some((true,None))) {break;}
                assert!(Instant::now()<end,"automatic replacement did not complete");
                std::thread::sleep(Duration::from_millis(1));
            }
            let completed=self.state.sizes.measurement(self.binding,&self.file).unwrap();
            assert_eq!(completed.status,Status::Complete,"recovery must actually complete, not retain partial bytes");
            assert_eq!(completed.files,8192);
            println!("NATIVE368 {}",serde_json::json!({"phase":"completed","submissions":self.submitted,"request":self.request,"known_bytes":completed.bytes,"files":completed.files,"status":"complete","auto_on":self.state.auto_sizes}));
            assert_eq!(self.state.sizes.measurement(self.binding,&self.file).and_then(|m|m.known_bytes()),Some(8192*3));
            assert_eq!(self.submitted,expected_submissions,"candidate must complete without duplicate submission");
            assert!(self.state.finish_folder_size_pump(self.binding,1,Some(self.binding),self.submitted,None));
            for n in 2..102 {assert!(!self.state.start_folder_size_pump(self.binding,n));}
            assert!(self.state.auto_sizes);
        }
    }
    #[test]
    fn short_real_copy_cancel_published_before_next_candidate_step_recovers_once() {
        let mut d=Drive::new("short-copy");
        d.start_and_wait_for_native_walk();
        // No candidate/hub sampling while the entire real Copy runs and releases
        // its read pause. Native child cancellation is independent of sampling.
        d.copy_through_real_policy_and_coordinator();
        d.publish_native_cancelled();
        assert!(matches!(d.step(false),Some((false,Some(_)))),"published internal native Cancelled must not make the actual automatic candidate gate skip its folder");
        d.finish_normally_once();
    }
    #[test]
    fn native_interrupt_consumed_by_candidate_step_retries_once() {
        let mut d=Drive::new("same-step-copy");
        d.start_and_wait_for_native_walk();
        let first=d.request;
        d.copy_through_real_policy_and_coordinator();
        std::thread::sleep(Duration::from_millis(100).saturating_sub(d.sample.elapsed()));
        let end=Instant::now()+Duration::from_secs(5);
        loop {
            match d.step(false) {
                Some((false,Some(id))) => {assert_ne!(Some(id),first);break;}
                Some((false,None)) => assert!(Instant::now()<end,"interrupted scan did not retry"),
                other => panic!("unexpected step after an interrupted scan: {other:?}"),
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(d.retries,1);
        d.finish_normally_once();
    }
    #[test]
    fn normal_shared_candidate_completes_once_without_interruption() {
        let mut d=Drive::new("normal");
        assert!(matches!(d.step(false),Some((false,Some(_)))));
        d.complete(1);
    }
    #[test]
    fn published_native_cancellation_waits_for_pending_confirmation_then_recovers_once() {
        let mut d=Drive::new("published-before-busy");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        // A real capture-bound operation_policy pending intent, no Shell/Delete execution.
        let mut policy=fm_application::operation_policy::Gate::default();
        let mut preferences=fm_application::operation_policy::Preferences::default();
        preferences.operations.delete=fm_operations::preferences::DeletePolicy::ConfirmRecycle;
        policy.apply(preferences).unwrap();
        let r=FileRequest{schema:OPERATION_SCHEMA,command:FileCommand::Recycle,captured:OperationIntent{id:369,origin:CommandOrigin::Menu,kind:OperationKind::Copy,sources:vec![d.file.clone()],target:d.root.clone()}};
        assert!(policy.prepare(r).unwrap().is_none());
        for _ in 0..100 {
            assert!(policy.pending_delete().is_some());
            assert_eq!(d.step(policy.pending_delete().is_some()),Some((false,None)));
            assert_eq!(d.submitted,1,"continuous pending operation must not resubmit");
            assert_eq!(d.state.sizes.measurement(d.binding,&d.file).map(|m|&m.status),Some(&Status::Cancelled));
        }
        policy.cancel_delete();assert!(policy.pending_delete().is_none());
        assert!(matches!(d.step(policy.pending_delete().is_some()),Some((false,Some(_)))));
        d.finish_normally_once();
    }
    #[test]
    fn explicit_cancel_after_native_terminal_does_not_resume() {
        let mut d=Drive::new("explicit-after-native");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        d.state.sizes.cancel(d.binding.ticket.session);
        for _ in 0..100 {assert_eq!(d.step(false),Some((true,None)));assert_eq!(d.submitted,1);}
        assert_eq!(d.state.sizes.measurement(d.binding,&d.file).map(|m|&m.status),Some(&Status::Cancelled));
    }
    #[test]
    fn retained_interrupt_rechecks_membership_and_never_marks_a_newer_job_cancelled() {
        let mut d=Drive::new("retained-interruption");
        d.start_and_wait_for_native_walk();
        d.copy_through_real_policy_and_coordinator();
        d.publish_native_cancelled();
        let id=d.request.unwrap();
        let session=d.binding.ticket.session;
        d.state.auto_sizes=false;
        assert!(!d.state.settle_retained_auto(d.binding,id));
        d.state.auto_sizes=true;
        d.state.settle_retained_auto(d.binding,id+1);
        assert_eq!(d.state.size_scanned.get(&session),Some(&d.binding));
        assert_eq!(d.state.sizes.measurement(d.binding,&d.file).unwrap().status,Status::Cancelled);
        assert!(d.state.settle_retained_auto(d.binding,id));
        assert!(!d.state.size_scanned.contains_key(&session));
        assert!(d.state.sizes.measurement(d.binding,&d.file).is_none());
        assert!(d.state.finish_folder_size_pump(d.binding,1,Some(d.binding),1,None));
        assert!(d.state.start_folder_size_pump(d.binding,2));
        let new_id=d.state.sizes.begin_automatic(d.binding,d.file.clone(),d.root.clone(),Limits::default()).unwrap();
        d.state.settle_retained_auto(d.binding,id);
        assert_eq!(d.state.sizes.automatic_request_id(d.binding),Some(new_id));
        assert_eq!(d.state.size_scanned.get(&session),Some(&d.binding));
        let end=Instant::now()+Duration::from_secs(8);
        while !d.state.sizes.poll(d.binding).unwrap() {assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        assert_eq!(d.state.sizes.measurement(d.binding,&d.file).unwrap().known_bytes(),Some(8192*3));
    }
    #[test]
    fn auto_off_after_native_terminal_does_not_resume() {
        let mut d=Drive::new("off-after-native");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        // Same production toggle withdrawal; actual Browser guard source-bound separately.
        d.state.auto_sizes=false;d.state.size_pumps.clear();d.state.size_scanned.clear();d.state.sizes.cancel(d.binding.ticket.session);
        for _ in 0..100 {assert_eq!(d.step(false),None);assert_eq!(d.submitted,1);}
    }
    #[test]
    fn closed_owner_after_native_terminal_does_not_resume() {
        let mut d=Drive::new("closed-after-native");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        d.state.sizes.close(d.binding.ticket.session);d.state.size_pumps.clear();d.state.size_scanned.clear();
        for _ in 0..100 {
            let mut changed=false;
            assert!(d.state.folder_size_candidate_step(d.binding,1,None,d.request,&d.file,&d.root,false,d.submitted,&mut d.retries,&mut changed).is_none());
            assert_eq!(d.submitted,1);assert!(d.state.sizes.snapshot(d.binding).is_none());
        }
    }
    #[test]
    fn stale_candidate_cannot_touch_a_new_binding_or_nonce_owner() {
        let mut d=Drive::new("stale-after-native");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        let old=d.binding;let id=d.request;
        let mut new=old;new.ticket.generation+=1;new.revision+=1;
        d.state.sizes.synchronize(new).unwrap();assert!(d.state.start_folder_size_pump(new,2));
        let mut changed=false;let mut retry=0;
        for (b,n) in [(old,1),(new,1)] {
            assert!(d.state.folder_size_candidate_step(b,n,Some(new),id,&d.file,&d.root,false,1,&mut retry,&mut changed).is_none());
            assert_eq!(d.state.size_pumps.get(&new.ticket.session),Some(&(new,2)));
        }
        assert!(!d.state.finish_folder_size_pump(old,1,Some(new),1,None));
        let a=d.state.folder_size_candidate_step(new,2,Some(new),None,&d.file,&d.root,false,0,&mut retry,&mut changed).unwrap().unwrap();
        let new_id=a.1.unwrap();assert_ne!(Some(new_id),id);
        let end=Instant::now()+Duration::from_secs(5);
        while d.state.sizes.busy(new) {
            assert!(Instant::now()<end);
            let _=d.state.folder_size_candidate_step(old,1,Some(new),id,&d.file,&d.root,false,1,&mut retry,&mut changed);
            let _=d.state.folder_size_candidate_step(new,2,Some(new),Some(new_id),&d.file,&d.root,false,1,&mut retry,&mut changed);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(d.state.sizes.measurement(new,&d.file).and_then(|m|m.known_bytes()),Some(8192*3));
        assert!(matches!(d.state.sizes.snapshot(new),Some(Snapshot::Ready{id,..}) if *id==new_id));
    }
    #[test]
    fn repeated_real_native_interruptions_exhaust_the_existing_candidate_budget() {
        let mut d=Drive::new("bounded-repeated");
        d.start_and_wait_for_native_walk();
        for interrupted in 0..4 {
            if interrupted>0 {d.wait_for_native_walk();}
            d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
            if interrupted<3 {assert!(matches!(d.step(false),Some((false,Some(_)))));}
            else {for _ in 0..100 {assert_eq!(d.step(false),Some((true,None)));}}
        }
        assert_eq!(d.submitted,4,"only the first submission plus three bounded retries");
        assert_eq!(d.retries,3);assert!(d.state.auto_sizes);
        assert!(!d.state.retire_folder_size_results(d.binding),"exhausted Cancelled must not create a proof-retirement retry spin");
        assert!(d.state.finish_folder_size_pump(d.binding,1,Some(d.binding),d.submitted,None));
        for n in 2..102 {assert!(!d.state.start_folder_size_pump(d.binding,n));}
        assert_eq!(d.state.sizes.measurement(d.binding,&d.file).map(|m|&m.status),Some(&Status::Cancelled));
    }
    #[test]
    fn native_recovery_preserves_other_completed_and_failed_rows() {
        let mut d=Drive::new("preserved-other-rows");
        let path=d.root.path.join("other");std::fs::create_dir(&path).unwrap();std::fs::write(path.join("value.txt"),b"xyzzy").unwrap();
        let other=fm_platform_windows::locate(&path).unwrap();
        d.state.sizes.begin(d.binding,Mode::Single,vec![other.clone()],Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);
        while !d.state.sizes.poll(d.binding).unwrap() {assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        assert_eq!(d.state.sizes.measurement(d.binding,&other).and_then(|m|m.known_bytes()),Some(5));
        let failed_path=d.root.path.join("failed");std::fs::create_dir(&failed_path).unwrap();let failed=fm_platform_windows::locate(&failed_path).unwrap();
        let error=fm_application::folder_sizes::Failure::product(SizeStage::Worker,Some(&failed.path),"owned finite failure control");
        d.state.sizes.remember_failure(d.binding,failed.clone(),error.clone());
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        assert!(matches!(d.step(false),Some((false,Some(_)))));d.finish_normally_once();
        // A native continuity gap can hide B without erasing its retained slot.
        // Prove that distinction through the real retirement/admission boundary,
        // rather than requiring a lost proof to remain visibly valid.
        let hidden=d.state.sizes.measurement(d.binding,&other).is_none();
        if hidden {
            assert!(!d.state.sizes.expired(d.binding,&other),"not a TTL control");
            assert!(d.state.retire_folder_size_results(d.binding),"hidden B must still be retained for real proof retirement, not erased by recovery");
            assert_eq!(d.state.sizes.measurement(d.binding,&d.file).and_then(|m|m.known_bytes()),Some(8192*3),"A must not be the retired slot");
            assert_eq!(d.state.sizes.measurement(d.binding,&failed).map(|m|&m.status),Some(&Status::Failed(error.clone())),"failed F must not be the retired slot");
            assert!(!d.state.retire_folder_size_results(d.binding),"the actual proof retirement must be consumed once");
            assert!(d.state.start_folder_size_pump(d.binding,2));
            let (mut request,mut submitted,mut retries)=(None,0,0);
            let end=Instant::now()+Duration::from_secs(5);
            loop {
                let mut changed=false;
                let (done,started)=d.state.folder_size_candidate_step(d.binding,2,Some(d.binding),request,&other,&d.root,false,submitted,&mut retries,&mut changed).unwrap().unwrap();
                if let Some(id)=started {request=Some(id);submitted+=1;}
                if done {break;}
                assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(submitted,1);assert_eq!(retries,0);
            assert!(d.state.finish_folder_size_pump(d.binding,2,Some(d.binding),submitted,None));
        }
        println!("NATIVE368 {}",serde_json::json!({"phase":"other-slot-preserved","continuity_retired":hidden,"other_known_bytes":d.state.sizes.measurement(d.binding,&other).and_then(|m|m.known_bytes()),"failed_retained":matches!(d.state.sizes.measurement(d.binding,&failed).map(|m|&m.status),Some(Status::Failed(_)))}));
        assert_eq!(d.state.sizes.measurement(d.binding,&other).and_then(|m|m.known_bytes()),Some(5));
        assert_eq!(d.state.sizes.measurement(d.binding,&failed).map(|m|&m.status),Some(&Status::Failed(error)));
    }
    #[test]
    fn replacement_manual_slot_is_neither_cancelled_nor_polled_by_old_candidate() {
        let mut d=Drive::new("preserved-manual");
        d.start_and_wait_for_native_walk();d.copy_through_real_policy_and_coordinator();d.publish_native_cancelled();
        let path=d.base.join("manual");std::fs::create_dir(&path).unwrap();std::fs::write(path.join("owned.txt"),b"manual").unwrap();let manual=fm_platform_windows::locate(&path).unwrap();
        let manual_id=d.state.sizes.begin(d.binding,Mode::Single,vec![manual.clone()],Limits::default()).unwrap();
        for _ in 0..100 {
            assert_eq!(d.step(false),Some((false,None)));assert_eq!(d.submitted,1);
            assert!(matches!(d.state.sizes.snapshot(d.binding),Some(Snapshot::Measuring{id,..}) if *id==manual_id));
        }
        let end=Instant::now()+Duration::from_secs(5);
        while !d.state.sizes.poll(d.binding).unwrap() {assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        assert_eq!(d.state.sizes.measurement(d.binding,&manual).and_then(|m|m.known_bytes()),Some(6));
        assert_eq!(d.step(false),Some((true,None)));assert_eq!(d.submitted,1);
    }

}

// Shared with the real async pump: tests exercise these exact ownership transitions,
// not a second scheduler or a projection of its maps.
impl super::State {
    // Internal capability pause is not user cancellation. The original pump
    // keeps its candidate/nonce, waits, then re-enters the normal admission path.
    fn folder_size_operations_paused(&mut self, binding: SizeBinding, request: Option<u64>, paused: bool) -> bool {
        if !paused { return false; }
        if let Some(id)=request {self.sizes.pause_request(binding,id);}
        self.size_auto_status.insert(binding.ticket.session,fm_settings::localization::tr("正在等待文件操作完成").into());
        true
    }
    // A request retained across a directory change has no original candidate
    // loop left to consume its interruption. Only retire that exact automatic
    // reply. A fresh cursor will recheck membership before retrying it.
    fn settle_retained_auto(&mut self, binding: SizeBinding, id: u64) -> bool {
        use fm_application::folder_sizes::{Snapshot, Status};
        if !self.auto_sizes { return false; }
        if let Some(Snapshot::Ready { id: ready, measurements }) = self.sizes.snapshot(binding)
            && *ready == id && let [value] = measurements.as_slice()
            && value.status == Status::Cancelled
        {
            let target = value.directory.clone();
            if self.sizes.retire_interrupted(binding, id, &target, true) {
                self.size_scanned.remove(&binding.ticket.session);
            }
        }
        true
    }
    fn folder_size_pump_current(&self, binding: SizeBinding, nonce: u64, current: Option<SizeBinding>) -> bool {
        self.auto_sizes && current == Some(binding)
            && self.size_pumps.get(&binding.ticket.session) == Some(&(binding, nonce))
    }
    // The actual candidate transition, shared by the async caller and native-boundary regressions.
    // `changed` carries only the existing GUI notification/expiry side effect to the caller.
    fn folder_size_candidate_step(&mut self, binding: SizeBinding, nonce: u64, current: Option<SizeBinding>,
        request: Option<u64>, file: &LocatedFile, root: &LocatedFile, paused: bool, attempted: usize,
        _retries: &mut usize, changed: &mut bool) -> Option<Result<(bool,Option<u64>),fm_application::folder_sizes::Failure>> {
        self.folder_size_candidate_step_observing_reuse(binding,nonce,current,request,file,root,paused,attempted,_retries,changed,|_|{})
    }
    // One observation boundary shared with the production caller. Normal execution
    // supplies a no-op; native regressions can let the actual monitor invalidate
    // a looked-up proof before retention, without constructing or editing proofs.
    fn folder_size_candidate_step_observing_reuse(&mut self, binding: SizeBinding, nonce: u64, current: Option<SizeBinding>,
        request: Option<u64>, file: &LocatedFile, root: &LocatedFile, paused: bool, attempted: usize,
        _retries: &mut usize, changed: &mut bool, after_lookup: impl FnOnce(&fm_application::folder_sizes::Controller))
        -> Option<Result<(bool,Option<u64>),fm_application::folder_sizes::Failure>> {
        if !self.folder_size_pump_current(binding,nonce,current) {return None;}
        if self.sizes.terminal_overflow_paused(binding){self.size_auto_status.insert(binding.ticket.session,fm_settings::localization::tr("大量项目未能完整统计，自动统计已暂停。可手动重试或重新开启。").into());return None;}
        if self.folder_size_operations_paused(binding,request,paused) {
            return Some(Ok((false,None)));
        }
        // A manual cell/menu request may own this session's one worker slot.
        if self.sizes.busy(binding) {
            if matches!(self.sizes.snapshot(binding),Some(fm_application::folder_sizes::Snapshot::Measuring{id,..}) if Some(*id)==request)
                && self.sizes.poll(binding).unwrap_or(false) {*changed=true;}
            if self.sizes.busy(binding) { return Some(Ok((false,None))); }
        }
        if let Some(id)=request {
            let retry=*_retries<3;
            if self.sizes.retire_interrupted(binding,id,file,retry) {
                if !retry {return Some(Ok((true,None)));}
                *_retries+=1;
            }
        }
        if self.sizes.automatic_terminal_suppressed(binding,root,file){return Some(Ok((true,None)));}
        self.sizes.prepare_reuse_pass(binding,nonce,root);
        if self.sizes.measurement(binding,file).is_some()
            || self.sizes.pass_measurement(binding,nonce,root,file).is_some() {
            after_lookup(&self.sizes);
            let retained=self.sizes.retain_reusable(binding,file)
                || self.sizes.retain_pass_reusable(binding,nonce,root,file);
            *changed |= retained;
            // A successful lookup is not ownership: the native proof may have
            // invalidated before adoption. Only skip for a retained row or a
            // still-visible local terminal; otherwise keep normal admission.
            if retained || self.sizes.measurement(binding,file).is_some() {
                return Some(Ok((true,None)));
            }
        }
        match self.sizes.begin_automatic(binding,file.clone(),root.clone(),Limits::default()) {
            Ok(id) => {
                self.size_auto_status.insert(binding.ticket.session,fm_settings::localization::format("自动统计中 · 已提交 {} 次", &[("0", (attempted+1).to_string())]));
                Some(Ok((false,Some(id))))
            }
            Err(error) => Some(Err(error)),
        }
    }
    pub(super) fn retire_folder_size_results(&mut self, binding: SizeBinding) -> bool {
        self.retire_folder_size_results_at(binding,Instant::now())
    }
    fn retire_folder_size_results_at(&mut self, binding: SizeBinding, now: Instant) -> bool {
        let retired = self.sizes.expire_at(binding,now);
        if retired { self.size_scanned.remove(&binding.ticket.session); }
        retired
    }
    // Shared with the real Browser timer consumer; no independent scheduler model.
    fn arm_folder_size_expiry(&mut self,binding:SizeBinding,nonce:u64,now:Instant)->Option<Duration> {
        let session=binding.ticket.session;
        let delay=self.sizes.next_expiry_at(binding,now)?;
        let deadline=now+delay;
        if self.size_expiry.get(&session).is_some_and(|(b,_,at)|*b==binding && *at<=deadline){return None;}
        self.size_expiry.insert(session,(binding,nonce,deadline));
        Some(delay)
    }
    fn take_folder_size_expiry(&mut self,binding:SizeBinding,nonce:u64,current:Option<SizeBinding>)->bool {
        let session=binding.ticket.session;
        if !self.size_expiry.get(&session).is_some_and(|(b,n,_)|*b==binding && *n==nonce){return false;}
        self.size_expiry.remove(&session);
        current==Some(binding)
    }
    fn folder_size_pump_blocked(&self, binding: SizeBinding, discover_top: bool) -> bool {
        let session = binding.ticket.session;
        (discover_top && self.size_scanned.get(&session) == Some(&binding))
            || self.size_pumps.get(&session).is_some_and(|(b,_)| *b == binding)
            || self.size_discovery_retries.get(&session).is_some_and(|r|
                r.binding == binding && r.retry_at.is_none_or(|at|Instant::now()<at))
    }
    fn start_folder_size_pass(&mut self, binding: SizeBinding, nonce: u64, discover_top: bool) -> bool {
        if self.folder_size_pump_blocked(binding, discover_top) { return false; }
        let session = binding.ticket.session;
        if self.size_discovery_retries.get(&session).is_some_and(|r|r.binding!=binding) {
            self.size_discovery_retries.remove(&session);
        }
        self.size_pumps.insert(session, (binding, nonce));
        // This is the admitted pass's marker. Retirement clears it even while
        // that pass is alive; finishing must not overwrite that rescan demand.
        if discover_top {
            self.size_scanned.insert(session, binding);
        }
        true
    }
    #[cfg(test)]
    fn start_folder_size_pump(&mut self, binding: SizeBinding, nonce: u64) -> bool {
        self.start_folder_size_pass(binding, nonce, true)
    }
    fn clear_folder_size_pumps(&mut self) {
        for (_, (binding,nonce)) in std::mem::take(&mut self.size_pumps) {
            self.sizes.finish_reuse_pass(binding,nonce);
        }
    }
    fn finish_folder_size_pump(&mut self, binding: SizeBinding, nonce: u64,
        current: Option<SizeBinding>, attempted: usize, problem: Option<String>) -> bool {
        let session = binding.ticket.session;
        if self.size_pumps.get(&session) != Some(&(binding, nonce)) { return false; }
        self.size_pumps.remove(&session);
        self.sizes.finish_reuse_pass(binding,nonce);
        if current == Some(binding) && self.auto_sizes {
            let status=if let Some(problem)=problem {
                let failures=self.size_discovery_retries.get(&session).filter(|r|r.binding==binding)
                    .map_or(1,|r|r.failures.saturating_add(1));
                let retry_at=(failures<=3).then(||Instant::now()+Duration::from_millis(250 << (failures-1)));
                self.size_discovery_retries.insert(session,DiscoveryRetry {binding,failures,nonce,retry_at});
                self.size_scanned.remove(&session);
                if retry_at.is_some() {fm_settings::localization::format("自动统计等待重试 {failures}/3 · {problem}", &[("failures", failures.to_string()), ("problem", problem.to_string())])}
                else {fm_settings::localization::format("自动统计暂停 · {problem}；重新开关可重试", &[("problem", problem.to_string())])}
            } else {
                self.size_discovery_retries.remove(&session);
                fm_settings::localization::format("本轮结束 · 自动提交 {attempted} 次；最多保留 8192 项 / 5 分钟，点击可重算", &[("attempted", attempted.to_string())])
            };
            self.size_auto_status.insert(session,status);
        }
        true
    }
    fn folder_size_discovery_retry_delay(&self,binding:SizeBinding,nonce:u64)->Option<Duration> {
        if !self.auto_sizes || self.size_pumps.contains_key(&binding.ticket.session) {return None;}
        let retry=self.size_discovery_retries.get(&binding.ticket.session)?;
        if retry.binding!=binding || retry.nonce!=nonce {return None;}
        Some(retry.retry_at?.saturating_duration_since(Instant::now()))
    }
}
impl Browser {
    fn schedule_folder_size_discovery_retry(&mut self,binding:SizeBinding,nonce:u64,cx:&mut Context<Self>) {
        let Some(delay)=self.functionality.folder_size_discovery_retry_delay(binding,nonce)else{return;};
        // Exactly one timer per failed pass, never a render-time idle poll.
        cx.spawn(async move|owner,cx|{
            Timer::after(delay.max(Duration::from_millis(1))).await;
            let _=owner.update(cx,|s,cx|{
                if s.size_binding(binding.ticket.session)==Some(binding)
                    && s.functionality.folder_size_discovery_retry_delay(binding,nonce)==Some(Duration::ZERO) {
                    cx.notify(); // normal render -> synchronize -> the unchanged admission path
                }
            });
        }).detach();
    }
    /// One next-expiry wake, not a running idle poll loop. Dead/stale weak owners do nothing.
    pub(crate) fn schedule_folder_size_expiry(&mut self,binding:SizeBinding,cx:&mut Context<Self>) {
        let session=binding.ticket.session;
        let nonce=next();
        let Some(delay)=self.functionality.arm_folder_size_expiry(binding,nonce,Instant::now())else{return;};
        cx.spawn(async move|owner,cx|{
            Timer::after(delay.max(Duration::from_millis(1))).await;
            let _=owner.update(cx,|s,cx|{
                let current=s.size_binding(session);
                if !s.functionality.take_folder_size_expiry(binding,nonce,current){return;}
                if s.functionality.retire_folder_size_results(binding){s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();}
                s.schedule_folder_size_expiry(binding,cx);
            });
        }).detach();
    }
    pub(crate) fn toggle_folder_sizes(&mut self, cx: &mut Context<Self>) {
        self.functionality.auto_sizes = !self.functionality.auto_sizes;
        self.functionality.clear_folder_size_pumps();
        self.functionality.size_scanned.clear();
        self.functionality.size_discovery_retries.clear();
        self.functionality.size_auto_status.clear();
        if !self.functionality.auto_sizes {
            for tab in &self.tabs {
                self.functionality.size_intents.insert(tab.session.id,next());
                self.functionality.sizes.cancel(tab.session.id);
            }
        } else {
            for tab in &self.tabs {self.functionality.sizes.reset_terminal_backoff(tab.session.id);self.functionality.sizes.retry_cancelled(tab.session.id);}
        }
        if !self.functionality.auto_sizes {
            let sessions=self.tabs.iter().map(|tab|tab.session.id).collect::<Vec<_>>();
            for session in sessions {self.await_folder_size_cancel(session,cx);}
        }
        self.synchronize_functionality(cx);
        self.accessibility_epoch = self.accessibility_epoch.wrapping_add(1);
        cx.notify();
    }
    pub(super) fn await_size_catalog_validation(&mut self,binding:SizeBinding,cx:&mut Context<Self>){
        let session=binding.ticket.session;
        let Some((_,id,_,_))=self.functionality.sizes.catalog_validation_request(binding)else{return;};
        if self.functionality.size_catalog_waits.get(&session)==Some(&id){return;}
        self.functionality.size_catalog_waits.insert(session,id);
        cx.spawn(async move|owner,cx|{
            let mut query:Option<(SizeBinding,std::sync::mpsc::Receiver<Result<fm_application::FolderSizePendingReceipt,String>>)>=None;
            loop{
                Timer::after(Duration::from_millis(50)).await;
                let again=owner.update(cx,|s,cx|{
                    if s.functionality.size_catalog_waits.get(&session)!=Some(&id){return false;}
                    let Some(now)=s.size_binding(session)else{s.functionality.size_catalog_waits.remove(&session);return false;};
                    let Some((original,current,root,target))=s.functionality.sizes.catalog_validation_request(now)else{s.functionality.size_catalog_waits.remove(&session);return false;};
                    if current!=id||s.functionality.sizes.cancellation_requested(now){s.functionality.size_catalog_waits.remove(&session);s.await_folder_size_cancel(session,cx);return false;}
                    if query.is_none(){
                        query=match s.directories.client.size_validate_pending(original,now,id,root,target){
                            Ok(rx)=>Some((now,rx)),Err(_)=>{s.functionality.sizes.reject_catalog_validation(now,id);None}};
                    }
                    if let Some((asked,rx))=&query{
                        match rx.try_recv(){
                            Ok(Ok(receipt))=>{
                                if !s.functionality.sizes.accept_catalog_validation(now,&receipt){s.functionality.sizes.reject_catalog_validation(now,id);}
                                s.functionality.size_catalog_waits.remove(&session);cx.notify();return false;
                            }
                            Ok(Err(_))|Err(std::sync::mpsc::TryRecvError::Disconnected)=>{
                                if *asked!=now{query=None;}else{s.functionality.sizes.reject_catalog_validation(now,id);s.functionality.size_catalog_waits.remove(&session);cx.notify();return false;}
                            }
                            Err(std::sync::mpsc::TryRecvError::Empty)=>{}
                        }
                    }
                    cx.notify();true
                }).unwrap_or(false);
                if !again{break;}
            }
        }).detach();
    }
    // Keep only this target worker receipt. Never reuse an old candidate cursor across epochs.
    pub(super) fn await_retained_auto_size_result(&mut self,binding:SizeBinding,cx:&mut Context<Self>){
        let session=binding.ticket.session;
        let Some(id)=self.functionality.sizes.automatic_request_id(binding)else{return;};
        if self.functionality.size_auto_revision_waits.get(&session).is_some_and(|(_,old)|*old==id){return;}
        self.functionality.size_auto_revision_waits.insert(session,(binding,id));
        cx.spawn(async move|owner,cx|{
            let mut binding=binding;
            loop{
                Timer::after(Duration::from_millis(100)).await;
                let again=owner.update(cx,|s,cx|{
                    if !s.functionality.size_auto_revision_waits.get(&session).is_some_and(|(_,old)|*old==id){return false;}
                    let current=s.size_binding(session);
                    if let Some(now)=current.filter(|now|s.functionality.sizes.pending_context_current(binding,*now,id)){
                        binding=now;s.functionality.size_auto_revision_waits.insert(session,(binding,id));
                    }
                    if current!=Some(binding)||s.functionality.sizes.automatic_request_id(binding)!=Some(id){s.functionality.size_auto_revision_waits.remove(&session);return false;}
                    match s.functionality.sizes.poll(binding){
                        Ok(false)=>true,
                        result=>{s.functionality.size_auto_revision_waits.remove(&session);
                            if let Err(error)=result { s.folder_size_job_failure(session,error,cx); }
                            else if !s.functionality.settle_retained_auto(binding,id) { s.publish_folder_size_result(binding,cx); }
                            s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);
                            s.schedule_folder_size_expiry(binding,cx);cx.notify();false}
                    }
                }).unwrap_or(false);
                if !again{break;}
            }
        }).detach();
    }
    pub(super) fn await_folder_size_cancel(&mut self, session:u64, cx:&mut Context<Self>) {
        let Some(binding)=self.size_binding(session) else {return;};
        if !self.functionality.sizes.cancellation_requested(binding) {return;}
        let Some(fm_application::folder_sizes::Snapshot::Measuring{id,..})=self.functionality.sizes.snapshot(binding) else {return;};
        let id=*id;
        if self.functionality.size_cancel_waits.get(&session)==Some(&(binding,id)){return;}
        self.functionality.size_cancel_waits.insert(session,(binding,id));
        cx.spawn(async move|owner,cx| {
            let mut binding=binding;
            loop {
                Timer::after(Duration::from_millis(100)).await;
                let more=owner.update(cx,|s,cx| {
                    if s.functionality.size_cancel_waits.get(&session)!=Some(&(binding,id)){return false;}
                    if let Some(now)=s.size_binding(session).filter(|now|s.functionality.sizes.pending_context_current(binding,*now,id)) {
                        binding=now;s.functionality.size_cancel_waits.insert(session,(binding,id));
                    }
                    let same=s.size_binding(session)==Some(binding) && matches!(s.functionality.sizes.snapshot(binding),
                        Some(fm_application::folder_sizes::Snapshot::Measuring{id:current,..}) if *current==id);
                    if !same {s.functionality.size_cancel_waits.remove(&session);return false;}
                    let automatic = s.functionality.sizes.automatic_request_id(binding) == Some(id);
                    match s.functionality.sizes.poll(binding) {
                        Ok(false)=>{cx.notify();true}
                        result=>{
                            s.functionality.size_cancel_waits.remove(&session);
                            if let Err(error)=result {s.folder_size_job_failure(binding.ticket.session, error,cx);}
                            else if !automatic || !s.functionality.settle_retained_auto(binding,id) {
                                s.publish_folder_size_result(binding,cx);
                            }
                            s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();false
                        }
                    }
                }).unwrap_or(false);
                if !more {break;}
            }
        }).detach();
    }
    pub(crate) fn folder_size_toggle_label(&self) -> String {
        let session = self.tabs[self.active].session.id;
        let binding = self.size_binding(session);
        let stopping = binding.is_some_and(|b|self.functionality.sizes.cancellation_requested(b));
        if binding.is_some_and(|b|self.functionality.sizes.terminal_overflow_paused(b)){return fm_settings::localization::tr("大量项目未能完整统计，自动统计已暂停。可手动重试或重新开启。").into();}
        if !stopping && binding.is_some_and(|b|self.functionality.sizes.catalog_validation_request(b).is_some()) {return fm_settings::localization::tr("正在核对目录变化，统计结果待确认…").into();}
        if stopping {return fm_settings::localization::tr("正在停止统计，等待当前读取结束…").into();}
        if !self.functionality.auto_sizes {return fm_settings::localization::tr("自动统计文件夹大小：关").into();}
        let bound = binding.is_some();
        let settled=self.tabs[self.active].view.as_ref().is_some_and(|v|
            matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)));
        if settled && let Some(binding) = binding
            && self.functionality.sizes.automatic_request_id(binding).is_some()
            && let Some(fm_application::folder_sizes::Snapshot::Measuring { directories, .. }) = self.functionality.sizes.snapshot(binding)
            && let Some(name) = directories.first().and_then(|d| d.path.file_name())
        {
            return fm_settings::localization::format("正在统计 {name}", &[("name", name.to_string_lossy().into_owned())]);
        }
        let status=request_feedback::automatic_status(bound,settled,
            self.functionality.size_auto_status.get(&session).map(String::as_str));
        fm_settings::localization::format("自动统计文件夹大小：开 · {status}", &[("status", status.to_string())])
    }
    fn size_pump_current(&self, binding: SizeBinding, nonce: u64) -> bool {
        self.functionality.folder_size_pump_current(binding,nonce,self.size_binding(binding.ticket.session))
    }
    fn request_size_candidates(&self, binding: SizeBinding, root: LocatedFile, after: i64)
        -> Result<Receiver<PageResult>, String> {
        self.directories.client.size_candidates(binding, root, after)
    }
    pub(crate) fn ensure_folder_size_pump(&mut self, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let session = tab.session.id;
        let Some(binding) = self.size_binding(session) else {return;};
        let Some(view) = tab.view.as_ref().filter(|v| matches!(v.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_))) else {return;};
        if self.functionality.folder_size_pump_blocked(binding, false)
            || self.functionality.sizes.terminal_overflow_paused(binding) {
            return;
        }
        let Some(root) = view.root_file.clone() else {return;};
        let discover_top = self.functionality.size_scanned.get(&session) != Some(&binding);
        let mut priority = Vec::new();
        if self.recursive_view() {
            let sizes = &mut self.functionality.sizes;
            for (_, row) in tab.cache.range(tab.top..tab.top.saturating_add(64)) {
                let file = &row.entry.file;
                if row.depth > 0 && row.available && row.entry.is_dir && !row.entry.is_link
                    && file.path.starts_with(&root.path)
                    && !sizes.automatic_terminal_suppressed(binding, &root, file)
                    && sizes.measurement(binding, file).is_none()
                {
                    priority.push(file.clone());
                }
            }
        }
        if discover_top {
            // The catalog cursor visits the rest of the direct children.
            priority.extend(
                tab.cache.range(tab.top..).chain(tab.cache.range(..tab.top)).map(|(_, row)| row)
                    .filter(|row| row.depth == 0 && row.available && row.entry.is_dir
                        && !row.entry.is_link && row.entry.file.path.parent() == Some(root.path.as_path()))
                    .take(64).map(|row| row.entry.file.clone()),
            );
        }
        if !discover_top && priority.is_empty() { return; }
        let nonce = next();
        if !self.functionality.start_folder_size_pass(binding, nonce, discover_top) {return;}
        self.functionality.size_auto_status.insert(session,fm_settings::localization::tr("正在排队").into());
        cx.spawn(async move |owner,cx| {
            let mut after = 0;
            let mut priority = Some(priority);
            let mut attempted = 0usize;
            let mut problem: Option<String> = None;
            'pages: loop {
                let page = if discover_top {
                    // Client::send is try_send. Full queues back off finitely.
                    let mut receiver = None;
                    for attempt in 0..3 {
                        let requested = owner.update(cx,|s,_| {
                            if !s.size_pump_current(binding,nonce) {return None;}
                            Some(s.request_size_candidates(binding,root.clone(),after))
                        }).ok().flatten();
                        match requested {
                            None => break 'pages,
                            Some(Ok(rx)) => {receiver=Some(rx);break;}
                            Some(Err(error)) => {
                                if attempt < 2 {Timer::after(Duration::from_millis(100 << attempt)).await;}
                                else {problem=Some(error);break 'pages;}
                            }
                        }
                    }
                    let Some(rx) = receiver else {break;};
                    let deadline = Instant::now() + Duration::from_secs(3);
                    loop {
                        if owner.update(cx,|s,_|s.size_pump_current(binding,nonce)).ok()!=Some(true) {break 'pages;}
                        match rx.try_recv() {
                            Ok(Ok(page)) => break page,
                            Ok(Err(error)) => {problem=Some(error);break 'pages;}
                            Err(TryRecvError::Disconnected) => {problem=Some(fm_settings::localization::tr("目录候选读取已停止").into());break 'pages;}
                            Err(TryRecvError::Empty) if Instant::now()<deadline => {Timer::after(Duration::from_millis(50)).await;},
                            Err(TryRecvError::Empty) => {problem=Some(fm_settings::localization::tr("目录候选读取超时").into());break 'pages;}
                        }
                    }
                } else {
                    fm_application::FolderSizePage { after, done: true, directories: Vec::new() }
                };
                if page.directories.len()>64 || (!page.done && page.after<=after) {
                    problem=Some(fm_settings::localization::tr("目录候选游标无效").into());break;
                }
                let files = priority.take().unwrap_or_default().into_iter().chain(page.directories);
                for file in files {
                    let mut attempt = 0;
                    let mut request:Option<u64> = None;
                    loop {
                        let action = owner.update(cx,|s,cx| {
                            if !s.size_pump_current(binding,nonce) {return None;}
                            let current=s.size_binding(session);
                            let hub=s.operations.read(cx);
                            let paused=hub.busy || hub.system_pending>0 || hub.conflict.is_some()
                                || hub.operation_policy.pending_delete().is_some() || hub.history_pending.is_some();
                            let mut changed=false;
                            let action=s.functionality.folder_size_candidate_step(binding,nonce,current,request,&file,&root,paused,attempted,&mut attempt,&mut changed);
                            if changed {s.schedule_folder_size_expiry(binding,cx);s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();}
                            else if matches!(&action,Some(Ok((false,Some(_))))) {cx.notify();}
                            action
                        }).ok().flatten();
                        match action {
                            None => break 'pages,
                            Some(Ok((true,_))) => {break;}
                            Some(Err(error)) if attempt < 3 && error.stage==SizeStage::Queue => {
                                attempt+=1;Timer::after(Duration::from_millis(100 << attempt)).await;
                            }
                            Some(Err(error)) => {
                                let _=owner.update(cx,|s,cx|{
                                    if s.size_pump_current(binding,nonce) {
                                        s.functionality.sizes.remember_failure(binding,file.clone(),error);
                                        s.schedule_folder_size_expiry(binding,cx);
                                        s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();
                                    }
                                });break;
                            }
                            Some(Ok((false,started))) => {
                                // Small folders usually finish before the next frame. Long
                                // reads and operation pauses keep the low-frequency poll.
                                let delay = if let Some(id) = started {
                                    request = Some(id);
                                    attempted += 1;
                                    24
                                } else { 100 };
                                Timer::after(Duration::from_millis(delay)).await;
                            },
                        }
                    }
                }
                after = page.after;
                if page.done {break;}
            }
            let _=owner.update(cx,|s,cx| {
                // An old future must never retire a replacement pump or relabel another root.
                let current=s.size_binding(session);
                if !s.functionality.finish_folder_size_pump(binding,nonce,current,attempted,problem) {return;}
                s.schedule_folder_size_discovery_retry(binding,nonce,cx);
                s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();
            });
        }).detach();
    }
    pub(crate) fn measure_folder_size_cell(&mut self, binding: SizeBinding, row: RowId, expected: &Entry, cx: &mut Context<Self>) {
        let session=self.tabs[self.active].session.id;
        let current=request_feedback::cell_binding(binding,self.size_binding(session),self.directory_projection_current())
            .filter(|now|now.ticket.session==session);
        let same_binding=current.is_some();
        let valid=same_binding && self.tabs[self.active].cache.values().any(|r|r.id==row && r.available
            && r.entry.is_dir && !r.entry.is_link && r.entry.same_file_version(expected));
        if let Some(message)=request_feedback::cell_rejection(same_binding,valid) {
            // Reject stale identity exactly as before; never retarget the click.
            self.folder_size_notice(message.into(),cx);
            cx.notify();
            return;
        }
        self.functionality.size_intents.insert(session,next());
        // The row identity is unchanged, but sibling metadata may have advanced
        // the root clock since paint. Start at the current accepted epoch.
        self.begin_folder_sizes(current.expect("validated cell binding"),Mode::Single,vec![expected.file.clone()],cx);
    }
}

#[cfg(all(test,windows))]
mod expiry_consumer_tests {
    use super::*;
    use ::core::prelude::v1::test;
    type S=super::super::State;
    fn binding(session:u64)->SizeBinding {
        SizeBinding{ticket:fm_contracts::Ticket{session,lane:fm_contracts::Lane::Directory,generation:1},revision:10}
    }
    fn fixture(name:&str)->(LocatedFile,LocatedFile) {
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join(name);
        std::fs::create_dir(&base).unwrap();std::fs::create_dir(base.join("A")).unwrap();
        std::fs::write(base.join("A/owned.txt"),b"abc").unwrap();
        (fm_platform_windows::locate(&base).unwrap(),fm_platform_windows::locate(&base.join("A")).unwrap())
    }
    fn state()->S {let mut s=S::default();s.auto_sizes=true;s}
    fn run(s:&mut S,b:SizeBinding,root:&LocatedFile,file:&LocatedFile,n:u64)->usize {
        assert!(s.start_folder_size_pump(b,n));
        let end=Instant::now()+Duration::from_secs(5);
        let(mut request,mut submitted,mut retries)=(None,0,0);
        loop {
            let mut changed=false;
            let action=s.folder_size_candidate_step(b,n,Some(b),request,file,root,false,submitted,&mut retries,&mut changed).unwrap().unwrap();
            // This is the actual Browser changed -> schedule call, shared arm implementation.
            if changed {s.arm_folder_size_expiry(b,n+1000,Instant::now());}
            if let Some(id)=action.1 {request=Some(id);submitted+=1;}
            if action.0 {break;}
            assert!(Instant::now()<end,"actual automatic candidate did not complete");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(s.finish_folder_size_pump(b,n,Some(b),submitted,None));
        assert_eq!(s.sizes.measurement(b,file).and_then(|m|m.known_bytes()),Some(3));
        submitted
    }
    fn close(s:&mut S,b:SizeBinding) {
        s.sizes.close(b.ticket.session);s.size_expiry.remove(&b.ticket.session);
        s.size_pumps.remove(&b.ticket.session);s.size_scanned.remove(&b.ticket.session);
    }
    fn reopen(name:&str)->(S,SizeBinding,LocatedFile,LocatedFile) {
        let (root,file)=fixture(name);let mut s=state();let old=binding(3721);let b=binding(3722);
        assert_eq!(run(&mut s,old,&root,&file,1),1);close(&mut s,old);
        s.sizes.synchronize(b).unwrap();
        assert_eq!(s.sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
        assert_eq!(run(&mut s,b,&root,&file,2),0,"reopen must reuse without a hidden native request");
        (s,b,root,file)
    }
    #[test]
    fn reusable_only_reopen_wakes_retires_and_automatically_completes_once() {
        let(mut s,b,root,file)=reopen("reuse-expiry");
        let now=Instant::now();let delay=s.sizes.next_expiry_at(b,now);
        println!("EXPIRY372 {}",serde_json::json!({"phase":"reusable-only-reopen","wake_ns":delay.map(|d|d.as_nanos()),"auto_on":s.auto_sizes}));
        assert!(delay.is_some(),"reused visible row must have a real expiry wake after the actual candidate skip");
        let due=now+delay.unwrap();let nonce=s.size_expiry[&b.ticket.session].1;
        assert!(!s.retire_folder_size_results_at(b,due-Duration::from_nanos(1)));
        assert!(s.take_folder_size_expiry(b,nonce,Some(b)));
        assert!(s.retire_folder_size_results_at(b,due),"wake must retire the reused row and demand an automatic pass");
        assert!(!s.retire_folder_size_results_at(b,due),"retirement must be one-shot");
        // Explicit mixed-clock test: advance only real Controller predicates;
        // monitor time is not advanced. Then drive the normal shared native candidate.
        assert_eq!(run(&mut s,b,&root,&file,3),1,"expired reusable value must not make normal candidate skip native recovery");
        assert!(!s.take_folder_size_expiry(b,nonce,Some(b)),"old callback cannot consume replacement timer");
        for n in 4..104 {assert!(!s.start_folder_size_pump(b,n));assert!(!s.retire_folder_size_results(b));}
        assert!(s.auto_sizes);
        println!("EXPIRY372 {}",serde_json::json!({"phase":"reuse-recovered","native_submissions":[1,0,1],"stable_checks":100,"mixed_clock":true}));
    }
    #[test]
    fn same_binding_earlier_native_deadline_replaces_later_armed_wake() {
        let(root_a,a)=fixture("older-proof");let(root_b,bfile)=fixture("newer-proof");
        let mut s=state();let old=binding(3723);let b=binding(3724);
        assert_eq!(run(&mut s,old,&root_a,&a,1),1);close(&mut s,old);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(run(&mut s,b,&root_b,&bfile,2),1);
        let now=Instant::now();let later=now+s.sizes.next_expiry_at(b,now).unwrap();let old_nonce=s.size_expiry[&b.ticket.session].1;
        // Real later completion with an older existing native registration. This
        // setup uses the public Controller; replacement decision is actual host code.
        s.sizes.begin_automatic(b,a.clone(),root_a,Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);
        while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        let now=Instant::now();let earlier=now+s.sizes.next_expiry_at(b,now).unwrap();
        assert!(earlier+Duration::from_millis(20)<later,"older real proof must actually yield earlier deadline");
        let replacement=s.arm_folder_size_expiry(b,2000,now);
        println!("EXPIRY372 {}",serde_json::json!({"phase":"earlier-deadline","earlier_by_ns":later.duration_since(earlier).as_nanos(),"replacement_ns":replacement.map(|d|d.as_nanos())}));
        assert!(replacement.is_some(),"same-binding later timer must be replaced by the actual earlier proof deadline");
        assert_eq!(now+replacement.unwrap(),earlier);
        assert!(!s.take_folder_size_expiry(b,old_nonce,Some(b)),"obsolete timer cannot consume replacement");
        assert!(s.take_folder_size_expiry(b,2000,Some(b)));
        assert!(s.retire_folder_size_results_at(b,earlier));
        assert_eq!(s.sizes.measurement(b,&bfile).and_then(|m|m.known_bytes()),Some(3));
        assert!(!s.retire_folder_size_results_at(b,earlier));
        assert!(s.auto_sizes);
    }
    #[test]
    fn unchanged_deadline_does_not_replace_or_rescan() {
        let(root,file)=fixture("no-spin");let mut s=state();let b=binding(3725);
        assert_eq!(run(&mut s,b,&root,&file,1),1);let nonce=s.size_expiry[&b.ticket.session].1;
        for n in 2..102 {
            assert!(s.arm_folder_size_expiry(b,n+2000,Instant::now()).is_none());
            assert!(!s.start_folder_size_pump(b,n));assert!(!s.retire_folder_size_results(b));
        }
        assert!(s.take_folder_size_expiry(b,nonce,Some(b)));assert!(!s.take_folder_size_expiry(b,nonce,Some(b)));
        assert!(s.arm_folder_size_expiry(b,4000,Instant::now()).is_some());
        assert!(s.auto_sizes);
    }
    #[test]
    fn native_content_change_on_reopened_row_retires_and_reenters_real_candidate() {
        let(mut s,b,root,file)=reopen("reuse-content");
        std::fs::write(file.path.join("owned.txt"),b"xyz").unwrap();
        let end=Instant::now()+Duration::from_secs(3);
        while s.sizes.measurement(b,&file).is_some(){assert!(Instant::now()<end,"actual native proof did not invalidate");std::thread::sleep(Duration::from_millis(5));}
        assert!(s.retire_folder_size_results(b),"reopened native invalidation must retire tracked reuse");
        assert!(!s.retire_folder_size_results(b));
        assert_eq!(run(&mut s,b,&root,&file,3),1);
        for n in 4..104 {assert!(!s.start_folder_size_pump(b,n));assert!(!s.retire_folder_size_results(b));}
        assert!(s.auto_sizes);
    }
    #[test]
    fn stale_binding_nonce_and_closed_owner_cannot_consume_live_wake() {
        let(root,file)=fixture("old-owner");let mut s=state();let old=binding(3726);let mut b=old;b.ticket.generation+=1;b.revision+=1;
        assert_eq!(run(&mut s,old,&root,&file,1),1);let old_nonce=s.size_expiry[&old.ticket.session].1;
        s.sizes.synchronize(b).unwrap();
        s.sizes.begin_automatic(b,file.clone(),root.clone(),Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);
        while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        assert!(s.arm_folder_size_expiry(b,5000,Instant::now()).is_some());
        assert!(!s.take_folder_size_expiry(old,old_nonce,Some(b)));
        let live_nonce=s.size_expiry[&b.ticket.session].1;
        assert!(!s.take_folder_size_expiry(b,live_nonce+1,Some(b)));
        assert!(s.take_folder_size_expiry(b,live_nonce,Some(b)));
        s.auto_sizes=false;s.size_pumps.clear();
        let mut retries=0;let mut changed=false;
        assert!(s.folder_size_candidate_step(b,3,Some(b),None,&file,&root,false,0,&mut retries,&mut changed).is_none());
        close(&mut s,b);assert!(s.arm_folder_size_expiry(b,6000,Instant::now()).is_none());
        assert!(!s.take_folder_size_expiry(b,live_nonce,None));assert!(s.sizes.snapshot(b).is_none());
    }
    #[test]
    fn native_invalidation_between_lookup_and_adoption_keeps_automatic_demand() {
        let(root,file)=fixture("lookup-adoption-native");let mut s=state();
        let old=binding(3741);let b=binding(3742);
        assert_eq!(run(&mut s,old,&root,&file,1),1);close(&mut s,old);
        s.sizes.synchronize(b).unwrap();
        assert!(s.sizes.next_expiry(b).is_none());assert!(s.size_expiry.is_empty());
        assert!(s.start_folder_size_pump(b,2));
        let(mut retries,mut changed,mut observed)=(0,false,false);
        let action=s.folder_size_candidate_step_observing_reuse(b,2,Some(b),None,&file,&root,false,0,&mut retries,&mut changed,|sizes|{
            assert_eq!(sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
            assert!(sizes.next_expiry(b).is_none(),"new session has no local expiry ownership");
            std::fs::write(file.path.join("owned.txt"),b"xyz").unwrap();
            let end=Instant::now()+Duration::from_secs(3);
            while sizes.measurement(b,&file).is_some(){assert!(Instant::now()<end,"actual native monitor did not invalidate the looked-up proof");std::thread::sleep(Duration::from_millis(5));}
            observed=true;
        }).unwrap().unwrap();
        assert!(observed,"the real successful lookup seam must be reached");
        println!("RACE374 {}",serde_json::json!({"phase":"after-native-invalidation-before-adoption","done":action.0,"replacement_request":action.1,"changed":changed,"expiry_owned":s.sizes.next_expiry(b).is_some(),"scanned":s.size_scanned.get(&b.ticket.session)==Some(&b),"auto_on":s.auto_sizes}));
        assert!(!action.0,"failed adoption must not finish an admitted candidate with no expiry owner or replacement request");
        let mut request=action.1;assert!(request.is_some(),"normal production admission must retain the demand");
        let mut submitted=1;let end=Instant::now()+Duration::from_secs(5);
        loop {
            let mut changed=false;
            let action=s.folder_size_candidate_step(b,2,Some(b),request,&file,&root,false,submitted,&mut retries,&mut changed).unwrap().unwrap();
            if changed {s.arm_folder_size_expiry(b,2000,Instant::now());}
            if let Some(id)=action.1 {request=Some(id);submitted+=1;}
            if action.0 {break;}
            assert!(Instant::now()<end,"replacement did not actually complete");std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(submitted,1);assert_eq!(retries,0);
        assert!(s.finish_folder_size_pump(b,2,Some(b),submitted,None));
        assert_eq!(s.sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
        assert!(s.sizes.next_expiry(b).is_some());assert!(s.size_expiry.contains_key(&b.ticket.session));
        for n in 3..103 {assert!(!s.start_folder_size_pump(b,n));assert!(!s.retire_folder_size_results(b));}
        assert!(s.auto_sizes);
        println!("RACE374 {}",serde_json::json!({"phase":"normal-candidate-recovered","replacement_submissions":submitted,"stable_checks":100,"auto_on":s.auto_sizes,"clock_injected":false}));
    }
    #[test]
    fn local_manual_terminal_keeps_its_expiry_without_new_candidate_submission() {
        let(root,file)=fixture("local-manual");let mut s=state();let old=binding(3743);let b=binding(3744);
        assert_eq!(run(&mut s,old,&root,&file,1),1);close(&mut s,old);s.sizes.synchronize(b).unwrap();
        assert_eq!(s.sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
        let id=s.sizes.begin(b,Mode::Single,vec![file.clone()],Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);
        while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        let now=Instant::now();let expiry=s.sizes.next_expiry_at(b,now);assert!(expiry.is_some());
        assert!(s.start_folder_size_pump(b,2));let mut retries=0;
        for _ in 0..100 {
            let mut changed=false;
            assert_eq!(s.folder_size_candidate_step(b,2,Some(b),None,&file,&root,false,0,&mut retries,&mut changed).unwrap().unwrap(),(true,None));
            assert!(!changed);assert_eq!(s.sizes.next_expiry_at(b,now),expiry);
            assert!(matches!(s.sizes.snapshot(b),Some(fm_application::folder_sizes::Snapshot::Ready{id:current,..}) if *current==id));
        }
        assert!(s.finish_folder_size_pump(b,2,Some(b),0,None));assert_eq!(retries,0);assert!(s.auto_sizes);
        assert_eq!(s.sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
    }
    #[test]
    fn local_failed_terminal_and_unrelated_slot_survive_reuse_candidate() {
        use fm_application::folder_sizes::{Failure,Snapshot,Stage,Status};
        let(root,file)=fixture("local-failed");let(_,other)=fixture("unrelated-slot");
        let mut s=state();let old=binding(3745);let b=binding(3746);
        assert_eq!(run(&mut s,old,&root,&file,1),1);close(&mut s,old);s.sizes.synchronize(b).unwrap();
        assert_eq!(s.sizes.measurement(b,&file).and_then(|m|m.known_bytes()),Some(3));
        let id=s.sizes.begin(b,Mode::Single,vec![other.clone()],Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);
        while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(1));}
        let error=Failure::product(Stage::Request,None,"owned local failure control");s.sizes.remember_failure(b,file.clone(),error.clone());
        let now=Instant::now();let expiry=s.sizes.next_expiry_at(b,now);assert!(expiry.is_some());
        assert!(s.start_folder_size_pump(b,2));let mut retries=0;
        for _ in 0..100 {
            let mut changed=false;
            assert_eq!(s.folder_size_candidate_step(b,2,Some(b),None,&file,&root,false,0,&mut retries,&mut changed).unwrap().unwrap(),(true,None));
            assert!(!changed);assert_eq!(s.sizes.next_expiry_at(b,now),expiry);
            assert_eq!(s.sizes.measurement(b,&file).map(|m|&m.status),Some(&Status::Failed(error.clone())));
            assert_eq!(s.sizes.measurement(b,&other).and_then(|m|m.known_bytes()),Some(3));
            assert!(matches!(s.sizes.snapshot(b),Some(Snapshot::Ready{id:current,..}) if *current==id));
        }
        assert!(s.finish_folder_size_pump(b,2,Some(b),0,None));assert_eq!(retries,0);assert!(s.auto_sizes);
    }
}

#[cfg(all(test,windows))]
mod reuse_capacity_consumer_tests {
    use super::*;
    use ::core::prelude::v1::test;
    type S=super::super::State;
    fn pass(s:&mut S,b:SizeBinding,root:&LocatedFile,files:&[LocatedFile],nonce:u64)->usize {
        // Match the sole production entry: host_functionality.rs93 synchronizes
        // accepted bindings before ensure_folder_size_pump at104. Admission itself
        // must not synchronize an obsolete callback back over a newer binding.
        s.sizes.synchronize(b).unwrap();
        assert!(s.start_folder_size_pump(b,nonce));
        if nonce==2 {
            let survivors=files.iter().filter(|f|s.sizes.measurement(b,f).is_some()).count();
            assert_eq!(survivors,files.len().min(128),"real native survivors after formal host synchronization and pump admission");
        }
        let mut submitted=0;
        for file in files {
            let(mut request,mut retries)=(None,0);
            let end=Instant::now()+Duration::from_secs(10);
            loop {
                let mut changed=false;
                let action=s.folder_size_candidate_step(b,nonce,Some(b),request,file,root,false,submitted,&mut retries,&mut changed).unwrap().unwrap();
                if let Some(id)=action.1 {request=Some(id);submitted+=1;}
                if action.0 {break;}
                assert!(Instant::now()<end,"real candidate failed to complete");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(s.sizes.measurement(b,file).and_then(|m|m.known_bytes()),Some(1));
        }
        assert!(s.finish_folder_size_pump(b,nonce,Some(b),submitted,None));
        submitted
    }
    fn check(count:usize) {
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required"))
            .join(format!("reuse-capacity-{count}"));
        std::fs::create_dir(&base).unwrap();
        let mut files=Vec::new();
        for i in 1..=count {
            let d=base.join(format!("D{i:03}"));std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("one.bin"),b"x").unwrap();files.push(fm_platform_windows::locate(&d).unwrap());
        }
        let root=fm_platform_windows::locate(&base).unwrap();
        let old=SizeBinding{ticket:fm_contracts::Ticket{session:3910,lane:fm_contracts::Lane::Directory,generation:1},revision:10};
        let new=SizeBinding{ticket:fm_contracts::Ticket{generation:3,..old.ticket},revision:12};
        let mut s=S::default();s.auto_sizes=true;s.sizes.synchronize(old).unwrap();
        assert_eq!(pass(&mut s,old,&root,&files,1),count);
        s.sizes.close(old.ticket.session);s.size_scanned.clear();
        // pass() follows the formal host outer synchronization order before
        // admission, so D001 cannot run before the accepted binding is established.
        let submitted=pass(&mut s,new,&root,&files,2);
        let survivors=count.min(128);
        println!("REUSE_CAPACITY count={count} survivors={survivors} submitted={submitted}");
        assert_eq!(submitted,count.saturating_sub(128),"new misses must not evict this pass's unconsumed native-proof hits");
        // Existing host nonce/current gate remains authoritative, including stale callbacks.
        let mut changed=false;let mut retries=0;
        assert!(s.folder_size_candidate_step(new,1,Some(new),None,&files[0],&root,false,0,&mut retries,&mut changed).is_none());
        assert!(!changed);
    }
    #[test] fn native_return_128_keeps_all_hits(){check(128);}
    #[test] fn native_return_129_preserves_128_survivors(){check(129);}
    #[test] fn native_return_200_preserves_later_page_survivors(){check(200);}
    #[test]
    fn native_pass_lifecycle_uses_formal_host_order_clear_and_session_retirement() {
        let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture required")).join("reuse-pass-host-lifecycle");
        std::fs::create_dir(&base).unwrap();let mut files=Vec::new();
        for name in ["A","B"] {let p=base.join(name);std::fs::create_dir(&p).unwrap();std::fs::write(p.join("one.bin"),b"x").unwrap();files.push(fm_platform_windows::locate(&p).unwrap());}
        let root=fm_platform_windows::locate(&base).unwrap();
        let old=SizeBinding{ticket:fm_contracts::Ticket{session:3911,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
        let new=SizeBinding{ticket:fm_contracts::Ticket{generation:3,..old.ticket},revision:3};
        let mut s=S::default();s.auto_sizes=true;assert_eq!(pass(&mut s,old,&root,&files,1),2);
        // Formal host order: synchronize_functionality.rs93 before ensure at104.
        s.size_scanned.clear();s.sizes.synchronize(new).unwrap();assert!(s.start_folder_size_pump(new,20));
        let mut changed=false;let mut retries=0;
        assert_eq!(s.folder_size_candidate_step(new,20,Some(new),None,&files[0],&root,false,0,&mut retries,&mut changed).unwrap().unwrap(),(true,None));
        assert!(s.sizes.pass_measurement(new,20,&root,&files[1]).is_some());
        // Exactly the production toggle's clear path, not a model of the cache.
        s.clear_folder_size_pumps();assert!(s.sizes.pass_measurement(new,20,&root,&files[1]).is_none());
        s.size_scanned.clear();assert!(s.start_folder_size_pump(new,21));
        s.folder_size_candidate_step(new,21,Some(new),None,&files[0],&root,false,0,&mut retries,&mut changed).unwrap().unwrap();
        assert!(s.sizes.pass_measurement(new,21,&root,&files[1]).is_some());
        assert!(!s.finish_folder_size_pump(new,20,Some(new),0,None));
        assert!(s.sizes.pass_measurement(new,21,&root,&files[1]).is_some(),"late finish cannot release replacement nonce");
        let newer=SizeBinding{ticket:fm_contracts::Ticket{generation:4,..new.ticket},revision:4};
        s.sizes.synchronize(newer).unwrap();assert!(s.start_folder_size_pump(newer,22));
        assert!(s.sizes.pass_measurement(new,21,&root,&files[1]).is_none());
        s.folder_size_candidate_step(newer,22,Some(newer),None,&files[0],&root,false,0,&mut retries,&mut changed).unwrap().unwrap();
        assert!(s.sizes.pass_measurement(newer,22,&root,&files[1]).is_some());
        // synchronize_functionality's real Controller session-retirement entry point.
        s.sizes.retain_sessions(&[]);
        assert!(s.sizes.pass_measurement(newer,22,&root,&files[1]).is_none());
    }

}

#[cfg(all(test,windows))]
mod mixed_terminal_regression {
    use super::*;
    use ::core::prelude::v1::test;
    use fm_application::folder_sizes::{Status,Stage};
    #[test]
    fn forty_four_candidates_continue_past_actual_budget_and_identity_failures() {
        let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap()).join("size44-mixed-terminal");
        std::fs::create_dir(&root).unwrap();let mut files=Vec::new();
        for n in 0..44 {let p=root.join(format!("folder-{n:02}"));std::fs::create_dir(&p).unwrap();std::fs::write(p.join("owned.txt"),b"abc").unwrap();files.push(fm_platform_windows::locate(&p).unwrap());}
        let root=fm_platform_windows::locate(&root).unwrap();let mut s=super::super::State::default();s.auto_sizes=true;
        let b=SizeBinding{ticket:fm_contracts::Ticket{session:4401,lane:fm_contracts::Lane::Directory,generation:1},revision:1};
        // Exercise actual reader terminals, not remember_failure or fake response injection.
        s.sizes.begin(b,Mode::Single,vec![files[0].clone()],Limits{duration:Duration::from_nanos(1),..Limits::default()}).unwrap();
        let end=Instant::now()+Duration::from_secs(5);while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}
        assert!(matches!(s.sizes.measurement(b,&files[0]).map(|m|&m.status),Some(Status::Partial)));
        assert!(s.sizes.measurement(b,&files[0]).unwrap().problems.iter().any(|p|p.stage==Stage::TimeBudget));
        files[1].id.object=files[1].id.object.wrapping_add(1);
        s.sizes.begin(b,Mode::Single,vec![files[1].clone()],Limits::default()).unwrap();
        let end=Instant::now()+Duration::from_secs(5);while !s.sizes.poll(b).unwrap(){assert!(Instant::now()<end);std::thread::sleep(Duration::from_millis(5));}
        assert!(matches!(s.sizes.measurement(b,&files[1]).map(|m|&m.status),Some(Status::Failed(_))));
        assert!(s.start_folder_size_pump(b,1));let mut submitted=0;
        for file in &files {
            let(mut request,mut retries)=(None,0);let end=Instant::now()+Duration::from_secs(8);
            loop {
                let mut changed=false;
                let action=s.folder_size_candidate_step(b,1,Some(b),request,file,&root,false,submitted,&mut retries,&mut changed).unwrap().unwrap();
                if let Some(id)=action.1 {request=Some(id);submitted+=1;}
                if action.0 {break;}
                assert!(Instant::now()<end,"a terminal candidate blocked later folders");std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert_eq!(submitted,42);assert!(s.finish_folder_size_pump(b,1,Some(b),submitted,None));
        for file in &files[2..] {assert_eq!(s.sizes.measurement(b,file).and_then(|m|m.known_bytes()),Some(3));}
        assert!(matches!(s.sizes.measurement(b,&files[0]).map(|m|&m.status),Some(Status::Partial)));
        assert!(matches!(s.sizes.measurement(b,&files[1]).map(|m|&m.status),Some(Status::Failed(_))));
        println!("SIZE44_MIXED complete=42 time_budget_partial=1 identity_failed=1 submitted=42");
    }
}
