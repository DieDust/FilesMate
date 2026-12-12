//! Search surface presentation and submission gating; no index, preference or command copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Surface {
    #[default]
    Local,
    /// A dedicated search tab; it shares controls with Local, not its directory session.
    Page,
    Quick,
}
pub const CONTROLS_SEMANTIC_ROOT: u64 = 54100;
pub(super) const QUICK_APP_SLOTS: usize = 3;
/// Page controls live in the always-painted header. Its empty body may have no bounds.
pub fn structured_body_semantic_root(surface: Surface) -> u64 {
    if surface == Surface::Page { 55240 } else { CONTROLS_SEMANTIC_ROOT }
}
#[cfg(test)]
mod header_semantic_tests {
    use super::*;
    #[test]
    fn empty_search_body_does_not_own_header_query_or_actions() {
        let body = structured_body_semantic_root(Surface::Page);
        assert_ne!(body, CONTROLS_SEMANTIC_ROOT);
        // Publication must stay closed over parents even when the zero-height body is omitted.
        let nodes = [(1, 1), (CONTROLS_SEMANTIC_ROOT, 1),
            (native_id("field-query", None).unwrap(), CONTROLS_SEMANTIC_ROOT),
            (native_id("search-submit", None).unwrap(), CONTROLS_SEMANTIC_ROOT)];
        assert!(nodes.iter().all(|(_, parent)| nodes.iter().any(|(id, _)| id == parent)));
        assert!(nodes.iter().all(|(id, _)| *id != body));
        assert_eq!(structured_body_semantic_root(Surface::Local), CONTROLS_SEMANTIC_ROOT);
        assert_eq!(structured_body_semantic_root(Surface::Quick), CONTROLS_SEMANTIC_ROOT);
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flyout {
    Scope,
    Type,
    Categories,
    Size,
    Date,
    Matching,
    Sort,
    History,
    Suggestions,
}
impl Flyout {
    pub fn key(self) -> &'static str {
        match self {
            Self::Scope => "scope",
            Self::Type => "type",
            Self::Categories => "categories",
            Self::Size => "size",
            Self::Date => "date",
            Self::Matching => "matching",
            Self::Sort => "sort",
            Self::History => "history",
            Self::Suggestions => "suggestions",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Scope => fm_settings::localization::tr("搜索范围"),
            Self::Type => fm_settings::localization::tr("文件类型"),
            Self::Categories => fm_settings::localization::tr("分类"),
            Self::Size => fm_settings::localization::tr("大小"),
            Self::Date => fm_settings::localization::tr("修改日期"),
            Self::Matching => fm_settings::localization::tr("筛选"),
            Self::Sort => fm_settings::localization::tr("排序"),
            Self::History => fm_settings::localization::tr("查询历史"),
            Self::Suggestions => fm_settings::localization::tr("查询建议"),
        }
    }
    pub fn reference_width(self) -> f32 {
        match self {
            Self::Scope | Self::Size => 332.,
            Self::Type | Self::Categories | Self::Date => 348.,
            Self::Matching => 520.,
            _ => 316.,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub control: f32,
    pub filter: f32,
    pub gap: f32,
    pub popup_height: f32,
    pub viewport_width: f32,
    pub narrow: bool,
    pub format_columns: usize,
}
pub fn metrics(width: f32, height: f32, control: f32, input: f32, gap: f32) -> Metrics {
    let width = if width.is_finite() {
        width.max(160.)
    } else {
        620.
    };
    let height = if height.is_finite() {
        height.max(160.)
    } else {
        500.
    };
    let control = if control.is_finite() {
        control.max(1.)
    } else {
        32.
    };
    let input = if input.is_finite() {
        input.max(control)
    } else {
        control + 4.
    };
    let gap = if gap.is_finite() { gap.max(4.) } else { 8. };
    let filter = (control - 4.).max(28.);
    let popup_height = (height - input - filter - gap * 5.).clamp(60., 420.);
    let format_width = (width - gap * 6. - 2.).min(314.).max(80.);
    Metrics {
        control,
        filter,
        gap,
        popup_height,
        viewport_width: width,
        narrow: width < 480.,
        format_columns: ((format_width + gap / 2.) / (68. + gap / 2.))
            .floor()
            .clamp(1., 4.) as usize,
    }
}
impl Metrics {
    pub fn preset_width(self, popup: Flyout) -> f32 {
        ((self.popup_width(popup) - self.gap * 4.75 - 2.) / 2.).max(24.)
    }
    pub fn popup_width(self, popup: Flyout) -> f32 {
        popup
            .reference_width()
            .min((self.viewport_width - self.gap * 2.).max(80.))
    }
}
/// Notifications include cursor/focus changes. Only text/IME transitions schedule a query.
#[derive(Clone, Debug, Default)]
pub struct QueryGate {
    text: String,
    marked: bool,
    ticket: u64,
}
impl QueryGate {
    pub const DELAY_MS: u64 = 250;
    pub fn reset(&mut self, text: &str, marked: bool) {
        self.text = text.into();
        self.marked = marked;
        self.invalidate();
    }
    pub fn revision(&self)->u64 {self.ticket}
    pub fn invalidate(&mut self) {
        self.ticket = self.ticket.saturating_add(1);
    }
    pub fn observe(&mut self, text: &str, marked: bool) -> Option<u64> {
        if self.text == text && self.marked == marked {
            return None;
        }
        self.reschedule(text, marked)
    }
    /// Restart a paused keyword after cancelling a filter draft, including unchanged text.
    pub fn reschedule(&mut self, text: &str, marked: bool) -> Option<u64> {
        self.text = text.into();
        self.marked = marked;
        // Exhaustion disables debounce until the owning entity is replaced.
        self.ticket = self.ticket.checked_add(1)?;
        (!marked).then_some(self.ticket)
    }
    pub fn ready(&self, ticket: u64, text: &str, marked: bool) -> bool {
        self.ticket != u64::MAX
            && self.ticket == ticket
            && self.text == text
            && !marked
            && !self.marked
    }
    /// A units/mode change with the same valid expression needs no new delivery.
    /// Pending or not-yet-observed edits still go through the normal submit path.
    pub fn retarget_presentation(&mut self, before: &str, after: &str, marked: bool, pending: bool) -> bool {
        if pending || !self.ready(self.ticket, before, marked) { return false; }
        self.reset(after, marked);
        true
    }
}
#[cfg(test)]
mod presentation_edit_tests {
    use super::*;
    #[test]
    fn unchanged_expression_mode_keeps_known_delivery_and_rejects_old_timer() {
        let mut gate=QueryGate::default();gate.reset("empty|single",false);
        let prior=gate.revision();
        assert!(gate.retarget_presentation("empty|single","empty|range",false,false));
        assert!(!gate.ready(prior,"empty|single",false));
        assert_eq!(gate.observe("empty|range",false),None);
    }
    #[test]
    fn presentation_change_does_not_swallow_pending_unobserved_or_ime_edits() {
        let mut gate=QueryGate::default();let ticket=gate.observe("min=1|MiB",false).unwrap();
        assert!(!gate.retarget_presentation("min=1|MiB","min=1|MiB|maxunit=GiB",false,true));
        assert!(gate.ready(ticket,"min=1|MiB",false));
        assert!(!gate.retarget_presentation("min=2|MiB","min=2|MiB|maxunit=GiB",false,false));
        assert!(!gate.retarget_presentation("min=1|MiB","min=1|MiB|maxunit=GiB",true,false));
        assert!(gate.ready(ticket,"min=1|MiB",false));
    }
}
pub fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
pub fn scope_label(id: &str) -> &'static str {
    match id {
        "directory" => fm_settings::localization::tr("当前文件夹"),
        "subtree" => fm_settings::localization::tr("当前文件夹及子文件夹"),
        _ => fm_settings::localization::tr("全局"),
    }
}
pub fn native_id(key: &str, category_index: Option<usize>) -> Option<u64> {
    let fixed = match key {
        "search-scoped-body" => 54798,
        "quick-clear-folder" => 54799,
        "quick-filter-done" => 55100,
        "quick-filter-advanced" => 55101,
        "quick-filter-back" => 55102,
        "quick-filter-reset" => 55103,
        "quick-filter-any-type" => 55104,
        "quick-filter-clear-type" => 55140,
        "quick-filter-clear-date" => 55141,
        "quick-filter-clear-size" => 55142,
        "quick-filter-clear-folder" => 55143,
        "quick-filter-clear-case" => 55144,
        "quick-filter-clear-path" => 55145,
        "quick-filter-clear-regex" => 55146,
        "quick-filter-clear-extended" => 55147,
        "field-query" => 54102,
        "search-submit" => 54120,
        "search-cancel" => 54121,
        "search-reset" => 54122,
        "search-clear-query" => 54123,
        "search-settings" => 54124,
        "search-close" => 54125,
        "quick-all-results" => 54126,
        "quick-inline-details" => 54129,
        "search-page-previous" => 55002,
        "search-page-next" => 55003,
        "search-apply" => 54127,
        "search-clear-current" => 54128,
        "quick-context-0" => 54145,
        "quick-context-1" => 54146,
        "quick-context-2" => 54147,
        "search-shortcut-scope" => 54140,
        "search-shortcut-type" => 54141,
        "search-shortcut-size" => 54142,
        "search-shortcut-date" => 54143,
        "search-shortcut-categories" => 54144,
        "search-trigger-scope" => 54130,
        "search-trigger-type" => 54131,
        "search-trigger-size" => 54132,
        "search-trigger-date" => 54133,
        "search-trigger-matching" => 54134,
        "search-trigger-sort" => 54135,
        "search-trigger-history" => 54136,
        "search-trigger-suggestions" => 54137,
        "field-extensions" => 54200,
        "field-size" => 54201,
        "field-size-min" => 55200,
        "field-size-max" => 55201,
        "filter-date-single" => 55202,
        "filter-date-range" => 55203,
        "field-modified" => 54202,
        "field-date-start" => 54204,
        "field-date-end" => 54205,
        "calendar-start" => 54206,
        "calendar-end" => 54207,
        "calendar-previous" => 54208,
        "calendar-next" => 54209,
        "field-folder" => 54203,
        "search-scope-directory" => 54300,
        "search-scope-subtree" => 54301,
        "search-scope-global" => 54302,
        "search-flag-case" => 54310,
        "search-flag-path" => 54311,
        "search-flag-regex" => 54312,
        "search-flag-extended" => 54313,
        "search-ascending" => 54520,
        "search-descending" => 54521,
        "search-clear-history" => 54680,
        _ => 0,
    };
    if fixed != 0 {
        return Some(fixed);
    }
    if key.starts_with("search-category-") {
        return category_index.filter(|i| *i < 32).map(|i| 54400 + i as u64);
    }
    if key.starts_with("search-popup-category-") {
        return category_index.filter(|i| *i < 32).map(|i| 54450 + i as u64);
    }
    for (prefix, base, limit) in [
        ("size-min-unit-",55210,4),
        ("size-max-unit-",55220,4),
        ("quick-filter-format-", 55110, 5),
        ("quick-filter-date-", 55120, 4),
        ("quick-filter-size-", 55130, 4),
        ("calendar-day-", 54220, 42),
        ("search-history-", 54600, 50),
        ("search-suggestion-", 54700, 12),
        ("quick-app-label-", 54720, QUICK_APP_SLOTS),
        ("quick-reveal-app-", 54724, QUICK_APP_SLOTS),
        ("quick-copy-path-app-", 54728, QUICK_APP_SLOTS),
        ("search-size-preset-", 54330, 5),
        ("search-date-preset-", 54340, 6),
        ("search-format-", 54350, 8),
        ("quick-result-", 54800, 50),
        ("quick-reveal-", 54850, 50),
        ("quick-copy-path-", 54900, 50),
        ("quick-narrow-folder-", 54950, 50),
    ] {
        if let Some(i) = key
            .strip_prefix(prefix)
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|i| *i < limit)
        {
            return Some(base + i as u64);
        }
    }
    let columns = [
        "name",
        "location",
        "type",
        "size",
        "modified",
        "created",
        "extension",
        "attributes",
        "accessed",
        "path",
        "tags",
    ];
    key.strip_prefix("search-sort-")
        .and_then(|s| columns.iter().position(|c| *c == s))
        .map(|i| 54500 + i as u64)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debounce_rejects_superseded_ime_and_cursor_notifications() {
        let mut g = QueryGate::default();
        let old = g.observe("设", false).unwrap();
        assert!(g.observe("设", false).is_none());
        assert!(g.observe("设计", true).is_none());
        assert!(!g.ready(old, "设", false));
        let current = g.observe("设计", false).unwrap();
        assert!(g.ready(current, "设计", false));
        assert!(!g.ready(current, "设计", true));
        g.reset("历史", false);
        assert!(!g.ready(current, "设计", false));
        assert!(g.observe("历史", false).is_none());
    }
    #[test]
    fn explicit_submission_invalidation_prevents_duplicate_debounce() {
        let mut g = QueryGate::default();
        let ticket = g.observe("query", false).unwrap();
        g.invalidate();
        assert!(!g.ready(ticket, "query", false));
        g.ticket = u64::MAX;
        assert!(g.observe("next", false).is_none());
        assert!(!g.ready(u64::MAX, "next", false));
    }
    #[test]
    fn narrow_large_font_popups_fit_the_window_without_fixed_panel_height() {
        for width in [160., 240., 380., 620., 1280.] {
            for control in [32., 40., 45.] {
                let m = metrics(width, 240., control, control + 4., 8.);
                assert_eq!(m.control, control);
                assert!((1..=4).contains(&m.format_columns));
                for flyout in [Flyout::Scope, Flyout::Type, Flyout::Matching, Flyout::Sort] {
                    assert!(m.popup_width(flyout) <= width - 16.);
                }
                assert!((60. ..=420.).contains(&m.popup_height));
            }
        }
        assert_eq!(
            metrics(620., 800., 32., 36., 8.).popup_width(Flyout::Matching),
            520.
        );
    }
    #[test]
    fn two_surfaces_and_popup_categories_have_unique_bounded_native_ids() {
        assert_eq!(native_id("search-sort-tags", None), Some(54510));
        assert_eq!(native_id("search-sort-priority", None), None);
        let keys = [
            "field-query",
            "search-submit",
            "search-cancel",
            "search-reset",
            "search-clear-query",
            "search-settings",
            "search-close",
            "quick-all-results",
            "quick-inline-details",
            "quick-clear-folder",
            "search-apply",
            "search-clear-current",
            "search-shortcut-scope",
            "search-shortcut-type",
            "search-shortcut-size",
            "search-shortcut-date",
            "search-shortcut-categories",
            "search-trigger-scope",
            "search-trigger-type",
            "search-trigger-size",
            "search-trigger-date",
            "search-trigger-matching",
            "search-trigger-sort",
            "search-trigger-history",
            "search-trigger-suggestions",
            "field-extensions",
            "field-size",
            "field-modified",
            "field-folder",
            "search-scope-directory",
            "search-scope-subtree",
            "search-scope-global",
            "search-flag-case",
            "search-flag-path",
            "search-flag-regex",
            "search-flag-extended",
            "search-ascending",
            "search-descending",
            "search-clear-history",
        ];
        let mut ids = std::collections::HashSet::new();
        for key in keys {
            assert!(ids.insert(native_id(key, None).unwrap()));
        }
        for i in 0..32 {
            assert!(ids.insert(native_id("search-category-custom", Some(i)).unwrap()));
            assert!(ids.insert(native_id("search-popup-category-custom", Some(i)).unwrap()));
        }
        for (prefix, limit) in [
            ("search-history-", 50),
            ("search-suggestion-", 12),
            ("quick-app-label-", QUICK_APP_SLOTS),
            ("quick-reveal-app-", QUICK_APP_SLOTS),
            ("quick-copy-path-app-", QUICK_APP_SLOTS),
            ("search-size-preset-", 5),
            ("search-date-preset-", 6),
            ("search-format-", 8),
            ("quick-result-", 50),
            ("quick-reveal-", 50),
            ("quick-copy-path-", 50),
            ("quick-narrow-folder-", 50),
        ] {
            for i in 0..limit {
                assert!(ids.insert(native_id(&format!("{prefix}{i}"), None).unwrap()));
            }
            assert!(native_id(&format!("{prefix}{limit}"), None).is_none());
        }
        for col in [
            "name",
            "location",
            "type",
            "size",
            "modified",
            "created",
            "extension",
            "attributes",
            "accessed",
            "path",
        ] {
            assert!(ids.insert(native_id(&format!("search-sort-{col}"), None).unwrap()));
        }
        assert!(ids.iter().all(|id| (54101..=54999).contains(id)));
        assert!(!ids.contains(&54000));
        assert!(!ids.contains(&54010));
        assert!(!ids.contains(&54012));
    }
}

pub fn format_selected(current: &str, extensions: &str) -> bool {
    let Ok(values)=fm_query::filter_facets::normalize_extensions(current) else{return false;};
    let Ok(chosen)=fm_query::filter_facets::normalize_extensions(extensions) else{return false;};
    !chosen.is_empty()&&chosen.iter().all(|value|values.contains(value))
}
#[cfg(test)]
mod formats {
    use super::*;
    #[test]
    fn a_group_is_checked_only_when_every_normalized_suffix_is_present() {
        assert!(!format_selected("PDF,Docx", "doc;docx;odt"));
        assert!(format_selected(".DOC　docx；ODT", "doc;docx;odt"));
        assert!(!format_selected("bad/ext", "ext"));
        assert!(!format_selected("", ""));
    }
}

/// Presentation only: preserve full paths on host routes and show the final two ancestors.
pub fn compact_location(path: &str) -> String {
    let parts: Vec<_> = path.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 2 {
        return path.to_owned();
    }
    parts[parts.len() - 2..].join(" › ")
}
pub fn date_caption(value: &str) -> String {
    match value {
        "" => "任意日期".into(),
        "today" => "今天".into(),
        "yesterday" => "昨天".into(),
        "7days" => "最近7天".into(),
        "30days" => "最近30天".into(),
        "90days" => "最近90天".into(),
        _ => value.replace("..", " – "),
    }
}

#[cfg(test)]
mod presentation_checks {
    use super::*;
    #[test]
    fn two_column_presets_fit_the_padded_popup_at_narrow_widths() {
        for width in [160., 240., 380., 620.] {
            let m = metrics(width, 500., 32., 36., 8.);
            for popup in [Flyout::Size, Flyout::Date] {
                let used = m.preset_width(popup) * 2. + m.gap * 4.75 + 2.;
                assert!(used <= m.popup_width(popup) + 0.01);
            }
        }
    }
    #[test]
    fn compact_locations_keep_roots_and_unicode_ancestors() {
        assert_eq!(compact_location(r"C:\"), r"C:\");
        assert_eq!(compact_location(r"C:\work"), r"C:\work");
        assert_eq!(compact_location(r"C:\work\项目\报告\"), "项目 › 报告");
        assert_eq!(compact_location("/home/user/reports"), "user › reports");
        assert_eq!(date_caption("7days"), "最近7天");
        assert_eq!(
            date_caption("2026-09-22..2026-09-28"),
            "2026-09-22 – 2026-09-28"
        );
    }
}

/// Minimal vertical adjustment from the currently painted nested control bounds.
pub fn reveal_offset(
    offset: f32,
    viewport_top: f32,
    viewport_bottom: f32,
    item_top: f32,
    item_bottom: f32,
) -> f32 {
    if ![offset, viewport_top, viewport_bottom, item_top, item_bottom]
        .iter()
        .all(|v| v.is_finite())
        || viewport_bottom <= viewport_top
        || item_bottom <= item_top
    {
        return offset;
    }
    if item_top < viewport_top {
        offset + viewport_top - item_top
    } else if item_bottom > viewport_bottom {
        offset - (item_bottom - viewport_bottom)
    } else {
        offset
    }
}
#[cfg(test)]
mod focus_and_pause_tests {
    use super::*;
    #[test]
    fn nested_grid_focus_scrolls_only_the_hidden_part() {
        assert_eq!(reveal_offset(0., 100., 300., 320., 352.), -52.);
        assert_eq!(reveal_offset(-52., 100., 300., 80., 112.), -32.);
        assert_eq!(reveal_offset(-32., 100., 300., 130., 162.), -32.);
        assert_eq!(reveal_offset(-32., 100., 100., 130., 162.), -32.);
    }
    #[test]
    fn cancelling_a_paused_filter_requeues_keyword_without_reviving_old_tickets() {
        let mut gate = QueryGate::default();
        let before_popup = gate.observe("report", false).unwrap();
        gate.invalidate();
        let during_popup = gate.observe("reports", false).unwrap();
        let resumed = gate.reschedule("reports", false).unwrap();
        assert!(!gate.ready(before_popup, "report", false));
        assert!(!gate.ready(during_popup, "reports", false));
        assert!(gate.ready(resumed, "reports", false));
        assert!(gate.reschedule("reports", true).is_none());
        assert!(!gate.ready(resumed, "reports", false));
        let ime_completed = gate.observe("reports", false).unwrap();
        assert!(gate.ready(ime_completed, "reports", false));
    }
}

#[cfg(test)]
mod page_id_checks {
    use super::*;
    #[test]
    fn dedicated_page_controls_do_not_overlap_legacy_search_or_file_routes() {
        assert_eq!(native_id("search-page-previous", None), Some(55002));
        assert_eq!(native_id("search-page-next", None), Some(55003));
        assert_ne!(
            native_id("quick-all-results", None),
            native_id("search-page-next", None)
        );
        assert!(native_id("search-page-next", None).unwrap() < (1 << 48));
    }
}

#[cfg(test)]
mod quick_filter_id_checks {
    use super::*;
    #[test]
    fn quick_filters_have_unique_stable_accessible_control_ids() {
        let mut keys: Vec<String> = ["done","advanced","back","reset","any-type"].into_iter()
            .map(|key| format!("quick-filter-{key}")).collect();
        keys.extend(["type","date","size","folder","case","path","regex","extended"].into_iter()
            .map(|key| format!("quick-filter-clear-{key}")));
        for (kind,count) in [("format",5),("date",4),("size",4)] {
            keys.extend((0..count).map(|i| format!("quick-filter-{kind}-{i}")));
        }
        let ids: std::collections::HashSet<_> = keys.iter().map(|key| native_id(key,None).unwrap()).collect();
        assert_eq!(ids.len(),keys.len());
        assert!(ids.iter().all(|id| (55100..55200).contains(id)));
        assert!(!ids.contains(&native_id("field-query",None).unwrap()));
    }
    #[test]
    fn quick_preset_id_ranges_reject_invalid_indices() {
        for key in ["quick-filter-format-5","quick-filter-date-4","quick-filter-size-4","quick-filter-date-999"] {
            assert_eq!(native_id(key,None),None);
        }
    }
}

/// One trigger owns its nested pages, not just the first enum variant it opens.
pub fn trigger_owns_popup(surface:Surface,trigger:Flyout,current:Option<Flyout>)->bool {
    current==Some(trigger)
        || (trigger==Flyout::Type && current==Some(Flyout::Categories))
        || (trigger==Flyout::Matching && if surface==Surface::Quick {
            current.is_some()
        }else{matches!(current,Some(Flyout::History|Flyout::Suggestions))})
}
#[cfg(test)]mod popup_owner_tests {
    use super::*;
    #[test]fn type_trigger_closes_its_nested_categories(){
        assert!(trigger_owns_popup(Surface::Page,Flyout::Type,Some(Flyout::Categories)));
        assert!(!trigger_owns_popup(Surface::Page,Flyout::Sort,Some(Flyout::Categories)));
    }
    #[test]fn matching_trigger_owns_its_attached_subpages(){
        for current in [Flyout::History,Flyout::Suggestions] {
            assert!(trigger_owns_popup(Surface::Page,Flyout::Matching,Some(current)));
        }
        assert!(trigger_owns_popup(Surface::Quick,Flyout::Matching,Some(Flyout::Sort)));
        assert!(!trigger_owns_popup(Surface::Page,Flyout::Matching,Some(Flyout::Sort)));
        assert!(!trigger_owns_popup(Surface::Quick,Flyout::Matching,None));
    }
}
