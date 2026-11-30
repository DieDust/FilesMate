//! Tree intents are separate from the spatial arrows used by List and Icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Expand,
    Collapse,
    Move(usize),
    Stay,
    ParentNotCached,
}
pub fn intent(
    key: &str,
    available_dir: bool,
    expanded: bool,
    depth: u32,
    child: Option<usize>,
    parent: Option<usize>,
) -> Option<Intent> {
    Some(match key {
        "right" if available_dir && !expanded => Intent::Expand,
        "right" if available_dir && expanded => child.map_or(Intent::Stay, Intent::Move),
        "right" => Intent::Stay,
        "left" if available_dir && expanded => Intent::Collapse,
        "left" if depth == 0 => Intent::Stay,
        "left" => parent.map_or(Intent::ParentNotCached, Intent::Move),
        _ => return None,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrows_distinguish_expansion_identity_from_adjacent_file_selection() {
        assert_eq!(
            intent("right", true, false, 0, None, None),
            Some(Intent::Expand)
        );
        assert_eq!(
            intent("right", true, true, 0, Some(8), None),
            Some(Intent::Move(8))
        );
        assert_eq!(
            intent("left", true, true, 2, None, Some(1)),
            Some(Intent::Collapse)
        );
        assert_eq!(
            intent("left", false, false, 2, None, Some(1)),
            Some(Intent::Move(1))
        );
        assert_eq!(
            intent("left", false, false, 40, None, None),
            Some(Intent::ParentNotCached)
        );
        assert_eq!(
            intent("right", false, false, 0, None, None),
            Some(Intent::Stay)
        );
    }
}
