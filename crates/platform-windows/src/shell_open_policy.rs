//! Shell association verb policy. No filesystem access or launch occurs here.
// https://learn.microsoft.com/en-us/windows/win32/api/shellapi/ns-shellapi-shellexecuteinfow
pub(super) fn verb(properties: bool) -> Option<Vec<u16>> {
    properties.then(|| "properties".encode_utf16().chain(Some(0)).collect())
}
#[cfg(test)] mod tests {
    use super::*;
    #[test] fn ordinary_associated_open_uses_registered_default() {
        assert_eq!(verb(false), None);
    }
    #[test] fn properties_does_not_use_default_action() {
        assert_eq!(verb(true), Some("properties".encode_utf16().chain(Some(0)).collect()));
    }
    #[test] fn default_may_be_play_without_open_registered() {
        let registered = [("play", "media-handler")];
        let resolve = |explicit: Option<&str>| registered.iter()
            .find(|(v,_)| *v == explicit.unwrap_or("play")).map(|(_,h)|*h);
        assert_eq!(resolve(Some("open")), None);
        assert_eq!(resolve(verb(false).as_ref().map(|_| "open")), Some("media-handler"));
    }
}

#[cfg(windows)]
pub(super) fn metadata_handle(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().access_mode(0).share_mode(7)
        .custom_flags(0x02000000 | 0x00200000).open(path)
}
#[cfg(all(test, windows))] mod windows_tests {
    use super::*;
    use std::{fs::OpenOptions, os::windows::fs::OpenOptionsExt};
    #[test] fn busy_media_can_be_classified_without_content_access() {
        let base=std::env::var_os("FM_P98_FIXTURE_ROOT").expect("explicit owned fixture root");
        let root=std::path::PathBuf::from(base);
        assert!(root.is_absolute() && root.is_dir());
        let path=root.join(format!("p98-owned-media-{}.mp4",std::process::id()));
        // Create an empty test file exclusively. Never a user's media file.
        let owned=OpenOptions::new().write(true).create_new(true).share_mode(0).open(&path).unwrap();
        assert!(OpenOptions::new().read(true).share_mode(3).open(&path).is_err());
        let meta=metadata_handle(&path).unwrap();
        assert!(!meta.metadata().unwrap().is_dir());
        assert_eq!(meta.metadata().unwrap().len(),0);
        drop(meta); drop(owned); // Retained as evidence, never permanent deletion.
    }
    #[test] fn missing_target_remains_error() {
        let base=std::env::var_os("FM_P98_FIXTURE_ROOT").unwrap();
        let missing=std::path::PathBuf::from(base).join(format!("not-created-{}",std::process::id()));
        assert!(metadata_handle(&missing).is_err());
    }
}
