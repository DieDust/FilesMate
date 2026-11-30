//! Launcher-only path display. Never derives a filesystem authority or query.
use std::collections::{BTreeMap, BTreeSet};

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
    let room=view*0.30 - control;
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
    #[test]fn on_narrow_or_large_font_width_falls_back_to_a_compact_remove_control(){
        assert_eq!(chip_width(270.,32.),None); assert_eq!(chip_width(285.,70.),None);
        assert_eq!(chip_width(360.,32.),Some(76.)); assert_eq!(chip_width(360.,70.),None);
        assert_eq!(chip_width(620.,32.),Some(154.)); assert_eq!(chip_width(1200.,32.),Some(168.));
    }
}

