//! Launcher path labels and layout. The indexed result still owns directory authority.
use gpui::{SharedString, TextRun, Window, px};
use std::{collections::{BTreeMap, BTreeSet}, path::Path};

pub(super) struct PathPart {
    pub levels_up: usize,
    pub label: String,
    pub full_path: String,
}

/// Display the exact component names, retaining the depth in the original path.
pub(super) fn path_parts(parent: &Path) -> Vec<PathPart> {
    let mut parts: Vec<_> = parent.ancestors().enumerate().take_while(|(_, path)| path.is_absolute())
        .map(|(levels_up, path)| {
            let full_path = crate::ui_elided_label::directory_label::display(&path.to_string_lossy());
            let label = path.file_name().map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| full_path.trim_end_matches('\\').to_owned());
            PathPart { levels_up, label, full_path }
        }).collect();
    parts.reverse();
    parts
}

pub(super) fn text_width(label: &str, size: f32, theme: &fm_contracts::ThemeSnapshot, w: &Window) -> f32 {
    let label: SharedString = label.to_owned().into();
    let ink = TextRun { len: label.len(), font: crate::ui_style::font(theme), color: gpui::rgb(theme.text).into(),
        background_color: None, underline: None, strikethrough: None };
    f32::from(w.text_system().shape_line(label, px(size), &[ink], None).width).ceil()
}

pub(super) fn fitted_chip_width(view: f32, control: f32, label_width: f32, gap: f32) -> Option<f32> {
    chip_width(view, control).map(|budget| (label_width + 11. + 1.5 * gap).max(control).min(budget))
}

/// Keep the root and as many nearest folders as fit. The first omitted folder
/// is represented by a glyph with no separate scope or focus target.
pub(super) fn suffix_start(widths: &[f32], separator: f32, ellipsis: f32, available: f32) -> usize {
    if widths.len() <= 2 || widths.iter().sum::<f32>() + separator * (widths.len() - 1) as f32 <= available {
        return 1;
    }
    let mut tail = widths.len() - 1;
    let mut room = available - widths[0] - 2. * separator - ellipsis - widths[tail];
    while tail > 2 && room >= widths[tail - 1] + separator {
        tail -= 1;
        room -= widths[tail] + separator;
    }
    tail
}

fn components(path: &str) -> Vec<&str> {
    path.split(['\\', '/']).filter(|s| !s.is_empty()).collect()
}

fn identity(path: &str) -> String {
    // Only compare display equivalents, never use this key to authorize IO.
    path.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn suffix(parts: &[&str], count: usize) -> String {
    parts[parts.len().saturating_sub(count)..].join(" › ")
}

/// Shortest useful distinct tails across currently visible results, rather
/// than printing the same synthetic "current › source" for every directory.
/// An identical terminal component on another volume adds the drive even
/// before disambiguation. Exact paths remain in the hover/focus description.
pub(super) fn labels(paths: &[&str]) -> Vec<String> {
    let distinct: BTreeMap<_, _> = paths.iter().filter(|p| !p.is_empty()).map(|p| (identity(p), *p)).collect();
    let entries: Vec<_> = distinct.iter().map(|(key, path)| (key, *path, components(path))).collect();
    paths.iter().map(|path| {
        let parts=components(path);
        if parts.is_empty(){return String::new();}
        let key=identity(path);
        let stem=parts.last().expect("nonempty").to_lowercase();
        let peer_volumes: BTreeSet<_>=entries.iter()
            .filter(|(_,_,p)|p.last().is_some_and(|x|x.to_lowercase()==stem))
            .filter_map(|(_,_,p)|p.first().filter(|it|it.ends_with(':')).map(|it|it.to_lowercase()))
            .collect();
        let drive=parts.first().filter(|it|it.ends_with(':')&&peer_volumes.len()>1);
        for count in 1..=parts.len() {
           let mut candidate=suffix(&parts,count);
           if let Some(drive)=drive.filter(|_|count<parts.len()){candidate=format!("{drive} › {candidate}");}
           let candidate_lower=candidate.to_lowercase();
           let collides=entries.iter().filter(|(other,_,_)|**other!=key).any(|(_,_,other)|{
              if count>other.len(){return false;}
              let mut other_label=suffix(other,count);
              if drive.is_some() && count<other.len(){
                  if let Some(d)=other.first().filter(|it|it.ends_with(':')){other_label=format!("{d} › {other_label}");}
              }
              other_label.to_lowercase()==candidate_lower
           });
           if !collides{return candidate;}
        }
        path.to_string()
    }).collect()
}

/// The chip budget leaves room to type and keep the existing controls at
/// min-window/large-text widths; compact mode exposes the name via tooltip.
pub(super) fn chip_width(view: f32, control: f32) -> Option<f32> {
    if !view.is_finite() || view < 280. || !control.is_finite() || control < 1. {return None;}
    let room = (view * 0.30 - control).floor();
    (room>=45.).then_some(room.min(168.))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn distinct_names_are_short_and_repeated_identical_dir_is_not_a_collision(){
        assert_eq!(labels(&[r"C:\School\Notes",r"c:/school/notes/",r"E:\Videos"]),vec!["Notes","notes","Videos"]);
    }
    #[test]fn same_name_across_drives_exposes_the_drive_at_once(){
        assert_eq!(labels(&[r"C:\School\Notes",r"D:\Courses\Notes"]),vec!["C: › Notes","D: › Notes"]);
    }
    #[test]fn same_name_same_drive_adds_only_the_required_ancestors(){
        assert_eq!(labels(&[r"C:\School\M1\Notes",r"C:\Work\M1\Notes",r"C:\Archive\Notes"]),vec!["School › M1 › Notes","Work › M1 › Notes","Archive › Notes"]);
    }
    #[test]fn share_suffix_and_root_stable_without_scope_authority(){
        assert_eq!(labels(&[r"\\server-a\share\Work",r"\\server-b\share\Work",r"E:\",""]),vec!["server-a › share › Work","server-b › share › Work","E:",""]);
    }
    #[cfg(windows)]
    #[test]
    fn components_keep_drive_share_and_exact_ancestor_depths() {
        let path = Path::new(r"\\?\E:\下载 目录\edge");
        let parts = path_parts(path);
        assert_eq!(parts.iter().map(|part| (part.label.as_str(), part.levels_up)).collect::<Vec<_>>(),
            vec![("E:", 2), ("下载 目录", 1), ("edge", 0)]);
        assert_eq!(parts[1].full_path, r"E:\下载 目录");
        let parts = path_parts(Path::new(r"\\机器\共享\下载"));
        assert_eq!(parts[0].label, r"\\机器\共享");
        assert_eq!(parts[0].levels_up, 1);
    }
    #[test]
    fn layout_fits_the_short_scope_chip_and_preserves_the_nearest_folders() {
        assert_eq!(fitted_chip_width(736., 32., 30., 8.), Some(53.));
        assert_eq!(fitted_chip_width(736., 32., 300., 8.), Some(168.));
        assert_eq!(suffix_start(&[18., 52., 80., 39.], 6., 12., 230.), 1);
        assert_eq!(suffix_start(&[18., 52., 80., 39.], 6., 12., 110.), 3);
        assert_eq!(suffix_start(&[18., 52., 80., 39.], 6., 12., 174.), 2);
    }
    #[test]fn on_narrow_or_large_font_width_falls_back_to_a_compact_remove_control(){
        assert_eq!(chip_width(270.,32.),None); assert_eq!(chip_width(285.,70.),None);
        assert_eq!(chip_width(360.,32.),Some(76.)); assert_eq!(chip_width(360.,70.),None);
        assert_eq!(chip_width(620.,32.),Some(154.)); assert_eq!(chip_width(1200.,32.),Some(168.));
    }
}

