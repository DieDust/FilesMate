use super::*;
use std::collections::BTreeMap;
#[derive(Default)] struct Fixture { values:BTreeMap<(String,String),Raw>, gate:Gate, writes:usize, fail:Option<(usize,bool)>, fail_restore:bool, missing_portable:Option<std::path::PathBuf> }
impl Backend for Fixture {
 fn read(&mut self,k:&str,n:&str)->Result<Option<Raw>,String>{Ok(self.values.get(&(k.into(),n.into())).cloned())}
 fn checked_write(&mut self,k:&str,n:&str,expected:Option<&Raw>,new:Option<&Raw>)->Result<(),String>{
  self.writes+=1;
  if self.values.get(&(k.into(),n.into()))!=expected{return Err("fixture external change".into());}
  if self.fail==Some((self.writes,false)){return Err("primary before write".into());}
  if self.fail_restore && self.fail.is_some_and(|(at,_)|self.writes>at){return Err("recovery denied".into());}
  if let Some(v)=new{self.values.insert((k.into(),n.into()),v.clone());}else{self.values.remove(&(k.into(),n.into()));}
  if self.fail==Some((self.writes,true)){return Err("primary after write".into());}Ok(())
 }
 fn explore_slot(&mut self)->Result<Option<ExploreKeys>,String>{
   Ok((!self.values.keys().any(|(k,_)| k.starts_with(DIRECTORY_EXPLORE))).then_some(ExploreKeys::Absent))
 }
 fn startup_gate(&mut self)->Result<Gate,String>{Ok(self.gate)}
 fn installed_target_missing(&mut self, exe: &Path) -> Result<bool,String> { self.portable_target_missing(exe) }
 fn portable_target_missing(&mut self, exe: &Path) -> Result<bool,String> {
    Ok(self.missing_portable.as_deref() == Some(exe))
 }
 fn folder_contract(&mut self,verb_name:&str)->Result<bool,String>{
  Ok(self.values.keys().all(|(key,name)|[DIRECTORY,FOLDER].iter().all(|root|{
   let verb=format!("{root}\\{verb_name}");
   if key==&verb {matches!(name.as_str(),""|"FilesMate.Owner")}else if key==&format!("{verb}\\command"){name.is_empty()}else{!key.starts_with(&(verb+"\\"))}
  })))
 }
}
fn plan(k:Toggle)->Plan{Plan::new(r"C:\Program Files\FilesMate\FilesMate.exe",k).unwrap()}

#[cfg(windows)]
#[path = "folder_repair_tests.rs"]
mod folder_repair_tests;

#[test]
fn portable_registration_roundtrips_and_preserves_the_original_default() {
    let portable = Plan::portable_folders(r"E:\包\filesmate-rust.exe").unwrap();
    let mut registry = Fixture::default();
    registry.values.insert((DIRECTORY_OPEN_COMMAND.into(), "".into()), Raw::sz("previous handler"));
    let original = registry.values.clone();
    assert_eq!(portable.set(&mut registry, true), Ok(State::On));
    let command = Raw::sz(r#""E:\包\filesmate-rust.exe" --portable --open "%1""#);
    assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(command));
    assert_eq!(registry.read(RUN, "FilesMate").unwrap(), None);
    assert_eq!(portable.set(&mut registry, false), Ok(State::Off));
    assert_eq!(registry.values, original);
}

#[test]
fn only_a_missing_portable_registration_can_be_restored_from_another_location() {
    let original_path = r"E:\FilesMate\filesmate-rust.exe";
    let source = Plan::portable_folders(original_path).unwrap();
    let moved = Plan::portable_folders(r"F:\FilesMate\filesmate-rust.exe").unwrap();
    let mut registry = Fixture::default();
    registry.values.insert((FOLDER.into(), "".into()), Raw::sz("previous default"));
    let original = registry.values.clone();
    assert_eq!(source.set(&mut registry, true), Ok(State::On));
    let registered = registry.values.clone();
    assert!(moved.set(&mut registry, false).is_err());
    assert_eq!(registry.values, registered);
    registry.missing_portable = Some(original_path.into());
    assert_eq!(moved.status(&mut registry), Ok(State::MovedPortable));
    assert!(moved.set(&mut registry, true).is_err());
    assert_eq!(registry.values, registered);
    assert_eq!(moved.set(&mut registry, false), Ok(State::Off));
    assert_eq!(registry.values, original);
    assert_eq!(moved.set(&mut registry, true), Ok(State::On));
    assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(Raw::sz(r#""F:\FilesMate\filesmate-rust.exe" --portable --open "%1""#)));
}

#[test]
fn portable_cannot_restore_an_installed_receipt_or_overwrite_an_external_change() {
    let installed = plan(Toggle::DefaultFolders);
    let portable = Plan::portable_folders(r"F:\FilesMate\filesmate-rust.exe").unwrap();
    let mut registry = Fixture::default();
    installed.set(&mut registry, true).unwrap();
    registry.missing_portable = Some(installed.owner.clone().into());
    let registered = registry.values.clone();
    assert!(portable.set(&mut registry, false).is_err());
    assert_eq!(registry.values, registered);
    installed.set(&mut registry, false).unwrap();
    portable.set(&mut registry, true).unwrap();
    registry.missing_portable = Some(portable.owner.clone().into());
    let moved = Plan::portable_folders(r"G:\FilesMate\filesmate-rust.exe").unwrap();
    let external = Raw::sz("chosen by another application");
    registry.values.insert((DIRECTORY_OPEN_COMMAND.into(), "".into()), external.clone());
    assert!(moved.set(&mut registry, false).is_err());
    assert_eq!(registry.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(external));
    assert!(registry.read(JOURNAL, "DefaultFolders").unwrap().is_some());
}
#[test] fn default_selection_roundtrip_preserves_absence_type_and_exact_bytes(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();
 b.values.insert((DIRECTORY.into(),"".into()),Raw{kind:7,bytes:vec![0,255,0,32]});
 b.values.insert(("unrelated".into(),"x".into()),Raw{kind:3,bytes:vec![7,0,8]});let old=b.values.clone();
 assert_eq!(p.status(&mut b).unwrap(),State::Off);
 assert_eq!(p.set(&mut b,true).unwrap(),State::On);
 for key in [DIRECTORY,FOLDER]{assert_eq!(b.read(key,"").unwrap(),Some(Raw::sz(DEFAULT_VERB)));}
 let receipt=b.read(JOURNAL,p.journal_name()).unwrap().unwrap();assert_eq!(receipt.kind,3);
 p.set(&mut b,false).unwrap();assert_eq!(b.values,old);
}
struct Racing {inner:Fixture,run_reads:usize}
impl Backend for Racing {
 fn read(&mut self,k:&str,n:&str)->Result<Option<Raw>,String>{
  if k==RUN {self.run_reads+=1;if self.run_reads==2 {self.inner.values.insert((k.into(),n.into()),Raw::sz("third party startup"));}}
  self.inner.read(k,n)
 }
 fn checked_write(&mut self,k:&str,n:&str,e:Option<&Raw>,v:Option<&Raw>)->Result<(),String>{self.inner.checked_write(k,n,e,v)}
 fn startup_gate(&mut self)->Result<Gate,String>{Ok(Gate::Enabled)}
 fn folder_contract(&mut self,verb_name:&str)->Result<bool,String>{self.inner.folder_contract(verb_name)}
}
#[test] fn concurrent_startup_registration_is_not_adopted_as_our_before_image(){
 let p=plan(Toggle::Startup);let mut b=Racing{inner:Fixture::default(),run_reads:0};
 assert!(p.set(&mut b,true).is_err(),"concurrent foreign registration was overwritten");
 assert_eq!(b.inner.read(RUN,"FilesMate").unwrap(),Some(Raw::sz("third party startup")));
 assert!(b.inner.read(JOURNAL,"Startup").unwrap().is_none());
}
#[test] fn every_write_before_and_after_failure_keeps_recoverable_original_bytes(){
 let p=plan(Toggle::DefaultFolders);
 for after in [false,true]{for at in 1..=p.entries.len()+1 {
  let mut b=Fixture::default();b.values.insert((FOLDER.into(),"".into()),Raw{kind:2,bytes:vec![0,6,9,0]});let before=b.values.clone();
  b.fail=Some((at,after));assert!(p.set(&mut b,true).is_err(),"fault not reached");assert!(b.writes>=at);
  b.fail=None;let fresh=plan(Toggle::DefaultFolders);fresh.set(&mut b,false).unwrap();assert_eq!(b.values,before,"fresh recovery lost original bytes at {at}/{after}");
 }}
}
#[test] fn subsequent_external_edit_is_preserved_while_other_owned_values_restore(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();p.set(&mut b,true).unwrap();
 let external=Raw{kind:7,bytes:vec![3,9,0,1]};b.values.insert((DIRECTORY.into(),"".into()),external.clone());
 assert!(p.set(&mut b,false).is_err());assert_eq!(b.read(DIRECTORY,"").unwrap(),Some(external));
 for e in p.entries.iter().filter(|e|e.key!=DIRECTORY){assert!(b.read(&e.key,&e.name).unwrap().is_none());}
 assert!(b.read(JOURNAL,p.journal_name()).unwrap().is_some());
}
#[test] fn other_installation_cannot_enable_or_restore_saved_plan(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();p.set(&mut b,true).unwrap();let before=b.values.clone();
 let moved=Plan::new(r"C:\Other\FilesMate.exe",Toggle::DefaultFolders).unwrap();assert!(moved.set(&mut b,true).is_err());assert!(moved.set(&mut b,false).is_err());assert_eq!(b.values,before);
}
#[test] fn startup_requires_independent_windows_gate_not_just_matching_run(){
 for gate in [Gate::Enabled,Gate::Unknown]{let p=plan(Toggle::Startup);let mut b=Fixture{gate,..Default::default()};
  let expected=if gate==Gate::Enabled{State::On}else{State::WindowsUnknown};assert_eq!(p.set(&mut b,true).unwrap(),expected);assert_eq!(p.status(&mut b).unwrap(),expected);
  b.gate=Gate::Disabled;assert_eq!(p.status(&mut b).unwrap(),State::Disabled);p.set(&mut b,false).unwrap();assert!(b.values.is_empty());
 }
 let p=plan(Toggle::Startup);let mut b=Fixture{gate:Gate::Disabled,..Default::default()};assert!(p.set(&mut b,true).is_err());assert_eq!(b.writes,0);
}
#[test] fn old_run_path_or_unowned_same_command_is_not_replaced(){
 let p=plan(Toggle::Startup);
 for old in [Raw::sz(r"C:\old\FilesMate.exe"),p.entries[0].value.clone()]{let mut b=Fixture::default();b.values.insert((RUN.into(),"FilesMate".into()),old);let before=b.values.clone();assert_eq!(p.status(&mut b).unwrap(),State::Conflict);assert!(p.set(&mut b,true).is_err());assert!(p.set(&mut b,false).is_err());assert_eq!(b.values,before);}
}
#[test] fn failure_during_compensation_retains_journal_primary_and_recovery_error(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture{fail:Some((3,true)),fail_restore:true,..Default::default()};
 let e=p.set(&mut b,true).unwrap_err();assert!(e.contains("primary after write")&&e.contains("recovery denied"));assert!(b.read(JOURNAL,p.journal_name()).unwrap().is_some());
 b.fail=None;b.fail_restore=false;p.set(&mut b,false).unwrap();assert!(b.values.is_empty());
}
#[test] fn journal_codec_refuses_truncation_wrong_type_and_trailing_bytes_before_writes(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();p.set(&mut b,true).unwrap();let good=b.read(JOURNAL,p.journal_name()).unwrap().unwrap();
 let mut variants=vec![Raw{kind:1,bytes:good.bytes.clone()}];
 for length in [0,1,8,good.bytes.len()-1]{variants.push(Raw{kind:3,bytes:good.bytes[..length].to_vec()});}
 let mut trailing=good.clone();trailing.bytes.push(1);variants.push(trailing);
 for bad in variants{b.values.insert((JOURNAL.into(),p.journal_name().into()),bad);let before=b.values.clone();let writes=b.writes;assert!(p.set(&mut b,false).is_err());assert_eq!(b.writes,writes);assert_eq!(b.values,before);}
}
#[test] fn unknown_merged_verb_contract_cannot_be_reported_as_enabled(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();
 b.values.insert((format!("{DIRECTORY}\\{DEFAULT_VERB}\\command"),"DelegateExecute".into()),Raw::sz("foreign handler"));let before=b.values.clone();
 assert!(p.set(&mut b,true).is_err(),"unknown handler was silently retained behind claimed enabled default");assert_eq!(b.values,before);
}
#[test] fn repeated_requested_state_is_idempotent(){
 let p=plan(Toggle::DefaultFolders);let mut b=Fixture::default();p.set(&mut b,false).unwrap();assert_eq!(b.writes,0);p.set(&mut b,true).unwrap();let n=b.writes;p.set(&mut b,true).unwrap();assert_eq!(b.writes,n);p.set(&mut b,false).unwrap();let n=b.writes;p.set(&mut b,false).unwrap();assert_eq!(b.writes,n);
}

#[test]
fn upgrade_existing_default_also_handles_explicit_open_and_restores_old_handler() {
 let p=plan(Toggle::DefaultFolders);
 let mut old=p.clone();
 assert_eq!(old.entries.pop().unwrap().key,DIRECTORY_EXPLORE_COMMAND);
 assert_eq!(old.entries.pop().unwrap().key,DIRECTORY_OPEN_COMMAND);
 let mut b=Fixture::default();
 b.values.insert((DIRECTORY_OPEN_COMMAND.into(),String::new()),Raw::sz("old-manager.exe \"%1\""));
 let initial=b.values.clone();
 old.set(&mut b,true).unwrap();

 assert!(p.upgrade_default_folders(&mut b).unwrap());
 assert_eq!(p.status(&mut b).unwrap(),State::On);
 let selected_verb=format!(r"{DIRECTORY}\{DEFAULT_VERB}\command");
 assert_eq!(b.read(DIRECTORY_OPEN_COMMAND,"").unwrap(),b.read(&selected_verb,"").unwrap());
 assert!(!p.upgrade_default_folders(&mut b).unwrap());
 p.restore_owned_folders(&mut b).unwrap();
 assert_eq!(b.values,initial);
}

#[test]
fn failed_legacy_upgrade_preserves_before_image_and_can_retry() {
 let p=plan(Toggle::DefaultFolders);
 let mut old=p.clone();old.entries.truncate(8);
 let mut b=Fixture::default();
 old.set(&mut b,true).unwrap();
 let legacy=b.values.clone();
 b.fail=Some((b.writes+2,false));
 assert!(p.upgrade_default_folders(&mut b).is_err());
 assert_eq!(b.values,legacy);
 b.fail=None;
 assert!(p.upgrade_default_folders(&mut b).unwrap());
 p.restore_owned_folders(&mut b).unwrap();
 assert!(b.values.is_empty());
}

#[test]
fn other_installation_uninstall_keeps_the_active_default() {
 let p=plan(Toggle::DefaultFolders);
 let mut b=Fixture::default();p.set(&mut b,true).unwrap();
 let current=b.values.clone();
 let other=Plan::new(r"C:\Other\FilesMate.exe",Toggle::DefaultFolders).unwrap();
 other.restore_owned_folders(&mut b).unwrap();
 assert_eq!(b.values,current);
}

#[test]
fn unowned_conflict_does_not_offer_an_impossible_restore() {
    use crate::system_integration::toggle_controls::Controls;
    for kind in [Toggle::Startup, Toggle::DefaultFolders, Toggle::RecycleBin] {
        let plan = plan(kind);
        let mut b = Fixture::default();
        let entry = &plan.entries[0];
        b.values.insert((entry.key.clone(),entry.name.clone()), Raw::sz("another installation"));
        let state = plan.control_status(&mut b);
        assert_eq!(state, Ok(State::Unowned));
        let mut controls = Controls::default();
        controls.finish(state.clone(), state.clone(), None);
        controls.recycle = Some(state);
        assert_eq!(controls.request(kind), None);
        assert!(!controls.busy);
        assert_eq!(b.writes, 0);
    }
}

#[test]
fn only_owned_conflicts_offer_restore_and_only_registered_defaults_are_checked() {
    use crate::system_integration::toggle_controls::{Controls, presentation};
    let mut b = Fixture::default();
    let kind = Toggle::DefaultFolders;
    let p = plan(kind);
    p.set(&mut b,true).unwrap();
    b.values.insert((FOLDER.into(),String::new()),Raw::sz("external"));
    let state = p.control_status(&mut b);
    assert_eq!(state,Ok(State::Conflict));
    let mut c = Controls::default();
    c.finish(Ok(State::Off),state,None);
    assert_eq!(c.request(kind),Some(false));
    for (value,checked) in [(State::Off,false),(State::DefaultOnly,true),(State::Unowned,false)] {
        c.finish(Ok(State::Off),Ok(value),None);
        assert_eq!(presentation(kind,c.state(kind),false,|s|s).checked,checked);
    }
}

#[test]
fn leftover_handler_uses_a_separate_reversible_verb_without_claiming_it() {
    let p = plan(Toggle::DefaultFolders);
    let mut b = Fixture::default();
    for e in &p.entries {
        b.values.insert((e.key.clone(), e.name.clone()), e.value.clone());
    }
    b.values.insert((p.entries[2].key.clone(), "DelegateExecute".into()), Raw::sz("other"));
    let original = b.values.clone();
    let choice = p.clone().resolve_folder(&mut b).unwrap();
    assert_eq!(choice.verb, SECONDARY_VERB);
    assert_eq!(choice.control_status(&mut b), Ok(State::Off));
    assert_eq!(choice.set(&mut b, true), Ok(State::DefaultOnly));
    assert_eq!(b.read(DIRECTORY, "").unwrap(), Some(Raw::sz(SECONDARY_VERB)));
    assert_eq!(b.read(DIRECTORY_OPEN_COMMAND, "").unwrap(), Some(p.entries[8].value.clone()));
    let reopened = p.clone().resolve_folder(&mut b).unwrap();
    assert_eq!(reopened.status(&mut b), Ok(State::DefaultOnly));
    assert!(!reopened.upgrade_default_folders(&mut b).unwrap());
    reopened.restore_owned_folders(&mut b).unwrap();
    assert_eq!(b.values, original);
    b.values.insert((choice.entries[0].key.clone(),"FilesMate.Owner".into()),Raw::sz("unknown"));
    let both = b.values.clone();
    let blocked = p.resolve_folder(&mut b).unwrap();
    assert_eq!(blocked.control_status(&mut b),Ok(State::Unowned));
    assert!(blocked.set(&mut b,true).is_err());
    assert_eq!(b.values,both);
}

#[test]
fn a_removed_install_can_be_relinked_only_on_explicit_request_with_intact_receipt() {
    use crate::system_integration::toggle_controls::Controls;
    let p = plan(Toggle::DefaultFolders);
    let mut b = Fixture::default();
    b.values.insert((DIRECTORY.into(),"".into()), Raw::sz("existing"));
    let initial = b.values.clone();
    p.set(&mut b,true).unwrap();
    let old = b.values.clone();
    let new = Plan::new(r"C:\New\FilesMate.exe",Toggle::DefaultFolders).unwrap();
    assert!(new.control_status(&mut b).is_err());
    b.missing_portable=Some(p.owner.clone().into());
    assert_eq!(new.control_status(&mut b),Ok(State::MovedInstalled));
    assert!(!new.upgrade_default_folders(&mut b).unwrap());
    new.restore_owned_folders(&mut b).unwrap();
    assert_eq!(b.values,old);
    let mut c=Controls::default();
    c.finish(Ok(State::Off),new.control_status(&mut b),None);
    assert_eq!(c.request(Toggle::DefaultFolders),Some(true));
    b.values.insert((FOLDER.into(),"".into()),Raw::sz("modified"));
    let changed=b.values.clone();
    assert!(new.set(&mut b,true).is_err());
    assert_eq!(b.values,changed);
    b.values=old;
    assert_eq!(new.set(&mut b,true),Ok(State::On));
    assert_eq!(b.read(DIRECTORY_OPEN_COMMAND,"").unwrap(),Some(new.entries[8].value.clone()));
    new.restore_owned_folders(&mut b).unwrap();
    assert_eq!(b.values,initial);
}

#[test]
fn upgrade_444_adds_only_the_free_explore_command_and_undoes_it() {
    let p=plan(Toggle::DefaultFolders);
    let mut old=p.clone();
    old.entries.truncate(9);
    for n in [8,9] {
        let mut previous=old.clone();
        previous.entries.truncate(n);
        let mut b=Fixture::default();
        let initial=b.values.clone();
        previous.set(&mut b,true).unwrap();
        assert!(p.upgrade_default_folders(&mut b).unwrap());
        assert_eq!(b.read(DIRECTORY_EXPLORE_COMMAND,"").unwrap(),Some(p.entries[8].value.clone()));
        assert!(!p.upgrade_default_folders(&mut b).unwrap());
        p.set(&mut b,false).unwrap();
        assert_eq!(b.values,initial);
    }
}

#[test]
fn explore_upgrade_preserves_foreign_commands_and_never_takes_the_virtual_class() {
    let p=plan(Toggle::DefaultFolders);
    let mut old=p.clone();
    old.entries.truncate(9);
    for name in ["","DelegateExecute","DropTarget"] {
        let mut b=Fixture::default();
        b.values.insert((DIRECTORY_EXPLORE_COMMAND.into(),name.into()),Raw::sz("foreign"));
        b.values.insert((format!(r"{FOLDER}\explore\command"),"DelegateExecute".into()),Raw::sz("native"));
        let initial=b.values.clone();
        old.set(&mut b,true).unwrap();
        let written=b.values.clone();
        assert!(!p.upgrade_default_folders(&mut b).unwrap());
        assert_eq!(b.values,written);
        assert_eq!(p.status(&mut b),Ok(State::On));
        p.set(&mut b,false).unwrap();
        assert_eq!(b.values,initial);
        p.set(&mut b,true).unwrap();
        p.set(&mut b,false).unwrap();
        assert_eq!(b.values,initial);
    }
}

#[test]
fn explore_upgrade_failure_preserves_the_entire_prior_receipt() {
    let p=plan(Toggle::DefaultFolders);
    for n in [8,9] {
        let mut old=p.clone();
        old.entries.truncate(n);
        for after in [false,true] {
            for step in 1..=1+p.entries.len()-n {
                let mut b=Fixture::default();
                old.set(&mut b,true).unwrap();
                let saved=b.values.clone();
                b.fail=Some((b.writes+step,after));
                assert!(p.upgrade_default_folders(&mut b).is_err());
                assert_eq!(b.values,saved);
                b.fail=None;
                assert!(p.upgrade_default_folders(&mut b).unwrap());
                p.set(&mut b,false).unwrap();
                assert!(b.values.is_empty());
            }
        }
    }
}

#[test]
fn explore_changed_after_enable_is_preserved_and_undo_remains_available() {
    let p=plan(Toggle::DefaultFolders);
    let mut b=Fixture::default();
    p.set(&mut b,true).unwrap();
    let replacement=Raw::sz("external");
    b.values.insert((DIRECTORY_EXPLORE_COMMAND.into(),String::new()),replacement.clone());
    assert_eq!(p.status(&mut b),Ok(State::Conflict));
    assert!(p.set(&mut b,false).is_err());
    assert_eq!(b.read(DIRECTORY_EXPLORE_COMMAND,"").unwrap(),Some(replacement));
    assert!(b.read(JOURNAL,"DefaultFolders").unwrap().is_some());
    b.values.remove(&(DIRECTORY_EXPLORE_COMMAND.into(),String::new()));
    assert_eq!(p.set(&mut b,false),Ok(State::Off));
    assert!(b.values.is_empty());
}
