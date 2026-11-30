//! Launcher result geometry: a dominant name plus one actionable directory line.
//! Single source for paint, scrolling and keyboard paging; never physical pixels.
#[derive(Debug,Clone,Copy)]
pub(super) struct Row{pub height:f32,pub parent_width:Option<f32>}
pub(super) fn parent_height(details:f32)->f32 {(details*1.25).ceil().max(18.)+4.}
pub(super) fn measure(_width:f32,name:f32,details:f32,control:f32,_stacked:f32,icon:f32,gap:f32)->Row {
    // Standard fonts fit 46 DIP. Accessibility fonts still grow with the text.
    let text=(name*1.25).ceil()+parent_height(details)+gap.max(4.)/4.;
    Row{height:text.max(control).max(icon+4.).max(46.),parent_width:None}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Apps,
    Files,
    Folders,
    FilesAndFolders,
    Contents,
}

/// Fit headings to the ranked rows. A mixed name/date sort stays in its original order.
pub(super) fn indexed_sections(folders: impl Iterator<Item = bool>) -> [Option<(usize, Section)>; 2] {
    let mut rows = folders.enumerate();
    let Some((_, first)) = rows.next() else { return [None; 2] };
    let kind = |folder| if folder { Section::Folders } else { Section::Files };
    let Some((split, second)) = rows.find(|&(_, folder)| folder != first) else {
        return [Some((0, kind(first))), None];
    };
    if rows.any(|(_, folder)| folder == first) {
        [Some((0, Section::FilesAndFolders)), None]
    } else {
        [Some((0, kind(first))), Some((split, kind(second)))]
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn normal_launcher_keeps_two_lines_and_46_dip_floor(){
        for width in [360.,736.,1150.] {let r=measure(width,16.,13.,32.,52.,32.,8.);assert_eq!(r.height,46.);assert!(r.parent_width.is_none());}
    }
    #[test] fn large_fonts_grow_without_clipping_directory_hit_target(){
        for (name,detail) in [(16.,15.),(24.,20.),(32.,28.)] {let r=measure(360.,name,detail,34.,50.,24.,8.);
            assert!(r.height >= (name*1.25).ceil()+parent_height(detail)+2.);assert!(r.parent_width.is_none());}
    }
    #[test] fn width_changes_do_not_reflow_or_shift_input(){assert_eq!(measure(360.,14.,12.,32.,50.,24.,8.).height,measure(620.,14.,12.,32.,50.,24.,8.).height);}

    #[test]
    fn headings_follow_existing_order_and_skip_empty_groups() {
        use Section::*;
        assert_eq!(indexed_sections([].into_iter()), [None; 2]);
        assert_eq!(indexed_sections([false, false].into_iter()), [Some((0, Files)), None]);
        assert_eq!(indexed_sections([true, true].into_iter()), [Some((0, Folders)), None]);
        assert_eq!(indexed_sections([false, false, true].into_iter()),
            [Some((0, Files)), Some((2, Folders))]);
        assert_eq!(indexed_sections([true, false, true].into_iter()),
            [Some((0, FilesAndFolders)), None]);
    }
}
