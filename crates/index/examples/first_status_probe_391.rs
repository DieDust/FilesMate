//! Manual bounded IPC regression harness; no GUI, directory query or mutation.
//! External runner supplies one fresh owned cache/root and exact worker bytes.
use fm_index::{Command, ipc::broker::Client, management::Action, read_scope::ReadScope};
use std::{path::PathBuf, sync::mpsc, time::{Duration, Instant}};
pub type IndexAction=fm_index::management::Action;
pub type IndexReply=fm_index::management::Reply;
pub type IndexStatus=fm_index::management::Status;
#[path="../../application/src/index_management_flow.rs"]
mod real_controller;
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    assert_eq!(args.len(), 4, "mode cache root worker required");
    let mode = args[0].to_str().expect("mode");
    assert!(matches!(mode, "private" | "cold" | "store-error"));
    let cache = PathBuf::from(&args[1]);
    let root = PathBuf::from(&args[2]);
    let worker = PathBuf::from(&args[3]);
    assert!(cache.is_absolute() && root.is_absolute() && worker.is_absolute());
    assert_eq!(std::fs::read(cache.join("probe-owned.marker")).unwrap(), b"FilesMate run391 owned IPC fixture\n");
    assert!(!cache.join("probe-consumed.marker").exists(), "fresh fixture only");
    std::fs::OpenOptions::new().write(true).create_new(true).open(cache.join("probe-consumed.marker")).unwrap();
    let scope = if mode == "private" { ReadScope::private(vec![root]).unwrap() } else {
        let captured=serde_json::to_value(ReadScope::private(vec![cache.clone()]).unwrap().binding()).unwrap();
        let binding=serde_json::from_value(serde_json::json!({"InspectStore":{"version":1,"cache":captured["Private"]["roots"][0]}})).unwrap();
        ReadScope::from_binding(binding).unwrap()
    };
    let client = Client::start_with_read_scope(cache, worker, None, scope).unwrap();
    let started = Instant::now();
    let (reply, rx) = mpsc::sync_channel(1);
    let mut controller=real_controller::Controller::default();
    controller.send(39101,Action::Inspect,false,|request,action|client.send(Command::Manage{request,action,reply})).unwrap();
    let initial = rx.recv_timeout(Duration::from_secs(10)).expect("first Inspect terminal must be bounded");
    let elapsed = started.elapsed().as_secs_f64();
    controller.receive(&initial).expect("first actual Controller request must be bound");
    println!("{}", serde_json::json!({"event":"initial_terminal", "seconds":elapsed, "ready_pid":client.metrics().pid, "reply":initial,"controller_phase":format!("{:?}",controller.read_phase),"pending":controller.pending.len()}));
    // Passive readiness is evidence only: no second Inspect or automatic replay.
    if mode == "cold" && initial.result.is_err() {
        while client.metrics().pid == 0 && started.elapsed() < Duration::from_secs(15) {
            std::thread::park_timeout(Duration::from_millis(10));
        }
        println!("{}", serde_json::json!({"event":"passive_readiness", "seconds":started.elapsed().as_secs_f64(), "ready_pid":client.metrics().pid, "management_submissions":1}));
    }
    client.shutdown();
    // shutdown is queued; outer Job observes/drains the actual worker lifetime.
    let end = Instant::now() + Duration::from_secs(3);
    while client.metrics().pid != 0 && Instant::now() < end { std::thread::park_timeout(Duration::from_millis(10)); }
    println!("{}", serde_json::json!({"event":"shutdown", "seconds":started.elapsed().as_secs_f64(), "ready_pid":client.metrics().pid}));
    if mode == "store-error" {
        assert!(initial.result.is_err(), "real Store failure must not become ready/success");
    } else {
        assert!(initial.result.is_ok(), "FIRST_INSPECT_FAILED: later readiness or retry cannot replace the first terminal");
        assert_eq!(initial.result.unwrap().schema, fm_index::INDEX_SCHEMA);
    }
}
