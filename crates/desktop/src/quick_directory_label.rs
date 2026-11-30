//! Display-only Windows paths. File/command bindings keep their original PathBuf and FileId.

pub(crate) fn display(path: &str) -> String {
    let value = path.replace('/', "\\");
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        if rest.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("UNC\\")) {
            return format!(r"\\{}", &rest[4..]);
        }
        if is_drive_path(rest) {
            return rest.to_owned();
        }
    }
    value
}

fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn root_end(path: &str) -> usize {
    if is_drive_path(path) {
        return 3;
    }
    if let Some(unc) = path.strip_prefix(r"\\") {
        if let Some((host, share_tail)) = unc.split_once('\\') {
            if !host.is_empty() && !share_tail.is_empty() {
                return share_tail.find('\\').map_or(path.len(), |n| 2 + host.len() + 1 + n + 1);
            }
        }
    }
    0
}

/// The launcher keeps the volume or share and the two nearest folders visible.
pub(crate) fn launcher(path: &str) -> String {
    let path = display(path);
    let root_len = root_end(&path);
    if root_len == 0 {
        return path;
    }
    let (root, rest) = path.split_at(root_len);
    let mut levels = rest.trim_end_matches('\\').rsplitn(3, '\\');
    match (levels.next(), levels.next(), levels.next()) {
        (Some(leaf), Some(parent), Some(_)) => format!("{root}…\\{parent}\\{leaf}"),
        _ => path,
    }
}

// Choose the most surrounding text that fits, without separating UTF-8 bytes.
pub(crate) fn middle<F: FnMut(&str) -> bool>(prefix: &str, value: &str, mut fits: F) -> String {
    let chars: Vec<_> = value.chars().collect();
    let make = |n: usize| {
        let left = n / 2;
        let right = n - left;
        format!("{prefix}{}…{}", chars[..left].iter().collect::<String>(),
            chars[chars.len() - right..].iter().collect::<String>())
    };
    if !fits(&make(0)) { return String::new(); }
    let (mut low, mut high) = (0, chars.len().saturating_sub(1));
    while low < high {
        let mid = (low + high + 1) / 2;
        if fits(&make(mid)) { low = mid; } else { high = mid - 1; }
    }
    make(low)
}

/// The full line has already overflowed. Prefer the whole rooted volume/share and last folder.
/// Restore as many nearest parent components as the actually measured glyph width permits.
pub(super) fn shortened<F: FnMut(&str) -> bool>(path: &str, mut fits: F) -> String {
    let end = root_end(path);
    if end == 0 || end == path.len() {
        return middle("", path, fits);
    }
    let (root, rest) = path.split_at(end);
    let parts: Vec<_> = rest.trim_end_matches('\\').split('\\').filter(|s| !s.is_empty()).collect();
    let Some(&leaf) = parts.last() else { return middle("", path, fits); };
    if parts.len() > 1 {
        let make = |n: usize| format!("{root}…\\{}", parts[parts.len()-n..].join("\\"));
        if fits(&make(1)) {
            let (mut low, mut high) = (1, parts.len() - 1);
            while low < high {
                let mid = (low + high + 1) / 2;
                if fits(&make(mid)) { low = mid; } else { high = mid - 1; }
            }
            return make(low);
        }
    }
    let clipped = middle(root, leaf, &mut fits);
    if !clipped.is_empty() { return clipped; }
    middle("", path, fits)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(path: &str, width: usize) -> String {
        let path = display(path);
        if path.chars().count() <= width { return path; }
        shortened(&path, |s| s.chars().count() <= width)
    }
    #[test]
    fn launcher_abbreviates_deep_paths_and_preserves_rooted_paths() {
        assert_eq!(launcher(r"\\?\D:\工作\报告\素材"), r"D:\…\报告\素材");
        assert_eq!(launcher(r"\\?\UNC\资料机\团队\项目\报告\素材"), r"\\资料机\团队\…\报告\素材");
        assert_eq!(launcher(r"D:\报告\素材"), r"D:\报告\素材");
        assert_eq!(launcher(r"\\资料机\团队"), r"\\资料机\团队");
    }
    #[test]
    fn drive_unc_and_directories_keep_their_display_identity() {
        assert_eq!(at(r"\\?\D:\工程\第七版\附件", 100), r"D:\工程\第七版\附件");
        assert_eq!(at(r"\\?\D:\工程\第七版\附件", 7), r"D:\…\附件");
        assert_eq!(at(r"\\?\UNC\资料机\团队\风格稿\留档\图片", 14), r"\\资料机\团队\…\图片");
        assert_eq!(at(r"E:\", 20), r"E:\");
        assert_eq!(at(r"\\资料机\团队", 20), r"\\资料机\团队");
        assert_eq!(display(r"\\?\Volume{a}\"), r"\\?\Volume{a}\");
        assert_eq!(at(r"D:\甲乙丙丁戊己庚辛壬癸", 7), r"D:\甲…壬癸");
    }
}
