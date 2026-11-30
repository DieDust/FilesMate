use super::*;
use std::time::{Duration,Instant};

struct Fixture(platform::Inputs);
impl Backend for Fixture {
    fn scan(&self,cancel:&Cancel)->(platform::Snapshot,Vec<String>){(platform::scan(&self.0,cancel),Vec::new())}
    fn verify(&self,root:&platform::Root,_:&Cancel)->Result<LocatedFile,String>{platform::verify_root(root)}
}
fn catalog(inputs:platform::Inputs)->Catalog {
    Catalog::with_backend(Arc::new(Fixture(inputs)),Arc::new(Gate{active:AtomicUsize::new(0),limit:1}))
}
fn finish(c:&mut Catalog,owner:Option<Owner>)->Delivery {
    let until=Instant::now()+Duration::from_secs(8);
    loop {let d=c.poll(owner);if !c.busy(){return d;}assert!(Instant::now()<until);thread::sleep(Duration::from_millis(2));}
}
fn fixture()->PathBuf {
    let root=std::env::temp_dir().canonicalize().unwrap().join(format!("fm-cloud-custom-{}-{}",std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();root
}
#[test]
fn custom_selection_checks_existing_directory_type_and_deduplicates_auto_and_saved_roots() {
    let base=fixture();let sync=base.join("sync");std::fs::create_dir(&sync).unwrap();
    let file=base.join("file.txt");std::fs::write(&file,b"preserved").unwrap();
    let mut c=catalog(platform::Inputs::default());
    for path in [base.join("missing"),file.clone(),PathBuf::from("relative"),PathBuf::from(r"\\server\share")] {
        c.inspect(path);let d=finish(&mut c,None);assert!(d.error.is_some());assert!(d.inspected.is_none());
    }
    c.inspect(sync.clone());let captured=finish(&mut c,None).inspected.unwrap();
    let folder=CloudFolder{id:1,label:"sync".into(),directory:captured.clone()};
    c.configure(vec![folder.clone()]);finish(&mut c,None);
    c.inspect(sync.clone());assert!(finish(&mut c,None).error.is_some());
    assert_eq!(c.published.custom.len(),1);
    let mut auto=catalog(platform::Inputs{one_drive:Some(sync.clone()),..Default::default()});
    auto.refresh();finish(&mut auto,None);auto.inspect(sync);assert!(finish(&mut auto,None).error.is_some());
    auto.configure(vec![folder]);finish(&mut auto,None);
    assert!(auto.published.roots.is_empty());assert_eq!(auto.published.custom.len(),1);
    assert_eq!(std::fs::read(file).unwrap(),b"preserved");
    // Fixture files intentionally retained for the local evidence audit.
}
#[test]
fn custom_refresh_retains_unavailable_reference_and_refuses_replacement_then_removal_preserves_files() {
    let base=fixture();let sync=base.join("sync");let moved=base.join("original");
    std::fs::create_dir(&sync).unwrap();std::fs::write(sync.join("retained.txt"),b"original").unwrap();
    let captured=platform::capture_local_directory(&sync).unwrap();
    let folder=CloudFolder{id:1,label:"sync".into(),directory:captured.clone()};
    let mut c=catalog(platform::Inputs{one_drive:Some(sync.clone()),..Default::default()});
    c.configure(vec![folder.clone()]);finish(&mut c,None);
    let owner=Owner{panel:1,session:2,directory_generation:3};let revision=c.published.revision;
    c.open_custom(1,revision,owner).unwrap();assert_eq!(finish(&mut c,Some(owner)).navigation,Some((owner,captured.clone())));
    std::fs::rename(&sync,&moved).unwrap();std::fs::create_dir(&sync).unwrap();
    c.open_custom(1,revision,owner).unwrap();let d=finish(&mut c,Some(owner));assert!(d.navigation.is_none());assert!(d.error.is_some());
    c.refresh();finish(&mut c,None);assert_eq!(c.published.custom[0].folder,folder);
    assert!(c.published.custom[0].unavailable.is_some());assert!(c.published.roots.is_empty());
    assert!(c.open_custom(1,c.published.revision,owner).is_err());
    // Restore the original private fixture and verify recovery uses the retained identity.
    std::fs::rename(&sync,base.join("replacement")).unwrap();std::fs::rename(&moved,&sync).unwrap();
    c.refresh();finish(&mut c,None);assert!(c.published.custom[0].unavailable.is_none());
    c.configure(Vec::new());finish(&mut c,None);assert!(c.published.custom.is_empty());
    assert_eq!(std::fs::read(sync.join("retained.txt")).unwrap(),b"original");
}
#[test]
fn custom_navigation_rejects_stale_revision_owner_and_removed_reference() {
    let base=fixture();let file=platform::capture_local_directory(&base).unwrap();
    let mut c=catalog(platform::Inputs::default());
    c.configure(vec![CloudFolder{id:1,label:"sync".into(),directory:file}]);finish(&mut c,None);
    let owner=Owner{panel:1,session:1,directory_generation:1};let revision=c.published.revision;
    assert!(c.open_custom(1,revision+1,owner).is_err());
    c.open_custom(1,revision,owner).unwrap();let d=finish(&mut c,Some(Owner{session:2,..owner}));assert!(d.navigation.is_none());
    c.configure(Vec::new());assert!(c.open_custom(1,revision,owner).is_err());finish(&mut c,None);
    c.inspect(base);c.cancel();assert!(finish(&mut c,None).inspected.is_none());
}
