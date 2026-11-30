//! The pre-Rust application's search settings and cache are not Lertaro inputs.
//! These role checks are no-I/O admission, not proof of a trusted snapshot.
use std::{fs::File, io, path::{Component, Path}};

#[derive(Clone, Copy, Debug)]
pub(crate) enum Role { Record, Snapshot, Delta }

fn role_leaf(leaf: &str, role: Role) -> bool {
    // No NTFS alternate streams or Win32 trimmed aliases of the old role.
    if leaf.is_empty() || leaf.ends_with([' ', '.']) || leaf.contains([':', '/', '\\', '\0']) {
        return false;
    }
    if leaf.eq_ignore_ascii_case("search-index.json") {
        return false;
    }
    let suffix = match role { Role::Record => "json", Role::Snapshot => "idx", Role::Delta => "delta" };
    leaf.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case(suffix))
}
pub(crate) fn valid(path: &Path, role: Role) -> bool {
    if !path.is_absolute() || path.components().any(|component| match component {
        Component::ParentDir => true,
        Component::Normal(part) => part.to_str().is_none_or(|s| s.contains([':', '\0']) || s.ends_with([' ', '.'])),
        _ => false,
    }) {
        return false;
    }
    // NT namespace/device paths don't name an ordinary filesystem artifact.
    #[cfg(windows)]
    if path.components().next().is_some_and(|c| matches!(c, Component::Prefix(p)
        if matches!(p.kind(), std::path::Prefix::DeviceNS(_)))) {
        return false;
    }
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| role_leaf(n, role))
}

pub(crate) fn open_record(path: &Path) -> io::Result<File> {
    if !valid(path, Role::Record) { return Err(io::ErrorKind::InvalidInput.into()); }
    // Do not follow a reparse *leaf* and then parse a different file's contents.
    // A held-path identity in the product's host remains its own boundary.
    #[cfg(windows)]
    {
        let f = fm_platform_windows::source_lease(path, false)?;
        let facts = fm_platform_windows::source_snapshot::read(&f)?;
        if !f.metadata()?.is_file() || facts.attributes & 0x400 != 0 || facts.links != 1 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(f)
    }
    #[cfg(unix)]
    {
        // Exact role precheck and Linux fixture support. No Windows inference from this arm.
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(path)?;
        if !m.is_file() || m.nlink() != 1 { return Err(io::ErrorKind::InvalidInput.into()); }
        File::open(path)
    }
    #[cfg(not(any(windows, unix)))]
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supported_roles_are_disjoint_and_exact() {
        for n in ["search-index.json", "SEARCH-INDEX.JSON", "search-index.json ", "search-index.json.",
            "search-index.json:other.json", "search-index.db", "search-index.db-wal",
            "search-index.db-shm", "search-index.db-journal", "search-index.db.rebuild-0123456789abcdef0123456789abcdef.db"] {
            for role in [Role::Record, Role::Snapshot, Role::Delta] { assert!(!role_leaf(n,role),"{n}"); }
        }
        for (n, role) in [("a.idx.source.json",Role::Record),("source.json",Role::Record),
            ("Search-index-extra.json",Role::Record),("base.IDX",Role::Snapshot),("a.delta",Role::Delta)] {
            assert!(role_leaf(n,role),"{n}");
        }
        assert!(!role_leaf("base.idx", Role::Record));
        assert!(!role_leaf("source.json", Role::Snapshot));
        assert!(!valid(Path::new("source.json"), Role::Record));
        #[cfg(windows)]
        for (n,role) in [(r"E:\我的索引\source.json",Role::Record),(r"E:\我的索引\base.idx",Role::Snapshot)] {
            assert!(valid(Path::new(n),role));
        }
    }

    #[test]
    fn legacy_files_are_refused_before_open_even_when_absent() {
        let temp=std::env::temp_dir().join(format!("fm-role-no-open-{}",std::process::id()));
        // Were the path opened before checking, the absent input would yield NotFound instead.
        for n in ["search-index.json", "SEARCH-INDEX.JSON", "search-index.db", "search-index.db-wal"] {
            assert_eq!(open_record(&temp.join(n)).unwrap_err().kind(),io::ErrorKind::InvalidInput);
        }
        assert_eq!(open_record(&temp.join("current.source.json")).unwrap_err().kind(),io::ErrorKind::NotFound);
    }
}
