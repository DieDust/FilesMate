use super::*;

#[test]
fn only_direct_children_in_order_and_no_partial_overflow() {
    let dir = Path::new(r"C:\下载");
    let picks = Picks::new(dir);
    let file = dir.join("ChatGPT Installer (1).exe");
    for item in [
        dir.to_owned(),
        dir.join(r"a\b"),
        dir.join(r"..\other"),
        PathBuf::from(r"C:\other\x"),
        file.clone(),
        file.clone(),
        dir.join("文件.zip"),
    ] {
        picks.add(item);
    }
    assert_eq!(picks.take(), [file, dir.join("文件.zip")]);
    for i in 0..=MAX_ITEMS {
        picks.add(dir.join(i.to_string()));
    }
    assert!(picks.take().is_empty());
}

use windows::Win32::UI::{
    Shell::{ILFindLastID, SHOpenFolderAndSelectItems, SWFO_NEEDDISPATCH},
    WindowsAndMessaging::GetWindowThreadProcessId,
};

#[test]
fn replacing_listener_signals_its_own_wait_only() {
    use windows::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject};
    let first = Arc::new(stop_event().unwrap());
    let second = Arc::new(stop_event().unwrap());
    let old = Listener(first.clone());
    let active = Listener(second.clone());
    drop(old);
    unsafe {
        assert_eq!(
            WaitForSingleObject(HANDLE(first.as_raw_handle()), 0),
            WAIT_OBJECT_0
        );
        assert_eq!(
            WaitForSingleObject(HANDLE(second.as_raw_handle()), 0),
            WAIT_TIMEOUT
        );
    }
    drop(active);
}

// Do not open Explorer or touch the user's default associations. Only ever
// issue the actual Shell call after finding our own window on a test folder.
fn send(dir: &Path, names: &[String], owner: u32, full: bool) {
    let _apartment = Apartment::init().unwrap();
    let shell: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.unwrap();
    let root = Pidl::parse(dir, true).unwrap();
    let loc = root.location().unwrap();
    let until = Instant::now() + Duration::from_secs(7);
    let _view = loop {
        let mut hwnd = 0;
        let mut pid = 0;
        if let Ok(view) = unsafe {
            shell.FindWindowSW(
                &loc,
                &VARIANT::default(),
                SWC_BROWSER,
                &mut hwnd,
                SWFO_NEEDDISPATCH,
            )
        } {
            unsafe {
                GetWindowThreadProcessId(HWND(hwnd as isize as _), Some(&mut pid));
            }
            if pid == owner {
                break view;
            }
        }
        assert!(
            Instant::now() < until,
            "no matching test view, owner {owner}, found {pid}"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    let items: Vec<_> = names
        .iter()
        .map(|name| {
            let path = dir.join(name);
            assert!(path.parent() == Some(dir) && path.exists());
            Pidl::parse(&path, true).unwrap()
        })
        .collect();
    assert!(!items.is_empty());
    let children: Vec<*const ITEMIDLIST> = items
        .iter()
        .map(|item| unsafe { ILFindLastID(item.0).cast_const() })
        .collect();
    unsafe {
        if full {
            assert_eq!(items.len(), 1);
            SHOpenFolderAndSelectItems(items[0].0, None, 0).unwrap();
        } else {
            SHOpenFolderAndSelectItems(root.0, Some(&children), 0).unwrap();
        }
    }
}

#[test]
#[ignore = "requires an interactive Windows shell and an isolated FilesMate fixture"]
fn deliver_to_running_filesmate() {
    let path = PathBuf::from(std::env::var_os("FM_REVEAL_QA_ROOT").unwrap());
    let owner = std::env::var("FM_REVEAL_PID")
        .unwrap()
        .parse::<u32>()
        .unwrap();
    let files = std::env::var("FM_REVEAL_NAMES").unwrap();
    assert!(path.is_absolute() && owner != 0);
    let names: Vec<_> = files.split('|').map(String::from).collect();
    send(
        &path,
        &names,
        owner,
        std::env::var_os("FM_REVEAL_FULL").is_some(),
    );
}

#[test]
#[ignore = "requires an interactive Windows shell"]
fn shell_roundtrip() {
    let dir = std::env::temp_dir().join(format!("FilesMate-reveal-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let names = [
        "ChatGPT Installer (1) 测试.exe".to_owned(),
        "Second file.zip".to_owned(),
    ];
    for name in &names {
        std::fs::write(dir.join(name), b"fixture").unwrap();
    }
    let mut actual = Vec::new();
    for full in [false, true] {
        let src = dir.clone();
        let targets = names[..if full { 1 } else { 2 }].to_vec();
        let sender = std::thread::spawn(move || send(&src, &targets, std::process::id(), full));
        // Exercise the real access check and the early-launch buffer. The
        // caller must be able to finish before a UI is ready to consume it.
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let listener = listen(dir.clone(), move |items| tx.send(items).unwrap()).unwrap();
        sender.join().unwrap();
        let result = rx.recv_timeout(LISTEN).expect("no Shell selection");
        drop(listener);
        actual.push(result);
        // A normal folder open must not leave a registered Shell view behind.
        let _apartment = Apartment::init().unwrap();
        let shell: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.unwrap();
        let loc = Pidl::parse(&dir, true).unwrap().location().unwrap();
        assert!(
            unsafe {
                shell.FindWindowSW(
                    &loc,
                    &VARIANT::default(),
                    SWC_BROWSER,
                    &mut 0,
                    SWFO_NEEDDISPATCH,
                )
            }
            .is_err()
        );
    }
    for name in &names {
        std::fs::remove_file(dir.join(name)).unwrap();
    }
    std::fs::remove_dir(&dir).unwrap();
    assert_eq!(actual[0], [dir.join(&names[0]), dir.join(&names[1])]);
    assert_eq!(actual[1], [dir.join(&names[0])]);
}
