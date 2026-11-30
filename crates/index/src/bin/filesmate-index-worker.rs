#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    if let Err(e) = fm_index::ipc::worker() {
        eprintln!("index IPC stopped: {e}");
        std::process::exit(2)
    }
}
