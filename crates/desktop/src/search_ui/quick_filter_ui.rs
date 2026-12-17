//! Direct quick-search filters. Advanced editors keep the original draft/apply transaction.
use super::*;
use super::quick_filters::{Change, Geometry, DATES, FORMATS, SIZES};

impl SearchPanel {
    fn filter_geometry(&self, m: Metrics, cx: &App) -> Geometry {
        let font = self.theme.read(cx).details_font_size;
        // Reserve label room before selecting complete rows; do not shrink localized text.
        let label_units = std::iter::once("全部类型")
            .chain(FORMATS.into_iter().chain(DATES).chain(SIZES).map(|(label, _)| label))
            .map(|key| fm_settings::localization::tr(key).chars()
                .map(|ch| if ch.is_ascii() { 0.6 } else { 1. }).sum::<f32>())
            .fold(0., f32::max);
        Geometry::new(m.viewport_width, font, m.control, m.gap)
            .with_card_min(label_units * font + m.gap * 2. + 2.)
    }
    pub(super) fn quick_summary_height(&self, m: Metrics, cx: &App) -> f32 {
        if self.popup.is_none() && quick_filters::count(&self.snapshot(cx)) > 0 { m.control + m.gap / 2. } else { 0. }
    }
    fn header_title(&self) -> &'static str {
        fm_settings::localization::tr(if self.quick_filter_advanced { "高级筛选" } else { "常用筛选" })
    }

    fn header_extra(&self, summary: &str, m: Metrics, w: &Window, cx: &App) -> f32 {
        let t = self.theme.read(cx);
        let font_size = px(t.details_font_size);
        // The shell uses two 1.25-gap insets, two panel paddings, and a 1px border.
        let room = (m.viewport_width - 4.5 * m.gap - 2.).max(1.);
        let text_run = |text: &str, weight| TextRun {
            len: text.len(), font: Font { weight, ..ui_style::font(t) }, color: rgb(t.text).into(),
            background_color: None, underline: None, strikethrough: None,
        };
        let measure = |text: &str, weight| f32::from(w.text_system().shape_line(
            text.to_owned().into(), font_size, &[text_run(text, weight)], None).width).ceil();
        if summary.is_empty() || measure(self.header_title(), FontWeight::SEMIBOLD)
            + measure(fm_settings::localization::tr("完成"), FontWeight::NORMAL)
            + measure(fm_settings::localization::tr("清空"), FontWeight::NORMAL)
            + 7. * m.gap + 4. + measure(summary, FontWeight::NORMAL) <= room { return 0.; }
        let line = px((t.details_font_size * 1.5).ceil());
        let height = w.text_system().shape_text(summary.to_owned().into(), font_size,
            &[text_run(summary, FontWeight::NORMAL)], Some(px(room)), None)
            .map(|lines| lines.iter().map(|l| f32::from(l.size(line).height)).sum::<f32>())
            .unwrap_or(f32::from(line));
        height.ceil() + m.gap / 2.
    }

    pub(super) fn quick_filter_height(&self, m: Metrics, summary: &str, w: &Window, cx: &App) -> f32 {
        let g = self.filter_geometry(m, cx);
        g.common_height(!self.notice.is_empty())
            + self.header_extra(summary, m, w, cx)
            + m.gap / 2. // spacing between the query and the filter panel
    }
    pub(super) fn apply_quick_filter(&mut self, change: Change, cx: &mut Context<Self>) {
        // Call the existing IME gate before touching any draft/input. No new IME path.
        if self.composing(cx) { return; }
        let reopen = self.popup == Some(Flyout::Matching);
        let advanced = self.quick_filter_advanced;
        let offset = self.popup_scroll.offset();
        let mut saved = self.snapshot(cx);
        if let Err(error)=quick_filters::apply(&mut saved,change,&self.categories) {
            self.notice=error.to_string();cx.notify();return;
        }
        // Change only the requested group: an unrelated incomplete field keeps its raw text.
        match change {
            Change::ClearAll=>self.restore_draft(saved,false,cx),
            Change::Clear(group)=>self.clear_editor_group(group,cx),
            Change::Date(_)=>self.sync_date_fields(&saved.query.conditions.modified,cx),
            Change::Size(_)=>self.sync_size_fields(&saved.query.conditions.size,cx),
            _=>self.install_facets(saved,cx),
        }
        self.stage_or_submit(cx);
        if self.notice.is_empty() {
            if reopen {
                self.quick_filter_advanced = advanced;
                self.popup_scroll.set_offset(offset);
                self.pending_focus = Some(change.focus_key());
            } else {
                self.pending_focus = Some("search-trigger-matching".into());
            }
        }
        cx.notify();
    }
    pub(super) fn quick_filter_header(&mut self, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        let hint = fm_settings::localization::tr("点选即生效").to_owned();
        let hint_theme = t.clone();
        let extra = self.header_extra(&self.quick_result_summary, m, w, cx);
        let heading = div().id("quick-filter-heading").min_w_0().truncate()
            .font_weight(FontWeight::SEMIBOLD).child(self.header_title())
            .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into());
        let heading = if let Some(frame) = &self.frame {
            crate::semantic::element(heading, 54766, 54100,
                fm_platform_windows::accessibility::Role::Label, self.header_title(), None, None, frame)
                .into_any_element()
        } else {
            heading.into_any_element()
        };
        let count = div().min_w_0().text_color(rgb(t.muted))
            .line_height(px((t.details_font_size * 1.5).ceil())).child(self.quick_result_summary.clone());
        let inactive = quick_filters::count(&self.snapshot(cx)) == 0;
        let clear = self.button("quick-filter-reset", fm_settings::localization::tr("清空"),
            Action::QuickFilter(Change::ClearAll), false, Kind::Quiet, inactive, Some(Flyout::Matching), m, w, cx);
        let done = self.button("quick-filter-done", fm_settings::localization::tr("完成"),
            Action::QuickFilterDone, false, Kind::Primary, false, Some(Flyout::Matching), m, w, cx);
        let actions = div().flex_none().flex().items_center().gap(px(m.gap / 2.)).child(clear).child(done);
        let row = div().h(px(m.control)).flex_shrink_0().flex().items_center().gap(px(m.gap)).child(heading);
        if extra == 0. {
            row.child(count.flex_1().text_right()).child(actions)
        } else {
            div().h(px(m.control + extra)).flex_shrink_0().flex().flex_col().gap(px(m.gap / 2.))
                .child(row.justify_between().child(actions)).child(count.w_full())
        }
    }
    fn choice_grid(choices: Vec<AnyElement>, g: Geometry, columns: usize) -> Div {
        let mut grid = div().flex().flex_col().gap(px(g.gap / 2.)).min_w_0();
        let mut items = choices.into_iter();
        loop {
            let batch: Vec<_> = items.by_ref().take(columns).collect();
            if batch.is_empty() { break; }
            // All groups share tracks. An incomplete last row leaves only empty space,
            // never stretched cards or invisible clickable placeholders.
            grid = grid.child(div().h(px(g.row)).flex_shrink_0().grid().grid_cols(columns as u16)
                .gap(px(g.gap / 2.)).children(batch));
        }
        grid
    }

    fn quick_filter_group(title: &'static str, choices: Vec<AnyElement>, g: Geometry, label_color: u32) -> Div {
        let grid = Self::choice_grid(choices, g, g.columns()).flex_1();
        div().min_w_0().flex_shrink_0().flex().gap(px(g.gap))
            .when(g.stacked, |d| d.flex_col().gap(px(g.gap / 2.)))
            .child(div().flex_shrink_0().font_weight(FontWeight::MEDIUM)
                .when(g.stacked, |d| d.h(px(g.line)).line_height(px(g.line)))
                .when(!g.stacked, |d| d.w(px(g.label_width)).h(px(g.row)).flex().items_center())
                .text_color(rgb(label_color)).truncate().child(fm_settings::localization::tr(title)))
            .child(grid)
    }
    pub(super) fn quick_filter_body(&mut self, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme.read(cx).clone();
        let g = self.filter_geometry(m, cx);
        let saved = self.snapshot(cx);
        let mut body = div().flex().flex_col().gap(px(m.gap / 2.));
        let mut formats = vec![self.button("quick-filter-any-type", fm_settings::localization::tr("全部类型"),
            Action::QuickFilter(Change::Clear(Flyout::Type)), saved.category_id == "All" && saved.query.conditions.extensions.is_empty(),
            Kind::QuickChoice, false, Some(Flyout::Matching), m, w, cx)];
        for (i, (label, extensions)) in FORMATS.into_iter().enumerate() {
            formats.push(self.button(&format!("quick-filter-format-{i}"), fm_settings::localization::tr(label),
                Action::QuickFilter(Change::Format(i)), format_selected(&saved.query.conditions.extensions, extensions),
                Kind::QuickChoice, false, Some(Flyout::Matching), m, w, cx));
        }
        let dates = DATES.into_iter().enumerate().map(|(i,(label,value))| self.button(
            &format!("quick-filter-date-{i}"), fm_settings::localization::tr(label), Action::QuickFilter(Change::Date(i)),
            saved.query.conditions.modified == value, Kind::QuickChoice, false, Some(Flyout::Matching), m, w, cx)).collect();
        let sizes = SIZES.into_iter().enumerate().map(|(i,(label,value))| self.button(
            &format!("quick-filter-size-{i}"), fm_settings::localization::tr(label), Action::QuickFilter(Change::Size(i)),
            saved.query.conditions.size == value, Kind::QuickChoice, false, Some(Flyout::Matching), m, w, cx)).collect();
        let advanced = div().h(px(m.control)).flex_none().flex().items_center().child(self.button(
            "quick-filter-advanced", fm_settings::localization::tr("高级筛选"),
            Action::QuickFilterAdvanced, false, Kind::Quiet, false, Some(Flyout::Matching), m, w, cx));
        body = body.child(Self::quick_filter_group("文件格式", formats, g, t.muted))
            .child(Self::quick_filter_group("修改日期", dates, g, t.muted))
            .child(Self::quick_filter_group("大小", sizes, g, t.muted))
            .child(advanced);
        if !self.notice.is_empty() {
            let hint = fm_settings::localization::validation_error(&self.notice);
            let hint_theme = t.clone();
            body = body.child(div().id("quick-filter-error").h(px(g.line * 2.)).flex_shrink_0().line_clamp(2)
                .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
                .text_color(rgb(t.danger)).child(fm_settings::localization::validation_error(&self.notice)));
        }
        body
    }
    /// Use the same category names, custom suffixes and date presets on every result surface.
    pub(super) fn active_filter_parts(&self, saved: &SavedSearch) -> Vec<(String, String, Change)> {
        let c = &saved.query.conditions;
        let mut parts: Vec<(String, String, Change)> = Vec::new();
        if saved.category_id != "All" || !c.extensions.is_empty() {
            let category = self.categories.iter().find(|v| v.id == saved.category_id)
                .map(fm_settings::localization::category_name).unwrap_or(&saved.category_id);
            let suffixes = c.extensions.split(';').map(|ext| ext.trim().to_uppercase()).collect::<Vec<_>>().join(" / ");
            let (key, value) = if c.extensions.is_empty() { ("文件类型", category.to_owned()) }
                else if saved.category_id == "All" { ("扩展名", suffixes) }
                else { ("文件类型", format!("{category} · {suffixes}")) };
            parts.push(("type".into(),format!("{}  {value}",fm_settings::localization::tr(key)),Change::Clear(Flyout::Type)));
        }
        for (id, label, value, group) in [("date","修改日期",&c.modified,Flyout::Date),("size","大小",&c.size,Flyout::Size),
            ("folder","附加目录条件",&c.folder,Flyout::Scope)] {
            if !value.is_empty() {
                let display = DATES.into_iter().chain(SIZES).chain([("昨天","yesterday"),("最近90天","90days"),("> 1 GB",">1gb")]).find(|(_, v)| *v == value.as_str())
                    .map(|(name,_)| fm_settings::localization::tr(name).to_owned()).unwrap_or_else(|| value.clone());
                parts.push((id.into(),format!("{}: {display}",fm_settings::localization::tr(label)),Change::Clear(group)));
            }
        }
        for (id, label, enabled) in [("case","区分大小写",saved.query.flags.match_case),("path","匹配完整路径",saved.query.flags.match_path),
            ("regex","正则表达式",saved.query.flags.regex),("extended","增强语法",saved.query.flags.extended)] {
            if enabled { parts.push((id.into(),fm_settings::localization::tr(label).into(),Change::Flag(id))); }
        }
        parts
    }

    pub(super) fn quick_filter_summary(&mut self, m: Metrics, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let saved = self.snapshot(cx);
        let parts = self.active_filter_parts(&saved);
        let mut chips = div().id("quick-filter-active-strip").flex_1().min_w_0().flex().items_center()
            .gap(px(m.gap / 2.)).overflow_x_scroll().track_scroll(&self.quick_filter_scroll);
        for (id,label,change) in parts {
            chips = chips.child(div().flex_shrink_0().max_w(px(220.)).child(self.button(
                &format!("quick-filter-clear-{id}"), &label, Action::QuickFilter(change), false,
                Kind::Quiet, false, self.popup, m, w, cx)));
        }
        div().h(px(m.control)).flex_shrink_0().min_w_0().flex().items_center().gap(px(m.gap / 2.))
            .child(chips).child(self.button("quick-filter-reset",fm_settings::localization::tr("清除全部筛选"),
                Action::QuickFilter(Change::ClearAll),false,Kind::Quiet,false,self.popup,m,w,cx))
    }
}
