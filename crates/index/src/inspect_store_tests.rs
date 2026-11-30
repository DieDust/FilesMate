//! Owned persistent Store capability: real disk open/migration, no volume route.
use super::*;
use crate::read_scope::{ReadBinding, ReadScope};
#[test]
fn inspect_store_rejects_wrong_version_identity_and_unbound_cache() {
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap());
    let cache=base.join("bound-store-refusals");std::fs::create_dir(&cache).unwrap();
    let captured=ReadScope::private(vec![cache.clone()]).unwrap().binding();
    let ReadBinding::Private{roots,..}=captured else {unreachable!()};let bound=roots[0].clone();
    assert!(ReadScope::from_binding(ReadBinding::InspectStore{version:2,cache:bound.clone()}).is_err());
    let mut stale=bound.clone();stale.id.object=stale.id.object.wrapping_add(1);
    assert!(ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:stale}).is_err());
    let scope=ReadScope::from_binding(ReadBinding::InspectStore{version:1,cache:bound.clone()}).unwrap();
    assert!(scope.store_lease(&base.join("unbound-never-created")).is_err());
    assert!(!base.join("unbound-never-created").exists());
    assert!(scope.authorize(&cache).is_err());
    assert!(scope.management(&management::Action::Register(bound)).is_err());
}
#[test]
fn existing_private_scope_stays_memory_only_and_ordinary_volume_flag_is_unchanged() {
    let base=PathBuf::from(std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").unwrap());
    let cache=base.join("private-still-memory");std::fs::create_dir(&cache).unwrap();
    std::fs::write(cache.join("index-v4.sqlite"),b"not a Store; Private must not open this disk file").unwrap();
    let scope=ReadScope::private(vec![cache.clone()]).unwrap();
    assert!(scope.store_lease(&cache).unwrap().is_none());
    let store=Store::open_with_scope(&cache,scope).unwrap();
    assert_eq!(store.db.query_row("SELECT value FROM metadata WHERE key='schema'",[],|r|r.get::<_,u32>(0)).unwrap(),INDEX_SCHEMA);
    assert_eq!(std::fs::read(cache.join("index-v4.sqlite")).unwrap(),b"not a Store; Private must not open this disk file");
    assert!(ReadScope::ordinary().volume_allowed());
}
#[test]
fn inspect_only_binding_opens_the_real_owned_store_without_directory_authority() {
    let base=std::env::var_os("FM_PRIVATE_READ_TEST_ROOT").expect("owned fixture root required");
    let cache=PathBuf::from(base).join("inspect-only-capability");
    std::fs::create_dir(&cache).unwrap();
    let captured=ReadScope::private(vec![cache.clone()]).unwrap().binding();
    let value=serde_json::to_value(captured).unwrap();
    let target=value["Private"]["roots"][0].clone();
    let wire=serde_json::json!({"InspectStore":{"version":1,"cache":target}});
    let decoded=serde_json::from_value::<ReadBinding>(wire);
    assert!(decoded.is_ok(), "explicit inspect-only persistent Store capability must be admitted");
    let scope=ReadScope::from_binding(decoded.unwrap()).unwrap();
    assert!(!scope.volume_allowed(), "disk storage must not grant a volume capability");
    {
        // Test-only legacy bytes in a newly created owned fixture. Match the
        // startup_capacity_tests fixture builder, not the guarded product opener:
        // the actual migration/admission below still uses Store::open_with_scope.
        let fixture_db=cache.join("index-v4.sqlite");
        assert!(!fixture_db.exists(), "never adopt or overwrite a pre-existing database");
        let db=rusqlite::Connection::open(&fixture_db).unwrap();
        db.execute_batch(include_str!("path_storage/legacy_v4.sql")).unwrap();
        db.execute("INSERT INTO metadata VALUES('owned-fixture-marker',391)",[]).unwrap();
        db.close().unwrap();
    }
    let store=Store::open_with_scope(&cache,scope.clone()).unwrap();
    assert_eq!(store.db.query_row("SELECT value FROM metadata WHERE key='owned-fixture-marker'",[],|r|r.get::<_,i64>(0)).unwrap(),391,
        "the real disk Store must be consumed, not a fresh in-memory substitute");
    assert_eq!(store.db.query_row("SELECT value FROM metadata WHERE key='schema'",[],|r|r.get::<_,u32>(0)).unwrap(),INDEX_SCHEMA);
    let (reply,_)=mpsc::sync_channel(1);
    assert!(scope.command(&Command::Manage{request:1,action:management::Action::Inspect,reply}).is_ok());
    assert!(scope.command(&Command::Register(cache.join("not-admitted"))).is_err());
    assert!(scope.command(&Command::Invalidate).is_err());
    assert!(scope.authorize(&cache).is_err(), "persistent Store does not grant directory read authority");
    drop(store);
    assert!(cache.join("index-v4.sqlite").is_file());
}
