use super::*;
use std::{fs,path::PathBuf};
#[test]
#[ignore = "Requires two marked NTFS fixture volumes"]
fn cross_and_mixed_inbound_capture_preserves_intent_without_dispatch() {
    let base=PathBuf::from(std::env::var_os("FM_V82_FIXTURE_ROOT").expect("Owned E fixture required"));
    let peer=PathBuf::from(std::env::var_os("FM_V82_PEER_ROOT").expect("Owned D fixture required"));
    for p in [&base,&peer] {let marker:serde_json::Value=serde_json::from_slice(&fs::read(p.join("OWNED-V82-FIXTURE.json")).unwrap()).unwrap();assert_eq!(marker["filesmate_v82_owned_fixture"],true);}
    let name=format!("fm-v82-prior-app-{}",std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let a=base.join(&name);let b=peer.join(&name);fs::create_dir(&a).unwrap();fs::create_dir(&b).unwrap();fs::create_dir(a.join("dst")).unwrap();
    fs::write(a.join("same"),b"same").unwrap();fs::write(b.join("cross"),b"cross").unwrap();let target=platform::locate(&a.join("dst")).unwrap();
    let same=platform::locate(&a.join("same")).unwrap();let cross=platform::locate(&b.join("cross")).unwrap();assert_ne!(cross.id.volume,target.id.volume);
    for sources in [vec![cross.clone()],vec![same.clone(),cross.clone()]] {
        let intent=capture(100,CommandOrigin::ExternalDrop,sources.clone(),&target).unwrap();
        assert_eq!(intent.sources,sources);
        assert_eq!(intent.target,target);
        assert_eq!(intent.kind,OperationKind::Move);
        assert_eq!(platform::locate(&same.path).unwrap(),same);assert_eq!(platform::locate(&cross.path).unwrap(),cross);assert_eq!(fs::read_dir(&target.path).unwrap().count(),0);
    }
}
