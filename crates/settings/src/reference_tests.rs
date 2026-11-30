//! Full settings/serde/Store regressions for the integrator's Cargo batch.
//! Defined here; NOT executed by the lightweight source adapter.
use super::*;
use fm_contracts::FileId;
fn file(object:u64)->LocatedFile{LocatedFile{id:FileId{volume:1,object},path:format!("C:/reference-fixture/{object}").into()}}
fn add(p:&mut Preferences,surface:Surface,object:u64)->u64{match p.reference_command(surface,Command::Add{directory:file(object),label:format!("Folder {object}")}).unwrap(){Changed::Selected(id)=>id,_=>unreachable!()}}
#[test] fn old_unassigned_items_survive_first_edit_and_serde_reopen(){
    let mut p=Preferences::default();let id=add(&mut p,Surface::Sidebar,10);p.navigation.bookmarks=None;
    let old=serde_json::to_vec(&p).unwrap();let mut loaded:Preferences=serde_json::from_slice(&old).unwrap();
    assert!(loaded.navigation.bookmarks.is_none());assert_eq!(loaded.navigation.references(Surface::Bar),loaded.navigation.references(Surface::Sidebar));
    loaded.reference_command(Surface::Sidebar,Command::Remove(id)).unwrap();
    let reopened:Preferences=serde_json::from_slice(&serde_json::to_vec(&loaded).unwrap()).unwrap();
    assert_eq!(reopened.navigation.references(Surface::Bar)[0].directory,file(10));assert!(reopened.navigation.pins.is_empty());assert_eq!(serde_json::to_vec(&p).unwrap(),old);
}
#[test] fn bar_add_sort_remove_and_sidebar_add_are_independent_after_reopen(){
    let mut p=Preferences::default();let a=add(&mut p,Surface::Bar,10);let b=add(&mut p,Surface::Bar,20);add(&mut p,Surface::Sidebar,30);
    p.reference_command(Surface::Bar,Command::MoveBefore{id:b,before:a}).unwrap();p.reference_command(Surface::Bar,Command::Remove(a)).unwrap();
    let p:Preferences=serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();p.validate().unwrap();
    assert_eq!(p.navigation.references(Surface::Bar).iter().map(|p|p.directory.id).collect::<Vec<_>>(),vec![file(20).id]);
    assert_eq!(p.navigation.pins.iter().map(|p|p.directory.id).collect::<Vec<_>>(),vec![file(30).id]);
}
#[test] fn failed_first_edit_does_not_materialize_or_lose_legacy_entries(){
    let mut p=Preferences::default();add(&mut p,Surface::Sidebar,10);p.navigation.bookmarks=None;let before=serde_json::to_vec(&p).unwrap();
    assert!(p.reference_command(Surface::Bar,Command::MoveBefore{id:1,before:999}).is_err());assert_eq!(serde_json::to_vec(&p).unwrap(),before);
}
#[test] fn capacity_is_per_surface_and_new_ids_never_alias(){
    let mut p=Preferences::default();for id in 1..=PIN_LIMIT as u64{add(&mut p,Surface::Bar,id);}
    let next=add(&mut p,Surface::Sidebar,100);assert!(p.navigation.references(Surface::Bar).iter().all(|p|p.id!=next));
    assert!(p.reference_command(Surface::Bar,Command::Add{directory:file(999),label:"overflow".into()}).is_err());assert_eq!(p.navigation.pins.len(),1);
}
#[test] fn schema15_original_is_retained_by_store_and_new_targets_survive_restart(){
    use crate::{Snapshot,Store,SCHEMA};
    let base=std::env::temp_dir().canonicalize().unwrap();let root=base.join(format!("fm-reference-surfaces-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();let mut p=Preferences::default();add(&mut p,Surface::Sidebar,10);p.navigation.bookmarks=None;
    let old=serde_json::to_vec(&Snapshot{schema:15,revision:42,preferences:p}).unwrap();std::fs::write(root.join("settings.json"),&old).unwrap();
    let (mut store,loaded)=Store::open(root.clone(),None).unwrap();assert!(loaded.writable);assert_eq!(loaded.snapshot.schema,SCHEMA);assert_eq!(std::fs::read(root.join("schema15-original.json")).unwrap(),old);
    let mut snapshot=loaded.snapshot;add(&mut snapshot.preferences,Surface::Bar,20);snapshot.revision+=1;store.save(&snapshot).unwrap();drop(store);
    let (store,reopened)=Store::open(root.clone(),None).unwrap();assert_eq!(reopened.snapshot.preferences.navigation.pins.len(),1);assert_eq!(reopened.snapshot.preferences.navigation.references(Surface::Bar).len(),2);assert_eq!(std::fs::read(root.join("schema15-original.json")).unwrap(),old);drop(store);
    assert_eq!(root.parent(),Some(base.as_path()));assert!(root.file_name().unwrap().to_string_lossy().starts_with("fm-reference-surfaces-"));std::fs::remove_dir_all(root).unwrap();
}
