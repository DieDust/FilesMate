//! A directory may be beneath a drive root; translated labels are never identities.
use std::path::{Component, Path, Prefix};
pub(crate) fn directory_letter(path: &Path) -> Option<char> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => return None,
    };
    if parts.next() != Some(Component::RootDir) {
        return None;
    }
    letter
        .is_ascii_alphabetic()
        .then(|| char::from(letter.to_ascii_uppercase()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_directories_select_their_root_without_parsing_a_label() {
        for (path, letter) in [
            (r"C:\Users\sample", 'C'),
            (r"d:\Photos\2026", 'D'),
            (r"\\?\e:\folder", 'E'),
        ] {
            assert_eq!(directory_letter(Path::new(path)), Some(letter));
        }
        for path in [
            r"\\server\share\folder",
            "Drive (C:)",
            "C:relative",
            "relative/folder",
        ] {
            assert_eq!(directory_letter(Path::new(path)), None);
        }
    }
}
