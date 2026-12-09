#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Lightweight standalone Windows Service executable for FilesMate read-only NTFS indexing.
//!
//! Modes:
//! - `--service`   : Invoked by Windows Service Control Manager (`FilesMateNtfsService`).
//! - `--install <sid>` : Deploy the service for the Windows account that approved setup.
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
            let Some(owner) = args.get(1) else {
                std::process::exit(2);
            };
            if let Err(err) = ntfs_service::install_and_start_service(&exe, owner) {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        Some("--install-if-needed") => {
            let Ok(exe) = std::env::current_exe() else {
                std::process::exit(2);
            };
            if !ntfs_service::service_needs_install_or_update(&exe) {
                return;
            }
            if let Err(err) = ntfs_service::install_and_start_elevated(0) {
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
        Some("--uninstall-if-installed") => {
            if matches!(
                ntfs_service::probe_status(),
                ntfs_service::ServiceStatus::Running { .. } | ntfs_service::ServiceStatus::Stopped
            ) {
                let _ = ntfs_service::uninstall_elevated(0);
            }
        }
        Some("--status") => {
            println!("{:?}", ntfs_service::probe_status());
        }
        _ => {
            eprintln!("Usage: filesmate-ntfs-service.exe [--service <sid> | --install <sid> | --uninstall | --status]");
            std::process::exit(2);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("FilesMate NTFS service is Windows-only");
    std::process::exit(2);
}
