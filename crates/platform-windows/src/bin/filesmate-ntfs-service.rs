#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Lightweight standalone Windows Service executable for FilesMate read-only NTFS indexing.
//!
//! Modes:
//! - `--service`   : Invoked by Windows Service Control Manager (`FilesMateNtfsService`).
//! - `--install`   : Install (or update) and start the Windows Service (requires Administrator).
//! - `--uninstall` : Stop and remove the Windows Service (requires Administrator).
//! - `--status`    : Print current service status and exit 0.

#[cfg(windows)]
fn main() {
    use fm_platform_windows::ntfs_service;
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--service") => {
            if let Err(err) = ntfs_service::run_windows_service() {
                eprintln!("FilesMate NTFS service failed: {err}");
                std::process::exit(1);
            }
        }
        Some("--install") => {
            let Ok(exe) = std::env::current_exe() else {
                std::process::exit(2);
            };
            if let Err(err) = ntfs_service::install_and_start_service(&exe) {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        Some("--uninstall") => {
            if let Err(err) = ntfs_service::uninstall_service() {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        Some("--status") => {
            println!("{:?}", ntfs_service::probe_status());
        }
        _ => {
            eprintln!("Usage: filesmate-ntfs-service.exe [--service | --install | --uninstall | --status]");
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("FilesMate NTFS service is Windows-only");
    std::process::exit(2);
}
