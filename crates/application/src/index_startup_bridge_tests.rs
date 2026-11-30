//! Facade deadline admission over explicit owned caches; no worker may launch.
use super::*;
#[test]
fn expired_inspect_deadline_reaches_real_broker_without_launch_or_ready() {
    let root=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required"));
    let cache=root.join("inspect-cache");std::fs::create_dir(&cache).unwrap();
    let captured=fm_index::read_scope::ReadScope::private(vec![cache.clone()]).unwrap().binding();
    let value=serde_json::to_value(captured).unwrap();
    let binding=serde_json::from_value(serde_json::json!({"InspectStore":{"version":1,"cache":value["Private"]["roots"][0]}})).unwrap();
    configure_index_read_scope(fm_index::read_scope::ReadScope::from_binding(binding).unwrap()).unwrap();
    let client=DirectoryClient::start_with_index(root.join("directory-cache"),cache,root.join("never-launch-worker.exe")).unwrap();
    let(tx,_)=std::sync::mpsc::sync_channel(1);
    assert!(client.inspect_index_before(39199,tx,std::time::Instant::now()-std::time::Duration::from_secs(1)).is_err());
    assert_eq!(client.index_pid(),0);assert!(!client.index_opening());
    client.index.shutdown();
}
