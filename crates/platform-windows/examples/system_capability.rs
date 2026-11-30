fn main() {
    let txt = fm_platform_windows::shell_commands::default_executable(".txt");
    let unknown = fm_platform_windows::shell_commands::default_executable(
        ".filesmate-private-unknown-20261011",
    );
    println!(
        "{}",
        serde_json::json!({"kind":"read-only Shell association capability; no launch", "txt":txt,"unknown":unknown})
    );
}
