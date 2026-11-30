//! Explicit read-only audit; no GUI and no third-party code is loaded.
use fm_platform_windows::shell_inventory::{Target, read_inventory};
fn main() -> Result<(), String> {
    let reports = [
        Target::Files {
            extensions: vec![".txt".into(), ".zip".into()],
        },
        Target::Directory,
        Target::DirectoryBackground,
    ]
    .iter()
    .map(|target| read_inventory(target, &fm_contracts::Cancel::default()))
    .collect::<Result<Vec<_>, _>>()?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "kind":"registration-inventory-only", "comActivated":false, "commandsInvoked":false,
            "registryWritten":false, "publisherClassification":"unknown", "reports":reports
        }))
        .map_err(|e| e.to_string())?
    );
    Ok(())
}
