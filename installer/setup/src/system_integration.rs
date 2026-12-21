//! The uninstall worker must perform recovery under the same HKCU view that
//! it verifies. A desktop child process exiting with zero is not a receipt.
//! Compile the same finite registry policy without linking the desktop runtime.
#![allow(dead_code)]

use std::path::Path;
use toggle_policy::{Backend, Plan, Raw, Toggle};

#[path = "../../../crates/platform-windows/src/system_integration/policy.rs"]
mod policy;
#[cfg(test)]
#[path = "../../../crates/platform-windows/src/system_integration/toggle_controls.rs"]
mod toggle_controls;
#[path = "../../../crates/platform-windows/src/system_integration/toggle_native.rs"]
mod toggle_native;
#[path = "../../../crates/platform-windows/src/system_integration/toggle_policy.rs"]
mod toggle_policy;

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
const INSTALLED_COPY_REQUIRED: &str = "installed copy required";

// NSIS and third-party uninstallers may change the spelling of a path. Use
// the exact stored spelling for byte comparisons only for the verified image.
// The shared policy still checks all receipt entries and the current values.
fn plan_for(image: &Path, toggle: Toggle, user: &mut impl Backend) -> Result<Plan, String> {
    let path = image.to_str().ok_or("Invalid Shell integration path")?;
    let plan = Plan::new(path, toggle)?;
    // Without a receipt resolve_folder chooses a *free* verb for a new
    // registration. For removal we must inspect both existing verbs instead.
    let mut keys: Vec<_> = plan
        .entries
        .iter()
        .filter(|e| e.name == "FilesMate.Owner")
        .map(|e| e.key.clone())
        .collect();
    if toggle == Toggle::DefaultFolders {
        use toggle_policy::{DIRECTORY, FOLDER, SECONDARY_VERB};
        keys.extend([DIRECTORY, FOLDER].map(|root| format!(r"{root}\{SECONDARY_VERB}")));
    }
    for key in keys {
        let Some(raw) = user.read(&key, "FilesMate.Owner")? else {
            continue;
        };
        if raw.kind != 1 || raw.bytes.len() % 2 != 0 {
            continue;
        }
        let words: Vec<_> = raw
            .bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        if let Some(data) = words.strip_suffix(&[0])
            && let Ok(owner) = String::from_utf16(data)
            && crate::ownership::same_path(Path::new(&owner), image)
            && raw == Raw::sz(&owner)
        {
            return Plan::new(&owner, toggle);
        }
    }
    Ok(plan)
}

fn reconcile(image: &Path, removing: bool) -> Result<(), String> {
    let _lock = toggle_native::FolderRegistrationLock::acquire()?;
    let mut user = toggle_native::CurrentUser;
    let [folders, bin] = [Toggle::DefaultFolders, Toggle::RecycleBin].map(|toggle| {
        let plan = plan_for(image, toggle, &mut user)?;
        if removing {
            plan.restore_for_removal(&mut user)
        } else {
            plan.repair_after_install(&mut user)
        }
    });
    let empty = toggle_native::prune_old_empty_verbs();
    toggle_native::notify_folder_associations();
    folders.and(bin).and(empty)
}

pub(crate) fn release(image: &Path) -> anyhow::Result<()> {
    reconcile(image, true).map_err(|e| anyhow::anyhow!("Shell restoration in setup worker: {e}"))
}

pub(crate) fn repair(image: &Path) -> anyhow::Result<()> {
    reconcile(image, false).map_err(|e| anyhow::anyhow!("Shell repair in setup worker: {e}"))
}

// Exercise the worker entry points with the shared, process-isolated registry tests.
#[cfg(test)]
fn restore_default_folders_for_uninstall() -> anyhow::Result<()> {
    let image = std::env::current_exe()?;
    let image = std::path::PathBuf::from(image.to_str().unwrap().to_ascii_uppercase());
    release(&image)?;
    crate::uninstall::verify_detached(&image)
}

#[cfg(test)]
fn repair_associations_after_install() -> anyhow::Result<()> {
    repair(&std::env::current_exe()?)
}
