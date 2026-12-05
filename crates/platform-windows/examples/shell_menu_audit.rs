//! Builds real COM menus on private fixtures; never shows a popup or invokes a verb.
use fm_platform_windows::{
    locate,
    shell_menu::{self, Event, Mode, Request, Target},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
fn audit(helper: &Path, request: Request) -> Result<serde_json::Value, String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let session = loop {
        match shell_menu::start(helper, request.clone()) {
            Ok(s) => break s,
            Err(e) if e.contains("still active") && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(e),
        }
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut snapshot = None;
    let mut closed = false;
    while Instant::now() < deadline {
        match session.try_event() {
            Ok(Event::Ready(value)) => {
                assert!(session.show(0, 0).is_err());
                assert!(session.authorize_selected(0).is_err());
                snapshot = Some(value);
                session.close();
            }
            Ok(Event::Closed { .. }) => {
                closed = true;
                break;
            }
            Ok(Event::Failed { message, .. }) => return Err(message),
            Ok(other) => return Err(format!("Unexpected audit event: {other:?}")),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(e) => return Err(e.to_string()),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !closed || snapshot.is_none() {
        return Err("Audit did not complete construction and close".into());
    }
    let cleanup = Instant::now() + Duration::from_secs(4);
    while !session.is_stopped() && Instant::now() < cleanup {
        if let Ok(Event::Failed { message, .. }) = session.try_event() {
            return Err(message);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !session.is_stopped() {
        return Err("Owned helper cleanup did not finish".into());
    }
    while let Ok(event) = session.try_event() {
        if let Event::Failed { message, .. } = event {
            return Err(message);
        }
    }
    let snapshot = snapshot.unwrap();
    if snapshot.items.is_empty() {
        return Err("Real COM menu unexpectedly contained no top-level rows".into());
    }
    Ok(
        serde_json::json!({"target":request.target,"selectionCount":request.files.len(),"snapshot":snapshot,
        "popupRejectedInAudit":true,"invokeRejectedInAudit":true,"closed":closed,"ownedHelperStopped":true}),
    )
}
fn main() -> Result<(), String> {
    let helper = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("helper executable required")?,
    );
    let fixture = std::env::temp_dir().join(format!(
        "fm-shell-com-audit-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&fixture).map_err(|e| e.to_string())?;
    let fixture = fixture.canonicalize().map_err(|e| e.to_string())?;
    let first = fixture.join("sample.txt");
    let second = fixture.join("second.txt");
    let directory = fixture.join("folder");
    std::fs::write(&first, b"private COM menu fixture").map_err(|e| e.to_string())?;
    std::fs::write(&second, b"second private fixture").map_err(|e| e.to_string())?;
    std::fs::create_dir(&directory).map_err(|e| e.to_string())?;
    let root = locate(&fixture).map_err(|e| e.to_string())?;
    let cases = [
        (Target::Items, vec![first.clone()]),
        (Target::Items, vec![first.clone(), second.clone()]),
        (Target::Items, vec![directory.clone()]),
        (Target::DirectoryBackground, vec![directory.clone()]),
    ];
    let mut results = Vec::new();
    for (i, (target, paths)) in cases.into_iter().enumerate() {
        let request = Request {
            version: shell_menu::VERSION,
            token: i as u64 + 1,
            parent_pid: std::process::id(),
            owner: 0,
            mode: Mode::Audit,
            target,
            files: paths
                .iter()
                .map(|p| locate(p).map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?,
            roots: vec![root.clone()],
            extended: false,
        };
        results.push(audit(&helper, request)?);
    }
    assert_eq!(std::fs::read(first).unwrap(), b"private COM menu fixture");
    assert_eq!(std::fs::read(second).unwrap(), b"second private fixture");
    let names = std::fs::read_dir(&fixture)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect::<Vec<_>>();
    assert_eq!(names.len(), 3);
    println!("{}",serde_json::to_string_pretty(&serde_json::json!({"fixture":fixture.to_string_lossy(),"cases":results,
        "realCOMConstruction":true,"visibleGuiStarted":false,"nativePopupShown":false,"commandsInvoked":false,
        "sourceContentsAndTopLevelEntriesUnchanged":true,"registryWrittenByHost":false})).unwrap());
    Ok(())
}
