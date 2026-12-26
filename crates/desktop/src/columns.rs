use fm_contracts::Entry;
use fm_settings::Column;
#[path = "local_date.rs"]
pub(crate) mod local_date;
#[path="column_fit.rs"]mod column_fit;

/// Shared desktop date display for directory columns and preview information.
pub(crate) fn format_local_timestamp(ms: u64) -> String {
    local_date::format(ms)
}
pub(crate) fn local_calendar_day(ms: u64) -> Option<u32> {
    local_date::calendar_day(ms)
}

pub(crate) fn format_local_date(ms: u64) -> String {
    local_date::format_date(ms)
}
pub fn width(c: Column) -> f32 {
    fm_settings::view_preferences::default_width(c)
}
pub fn text(e: &Entry, c: Column) -> String {
    column_text(e, c, false)
}

pub(crate) fn details_text(e: &Entry, c: Column) -> String {
    column_text(e, c, true)
}

fn column_text(e: &Entry, c: Column, show_modified_time: bool) -> String {
    // DirectorySnapshot carries real native enumeration values. Display them
    // while handle verification runs; operation identity checks remain separate.
    if !e.details.verification.verified() && !e.details.verification.pending()
        && !crate::directory_read_status::retained_metadata_fields(&e.details.verification, e.details.attributes)
        && matches!(c, Column::Size | Column::Modified | Column::Created | Column::Accessed
            | Column::Attributes) {
        return if c == Column::Size && e.is_dir { String::new() } else { "—".into() };
    }
    let ext = e
        .file
        .path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let date = |ms: Option<u64>| {
        ms.map(format_local_date)
            .unwrap_or_else(|| "—".into())
    };
    let text=match c {
        Column::Name => e.name.clone(),
        Column::Location => e
            .file
            .path
            .parent()
            .unwrap_or(std::path::Path::new(""))
            .display()
            .to_string(),
        Column::Type => {
            if e.is_dir {
                fm_settings::localization::tr("文件夹").into()
            } else if ext.is_empty() {
                fm_settings::localization::tr("文件").into()
            } else {
                fm_settings::localization::format("{} 文件", &[("0", format!("{}", ext.to_uppercase()))])
            }
        }
        Column::Size => {
            if e.is_dir {
                String::new()
            } else {
                format_size(e.size)
            }
        }
        Column::Modified if show_modified_time => local_date::format_seconds(e.modified_ms),
        Column::Modified => format_local_date(e.modified_ms),
        Column::Created if show_modified_time => e.details.created_ms.map(local_date::format_seconds).unwrap_or_else(|| "—".into()),
        Column::Created => date(e.details.created_ms),
        Column::Accessed => date(e.details.accessed_ms),
        Column::Extension => if e.is_dir { String::new() } else { ext },
        Column::FullPath => e.file.path.display().to_string(),
        Column::NameLength => e.name.chars().count().to_string(),
        Column::FolderName => e.file.path.parent().map(|parent|
            parent.file_name().unwrap_or(parent.as_os_str()).to_string_lossy().into_owned()).unwrap_or_default(),
        Column::PathLength => e.file.path.to_string_lossy().chars().count().to_string(),
        Column::ReadOnly | Column::Compressed | Column::Hidden | Column::System
        | Column::ArchiveFlag | Column::Encrypted => {
            let bit = c.sort_key().attribute_mask().unwrap_or_default();
            match e.details.attributes.filter(|_| e.details.verification.verified() || e.details.verification.pending()) {
                Some(flags) => fm_settings::localization::tr(if flags & bit != 0 { "是" } else { "否" }).into(),
                None => "—".into(),
            }
        }
        Column::Attributes => e
            .details
            .attributes
            .map(|a| {
                let mut flags = Vec::new();
                for (bit, name) in [
                    (1, fm_settings::localization::tr("只读")),
                    (2, fm_settings::localization::tr("隐藏")),
                    (4, fm_settings::localization::tr("系统")),
                    (32, fm_settings::localization::tr("存档")),
                    (1024, fm_settings::localization::tr("链接")),
                    (2048, fm_settings::localization::tr("压缩")),
                    (16384, fm_settings::localization::tr("加密")),
                ] {
                    if a & bit != 0 {
                        flags.push(name);
                    }
                }
                format!("{} (0x{a:X})", flags.join("·"))
            })
            .unwrap_or_else(|| "—".into()),
        // Static examples have no tag service. Live directory cells override
        // this fallback using the asynchronous identity/revision projection.
        Column::Tags => "—".into(),
    };
    text
}

/// Compact labels on the details type badge; accessible values stay descriptive.
pub fn type_badge(e: &Entry) -> String {
    let extension = e
        .file
        .path
        .extension()
        .unwrap_or_default()
        .to_string_lossy();
    if e.is_dir || extension.is_empty() {
        text(e, Column::Type)
    } else {
        extension.to_uppercase()
    }
}

pub(crate) fn format_count_commas(value: u64) -> String {
    let raw = value.to_string();
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        let number = format!("{value:.1}");
        format!("{} {}", number.trim_end_matches(".0"), UNITS[unit])
    }
}

/// Shared by the header and every details row, including the name column.
#[derive(Clone, Debug)]
pub struct Layout {
    pub cells: Vec<(Column, f32)>,
    pub content_width: f32,
    pub gap: f32,
    pub left: f32,
    pub right: f32,
}
fn details_text_scale(font: f32) -> f32 {
    // The default metrics already fit up to 12.5 DIP including cell insets.
    (1. + (font - 12.5) / 11.).clamp(1., 2.)
}

impl Layout {
    pub fn column_end(&self) -> f32 {
        self.content_width - self.right
    }

    /// A temporary display projection for untouched ordinary multi-pane defaults.
    /// The host scopes this to Details panes; explicit settings and live resize
    /// previews are deliberately excluded even when their values equal defaults.
    pub fn fit_default_pane(&mut self,configured:&[Column],view:&fm_settings::view_preferences::ViewPreferences,
        viewport:f32,name_minimum:f32,details_font:f32)->bool {
        use fm_settings::view_preferences::{column_defaults,ViewMode};
        if configured!=column_defaults::LEGACY || view.mode!=ViewMode::Details || !view.auto_name_width
            || view.column_order_customized || !view.column_widths.is_empty()
            || !self.cells.iter().map(|(column,_)|*column).eq(column_defaults::DIRECTORY.iter().copied()) {return false;}
        let widths=std::array::from_fn(|index|self.cells[index].1);
        let Some(plan)=column_fit::plan(viewport,self.left+self.right,name_minimum,details_font,widths)else{return false;};
        self.cells.truncate(plan.visible);
        for ((_,width),next) in self.cells.iter_mut().zip(plan.widths) {*width=next;}
        self.content_width=self.cells.iter().map(|(_,width)|width).sum::<f32>()+self.left+self.right;
        true
    }
    /// A plain directory already exposes its shared parent in the address bar.
    /// Reassign only its unsaved Location width; manual columns remain exact.
    pub fn compact_directory_location(&mut self, view: &fm_settings::view_preferences::ViewPreferences, viewport: f32) {
        if !view.auto_name_width || view.column_widths.iter().any(|w| w.column == Column::Location) { return; }
        let existing_overflow = (self.content_width - viewport.max(0.)).max(0.);
        let mut reclaimed = 0.;
        if let Some((_, location)) = self.cells.iter_mut().find(|(c, _)| *c == Column::Location) {
            reclaimed = (*location - 80.).max(0.);
            *location -= reclaimed;
        }
        // Both ordinary defaults and legacy six-column layouts give unused
        // metadata space to filenames. Explicit widths remain authoritative.
        let metadata = [Column::Name, Column::Type, Column::Size, Column::Modified, Column::Tags];
        let optional = usize::from(self.cells.iter().any(|(column, _)| *column == Column::Created))
            + usize::from(self.cells.iter().any(|(column, _)| *column == Column::Location));
        let defaults = metadata.iter().all(|c| self.cells.iter().any(|(column, _)| column == c))
            && self.cells.len() == metadata.len() + optional;
        if defaults {
            for (column, width) in &mut self.cells {
                if view.column_widths.iter().any(|w| w.column == *column) { continue; }
                let limit = match column { Column::Type => 78., Column::Size => 72., Column::Tags => 136., _ => continue };
                let extra = (*width - limit).max(0.); *width -= extra; reclaimed += extra;
            }
        }
        if let Some((_, name)) = self.cells.iter_mut().find(|(c, _)| *c == Column::Name) {
            *name = (*name + (reclaimed - existing_overflow).max(0.)).min(1200.);
        }
        self.content_width = self.cells.iter().map(|(_, w)| w).sum::<f32>() + self.left + self.right;
    }

    /// Preserve explicit widths. Reclaim only default path-column space before
    /// allowing the full table to overflow a narrow viewport.
    pub fn fit_name_minimum(&mut self, minimum: f32, viewport: f32,
        view: &fm_settings::view_preferences::ViewPreferences, gap: f32) {
        if !view.auto_name_width || !minimum.is_finite() { return; }
        let Some((_, name)) = self.cells.iter_mut().find(|(c, _)| *c == Column::Name) else { return; };
        *name = name.max(minimum.clamp(96., 1200.));
        let total = self.cells.iter().map(|(_, w)| w).sum::<f32>() + self.left + self.right;
        let mut excess = if viewport.is_finite() { (total - viewport.max(0.)).max(0.) } else { 0. };
        let path_min = if gap.is_finite() { (gap * 20.).clamp(96., 260.) } else { 160. };
        for (column, width) in &mut self.cells {
            if matches!(column, Column::Location | Column::FullPath)
                && !view.column_widths.iter().any(|w| w.column == *column) {
                let reclaim = (*width - path_min).max(0.).min(excess);
                *width -= reclaim;
                excess -= reclaim;
            }
        }
        self.content_width = self.cells.iter().map(|(_, w)| w).sum::<f32>() + self.left + self.right;
    }
    /// At larger text sizes, let the badge and the two timestamps grow together.
    /// Take the extra width from the automatic name/tag budget, never a saved column.
    pub fn fit_directory_text(
        &mut self, configured: &[Column], view: &fm_settings::view_preferences::ViewPreferences,
        viewport: f32, minimum: f32, font: f32, type_min: f32,
    ) {
        use fm_settings::view_preferences::{ViewMode, column_defaults};
        if configured != column_defaults::LEGACY || view.mode != ViewMode::Details
            || !view.auto_name_width || view.column_order_customized || !view.column_widths.is_empty()
            || ![viewport, minimum, font, type_min].iter().all(|x| x.is_finite())
            || !self.cells.iter().map(|cell| cell.0).eq(column_defaults::DIRECTORY.iter().copied())
            || (font <= 12.5 && type_min <= self.cells[1].1)
        {
            return;
        }
        let scale = details_text_scale(font);
        let available = viewport - self.left - self.right;
        let type_width = (78. * scale).max(type_min);
        let size = 76. * scale;
        let date = 148. * scale;
        let flexible = available - type_width - size - 2. * date;
        let name = minimum.clamp(96., 1200.);
        let tags = (flexible - name).clamp(64. * scale, 136. * scale);
        let widths = [(flexible - tags).clamp(name, 1200.), type_width, size, date, date, tags];
        for ((_, width), next) in self.cells.iter_mut().zip(widths) {
            *width = next;
        }
        self.content_width = widths.iter().sum::<f32>() + self.left + self.right;
    }

    /// Give a search hit enough room for its icon and basename. Location still
    /// identifies duplicate names, unlike a plain directory's shared path.
    /// Keep both time columns and allow horizontal scrolling below the minimum.
    pub fn fit_search_defaults(
        &mut self, configured: &[Column], view: &fm_settings::view_preferences::ViewPreferences,
        viewport: f32, minimum: f32, font: f32,
    ) {
        use fm_settings::view_preferences::{ViewMode, column_defaults};
        use Column::*;
        if configured != column_defaults::LEGACY || view.mode != ViewMode::Details
            || !view.auto_name_width || view.column_order_customized || !view.column_widths.is_empty()
            || !viewport.is_finite() || !font.is_finite() || !minimum.is_finite()
            || !self.cells.iter().map(|cell| cell.0).eq([Name, Location, Type, Size, Modified, Created, Tags])
        {
            return;
        }

        let scale = details_text_scale(font);
        let name = (minimum + font * 4.).clamp(176., 1200.);
        let mut widths = [name, 144. * scale, 78. * scale, 76. * scale,
            148. * scale, 148. * scale, 64. * scale];
        let available = viewport - self.left - self.right;
        let extra = (available - widths.iter().sum::<f32>()).max(0.);
        // Restore the lesser-used columns gradually. Resizing must never take
        // space back from a name the user could already read.
        for (index, share, limit) in [(1, 0.30, 260.), (2, 0.05, 100.), (3, 0.04, 88.), (6, 0.20, 176.)] {
            widths[index] += (extra * share).min((limit * scale - widths[index]).max(0.));
        }
        widths[0] = (available - widths[1..].iter().sum::<f32>()).clamp(name, 1200.);
        for ((_, width), value) in self.cells.iter_mut().zip(widths) {
            *width = value;
        }
        self.content_width = self.left + self.right + widths.iter().sum::<f32>();
    }

    /// The result table is the directory table plus its containing-folder column.
    /// No persistence or extra per-row allocation: preserve unrelated column choices.
    pub fn for_search(directory:&[Column],view:&fm_settings::view_preferences::ViewPreferences,viewport:f32,gap:f32)->Self {
        let missing_name = !directory.contains(&Column::Name);
        let missing_location = !directory.contains(&Column::Location);
        let prefix = [Column::Name, Column::Location].into_iter().take(usize::from(missing_name) * 2);
        let columns = prefix.chain(directory.iter().copied()
            .filter(|c| (*c == Column::Location && !missing_name)
                || (*c != Column::Location && fm_query::ordering::SortColumn::from_id(c.id()).is_some()))
            .flat_map(|c| [Some(c), (missing_location && c == Column::Name).then_some(Column::Location)]
                .into_iter().flatten()));
        let mut layout=Self::from_iter(columns,view,viewport,gap);
        // Use the ordinary metadata widths, keeping a real address column rather than
        // shrinking it as if the common parent were already shown in an address bar.
        if view.auto_name_width && view.column_widths.is_empty()
            && layout.cells.iter().map(|p|p.0).eq(fm_settings::view_preferences::column_defaults::LEGACY.iter().copied()) {
            let excess=(layout.content_width-viewport.max(0.)).max(0.);let mut free=0.;
            for (c,width) in &mut layout.cells {
                let cap=match c {Column::Type=>78.,Column::Size=>72.,Column::Tags=>136.,_=>continue};
                let cut=(*width-cap).max(0.);*width-=cut;free+=cut;
            }
            if let Some((_,name))=layout.cells.iter_mut().find(|(c,_)|*c==Column::Name){*name=(*name+(free-excess).max(0.)).min(1200.);}
            layout.content_width=layout.cells.iter().map(|(_,width)|width).sum::<f32>()+layout.left+layout.right;
        }
        layout
    }
    pub fn new(
        columns: &[Column],
        view: &fm_settings::view_preferences::ViewPreferences,
        viewport: f32,
        gap: f32,
    ) -> Self {
        Self::from_iter(columns.iter().copied(),view,viewport,gap)
    }
    fn from_iter(columns:impl Iterator<Item=Column>,view:&fm_settings::view_preferences::ViewPreferences,viewport:f32,gap:f32)->Self {
        let gap = if gap.is_finite() {
            gap.clamp(1., 32.)
        } else {
            8.
        };
        let mut cells = Vec::new();
        for column in columns {
            if !cells.iter().any(|(c, _)| *c == column) {
                cells.push((column, view.width(column)));
            }
        }
        if !cells.iter().any(|(c, _)| *c == Column::Name) {
            cells.insert(0, (Column::Name, view.width(Column::Name)));
        }
        // FileRowFormatter: 12/16 DIP outer insets. Column widths include their
        // own cell padding; inserting another gap between them shifts every header.
        let left = gap * 1.5;
        let right = gap * 2.;
        let spacing = left + right;
        // The approved four-column details table gives metadata useful space
        // rather than putting every spare pixel in Name. Saved widths, other
        // column sets, and manual name sizing retain their existing behavior.
        let standard_details = view.mode == fm_settings::view_preferences::ViewMode::Details
            && view.auto_name_width && cells.len() == 4
            && [Column::Name, Column::Type, Column::Size, Column::Modified]
                .iter().all(|column| cells.iter().any(|(c, _)| c == column));
        if standard_details && viewport.is_finite() {
            let available = (viewport - spacing).max(0.);
            for (column, width) in &mut cells {
                let share = match column {
                    Column::Type => 0.15684,
                    Column::Size => 0.17398,
                    Column::Modified => 0.22262,
                    _ => continue,
                };
                if !view.column_widths.iter().any(|saved| saved.column == *column) {
                    *width = (available * share).clamp(view.width(*column), 1200.);
                }
            }
        }
        let others: f32 = cells
            .iter()
            .filter(|(c, _)| *c != Column::Name)
            .map(|(_, w)| w)
            .sum();
        if view.auto_name_width {
            let viewport = if viewport.is_finite() {
                viewport.max(0.)
            } else {
                0.
            };
            let name = (viewport - others - spacing).clamp(96., 1200.);
            cells
                .iter_mut()
                .find(|(c, _)| *c == Column::Name)
                .unwrap()
                .1 = name;
        }
        let content_width = cells.iter().map(|(_, w)| w).sum::<f32>() + spacing;
        Self {
            cells,
            content_width,
            gap: 0.,
            left,
            right,
        }
    }
}
#[cfg(test)]
mod layout_tests {
    use super::*;
    use fm_settings::view_preferences::ViewPreferences;
    #[test]
    fn untouched_pane_defaults_share_one_bounded_header_and_row_layout_without_saving_preferences(){
        use fm_settings::view_preferences::column_defaults;
        let prefs=ViewPreferences::default();let before=prefs.clone();
        for (width,expected) in [(240.,2),(320.,3),(400.,4),(505.,5),(565.,6)] {
            let mut layout=Layout::new(column_defaults::DIRECTORY,&prefs,width,8.);
            layout.compact_directory_location(&prefs,width);
            layout.fit_name_minimum(141.,width,&prefs,8.);
            let insets=(layout.left,layout.right,layout.gap);
            assert!(layout.fit_default_pane(column_defaults::LEGACY,&prefs,width,141.,12.5));
            assert_eq!(layout.cells.len(),expected);
            assert!(layout.cells.iter().map(|(column,_)|*column).eq(column_defaults::DIRECTORY[..expected].iter().copied()));
            assert!((layout.content_width-width).abs()<0.001);
            assert_eq!((layout.left,layout.right,layout.gap),insets);
        }
        assert_eq!(prefs,before);
        let mut restored=Layout::new(column_defaults::DIRECTORY,&prefs,850.,8.);
        restored.compact_directory_location(&prefs,850.);
        restored.fit_name_minimum(141.,850.,&prefs,8.);
        let normal=restored.clone();
        assert!(!restored.fit_default_pane(column_defaults::LEGACY,&prefs,850.,141.,12.5));
        assert_eq!(restored.cells,normal.cells);
    }
    #[test]
    fn responsive_projection_never_guesses_intent_from_customized_or_ambiguous_defaults(){
        use fm_settings::view_preferences::column_defaults;
        let prefs=ViewPreferences::default();
        let mut cases=Vec::new();
        let mut p=prefs.clone();p.column_order_customized=true;cases.push(p);
        let mut p=prefs.clone();p.auto_name_width=false;cases.push(p);
        let mut p=prefs.clone();p.set_width(Column::Type,prefs.width(Column::Type));cases.push(p);
        // A live resize preview materializes a width in the effective view too.
        let mut p=prefs.clone();p.set_width(Column::Type,78.);cases.push(p);
        for p in cases {
            let mut layout=Layout::new(column_defaults::DIRECTORY,&p,240.,8.);let before=layout.clone();
            assert!(!layout.fit_default_pane(column_defaults::LEGACY,&p,240.,141.,12.5));
            assert_eq!(layout.cells,before.cells);assert_eq!(layout.content_width,before.content_width);
        }
        let mut layout=Layout::new(column_defaults::DIRECTORY,&prefs,240.,8.);let before=layout.cells.clone();
        assert!(!layout.fit_default_pane(column_defaults::DIRECTORY,&prefs,240.,141.,12.5));
        assert_eq!(layout.cells,before,"an unflagged non-legacy stored order is ambiguous");
        let mut recursive=Layout::new(column_defaults::RECURSIVE,&prefs,240.,8.);let before=recursive.cells.clone();
        assert!(!recursive.fit_default_pane(column_defaults::LEGACY,&prefs,240.,141.,12.5));
        assert_eq!(recursive.cells,before);
    }
    #[test]
    fn plain_directory_gives_default_location_space_to_name_but_keeps_manual_widths() {
        let mut p = ViewPreferences::default();
        let cols = [Column::Name, Column::Location, Column::Size];
        let mut layout = Layout::new(&cols, &p, 600., 8.);
        let before = layout.cells[0].1;
        layout.compact_directory_location(&p, 600.);
        assert_eq!(layout.cells[1].1, 80.);
        assert_eq!(layout.cells[0].1, before + 180.);
        assert_eq!(layout.content_width, 600.);
        let mut narrow = Layout::new(&cols, &p, 360., 8.);
        narrow.compact_directory_location(&p, 360.);
        assert_eq!(narrow.content_width, 360.);
        assert_eq!(narrow.cells[0].1, 164.);
        let six = [Column::Name,Column::Location,Column::Type,Column::Size,Column::Modified,Column::Tags];
        let mut normal = Layout::new(&six, &p, 690., 6.);
        normal.compact_directory_location(&p, 690.);
        assert_eq!(normal.content_width, 690.);
        assert_eq!((normal.cells[0].1, normal.cells[5].1), (155., 136.));
        p.set_width(Column::Tags, 176.);
        let mut custom = Layout::new(&six, &p, 690., 6.);
        custom.compact_directory_location(&p, 690.);
        assert_eq!(custom.cells[5].1,176.);
        p.column_widths.clear();
        p.set_width(Column::Location, 240.);
        let mut saved = Layout::new(&cols, &p, 600., 8.);
        let expected = saved.cells.clone(); saved.compact_directory_location(&p, 600.);
        assert_eq!(saved.cells, expected);
        p.column_widths.clear(); p.auto_name_width = false;
        let mut manual = Layout::new(&cols, &p, 600., 8.);
        let expected = manual.cells.clone(); manual.compact_directory_location(&p, 600.);
        assert_eq!(manual.cells, expected);
    }
    #[test]
    fn ordinary_five_columns_reclaim_empty_tags_without_overriding_saved_widths() {
        let cols = [Column::Name, Column::Type, Column::Size, Column::Modified, Column::Tags];
        let mut prefs = ViewPreferences::default();
        let mut layout = Layout::new(&cols, &prefs, 690., 6.);
        let name_before = layout.cells[0].1;
        layout.compact_directory_location(&prefs, 690.);
        assert_eq!(layout.cells[4].1, 136.);
        assert!(layout.cells[0].1 > name_before);
        assert_eq!(layout.content_width, 690.);
        prefs.set_width(Column::Tags, 176.);
        let mut saved = Layout::new(&cols, &prefs, 690., 6.);
        saved.compact_directory_location(&prefs, 690.);
        assert_eq!(saved.cells[4].1, 176.);
        prefs.auto_name_width = false;
        let mut manual = Layout::new(&cols, &prefs, 690., 6.);
        let expected = manual.clone();
        manual.compact_directory_location(&prefs, 690.);
        assert_eq!(manual.cells, expected.cells);
    }
    #[test]
    fn standard_details_keeps_saved_widths_and_narrow_columns_visible() {
        let columns = [Column::Name, Column::Type, Column::Size, Column::Modified];
        let mut prefs = ViewPreferences::default();
        prefs.set_width(Column::Type, 240.);
        for viewport in [360., 900.] {
            let mut layout = Layout::new(&columns, &prefs, viewport, 8.);
            layout.fit_name_minimum(169., viewport, &prefs, 8.);
            assert_eq!(layout.cells.iter().map(|(c, _)| *c).collect::<Vec<_>>(), columns);
            assert_eq!(layout.cells[1].1, 240.);
            assert!(layout.cells[0].1 >= 169.);
            assert!(layout.cells[2].1 >= prefs.width(Column::Size));
            assert!(layout.cells[3].1 >= prefs.width(Column::Modified));
        }
        prefs.auto_name_width = false;
        let manual = Layout::new(&columns, &prefs, 900., 8.);
        assert!(manual.cells.iter().all(|(column, width)| *width == prefs.width(*column)));
    }
    #[test]
    fn narrow_auto_width_reclaims_only_default_paths_and_never_hides_columns() {
        let mut prefs=ViewPreferences::default();
        let columns=[Column::Name,Column::Location,Column::Size];
        let mut layout=Layout::new(&columns,&prefs,420.,8.);
        layout.fit_name_minimum(135.,420.,&prefs,8.);
        assert_eq!(layout.cells,vec![(Column::Name,135.),(Column::Location,169.),(Column::Size,88.)]);
        assert_eq!(layout.content_width,420.);
        prefs.set_width(Column::Location,260.);
        let mut fixed=Layout::new(&columns,&prefs,420.,8.);
        fixed.fit_name_minimum(135.,420.,&prefs,8.);
        assert_eq!(fixed.cells[1].1,260.);
        assert!(fixed.content_width>420.);
    }
    #[test]
    fn header_and_rows_share_order_and_overflow_width() {
        let p = ViewPreferences::default();
        let cols = [Column::Size, Column::Name, Column::FullPath];
        let narrow = Layout::new(&cols, &p, 220., 8.);
        assert_eq!(
            narrow.cells,
            vec![
                (Column::Size, 88.),
                (Column::Name, 96.),
                (Column::FullPath, 360.)
            ]
        );
        assert_eq!(narrow.content_width, 572.);
        let wide = Layout::new(&cols, &p, 900., 8.);
        assert_eq!(wide.content_width, 900.);
        assert_eq!(wide.cells[1].1, 424.);
    }
    #[test]
    fn missing_name_and_duplicates_are_bounded() {
        let p = ViewPreferences::default();
        let layout = Layout::new(&[Column::Size, Column::Size], &p, f32::NAN, f32::INFINITY);
        assert_eq!(layout.cells, vec![(Column::Name, 96.), (Column::Size, 88.)]);
        assert!(layout.content_width.is_finite());
    }
    #[test]
    fn readable_sizes_keep_zero_and_binary_unit_boundaries() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1 KB"),
            (1536, "1.5 KB"),
            (10240, "10 KB"),
            (1048576, "1 MB"),
        ] {
            assert_eq!(format_size(bytes), expected);
        }
        assert!(!format_size(u64::MAX).contains("inf"));
    }
}


#[cfg(test)]
mod snapshot_display_tests {
    use super::*;
    use fm_contracts::{EntryDetails,EntryVerification,FileId,LocatedFile};
    #[test]
    fn native_snapshot_dates_and_sizes_do_not_flash_when_handle_verification_completes() {
        let pending=Entry {file:LocatedFile{path:"C:/owned-date-display/file.txt".into(),id:FileId{volume:1,object:4}},
            name:"file.txt".into(),is_dir:false,is_link:false,size:12345,modified_ms:1_600_000_000_000,
            details:EntryDetails{verification:EntryVerification::DirectorySnapshot,attributes:Some(32),
                created_ms:Some(1_500_000_000_000),accessed_ms:Some(1_600_000_000_000),..Default::default()}};
        let mut verified=pending.clone();verified.details.verification=EntryVerification::HandleVerified;
        for column in [Column::Size,Column::Modified,Column::Created,Column::Accessed,Column::Attributes] {
            assert_eq!(text(&pending,column),text(&verified,column),"{column:?}");
        }
    }
}


#[cfg(test)] mod search_table_projection {
    use super::*;
    use fm_settings::view_preferences::{ViewPreferences,column_defaults};
    fn ids(l:&Layout)->Vec<Column>{l.cells.iter().map(|c|c.0).collect()}
    #[test] fn ordinary_defaults_plus_address_immediately_after_name() {
        let p=ViewPreferences::default();let d=Layout::new(column_defaults::DIRECTORY,&p,820.,8.);
        let s=Layout::for_search(column_defaults::DIRECTORY,&p,820.,8.);
        assert_eq!(&ids(&s)[..2], &[Column::Name, Column::Location]);
        assert_eq!(ids(&s).into_iter().filter(|c|*c!=Column::Location).collect::<Vec<_>>(),ids(&d));
        // Location has a real column. Its width can come out of the automatic
        // name budget, but never out of a manually sized column or the minimum.
        let location = s.cells[1].1;
        assert_eq!(location, p.width(Column::Location));
        assert!(s.cells[0].1 >= (d.cells[0].1 - location).max(96.));
        let occupied = s.cells.iter().map(|cell| cell.1).sum::<f32>() + s.left + s.right;
        assert_eq!(s.content_width, occupied);
        assert!(occupied >= 820.);
    }
    #[test]
    fn search_widths_leave_room_for_names_without_cropping_dates_or_losing_columns() {
        let view = ViewPreferences::default();
        let mut previous: f32 = 0.;
        for width in [400., 820., 876., 920., 1120., 1440., 1920.] {
            let mut layout = Layout::for_search(column_defaults::DIRECTORY, &view, width, 8.);
            layout.fit_name_minimum(133., width, &view, 8.);
            layout.fit_search_defaults(column_defaults::LEGACY, &view, width, 133., 12.);
            assert_eq!(layout.cells.len(), 7);
            assert!(layout.cells[0].1 >= previous.max(181.));
            assert!(layout.cells[1].1 >= 144.);
            assert!(layout.cells[4].1 >= 148. && layout.cells[5].1 >= 148.);
            if width >= 876. { assert_eq!(layout.content_width, width); }
            previous = layout.cells[0].1;
        }
    }
    #[test]
    fn default_window_fits_search_metadata_with_fractional_text_metrics() {
        let view = ViewPreferences::default();
        let width = 876.;
        let mut layout = Layout::for_search(column_defaults::DIRECTORY, &view, width, 8.);
        layout.fit_search_defaults(column_defaults::LEGACY, &view, width, 133., 12.5);
        assert!((layout.content_width - width).abs() < 0.01);
        assert!(layout.cells[0].1 >= 183. && layout.cells[1].1 >= 144.);
        assert!(layout.cells[4].1 >= 148. && layout.cells[5].1 >= 148.);
    }

    #[test]
    fn large_directory_text_balances_dates_badge_and_tags_without_changing_user_widths() {
        let mut view = ViewPreferences::default();
        let mut layout = Layout::new(column_defaults::DIRECTORY, &view, 876., 8.);
        layout.compact_directory_location(&view, 876.);
        let old = layout.cells.clone();
        layout.fit_directory_text(column_defaults::LEGACY, &view, 876., 133., 12.5, 76.);
        assert_eq!(layout.cells, old);
        for width in [600., 876., 1014., 1440.] {
            layout.fit_directory_text(column_defaults::LEGACY, &view, width, 178., 17.5, 118.);
            assert!(layout.cells[0].1 >= 178. && layout.cells[1].1 >= 118.);
            assert!(layout.cells[3].1 >= 211. && layout.cells[3].1 == layout.cells[4].1);
            assert!(layout.cells[5].1 >= 90.);
            assert!(width < 1014. || (layout.content_width - width).abs() < 0.01);
        }
        view.set_width(Column::Type, 102.);
        let mut custom = Layout::new(column_defaults::DIRECTORY, &view, 876., 8.);
        let old = custom.cells.clone();
        custom.fit_directory_text(column_defaults::LEGACY, &view, 876., 178., 17.5, 118.);
        assert_eq!(custom.cells, old);
    }

    #[test]
    fn saved_column_choices_and_large_text_are_respected() {
        let mut view = ViewPreferences::default();
        let mut layout = Layout::for_search(column_defaults::DIRECTORY, &view, 700., 8.);
        layout.fit_search_defaults(column_defaults::LEGACY, &view, 700., 155., 18.);
        assert!(layout.cells[0].1 >= 227. && layout.cells[4].1 >= 222.);
        assert!(layout.content_width > 700.);
        for choice in 0..3 {
            view = ViewPreferences::default();
            match choice {
                0 => view.column_order_customized = true,
                1 => { view.set_width(Column::Size, 133.); }
                _ => view.auto_name_width = false,
            }
            let mut layout = Layout::for_search(column_defaults::DIRECTORY, &view, 860., 8.);
            let cells = layout.cells.clone();
            layout.fit_search_defaults(column_defaults::LEGACY, &view, 860., 133., 12.);
            assert_eq!(layout.cells, cells);
        }
    }
    #[test] fn local_column_choices_survive_search_without_mutation() {
        let mut p=ViewPreferences::default();p.set_width(Column::Location,233.);
        let ordinary=[Column::Size,Column::Location,Column::Name,Column::Tags];
        let s=Layout::for_search(&ordinary,&p,640.,8.);
        assert_eq!(ids(&s),ordinary);
        assert_eq!(s.cells[1].1,233.);
    }
    #[test] fn a_missing_name_is_repaired_before_address_with_no_duplicate_address() {
        let s=Layout::for_search(&[Column::Location,Column::Type,Column::Location],&Default::default(),600.,8.);
        assert_eq!(ids(&s),[Column::Name,Column::Location,Column::Type]);
    }
}
