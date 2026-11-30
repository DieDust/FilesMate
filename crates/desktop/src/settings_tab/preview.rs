//! Demo data rendered by the real directory row and preview text presenters.
//! The unpublished semantic frame and read-only row path have no file commands.
use crate::{Browser, columns, semantic, ui_style, views};
use crate::shared_preferences::skin_editor::{PreviewSlots, preview::{SharedPreview, DirectoryRenderer}};
use std::{cell::RefCell, rc::Rc};
use fm_contracts::{DirectoryRow, Entry, EntryDetails, FileId, LoadState, LocatedFile, RowId, ThemeSnapshot, TreeLines};
use fm_settings::{Column, view_preferences::ViewMode};
use gpui::{prelude::*, *};

/// Shared chrome, menu and information renderer. The callback holds only a freshly
/// built read-only element, never a Browser entity or file-operation capability.
pub(crate) struct PreviewState {
    shared: SharedPreview,
    directory: Rc<RefCell<Option<AnyElement>>>,
}
impl PreviewState {
    pub(crate) fn new(theme: Entity<ThemeSnapshot>, cx: &mut App) -> Self {
        let directory = Rc::new(RefCell::new(None));
        let slot = directory.clone();
        let renderer: DirectoryRenderer = Rc::new(move |_, _, _| slot.borrow_mut().take()
            .unwrap_or_else(|| div().into_any_element()));
        Self { shared: SharedPreview::new(theme, Some(renderer), cx), directory }
    }
    pub(crate) fn configure(&self, p: fm_settings::Preferences, viewport: Size<Pixels>) { self.shared.configure(p, viewport); }
    pub(crate) fn slots(&self, directory: AnyElement, frame: &semantic::Frame, cx: &mut App) -> PreviewSlots {
        self.slots_scaled(directory, frame, 1., cx)
    }
    pub(crate) fn slots_scaled(&self, directory: AnyElement, frame: &semantic::Frame, scale: f32, cx: &mut App) -> PreviewSlots {
        self.directory.replace(Some(directory));
        self.shared.slots_scaled(frame, scale, cx)
    }
    pub(crate) fn overview_scaled(&self, directory: AnyElement, frame: &semantic::Frame, scale: f32, width: f32, cx: &mut App) -> AnyElement {
        self.directory.replace(Some(directory));
        self.shared.overview_scaled(frame, scale, width, cx)
    }
}

fn make_sample(index: usize, language: fm_settings::localization::Language) -> DirectoryRow {
    use fm_settings::localization::text;
    let (key, directory, bytes) = [
        ("工作资料", true, 0), ("会议记录", true, 0), ("项目方案", true, 0),
        ("工作总结.docx", false, 24576), ("设计稿.png", false, 1835008),
        ("产品手册.pdf", false, 65536), ("任务清单.xlsx", false, 2048),
    ][index];
    let name = text(language, key);
    DirectoryRow { tree_lines: None, id: RowId(index as i64 + 1),
        entry: Entry { details: EntryDetails::default(),
            file: LocatedFile { id: FileId { volume: 0, object: index as u64 + 1 }, path: std::path::PathBuf::from(text(language, "示例资料")).join(name) },
            name: name.into(), is_dir: directory, is_link: false, size: bytes, modified_ms: 1791873000000 },
        depth: 0, expanded: false, selected: index == 0, available: true, state: LoadState::Complete }
}

pub(super) fn sample_rows(language: fm_settings::localization::Language) -> &'static [DirectoryRow; 7] {
    use std::sync::OnceLock;
    static ROWS: [OnceLock<[DirectoryRow; 7]>; 4] = [const { OnceLock::new() }; 4];
    ROWS[language as usize].get_or_init(|| std::array::from_fn(|index| make_sample(index, language)))
}

fn sample(index: usize, tree: bool) -> DirectoryRow {
    let mut row = sample_rows(fm_settings::localization::current())[index].clone();
    if tree {
        let (depth, continues, children) = [
            (0, 0, true), (1, 1, false), (1, 0, true), (2, 2, false),
            (2, 2, false), (2, 2, false), (2, 0, false),
        ][index];
        row.depth = depth;
        row.expanded = children;
        row.tree_lines = Some(TreeLines::new(continues, children));
    }
    row
}

impl Browser {
    pub(crate) fn settings_demo_rows(&self, mode: ViewMode, width: f32, tree: bool,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        self.settings_demo_rows_with_theme(mode, width, tree, &t, frame, cx)
    }
    pub(crate) fn settings_demo_rows_with_theme(&self, mode: ViewMode, width: f32, tree: bool,
        t: &ThemeSnapshot, frame: &semantic::Frame, cx: &mut Context<Self>) -> Div {
        let mut prefs = self.preferences.read(cx).prefs.clone();
        prefs.view.mode = mode;
        prefs.view.icon_size = fm_settings::view_preferences::IconSize::ALL[0];
        let mut g = views::geometry_for(&prefs, &t, width);
        let layout = columns::Layout::new(&prefs.columns, &prefs.view, width, t.gap);
        let mut body = div().w(px(width)).max_w_full().min_w_0().overflow_hidden().flex().flex_col();
        if mode == ViewMode::Details {
            body = body.child(views::presentation::header_frame(&layout, t).children(layout.cells.iter().map(|(column, w)|
                div().w(px(*w)).flex_none().min_w_0().overflow_hidden()
                    .when(*column == Column::Name, |d| d.pl(px(views::presentation::name_leading(&layout, t))))
                    .when(*column != Column::Name, |d| d.px(px(t.gap)))
                    .when(*column == Column::Size, |d| d.text_right())
                    .child(fm_settings::localization::tr(column.label())))));
        }
        let mut rows = div().w_full().min_w_0().flex().when(mode == ViewMode::Icons, |d| d.flex_wrap())
            .when(mode != ViewMode::Icons, |d| d.flex_col());
        for index in 0..if mode == ViewMode::Icons { 4 } else { 7 } {
            let row = sample(index, tree);
            if mode == ViewMode::Icons { g.item_width = (width / 2.).floor(); }
            let w = if mode == ViewMode::Icons { g.item_width } else { width };
            let content = self.view_settings_demo_row(index, &row, g, &layout, t, frame, cx);
            rows = rows.child(views::presentation::row_frame(g, &layout)
                .child(views::presentation::row_highlight(index, row.selected, prefs.view.alternating_rows, g, &layout, t)).child(content));
        }
        body.child(rows)
    }

}

impl Browser {
    pub(crate) fn settings_production_thumbnail(&self, scene: crate::chrome_ui::preview::Scene,
        theme: &ThemeSnapshot, width: f32, viewport: Size<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let source_width = f32::from(viewport.width).max(160.);
        let scale = (width / source_width).clamp(0.05, 1.);
        let frame = crate::semantic::frame(self.accessibility_epoch, theme.clone());
        let content_width = crate::shared_preferences::skin_editor::preview::directory_width_with_theme(width, scale, theme);
        let content = self.settings_demo_rows_with_theme(self.preferences.read(cx).prefs.view.mode, content_width, false, theme, &frame, cx);
        let shell = crate::chrome_ui::preview::window(theme.clone(), self.preferences.read(cx).prefs.clone(), scene, content.into_any_element());
        crate::shared_preferences::skin_editor::scaled::preview(shell, scale, f32::from(viewport.height) * scale).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::sample_rows;
    use fm_settings::localization::Language;

    #[test]
    fn appearance_samples_follow_each_language_in_the_same_process() {
        for (language, folder, document) in [
            (Language::ZhCn, "工作资料", "工作总结.docx"),
            (Language::En, "Work files", "Work summary.docx"),
            (Language::Ja, "仕事の資料", "業務報告.docx"),
            (Language::ZhTw, "工作資料", "工作總結.docx"),
            (Language::En, "Work files", "Work summary.docx"),
        ] {
            let samples = sample_rows(language);
            assert_eq!(samples[0].entry.name, folder);
            assert_eq!(samples[3].entry.name, document);
            assert_eq!(samples[3].entry.file.path.file_name().unwrap(), document);
        }
    }
}
