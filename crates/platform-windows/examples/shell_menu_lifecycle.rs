//! Exercises only the dedicated local stall fixture, never real Shell handlers.
use fm_platform_windows::{
    locate,
    shell_menu::{self, Event, Mode, Request, Target},
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
fn main() -> Result<(), String> {
    let helper = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("stall fixture executable required")?,
    );
    if !helper
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(
            std::env::temp_dir()
                .canonicalize()
                .map_err(|e| e.to_string())?,
        )
    {
        return Err("Lifecycle probe only accepts a temporary fixture".into());
    }
    let root = std::env::temp_dir().join(format!(
        "fm-shell-lifetime-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    let file = root.join("private.txt");
    std::fs::write(&file, b"private lifecycle fixture").map_err(|e| e.to_string())?;
    let mut cases = Vec::new();
    for (i, timeout) in [false, true].into_iter().enumerate() {
        let request = Request {
            version: shell_menu::VERSION,
            token: i as u64 + 20,
            parent_pid: std::process::id(),
            owner: 0,
            mode: Mode::Audit,
            target: Target::Items,
            files: vec![locate(&file).map_err(|e| e.to_string())?],
            roots: vec![locate(&root).map_err(|e| e.to_string())?],
            extended: timeout,
        };
        let session = shell_menu::start(&helper, request)?;
        let started = Instant::now();
        let mut ready = false;
        let mut closed = false;
        let mut timed_out = false;
        while started.elapsed() < Duration::from_secs(22) {
            while let Ok(event) = session.try_event() {
                match event {
                    Event::Ready(_) => {
                        ready = true;
                        session.close();
                    }
                    Event::Closed { .. } => closed = true,
                    Event::Failed {
                        message,
                        invocation_may_have_started,
                        ..
                    } => {
                        if timeout && message.contains("timed out") && !invocation_may_have_started
                        {
                            timed_out = true;
                        } else {
                            return Err(message);
                        }
                    }
                    other => return Err(format!("Unexpected fixture event: {other:?}")),
                }
            }
            if session.is_stopped() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !session.is_stopped() || (timeout && !timed_out) || (!timeout && (!ready || !closed)) {
            return Err("Lifecycle fixture failed cancellation/timeout cleanup".into());
        }
        cases.push(serde_json::json!({"timeout":timeout,"ready":ready,"closed":closed,"timedOut":timed_out,"ownedHelperStopped":true,"elapsedMs":started.elapsed().as_millis()}));
    }
    assert_eq!(std::fs::read(file).unwrap(), b"private lifecycle fixture");
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"cases":cases,"realCOMUsed":false,"userProcessesTerminated":false})
        )
        .unwrap()
    );
    Ok(())
}
