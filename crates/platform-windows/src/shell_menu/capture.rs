//! Root capture for an already actor-bound selection. This grants no invocation
//! authority: the helper repeats identity/lease checks and the actor must recapture.
use fm_contracts::{Cancel, ExecutionScope, LocatedFile};

pub fn capture_roots_scoped(
    files: &[LocatedFile], scope: &ExecutionScope, cancel: &Cancel,
) -> Result<Vec<LocatedFile>, String> {
    if files.is_empty() || files.len()>64 { return Err("Menu requires 1-64 captured items".into()); }
    let paths = match scope {
        ExecutionScope::Isolated(paths) => paths.clone(),
        ExecutionScope::UserCaptured => {
            // Validate original spelling, every ancestor and captured identity.
            // Never use the development samples directory for real user selections.
            // Properties itself is single-target. Validate every identity independently,
            // then let the real Shell receive the complete captured selection.
            // Never reduce a multi-selection to its first item or invoke per-item verbs.
            for file in files {
                crate::shell_commands::properties_available_scoped(std::slice::from_ref(file), scope, cancel)?;
            }
            let mut paths = Vec::new();
            for file in files {
                let root = file.path.ancestors().last()
                    .filter(|root| root.is_absolute())
                    .ok_or("Captured Shell selection has no absolute volume root")?;
                if !paths.iter().any(|path| path == root) { paths.push(root.to_path_buf()); }
            }
            paths
        }
    };
    if paths.is_empty() || paths.len() > 16 {
        return Err("Menu requires 1-16 captured roots".into());
    }
    paths.iter().map(|path| {
        if cancel.is_cancelled() { return Err("Shell root capture cancelled".into()); }
        crate::locate(path).map_err(|error| error.to_string())
    }).collect()
}
