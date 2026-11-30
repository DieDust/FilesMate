use super::*;
fn entry(path:&str,id:u64)->Entry {
    Entry {file:fm_contracts::LocatedFile {id:FileId {volume:1,object:id},path:path.into()},
        name:path.rsplit(['\\','/']).next().unwrap().into(),is_dir:false,is_link:false,size:1,
        modified_ms:1,details:Default::default()}
}
fn candidate(path:&str,id:u64)->Candidate {
    Candidate {entry:entry(path,id),source:Source::UserPrograms,
        launch:Some(LaunchIdentity {merge_policy:MergePolicy::Verified,target:FileId {volume:1,object:90},target_path:r"C:\Apps\QQ.exe".into(),
            arguments:String::new(),working_directory:WorkingDirectory::Inherited,show_command:1,hotkey:0}),aliases:vec![],hidden_parent:false}
}
#[test]
fn launch_key_preserves_arguments_working_directory_and_launch_flags() {
    let base=candidate(r"C:\Programs\QQ.lnk",1);
    let key=base.launch_key().unwrap();
    let mut changed=base.clone();changed.launch.as_mut().unwrap().arguments="--profile personal".into();
    assert_ne!(key,changed.launch_key().unwrap());
    let personal=changed.launch_key().unwrap();
    changed.launch.as_mut().unwrap().arguments="--profile Personal".into();
    assert_ne!(personal,changed.launch_key().unwrap());
    let mut changed=base.clone();changed.launch.as_mut().unwrap().working_directory=WorkingDirectory::Verified {id:FileId {volume:1,object:99},path:r"C:\Workspace".into()};
    assert_ne!(key,changed.launch_key().unwrap());
    let mut changed=base.clone();changed.launch.as_mut().unwrap().show_command=3;
    assert_ne!(key,changed.launch_key().unwrap());
}
#[test]
fn source_preference_never_places_a_raw_exe_ahead_of_a_user_shortcut() {
    let shortcut=candidate(r"C:\Desktop\QQ.lnk",1);
    let mut executable=candidate(r"C:\Apps\QQ.exe",2);executable.source=Source::UserAppPaths;
    assert!(shortcut.preference()<executable.preference());
    assert!(!Source::Indexed.registered());assert!(Source::UserPrograms.registered());
    let mut alternate=shortcut.clone();alternate.launch.as_mut().unwrap().target_path=r"C:\Alias\QQ.exe".into();
    assert_ne!(alternate.launch_key().unwrap(),shortcut.launch_key().unwrap());
}
#[test]
fn equivalent_launches_share_key_but_opaque_shortcuts_never_do() {
    let a=candidate(r"C:\UserPrograms\QQ.lnk",1);
    let mut b=candidate(r"C:\CommonPrograms\QQ.lnk",2);
    assert_eq!(a.launch_key().unwrap(),b.launch_key().unwrap());
    b.launch=None;assert_eq!(b.launch_key().unwrap(),None);
    assert!(Source::UserPrograms.priority()<Source::MachineAppPaths.priority());
}
struct Fake;
impl Provider for Fake {
    fn children(&self,_:&std::path::Path,_:usize,_:&Cancel)->Result<Vec<Node>,String> {
        Ok(vec![Node {path:"programs/QQ.lnk".into(),directory:false,reparse:false},
            Node {path:"programs/readme.txt".into(),directory:false,reparse:false}])
    }
    fn candidate(&self,path:&std::path::Path,source:Source,_:&str,_:&Cancel)->Result<Candidate,String> {
        let mut c=candidate(&path.to_string_lossy(),1);c.source=source;Ok(c)
    }
}
#[test]
fn fake_directory_collects_programs_without_native_discovery() {
    let plan=Plan {directories:vec![("programs".into(),Source::UserPrograms)],..Default::default()};
    let report=collect(plan,&Fake,&Cancel::default());
    assert!(!report.incomplete);assert_eq!(report.entries.len(),1);assert_eq!(report.entries[0].entry.name,"QQ.lnk");
}
#[test]
fn cancelled_discovery_does_not_visit_fixture() {
    let cancel=Cancel::default();cancel.cancel();
    let plan=Plan {directories:vec![("programs".into(),Source::UserPrograms)],..Default::default()};
    let report=collect(plan,&Fake,&cancel);assert!(report.incomplete);assert!(report.entries.is_empty());
}
#[test]
fn registered_source_wins_over_an_indexed_copy_of_the_same_path() {
    let path:PathBuf="programs/QQ.lnk".into();
    let plan=Plan {direct:vec![(path.clone(),Source::Indexed,String::new()),(path,Source::UserAppPaths,String::new())],..Default::default()};
    let report=collect(plan,&Fake,&Cancel::default());
    assert_eq!(report.entries.len(),1);assert_eq!(report.entries[0].source,Source::UserAppPaths);
    assert!(report.entries[0].source.registered());
}
#[test]
fn ordinary_verbatim_drive_spelling_is_equivalent_but_special_names_are_not() {
    let base=candidate(r"C:\Programs\QQ.lnk",1);
    let mut wide=base.clone();wide.launch.as_mut().unwrap().target_path=r"\\?\C:\Apps\QQ.exe".into();
    assert_eq!(base.launch_key().unwrap(),wide.launch_key().unwrap());
    wide.launch.as_mut().unwrap().target_path=r"\\?\C:\Apps\QQ.exe.".into();
    assert_ne!(base.launch_key().unwrap(),wide.launch_key().unwrap());
    assert_eq!(drive_spelling(std::path::Path::new(r"\\?\C:\Apps\CON.exe")),PathBuf::from(r"\\?\C:\Apps\CON.exe"));
}
struct LaunchReadFixture { launch:Option<LaunchIdentity>, issue:Option<String> }
impl Provider for LaunchReadFixture {
    fn children(&self,_:&std::path::Path,_:usize,_:&Cancel)->Result<Vec<Node>,String> {
        panic!("launch-read fixtures use direct entries only")
    }
    fn candidate(&self,path:&std::path::Path,source:Source,alias:&str,_:&Cancel)->Result<Candidate,String> {
        let mut candidate=candidate(&path.to_string_lossy(),1);
        candidate.source=source;candidate.launch=self.launch.clone();candidate.aliases=vec![alias.into()];
        Ok(candidate)
    }
    fn candidate_with_issue(&self,path:&std::path::Path,source:Source,alias:&str,cancel:&Cancel)->Result<(Candidate,Option<String>),String> {
        self.candidate(path,source,alias,cancel).map(|candidate|(candidate,self.issue.clone()))
    }
}
fn launch_read_plan(count:usize)->Plan {
    Plan {direct:(0..count).map(|index|(format!("private-programs/QQ-{index}.lnk").into(),Source::CommonPrograms,"registered alias".into())).collect(),..Default::default()}
}
#[test]
fn successful_launch_metadata_survives_collection_without_an_issue() {
    let launch=candidate("QQ.lnk",1).launch.unwrap();
    let provider=LaunchReadFixture {launch:Some(launch.clone()),issue:None};
    let report=collect(launch_read_plan(1),&provider,&Cancel::default());
    assert!(!report.incomplete);assert!(report.issues.is_empty());assert_eq!(report.entries.len(),1);
    assert_eq!(report.entries[0].launch,Some(launch));
    assert_eq!(report.entries[0].source,Source::CommonPrograms);
    assert_eq!(report.entries[0].aliases,vec!["registered alias"]);
}
#[test]
fn unsupported_launch_metadata_keeps_an_opaque_entry_without_an_issue() {
    let provider=LaunchReadFixture {launch:None,issue:None};
    let report=collect(launch_read_plan(1),&provider,&Cancel::default());
    assert!(!report.incomplete);assert!(report.issues.is_empty());assert_eq!(report.entries.len(),1);
    assert_eq!(report.entries[0].launch_key().unwrap(),None);
}
#[test]
fn failed_launch_metadata_keeps_the_entry_and_reports_the_underlying_error() {
    let error="IShellLinkW::GetPath failed (HRESULT 0x80004005): fixture failure";
    let provider=LaunchReadFixture {launch:None,issue:Some(error.into())};
    let report=collect(launch_read_plan(1),&provider,&Cancel::default());
    assert!(report.incomplete);assert_eq!(report.entries.len(),1);assert_eq!(report.issues.len(),1);
    assert_eq!(report.entries[0].launch_key().unwrap(),None);
    assert_eq!(report.entries[0].source,Source::CommonPrograms);
    assert_eq!(report.entries[0].aliases,vec!["registered alias"]);
    assert!(report.issues[0].contains("QQ-0.lnk"));assert!(report.issues[0].contains(error));
    assert!(!report.issues[0].contains("private-programs"));
}
#[test]
fn launch_diagnostics_share_the_report_budget_and_bound_utf8_text() {
    let error=format!("IPersistStream::Load failed (HRESULT 0x80004005): {}","\u{754c}".repeat(2000));
    let provider=LaunchReadFixture {launch:None,issue:Some(error)};
    let mut plan=launch_read_plan(20);
    for (index,(path,_,_)) in plan.direct.iter_mut().enumerate() {
        *path=format!("private-programs/{}-{index}.lnk","\u{6e2c}\u{8a66}\u{1f600}".repeat(60)).into();
    }
    plan.issues.push("Existing discovery issue".into());
    let report=collect(plan,&provider,&Cancel::default());
    assert!(report.incomplete);assert_eq!(report.entries.len(),20);assert_eq!(report.issues.len(),16);
    assert_eq!(report.issues[0],"Existing discovery issue");
    for issue in &report.issues[1..] {
        assert!(issue.len()<=MAX_LAUNCH_ISSUE_BYTES);assert!(issue.ends_with("..."));
        assert!(issue.contains("IPersistStream::Load failed (HRESULT 0x80004005)"));
        assert!(!issue.contains("private-programs"));assert!(!issue.contains('\u{fffd}'));
    }
}
#[test]
fn entry_only_metadata_never_produces_a_merge_key_and_still_counts_toward_budget() {
    let mut launch=candidate("one.lnk",1).launch.unwrap();launch.merge_policy=MergePolicy::EntryOnly;
    let mut first=candidate("one.lnk",1);first.launch=Some(launch.clone());
    let mut second=first.clone();second.entry=entry("two.lnk",2);
    assert_eq!(first.launch_key().unwrap(),None);assert_eq!(second.launch_key().unwrap(),None);
    launch.arguments="a".repeat(256*1024);
    let provider=LaunchReadFixture {launch:Some(launch),issue:None};
    let report=collect_until(launch_read_plan(40),&provider,&Cancel::default(),Instant::now()+Duration::from_secs(10));
    assert!(report.incomplete);assert!(report.entries.len()<40);
    assert_eq!(report.issues,vec!["Program entry byte budget exceeded"]);
}
