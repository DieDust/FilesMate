use super::{Request, Target};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
};
pub(super) struct Prepared {
    pub paths: Vec<PathBuf>,
    pub leases: HashMap<PathBuf, File>,
}
pub(super) fn prepare(request: &Request) -> Result<Prepared, String> {
    request.validate()?;
    let mut prepared = Prepared {
        paths: Vec::new(),
        leases: HashMap::new(),
    };
    // Open original spellings root-first, retaining deny-write and deny-delete handles before
    // resolving the next component. OPEN_REPARSE_POINT checks the opened object,
    // not a preceding metadata observation. Shared prefixes reuse their lease.
    for target in &request.roots {
        for part in original_chain(&target.path)? {
            hold(&mut prepared, &part)?;
        }
    }
    let mut roots = Vec::new();
    for root in &request.roots {
        let path = std::fs::canonicalize(&root.path).map_err(|e| e.to_string())?;
        hold(&mut prepared, &path)?;
        let lease = &prepared.leases[&path];
        let original = &prepared.leases[&root.path];
        if !lease.metadata().map_err(|e| e.to_string())?.is_dir()
            || crate::identity(original).map_err(|e| e.to_string())? != root.id
            || crate::identity(lease).map_err(|e| e.to_string())? != root.id
        {
            return Err("Captured Shell root identity changed".into());
        }
        roots.push(path);
    }
    for source in &request.files {
        // A replaced captured root is diagnosed before opening descendants.
        // Original source ancestors remain held before any canonicalization.
        for part in original_chain(&source.path)? { hold(&mut prepared, &part)?; }
        let path = std::fs::canonicalize(&source.path).map_err(|e| e.to_string())?;
        let root = roots
            .iter()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
            .ok_or("Selection is outside captured Shell roots")?;
        let mut chain = path
            .ancestors()
            .take_while(|part| part.starts_with(root))
            .map(|p| p.to_path_buf())
            .collect::<Vec<_>>();
        if chain.len() > 64 {
            return Err("Shell path depth exceeds budget".into());
        }
        chain.reverse();
        for part in chain {
            hold(&mut prepared, &part)?;
        }
        let held = &prepared.leases[&path];
        if crate::identity(held).map_err(|e| e.to_string())? != source.id
            || crate::identity(&prepared.leases[&source.path]).map_err(|e| e.to_string())? != source.id {
            return Err("Captured Shell selection identity changed".into());
        }
        if request.target == Target::DirectoryBackground
            && !held.metadata().map_err(|e| e.to_string())?.is_dir()
        {
            return Err("Background menu requires a directory".into());
        }
        prepared.paths.push(path);
    }
    if request.target == Target::Items
        && prepared
            .paths
            .iter()
            .any(|path| path.parent() != prepared.paths[0].parent())
    {
        return Err("Mixed-parent Shell selections are not supported by this host".into());
    }
    Ok(prepared)
}
// Both original and canonical spellings share one bounded lease table.
// 64 items + 16 roots, each at most 64 ancestors; fail closed on alias overhead.
const MAX_LEASES: usize = 8192;
pub(super) fn original_chain(path: &std::path::Path) -> Result<Vec<PathBuf>, String> {
    if !path.is_absolute()
        || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return Err("Invalid captured Shell path".into());
    }
    let mut chain = path.ancestors().map(|part| part.to_path_buf()).collect::<Vec<_>>();
    if chain.len() > 64 { return Err("Shell path depth exceeds budget".into()); }
    chain.reverse();
    Ok(chain)
}
fn hold(prepared: &mut Prepared, path: &std::path::Path) -> Result<(), String> {
    if !prepared.leases.contains_key(path) {
        if prepared.leases.len() >= MAX_LEASES { return Err("Shell lease budget exceeded".into()); }
        let held = lease(path)?;
        prepared.leases.insert(path.to_path_buf(), held);
    }
    Ok(())
}
// Retain an identity-checked lease on the selected chain without breaking normal
// desktop files that are open for writing by another application (such as active
// config JSONs, logs, or open documents). Try read + share RW first (still blocks
// rename/delete while the menu is visible); if an ancestor or locked file refuses
// read sharing, fall back to a zero-access metadata handle so identity is still
// verified both before construction and right before InvokeCommand.
fn lease(path: &std::path::Path) -> Result<File, String> {
    let flags = 0x02000000 | 0x00200000; // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    let file = OpenOptions::new()
        .read(true)
        .share_mode(3) // FILE_SHARE_READ | FILE_SHARE_WRITE
        .custom_flags(flags)
        .open(path)
        .or_else(|_| {
            OpenOptions::new()
                .access_mode(0)
                .share_mode(7) // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
                .custom_flags(flags)
                .open(path)
        })
        .map_err(|e| e.to_string())?;
    if file
        .metadata()
        .map_err(|e| e.to_string())?
        .file_attributes()
        & 0x400
        != 0
        && crate::shell_commands::is_name_surrogate_reparse_point(path)
    {
        return Err("Reparse targets are not admitted to Shell menus".into());
    }
    Ok(file)
}
pub(super) fn wide_path(path: &std::path::Path) -> Result<Vec<u16>, String> {
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    if value.starts_with(&[92, 92, 63, 92, 85, 78, 67, 92]) {
        value.splice(0..8, [92, 92]);
    } else if value.starts_with(&[92, 92, 63, 92]) {
        value.drain(0..4);
    }
    if value.contains(&0) || value.len() > 32767 {
        return Err("Invalid Shell path".into());
    }
    value.push(0);
    Ok(value)
}
