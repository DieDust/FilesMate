//! Admission follows the sort core's real tag-catalog URI limit.
use std::path::Path;
pub(crate) fn local_tag_catalog_root(root: &Path) -> bool {
    let Some(text) = root.to_str() else {
        return false;
    };
    let text = text.to_ascii_lowercase();
    !text.starts_with(r"\\?\unc\") && !(text.starts_with(r"\\") && !text.starts_with(r"\\?\"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unc_catalogs_are_not_confused_with_local_or_extended_local_paths() {
        for root in [r"C:\data", r"\\?\C:\data", r"C:\资料"] {
            assert!(local_tag_catalog_root(Path::new(root)));
        }
        for root in [
            r"\\server\share",
            r"\\?\UNC\server\share",
            r"\\?\unc\server\share",
        ] {
            assert!(!local_tag_catalog_root(Path::new(root)));
        }
    }
}
