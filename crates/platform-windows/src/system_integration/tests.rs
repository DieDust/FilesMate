//! Pure transaction tests. All registry calls target this in-memory fixture.
use super::*;
use std::collections::BTreeMap;
#[derive(Default)] struct Fixture {values:BTreeMap<(String,String),String>,writes:usize,fail_at:Option<usize>}
impl Registry for Fixture {
    fn read(&mut self,key:&str,name:&str)->Result<Option<String>,String>{Ok(self.values.get(&(key.into(),name.into())).cloned())}
    fn compare_set(&mut self,key:&str,name:&str,expected:Option<&str>,new:Option<&str>)->Result<(),String>{
        self.writes+=1;if self.fail_at==Some(self.writes){return Err("fixture access denied".into());}
        let slot=(key.into(),name.into());
        if self.values.get(&slot).map(String::as_str)!=expected{return Err("fixture concurrent change".into());}
        if let Some(value)=new{self.values.insert(slot,value.into());}else{self.values.remove(&slot);}Ok(())
    }
}
fn plan(kind:Kind)->Plan {Plan::new(r"C:\Program Files\FilesMate\FilesMate.exe",kind).unwrap()}
#[test] fn commands_quote_executable_and_folder_and_keep_installed_profile(){
    assert_eq!(plan(Kind::Startup).values[0].data,r#""C:\Program Files\FilesMate\FilesMate.exe" --installed"#);
    assert_eq!(plan(Kind::FolderVerb).values.last().unwrap().data,r#""C:\Program Files\FilesMate\FilesMate.exe" --installed --open "%1""#);
    assert!(plan(Kind::Startup).values.iter().all(|v|v.key==RUN_KEY));
    assert!(plan(Kind::FolderVerb).values.iter().all(|v|v.key.starts_with(VERB_KEY)));
}
#[test] fn no_default_or_machine_association_target_is_written(){
    for kind in [Kind::Startup,Kind::FolderVerb]{for v in plan(kind).values{
        assert!(!v.key.contains("UserChoice")&&!v.key.contains("Directory\\shell\\open")&&!v.key.contains("Folder\\shell"));
    }}
}
#[test] fn enable_readback_disable_and_other_values_survive(){
    for kind in [Kind::Startup,Kind::FolderVerb]{let p=plan(kind);let mut r=Fixture::default();
        r.values.insert((RUN_KEY.into(),"Unrelated".into()),"keep".into());
        assert_eq!(p.status(&mut r).unwrap(),Status::Absent);p.apply(&mut r,true).unwrap();assert_eq!(p.status(&mut r).unwrap(),Status::Owned);
        p.apply(&mut r,false).unwrap();assert_eq!(p.status(&mut r).unwrap(),Status::Absent);
        assert_eq!(r.values.len(),1);assert_eq!(r.values.values().next().unwrap(),"keep");
    }
}
#[test] fn foreign_owner_or_command_is_never_overwritten_or_removed(){
    for kind in [Kind::Startup,Kind::FolderVerb]{let p=plan(kind);let mut r=Fixture::default();p.apply(&mut r,true).unwrap();
        let v=p.values.last().unwrap();r.values.insert((v.key.into(),v.name.into()),"other executable".into());let before=r.values.clone();
        assert_eq!(p.status(&mut r).unwrap(),Status::Conflict);assert!(p.apply(&mut r,true).is_err());assert!(p.apply(&mut r,false).is_err());assert_eq!(r.values,before);
    }
}
#[test] fn partial_registration_failure_rolls_back_only_own_values(){let p=plan(Kind::FolderVerb);let mut r=Fixture{fail_at:Some(2),..Default::default()};assert!(p.apply(&mut r,true).is_err());assert!(r.values.is_empty());}
#[test] fn partial_unregistration_failure_restores_owned_snapshot(){let p=plan(Kind::FolderVerb);let mut r=Fixture::default();p.apply(&mut r,true).unwrap();let before=r.values.clone();r.fail_at=Some(r.writes+2);assert!(p.apply(&mut r,false).is_err());assert_eq!(r.values,before);}
#[test] fn quote_nul_relative_and_overlong_startup_commands_are_rejected(){for exe in ["FilesMate.exe","C:\\bad\"name.exe","C:\\bad\0name.exe","C:\\%1\\FilesMate.exe"]{assert!(Plan::new(exe,Kind::Startup).is_err());}assert!(Plan::new(&format!("C:\\{}.exe","x".repeat(280)),Kind::Startup).is_err());}
#[test] fn repeated_enable_and_disable_do_not_rewrite_values(){let p=plan(Kind::Startup);let mut r=Fixture::default();p.apply(&mut r,false).unwrap();assert_eq!(r.writes,0);p.apply(&mut r,true).unwrap();let writes=r.writes;p.apply(&mut r,true).unwrap();assert_eq!(r.writes,writes);p.apply(&mut r,false).unwrap();let writes=r.writes;p.apply(&mut r,false).unwrap();assert_eq!(r.writes,writes);}
#[test] fn moved_installation_cannot_take_over_or_undo_previous_path(){let p=plan(Kind::FolderVerb);let mut r=Fixture::default();p.apply(&mut r,true).unwrap();let old=r.values.clone();let moved=Plan::new(r"C:\Other FilesMate\FilesMate.exe",Kind::FolderVerb).unwrap();assert!(moved.apply(&mut r,true).is_err());assert!(moved.apply(&mut r,false).is_err());assert_eq!(r.values,old);p.apply(&mut r,false).unwrap();}
struct WriteThenFail {inner:Fixture,armed:bool}
impl Registry for WriteThenFail {
    fn read(&mut self,k:&str,n:&str)->Result<Option<String>,String>{self.inner.read(k,n)}
    fn compare_set(&mut self,k:&str,n:&str,e:Option<&str>,v:Option<&str>)->Result<(),String>{self.inner.compare_set(k,n,e,v)?;if self.armed {self.armed=false;Err("write completed then receipt failed".into())}else{Ok(())}}
}
#[test] fn write_before_error_is_compensated_not_leaked(){let p=plan(Kind::FolderVerb);let mut r=WriteThenFail{inner:Fixture::default(),armed:true};assert!(p.apply(&mut r,true).is_err());assert!(r.inner.values.is_empty());}
struct ExternalRace {inner:Fixture}
impl Registry for ExternalRace {
    fn read(&mut self,k:&str,n:&str)->Result<Option<String>,String>{self.inner.read(k,n)}
    fn compare_set(&mut self,k:&str,n:&str,e:Option<&str>,v:Option<&str>)->Result<(),String>{self.inner.compare_set(k,n,e,v)?;self.inner.values.insert((k.into(),n.into()),"external replacement".into());Err("external change during write".into())}
}
#[test] fn failed_recovery_is_visible_and_preserves_external_replacement(){let p=plan(Kind::Startup);let mut r=ExternalRace{inner:Fixture::default()};let error=p.apply(&mut r,true).unwrap_err();assert!(error.contains("恢复未完成"));assert_eq!(r.inner.values.values().next().unwrap(),"external replacement");}

#[test] fn normal_folder_launch_can_undo_but_private_profile_never_registers(){
    let args=|values:&[&str]|values.iter().map(|s|s.to_string()).collect::<Vec<_>>();
    for values in [&[][..],&["--installed"][..],&["--installed","--open",r"C:\Folder with spaces"][..],&["--open",r"C:\Folder"][..]] {assert!(launch_supported(&args(values),false));}
    for values in [&["--portable"][..],&["--settings-dir",r"C:\private"][..],&["--data-dir",r"C:\private"][..],&["--sample-index-roots",r"C:\private"][..],&["--open"][..],&["--open","relative"][..],&["--installed","--installed"][..]] {assert!(!launch_supported(&args(values),false));}
    assert!(!launch_supported(&[],true));
}

#[test]
fn portable_folder_integration_accepts_only_ordinary_portable_launches() {
    let args = |values: &[&str]| values.iter().map(|value| value.to_string()).collect::<Vec<_>>();
    for values in [&[][..], &["--portable"][..], &["--portable", "--open", r"E:\QA folder"][..]] {
        assert_eq!(LaunchMode::folder_launch(&args(values), true), Some(LaunchMode::Portable));
        assert!(!launch_supported(&args(values), true));
    }
    for values in [
        &["--installed"][..],
        &["--portable", "--settings-dir", r"E:\QA"][..],
        &["--portable", "--portable"][..],
        &["--open", "relative"][..],
    ] {
        assert_eq!(LaunchMode::folder_launch(&args(values), true), None);
    }
    assert_eq!(LaunchMode::folder_launch(&args(&["--portable"]), false), None);
}

