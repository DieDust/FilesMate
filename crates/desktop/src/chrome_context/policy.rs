//! Pure context policy. Filesystem validation is performed asynchronously by the host.
use std::path::PathBuf;

pub fn clipboard_path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(text);
    if text.is_empty()
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '*' | '?' | '<' | '>' | '|'))
    {
        return None;
    }
    let path = PathBuf::from(text);
    path.is_absolute().then_some(path)
}

/// Capture identities, not mutable indices, and retain one navigable tab even
/// when the context target is Settings/Search. Close rightmost tabs first.
pub fn close_targets(tabs: &[(u64, bool)], anchor: u64, right_only: bool) -> Vec<u64> {
    let Some(at) = tabs.iter().position(|(id, _)| *id == anchor) else {
        return vec![];
    };
    let keeper = if tabs[at].1 {
        Some(anchor)
    } else {
        tabs.iter()
            .find(|(_, navigable)| *navigable)
            .map(|(id, _)| *id)
    };
    tabs.iter()
        .enumerate()
        .rev()
        .filter(|(i, (id, _))| *id != anchor && Some(*id) != keeper && (!right_only || *i > at))
        .map(|(_, (id, _))| *id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_single_absolute_path_text() {
        for text in [r"C:\Work", r#" "C:\Work files" "#, r"\\server\share\folder"] {
            assert!(clipboard_path(text).is_some(), "{text}");
        }
        for text in [
            "",
            "  ",
            "relative",
            r"C:relative",
            "https://example.com",
            "C:\\one\nC:\\two",
            r"C:\*.txt",
            r"C:\folder|command",
            r#""C:\unclosed"#,
        ] {
            assert!(clipboard_path(text).is_none(), "{text}");
        }
    }
    #[test]
    fn batch_close_keeps_target_and_one_navigable_tab() {
        let tabs = [(1, true), (2, true), (3, false), (4, true)];
        assert_eq!(close_targets(&tabs, 2, false), vec![4, 3, 1]);
        assert_eq!(close_targets(&tabs, 2, true), vec![4, 3]);
        assert_eq!(close_targets(&tabs, 3, false), vec![4, 2]);
        assert!(close_targets(&tabs, 4, true).is_empty());
        assert!(close_targets(&tabs, 99, false).is_empty());
        assert!(close_targets(&[(1, true)], 1, false).is_empty());
    }
}
