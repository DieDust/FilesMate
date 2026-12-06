use std::path::{Component, PathBuf};

const SNAPSHOT: &str = "--native-search-snapshot";
const RETIRED: &[&str] = &[
    "--search-source-record",
    "--lertaro-snapshot-qa",
    "--search-launcher-process",
    "--qa-scope-flow21",
    "--qa-scope-flow-width",
    "--qa-visual37",
];

pub(super) fn read_snapshot(args: &[String]) -> Result<Option<PathBuf>, &'static str> {
    let mut snapshot = None;
    for (index, argument) in args.iter().enumerate().skip(1) {
        let flag = argument.split('=').next().unwrap_or("");
        if RETIRED.contains(&flag) {
            return Err("此版本使用内建索引，请在设置的磁盘索引页查看索引范围。");
        }
        if flag != SNAPSHOT {
            continue;
        }
        if !cfg!(feature = "experimental-native-filename-index") {
            return Err("This build does not include native filename search");
        }
        if argument != SNAPSHOT || snapshot.is_some() {
            return Err("Use one separate --native-search-snapshot flag and directory");
        }
        let path = args
            .get(index + 1)
            .filter(|arg| !arg.starts_with("--"))
            .map(PathBuf::from)
            .ok_or("Native filename snapshot directory is missing")?;
        if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
            return Err("Native filename snapshot requires an absolute directory");
        }
        snapshot = Some(path);
    }
    if snapshot.is_some()
        && args.iter().any(|arg| {
            matches!(
                arg.split('=').next(),
                Some("--legacy-settings-dir" | "--combined-search-process")
            )
        })
    {
        return Err(
            "Native filename preview cannot be combined with another search or migration mode",
        );
    }
    Ok(snapshot)
}

#[cfg(feature = "experimental-native-filename-index")]
pub(super) fn ordinary_index_allowed(args: &[String]) -> bool {
    !args.iter().skip(1).any(|argument| {
        matches!(
            argument.split('=').next(),
            Some("--sample-root" | "--sample-peer")
        ) || argument.starts_with("--experimental-compact-")
            || argument.starts_with("--compact-")
    })
}

#[cfg(feature = "native-search-default")]
pub(super) fn migrate_launcher_mode(directory: &std::path::Path, cx: &mut gpui::App) {
    use std::io::Read;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    const MIGRATED: &str = "search_launcher_mode_migrated_v1";
    let settings = crate::shared_preferences::entity(cx);
    let state = settings.read(cx);
    if !state.sidebar_writable() || state.prefs.extensions.contains_key(MIGRATED) {
        return;
    }
    let path = directory.join("launcher-search-mode-v1.json");
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    else {
        return;
    };
    if !file.metadata().is_ok_and(|meta| {
        meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            && meta.len() <= 4096
    }) {
        return;
    }
    let mut bytes = Vec::new();
    if file.take(4097).read_to_end(&mut bytes).is_ok()
        && bytes.len() <= 4096
        && let Ok(mode) = serde_json::from_slice(&bytes)
    {
        settings.update(cx, |state, cx| {
            state.change(
                |prefs| {
                    prefs.search.global_mode = mode;
                    prefs.extensions.insert(MIGRATED.into(), true.into());
                },
                cx,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_the_retired_index_entry_points() {
        for flag in RETIRED {
            let args = vec!["FilesMate".into(), format!("{flag}=ignored")];
            assert!(read_snapshot(&args).is_err(), "{flag}");
        }
        assert_eq!(
            read_snapshot(&["FilesMate".into(), "--installed".into()]),
            Ok(None)
        );
    }
}
