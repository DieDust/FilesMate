//! Console-subsystem companion for background icons and previews.

#[cfg(windows)]
fn main() {
    if let Some(code) = fm_platform_windows::system_icons::run_helper_if_requested() {
        std::process::exit(code);
    }
    let code = match std::env::args_os().nth(1).as_deref().and_then(|value| value.to_str()) {
        Some("--preview-worker") => fm_preview::decoder::worker(),
        Some("--preview-worker-session") => fm_preview::decoder::worker_session(),
        Some("--media-worker") => fm_preview::media::worker(),
        _ => 64,
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {}
