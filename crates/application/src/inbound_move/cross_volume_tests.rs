use super::*;
use std::{fs,path::PathBuf};
#[test]
fn cross_and_mixed_inbound_capture_refused_before_dispatch() {
    let base=PathBuf::from(std::env::var_os("FM_V82_FIXTURE_ROOT").expect("Owned E fixture required"));
    let peer=PathBuf::from(std::env::var_os("FM_V82_PEER_ROOT").expect("Owned D fixture required"));
    for p in [&base,&peer] {let marker:serde_json::Value=serde_json::from_slice(&fs::read(p.join("OWNED-V82-FIXTURE.json")).unwrap()).unwrap();assert_eq!(marker["filesmate_v82_owned_fixture"],true);}
    let name=format!("fm-v82-prior-app-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let a=base.join(&name);let b=peer.join(&name);fs::create_dir(&a).unwrap();fs::create_dir(&b).unwrap();fs::create_dir(a.join("dst")).unwrap();
    fs::write(a.join("same"),b"same").unwrap();fs::write(b.join("cross"),b"cross").unwrap();let target=platform::locate(&a.join("dst")).unwrap();
    let same=platform::locate(&a.join("same")).unwrap();let cross=platform::locate(&b.join("cross")).unwrap();assert_ne!(cross.id.volume,target.id.volume);
    for sources in [vec![cross.clone()],vec![same.clone(),cross.clone()]] {
        assert!(capture(100,CommandOrigin::ExternalDrop,sources,&target).unwrap_err().contains("Cross-volume MOVE disabled"));
        assert_eq!(platform::locate(&same.path).unwrap(),same);assert_eq!(platform::locate(&cross.path).unwrap(),cross);assert_eq!(fs::read_dir(&target.path).unwrap().count(),0);
    }
}
