//! Quick choices edit the existing SavedSearch; canonical query/sort semantics stay in fm-query.
use super::{filters, layout::Flyout};
use fm_query::{categories::Category,filter_facets::{self,EditError}};
use fm_query::suggestions::SavedSearch;

pub const FORMATS: [(&str, &str); 5] = [
    ("PDF", "pdf"), ("Word", "doc;docx;odt"), ("Excel", "xls;xlsx;csv"),
    ("图片", "png;jpg;jpeg;gif;webp;svg"), ("压缩包", "zip;7z;rar;tar;gz"),
];
pub const DATES: [(&str, &str); 4] = [
    ("任意日期", ""), ("今天", "today"), ("最近7天", "7days"), ("最近30天", "30days"),
];
pub const SIZES: [(&str, &str); 4] = [
    ("任意大小", ""), ("< 1 MiB", "<1mb"), ("1–100 MiB", "1mb..100mb"), ("> 100 MiB", ">100mb"),
];
#[derive(Clone, Copy, Debug)]
pub enum Change { Format(usize), Date(usize), Size(usize), Flag(&'static str), Clear(Flyout), ClearAll }
impl Change {
    pub fn focus_key(self) -> String {
        match self {
            Self::Format(i) => format!("quick-filter-format-{i}"),
            Self::Date(i) => format!("quick-filter-date-{i}"),
            Self::Size(i) => format!("quick-filter-size-{i}"),
            Self::Flag(id) => format!("search-flag-{id}"),
            Self::Clear(Flyout::Type) => "quick-filter-any-type".into(),
            Self::Clear(Flyout::Date) => "quick-filter-date-0".into(),
            Self::Clear(Flyout::Size) => "quick-filter-size-0".into(),
            _ => "quick-filter-done".into(),
        }
    }
}
pub fn apply(saved: &mut SavedSearch, change: Change, categories:&[Category]) -> Result<(),EditError> {
    match change {
        Change::Format(i) => if let Some((_, extensions)) = FORMATS.get(i) {
            filter_facets::toggle_extensions(saved,extensions,categories)?;
        },
        Change::Date(i) => if let Some((_, value)) = DATES.get(i) { saved.query.conditions.modified = (*value).into(); },
        Change::Size(i) => if let Some((_, value)) = SIZES.get(i) { saved.query.conditions.size = (*value).into(); },
        Change::Flag(id) => match id {
            "case" => saved.query.flags.match_case = !saved.query.flags.match_case,
            "path" => saved.query.flags.match_path = !saved.query.flags.match_path,
            "regex" => saved.query.flags.regex = !saved.query.flags.regex,
            "extended" => saved.query.flags.extended = !saved.query.flags.extended,
            _ => {},
        },
        Change::Clear(group) => filters::clear_current(saved, group),
        Change::ClearAll => filters::clear_all(saved),
    }
    Ok(())
}
pub fn count(saved: &SavedSearch) -> usize {
    let c = &saved.query.conditions;
    let f = &saved.query.flags;
    [saved.category_id != "All" || !c.extensions.is_empty(), !c.modified.is_empty(),
        !c.size.is_empty(), !c.folder.is_empty(), f.match_case, f.match_path, f.regex, f.extended]
        .into_iter().filter(|value| *value).count()
}

/// Shared geometry for the launcher’s compact preset rows.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub stacked: bool, pub label_width: f32, pub row: f32, pub line: f32, pub gap: f32,
    available: f32, card_min: f32, control: f32,
}

impl Geometry {
    pub fn new(viewport: f32, font: f32, control: f32, gap: f32) -> Self {
        let viewport = if viewport.is_finite() { viewport.max(160.) } else { 620. };
        let font = if font.is_finite() { font.max(10.) } else { 12. };
        let gap = if gap.is_finite() { gap.max(4.) } else { 8. };
        let stacked = viewport < 480.;
        let label_width = (font * 7.5).max(86.);
        let available = (viewport - gap * 4.5 - 4.).max(1.);
        Self { stacked, label_width, row: control, line: (font * 1.5).ceil(), gap,
            available, control, card_min: font * 5. + gap * 2. }
    }
    pub fn with_card_min(mut self, minimum: f32) -> Self {
        if minimum.is_finite() { self.card_min = self.card_min.max(minimum); }
        self.stacked |= self.available < self.label_width + 2. * self.card_min + 1.5 * self.gap;
        self
    }
    pub fn columns(self) -> usize {
        let width = self.available - if self.stacked { 0. } else { self.label_width + self.gap };
        let capacity = ((width + self.gap / 2.) / (self.card_min + self.gap / 2.))
            .floor().clamp(1., 6.) as usize;
        // Five columns leave a lone format on a second line while no other group needs five.
        if capacity == 5 { 4 } else { capacity }
    }
    pub fn group_height(self, choices: usize) -> f32 {
        let rows = choices.div_ceil(self.columns()).max(1) as f32;
        rows * self.row + (rows - 1.) * self.gap / 2.
            + if self.stacked { self.line + self.gap / 2. } else { 0. }
    }
    pub fn common_height(self, notice: bool) -> f32 {
        let groups = [FORMATS.len() + 1, DATES.len(), SIZES.len()]
            .into_iter().map(|choices| self.group_height(choices)).sum::<f32>();
        2. * self.control + groups + 4. * self.gap
            + if notice { 2. * self.line + self.gap / 2. } else { 0. }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::layout::format_selected;
    fn apply(saved:&mut SavedSearch,change:Change){super::apply(saved,change,&Category::defaults()).unwrap();}
    fn saved() -> SavedSearch {
        let mut s=SavedSearch::default();s.scope_id="global".into();s.directory=r"E:\fixture".into();
        s.query.text="report".into();s.sort.descending=true;s
    }
    #[test]
    fn direct_choices_preserve_keyword_scope_directory_and_order() {
        for change in [Change::Format(0),Change::Date(2),Change::Size(3),Change::Flag("case"),Change::ClearAll] {
            let original=saved();let mut s=original.clone();apply(&mut s,change);
            assert_eq!(s.query.text,original.query.text);assert_eq!(s.sort,original.sort);
            assert_eq!(s.scope_id,original.scope_id);assert_eq!(s.directory,original.directory);
        }
    }
    #[test]
    fn formats_reject_conflicting_category_and_preserve_valid_context() {
        let mut s=saved();s.category_id="Images".into();let before=s.clone();
        assert!(super::apply(&mut s,Change::Format(0),&Category::defaults()).is_err());assert_eq!(s,before);
        s.category_id="All".into();apply(&mut s,Change::Format(0));
        assert_eq!(s.category_id,"All");assert_eq!(s.query.conditions.extensions,"pdf");
        apply(&mut s,Change::Format(1));assert!(format_selected(&s.query.conditions.extensions,"pdf"));
        assert!(format_selected(&s.query.conditions.extensions,FORMATS[1].1));
        apply(&mut s,Change::Format(0));assert!(!format_selected(&s.query.conditions.extensions,"pdf"));
        assert!(format_selected(&s.query.conditions.extensions,FORMATS[1].1));
    }
    #[test]
    fn date_and_size_are_single_select_and_clear_independently() {
        let mut s=saved();apply(&mut s,Change::Date(1));apply(&mut s,Change::Date(2));
        apply(&mut s,Change::Size(3));assert_eq!(s.query.conditions.modified,"7days");
        apply(&mut s,Change::Clear(Flyout::Date));assert!(s.query.conditions.modified.is_empty());
        assert_eq!(s.query.conditions.size,">100mb");
        apply(&mut s,Change::Size(0));assert_eq!(count(&s),0);
    }
    #[test]
    fn custom_values_survive_unrelated_common_choices() {
        let mut s=saved();s.query.conditions.extensions="rs;toml".into();
        s.query.conditions.modified="2026-01-01..2026-10-16".into();s.query.conditions.folder=r"E:\fixture\inside".into();
        apply(&mut s,Change::Size(2));assert_eq!(s.query.conditions.extensions,"rs;toml");
        assert_eq!(s.query.conditions.modified,"2026-01-01..2026-10-16");
        assert_eq!(s.query.conditions.folder,r"E:\fixture\inside");
    }
    #[test]
    fn every_active_flag_can_be_removed_without_clearing_other_flags() {
        let mut s=saved();for id in ["case","path","regex","extended"] { apply(&mut s,Change::Flag(id)); }
        assert_eq!(count(&s),4);apply(&mut s,Change::Flag("path"));
        assert!(!s.query.flags.match_path);assert!(s.query.flags.match_case);assert_eq!(count(&s),3);
    }
    #[test]
    fn clear_all_preserves_context_but_clears_all_filter_groups() {
        let mut s=saved();apply(&mut s,Change::Format(2));apply(&mut s,Change::Date(3));
        apply(&mut s,Change::Size(3));apply(&mut s,Change::Flag("regex"));s.query.conditions.folder="inside".into();
        assert_eq!(count(&s),5);apply(&mut s,Change::ClearAll);assert_eq!(count(&s),0);
        assert_eq!(s.query.text,"report");assert_eq!(s.scope_id,"global");assert!(s.sort.descending);
    }
    #[test]
    fn invalid_preset_indices_and_flag_names_do_not_mutate_state() {
        for change in [Change::Format(usize::MAX),Change::Date(99),Change::Size(99),Change::Flag("unknown")] {
            let mut s=saved();let original=s.clone();apply(&mut s,change);assert_eq!(s,original);
        }
    }
    #[test]
    fn wide_presets_leave_room_for_more_than_one_result() {
        let g = Geometry::new(620., 12., 32., 8.).with_card_min(98.);
        assert!(!g.stacked);
        assert_eq!(g.columns(), 4);
        assert_eq!(g.common_height(false), 228.);
    }

    #[test]
    fn partial_rows_keep_shared_track_widths_at_narrow_widths_and_large_fonts() {
        for width in [160.,380.,480.,580.,620.] { for font in [12.,16.,20.] {
            let g=Geometry::new(width,font,40.,8.);assert_eq!(g.stacked,width<480.);
            for choices in [6usize,4,5,3] {
                let columns=g.columns();assert!((1..=6).contains(&columns));
                let rows=choices.div_ceil(columns) as f32;
                let expected=rows*g.row+(rows-1.)*g.gap/2. + if g.stacked {g.line+g.gap/2.} else {0.};
                assert_eq!(g.group_height(choices),expected);
            }
            assert!(g.common_height(false).is_finite());
        }}
    }
    #[test]
    fn error_content_adds_only_its_rendered_block() {
        let g=Geometry::new(620.,12.,32.,8.);
        assert_eq!(g.common_height(true) - g.common_height(false), 2. * g.line + g.gap / 2.);
    }
    #[test]
    fn narrow_large_text_stacks_labels_and_wraps_choices() {
        let medium = Geometry::new(380., 19., 40., 8.).with_card_min(120.);
        assert!(medium.stacked);
        assert_eq!(medium.columns(), 2);
        let narrow = Geometry::new(240., 19., 32., 8.).with_card_min(120.);
        assert!(narrow.stacked);
        assert_eq!(narrow.columns(), 1);
        assert_eq!(narrow.row, 32.);
    }

}
