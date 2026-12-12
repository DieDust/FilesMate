//! Windows fixtures own both the link and its target, never the user's files.
use super::*;
use std::os::windows::process::CommandExt;

fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "New-Item -ItemType Junction -Path $env:FM_TEST_LINK -Target $env:FM_TEST_TARGET -ErrorAction Stop | Out-Null"])
        .env("FM_TEST_LINK", link)
        .env("FM_TEST_TARGET", target)
        .creation_flags(0x08000000)
        .output().unwrap();
    assert!(made.status.success(), "{made:?}");
    assert!(reparse(&fs::symlink_metadata(link).unwrap()));
}

fn resume(f: &mut Fixture, direct: bool) {
    let journal = f.c().journal_path.clone();
    f.coordinator = None;
    f.coordinator = Some(Coordinator::resume_for_scope(ExecutionScope::UserCaptured, &journal).unwrap());
    f.c().direct_recycle_test_enabled = direct;
}

fn assert_available(f: &mut Fixture) {
    let mut cache = history_availability::ProbeCache::default();
    for _ in 0..10 {
        let (check, _) = cache.check(f.c().history_probe());
        assert!(!check.transactions.is_empty());
        if check.transactions.iter().all(|t| t.state == history_availability::Availability::Available) {
            return;
        }
    }
    panic!("no available history action");
}

#[test]
fn recycle_authorizes_the_selected_link_only() {
    let mut f = Fixture::new();
    let parent = f.root.join("src");
    let target = f.root.join("dst");
    let link = parent.join("link");
    let data = target.join("preserved");
    fs::write(&data, b"preserved").unwrap();
    junction(&link, &target);
    let child = link.join("preserved");
    let through = f.request(FileCommand::Recycle, &[child], &link);
    assert!(authorization::Capture::request(&through).is_err());
    for cmd in [FileCommand::Transfer(OperationKind::Copy), FileCommand::DeletePermanent] {
        assert!(authorization::Capture::request(&f.request(cmd, &[link.clone()], &parent)).is_err());
    }
    // No direct placement available. The link must not be passed to the Shell.
    let req = f.request(FileCommand::Recycle, &[link.clone()], &parent);
    assert!(authorization::Capture::request(&req).is_ok());
    let r = f.run(&req);
    assert!(matches!(&r.items[0].state, ItemState::Failed(s) if s == "recycle link requires same-volume placement"));
    assert!(!r.items[0].source_removed);
    assert_eq!(fs::read(&data).unwrap(), b"preserved");
    fs::remove_dir(link).unwrap();
}

#[test]
fn shell_proof_checks_link_itself_and_stops_at_cycles() {
    let f = Fixture::new();
    let folder = f.root.join("src");
    let link = folder.join("cycle");
    junction(&link, &folder);
    let root = platform::locate(&folder).unwrap();
    let cancel = Cancel::default();
    let reader = tree_manifest::Reader::default();
    let saved = reader.recycle(&root, &cancel, None).unwrap();
    assert!(tree_manifest::summarized(&saved));
    assert!(verify_receipt(&root, &saved, &cancel, None).unwrap());
    assert!(manifest(&root, &cancel).is_err());
    fs::remove_dir(&link).unwrap();
    junction(&link, &f.root.join("dst"));
    assert!(!verify_receipt(&root, &saved, &cancel, None).unwrap());
    fs::remove_dir(link).unwrap();
}

#[test]
#[ignore = "Requires a real current-user NTFS Recycle Bin"]
fn mixed_batch_roundtrip_including_dangling_link() {
    let mut f = Fixture::new();
    f.c().direct_recycle_test_enabled = true;
    let parent = f.root.join("src");
    let outside = f.root.join("dst");
    let link = parent.join("链接");
    let dangling = parent.join("dangling");
    let plain = parent.join("plain.txt");
    let absent = outside.join("absent");
    let data = outside.join("keep.dat");
    fs::write(&plain, b"plain").unwrap();
    fs::write(&data, b"outside").unwrap();
    junction(&link, &outside);
    fs::create_dir(&absent).unwrap();
    junction(&dangling, &absent);
    fs::remove_dir(absent).unwrap();
    let paths = [link.clone(), plain.clone(), dangling.clone()];
    let request = f.request(FileCommand::Recycle, &paths, &parent);
    let originals = request.captured.sources.clone();
    let result = f.run(&request);
    complete(&result);
    assert_eq!(result.items.len(), 3);
    assert!(result.items.iter().all(|item| item.undoable && item.source_removed));
    assert!(paths.iter().all(|p| !path_occupied(p).unwrap()));
    assert_eq!(fs::read(&data).unwrap(), b"outside");
    resume(&mut f, true);
    assert_available(&mut f);
    fs::write(&link, b"occupied").unwrap();
    assert!(!matches!(f.history(FileCommand::Undo).items[0].state, ItemState::Complete));
    assert_eq!(fs::read(&link).unwrap(), b"occupied");
    fs::remove_file(&link).unwrap();
    complete(&f.history(FileCommand::Undo));
    resume(&mut f, true);
    assert_available(&mut f);
    complete(&f.history(FileCommand::Redo));
    complete(&f.history(FileCommand::Undo));
    for source in originals { platform::verify(&source).unwrap(); }
    assert_eq!(fs::read(plain).unwrap(), b"plain");
    fs::remove_dir(link).unwrap();
    fs::remove_dir(dangling).unwrap();
    assert_eq!(fs::read(data).unwrap(), b"outside");
}

#[test]
#[ignore = "Requires a real current-user NTFS Recycle Bin"]
fn parent_with_junction_roundtrips_in_both_modes() {
    for direct in [false, true] {
        let mut f = Fixture::new();
        f.c().direct_recycle_test_enabled = direct;
        let parent = f.root.join("src");
        let folder = parent.join("container");
        fs::create_dir(&folder).unwrap();
        let outside = f.root.join("dst");
        let link = folder.join("junction");
        let data = outside.join("untouched.dat");
        fs::write(&data, b"untouched").unwrap();
        fs::write(folder.join("test.txt"), b"in tree").unwrap();
        junction(&link, &outside);
        let id = platform::locate(&link).unwrap();
        let request = f.request(FileCommand::Recycle, &[folder.clone()], &parent);
        complete(&f.run(&request));
        assert_eq!(matches!(f.c().undo.last().unwrap().inverse[0], Inverse::RestoreDirect {..}), direct);
        assert_eq!(fs::read(&data).unwrap(), b"untouched");
        assert!(!path_occupied(&folder).unwrap());
        resume(&mut f, direct);
        assert_available(&mut f);
        complete(&f.history(FileCommand::Undo));
        complete(&f.history(FileCommand::Redo));
        complete(&f.history(FileCommand::Undo));
        platform::verify(&id).unwrap();
        fs::remove_dir(link).unwrap();
        assert_eq!(fs::read(&data).unwrap(), b"untouched");
        assert_eq!(fs::read(folder.join("test.txt")).unwrap(), b"in tree");
    }
}
