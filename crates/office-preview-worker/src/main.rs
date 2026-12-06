#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows_host;

#[cfg(windows)]
fn main() {
    std::process::exit(windows_host::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Office preview requires Windows");
    std::process::exit(1);
}
