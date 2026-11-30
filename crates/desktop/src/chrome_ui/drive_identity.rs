//! Drive identity comes from the actual root, never a translated display label.
use std::path::{Component, Path, Prefix};

pub fn root_letter(path: &Path) -> Option<char> {
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else { return None; };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
        _ => return None,
    };
    if components.next() != Some(Component::RootDir) || components.next().is_some() {
        return None;
    }
    letter.is_ascii_alphabetic().then(|| char::from(letter.to_ascii_uppercase()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn actual_drive_roots_identify_c_d_e_and_normalize_case() {
        for (path, expected) in [(r"C:\", 'C'), (r"D:\", 'D'), (r"E:\", 'E'),
            ("c:/", 'C'), (r"\\?\e:\", 'E')] {
            assert_eq!(root_letter(Path::new(path)), Some(expected));
        }
    }

    #[test]
    fn labels_unc_and_mount_directories_do_not_fabricate_drive_letters() {
        for path in ["Drive (C:)", "C:", r"C:\mounted-volume", r"\\server\share\",
            r"\\?\Volume{1234}\", "", "example"] {
            assert_eq!(root_letter(Path::new(path)), None, "{path}");
        }
    }
}
