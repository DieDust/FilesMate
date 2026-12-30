//! The file-open history has its own filters and never deletes a source file.
use super::{appearance::{SettingsActionState, SettingsUi}, components::SettingsPickerOption, management::Action};
use crate::{Browser, semantic, ui_catalog::Glyph, ui_style};
use fm_contracts::{CommandOrigin, SystemRequest, SystemCommand, SYSTEM_COMMAND_SCHEMA};
use fm_platform_windows::accessibility::Role;
use fm_settings::{localization::tr, workspace_policy::home::RecentUsed};
use gpui::{prelude::*, *};
use std::{collections::{BTreeMap, BTreeSet}, path::PathBuf};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SearchScope { #[default] Name, Path, Both }
impl SearchScope {
    fn label(self)->&'static str {
        tr(match self { Self::Name=>"名称", Self::Path=>"路径", Self::Both=>"名称和路径" })
    }
    fn placeholder(self) -> &'static str {
        tr(match self { Self::Name=>"搜索名称", Self::Path=>"搜索路径", Self::Both=>"搜索名称或路径" })
    }
    fn matches(self, query:&str, name:&str, path:&str)->bool {
        query.is_empty() || (self!=Self::Path && name.to_lowercase().contains(query))
            || (self!=Self::Name && path.to_lowercase().contains(query))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum HistoryRange { #[default] All, Today, Week, Month, Yesterday }

impl HistoryRange {
    fn includes(self, day: Option<u32>, today: Option<u32>) -> bool {
        if self == Self::All { return true; }
        let age = today.zip(day).and_then(|(today, day)| today.checked_sub(day));
        age.is_some_and(|age| match self {
            Self::Today => age == 0, Self::Yesterday => age == 1,
            Self::Week => age <= 6, Self::Month => age <= 29, Self::All => true,
        })
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct VisitKey(PathBuf, u64);

impl From<&RecentUsed> for VisitKey {
    fn from(record: &RecentUsed) -> Self { Self(record.file.path.clone(), record.opened_at_ms) }
}

#[derive(Default)]
struct Day {
    label: String,
    count: usize,
    hours: BTreeMap<u16, usize>,
}

type Period = (u32, Option<u16>);
type Visit = (RecentUsed, Option<u32>, Option<u16>);

impl Browser {
    pub(crate) fn render_settings_history(&self, width: f32, page: Entity<SettingsUi>,
        results_scroll: &ScrollHandle, frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        use crate::columns::local_date::{calendar_day, calendar_hour, format_clock, format_date};

        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let ui = page.read(cx);
        let filter = ui.history_filter.clone();
        let range = ui.history_range;
        let scope=ui.history_scope;
        let expanded=ui.history_expanded.clone();
        let period = ui.history_period;
        let selection = ui.history_selection.clone();
        let writable = self.preferences.read(cx).sidebar_writable();
        let home = &self.preferences.read(cx).prefs.workspace.home;
        let recording = crate::workspace_policy::home::receipts::records_history(home);
        let mut records = home.recent_used.clone();
        records.sort_by_key(|record| std::cmp::Reverse(record.opened_at_ms));
        let query = filter.read(cx).buffer.text.trim().to_lowercase();
        let today = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()
            .and_then(|elapsed| calendar_day(elapsed.as_millis() as u64));

        let mut days = BTreeMap::<u32, Day>::new();
        let mut visits = Vec::<Visit>::new();
        for record in records {
            let day = calendar_day(record.opened_at_ms);
            let hour = calendar_hour(record.opened_at_ms);
            let name = record.file.path.file_name().unwrap_or(record.file.path.as_os_str()).to_string_lossy();
            if !range.includes(day, today)
                || !scope.matches(&query, &name, &record.file.path.to_string_lossy()) { continue; }
            if let Some(day) = day {
                let summary = days.entry(day).or_insert_with(|| Day {
                    label: format_date(record.opened_at_ms), ..Default::default()
                });
                summary.count += 1;
                if let Some(hour) = hour { *summary.hours.entry(hour).or_default() += 1; }
            }
            visits.push((record, day, hour));
        }
        let period = period.filter(|(day, _)| days.contains_key(day));
        let count = visits.len();
        visits.retain(|(_, day, hour)| period.is_none_or(|(chosen, slot)|
            *day == Some(chosen) && (slot.is_none() || slot == *hour)));

        let recording_label = tr("记录打开历史");
        let recording_toggle = self.settings_labeled_toggle(74796, recording_label, recording, writable,
            move |host, cx| host.preferences.update(cx, |state, cx| state.change(|prefs| {
                prefs.workspace.home.extensions.insert(crate::workspace_policy::home::receipts::RECORD_HISTORY.into(), (!recording).into());
            }, cx)), cx);
        let options = [(HistoryRange::All, "全部时间"), (HistoryRange::Today, "今天"),
            (HistoryRange::Week, "近 7 天"), (HistoryRange::Month, "近 30 天"), (HistoryRange::Yesterday, "昨天")];
        let search_field=semantic::element(filter.clone(), 74790, 1, Role::TextInput, scope.placeholder(),
            Some(semantic::Route::InputEntity(filter.clone())), Some(filter.read(cx).focus.clone()), frame)
            .value(filter.read(cx).buffer.text.clone());
        let scope_options=[SearchScope::Name,SearchScope::Path,SearchScope::Both].into_iter().enumerate()
            .map(|(index,value)| {
                let owner=page.clone();
                let results_scroll = results_scroll.clone();
                SettingsPickerOption {id:85845+index as u64,title:value.label().into(),selected:scope==value,
                    enabled:true,run:std::rc::Rc::new(move|_,cx|owner.update(cx,|ui,cx|{
                        ui.history_scope=value;
                        ui.history_filter.update(cx, |input,cx| { input.set_placeholder(value.placeholder()); cx.notify(); });
                        ui.history_selection.clear();
                        results_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }))}
            }).collect::<Vec<_>>();
        let scope_width = scope_options.iter().map(|option| self.settings_text_width(
            &option.title, design.field, FontWeight::NORMAL, window, cx)).fold(0., f32::max)
            + design.field + design.card_gap * 2.5 + 4.;
        let picker=self.compact_settings_picker(85844,tr("历史记录搜索范围"),scope.label(),scope_options,page.clone(),cx);
        let mut controls = vec![((width * 0.3).clamp(160., 300.), search_field.into_any_element()), (scope_width, picker)];
        for (index, (value, title)) in options.into_iter().enumerate() {
            let page = page.clone();
            let results_scroll = results_scroll.clone();
            let label = tr(title);
            controls.push((self.settings_management_button_width(label, Action::Secondary, window, cx),
                self.settings_radio_choice(74791 + index as u64, label, range == value,
                    move |_, cx| page.update(cx, |ui, cx| {
                        ui.history_range = value;
                        ui.history_period = None;
                        ui.history_selection.clear();
                        ui.history_period_scroll.set_offset(point(px(0.), px(0.)));
                        results_scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    }), cx)));
        }
        controls.push((self.settings_management_toggle_width(recording_label, window, cx), recording_toggle));
        let controls = self.settings_management_flow(width, controls, cx);

        let rail_width = self.settings_collection_rail_width(width, 174. * design.text_scale, cx);
        let rail_scroll = page.read(cx).history_period_scroll.clone();
        let mut rail = self.settings_collection_scroll("history-periods", &rail_scroll).flex_auto().gap(px(3.));
        let all=page.clone();
        let all_results = results_scroll.clone();
        rail = rail.child(self.library_scope_button(85800, tr("范围内所有日期"),
            count, period.is_none(), 0., move |_, cx| set_period(&all, None, &all_results, cx), cx));
        for (index,(day,summary)) in days.iter().rev().enumerate() {
            let day=*day;
            let owner=page.clone();
            let date_results = results_scroll.clone();
            let toggle=page.clone();
            let disclosure=expanded.contains(&day);
            let base=85900+32*index as u64;
            let branch=self.management_action(base+30,tr(if disclosure {"收起时段"} else {"展开时段"}),
                if disclosure {Glyph::ChevronDown} else {Glyph::ChevronRight},!summary.hours.is_empty(),move|_,cx|{
                    toggle.update(cx,|ui,cx|{
                        if !ui.history_expanded.remove(&day) {ui.history_expanded.insert(day);}
                        cx.notify();
                    });
                },cx);
            rail=rail.child(div().w_full().flex_none().flex().items_center()
                .child(branch).child(div().min_w_0().flex_1()
                    .child(self.library_scope_button(base,&summary.label,summary.count,period==Some((day,None)),0.,
                        move |_, cx| set_period(&owner, Some((day, None)), &date_results, cx), cx))));
            if disclosure {
                let mut hours=div().flex_none().ml(px(13.)).pl(px(12.)).border_l_1()
                    .border_color(rgb(theme.border)).flex().flex_col().gap(px(3.));
                for (&hour,&count) in summary.hours.iter().rev() {
                    let owner=page.clone();
                    let hour_results = results_scroll.clone();
                    hours=hours.child(self.library_scope_button(base+u64::from(hour)+1,
                        &format!("{hour:02}:00–{hour:02}:59"),count,period==Some((day,Some(hour))),0.,
                        move |_, cx| set_period(&owner, Some((day, Some(hour))), &hour_results, cx), cx));
                }
                rail=rail.child(hours);
            }
        }
        let dates = self.settings_collection_card("history-period-list",
            self.settings_management_title(tr("日期与时段"), cx), cx).child(rail);
        let keys = visits.iter().map(|(r, _, _)| VisitKey::from(r)).collect::<BTreeSet<_>>();
        let list = super::list_selection::List::new(page.clone(), keys.clone(),
            |ui| (&mut ui.history_marquee, &mut ui.history_selection), writable);
        let selected = keys.intersection(&selection).cloned().collect::<BTreeSet<_>>();
        let selected_count = selected.len();
        let all_selected = !keys.is_empty() && keys.len() == selected_count;
        let total = visits.len();
        let select = page.clone();
        let select_label = if all_selected { "取消全选" } else { "全选当前结果" };
        let check = self.library_checkbox(74865, tr(select_label), all_selected, writable && !keys.is_empty(), move |_, cx| {
            select.update(cx, |ui, cx| {
                if all_selected { ui.history_selection.clear(); }
                else { ui.history_selection = keys.clone(); }
                cx.notify();
            });
        }, cx);
        let remove = page.clone();
        let delete_label = tr("删除选中记录");
        let delete = self.settings_management_button(74866, delete_label, Action::Destructive, writable && selected_count > 0,
            move |host, cx| host.remove_history(&remove, &selected, cx), cx);
        let count_label = fm_settings::localization::format(
            if selected_count == 0 { "{count} 项" } else { "{count} 项 · 已选 {selected} 项" },
            &[("count", total.to_string()), ("selected", selected_count.to_string())]);
        let selection_tools = vec![
            (27., check),
            (self.settings_text_width(&count_label, design.description, FontWeight::NORMAL, window, cx),
                self.settings_note(&count_label, cx).into_any_element()),
            (self.settings_management_button_width(delete_label, Action::Destructive, window, cx), delete),
        ];
        let mut rows = div().w_full().min_w_0().flex_none().flex().flex_col()
            .children(self.imported_activity_controls(cx).map(|panel| panel.flex_none().mb(px(design.card_gap))));
        let mut last = None;
        for (index, (record, day, _)) in visits.into_iter().enumerate() {
            if last != Some(day) {
                let first = last.is_none();
                last = Some(day);
                rows = rows.child(div().w_full().flex_none()
                    .when(!first, |d| d.mt(px(design.card_gap))).mb(px(design.card_gap / 2.))
                    .px(px(10.)).py(px(5.)).rounded(px(ui_style::control_corner_radius(&theme)))
                    .bg(ui_style::surface(&theme, theme.canvas)).text_color(rgb(theme.muted))
                    .text_size(px(design.description)).font_weight(FontWeight::SEMIBOLD)
                    .child(format_date(record.opened_at_ms)));
            }
            let label = record.file.path.file_name().unwrap_or(record.file.path.as_os_str()).to_string_lossy().into_owned();
            let path = record.file.path.to_string_lossy();
            let node = 74800 + index as u64;
            let key = VisitKey::from(&record);
            let checked = selection.contains(&key);
            let hit = page.clone();
            let selection_key = key.clone();
            let choose = self.library_checkbox(85200 + index as u64, &format!("{} {label}", tr("选中")), checked, writable, move |_, cx| {
                hit.update(cx, |ui, cx| {
                    if !ui.history_selection.remove(&selection_key) { ui.history_selection.insert(selection_key.clone()); }
                    cx.notify();
                });
            }, cx);
            let icon = crate::ui_icons::file_icon(&label, record.directory, 19.);
            let time = format_clock(record.opened_at_ms);
            let desc = self.management_row_text(&label, &path, cx);
            let removal = page.clone();
            let remove = BTreeSet::from([VisitKey::from(&record)]);
            let open = div().flex().items_center().gap(px(design.card_gap / 2.)).min_w_0()
                .flex_1().min_h(px(design.control_height)).px(px(5.)).py(px(2.))
                .rounded(px(ui_style::CornerRadii::new(&theme).row))
                .child(icon).child(desc);

            let context = record.clone();
            let action = self.settings_visual_action(node, &label, Role::Button, SettingsActionState::Checked(false), true,
                open, move |host, cx| {
                    if !host.preferences.read(cx).prefs.workspace.home.recent_used.contains(&record) { return; }
                    let request = SystemRequest { schema: SYSTEM_COMMAND_SCHEMA, id: crate::next(), origin: CommandOrigin::Sidebar,
                        session: host.tabs[host.active].session.id, command: SystemCommand::Open, files: vec![record.file.clone()] };
                    host.operations.update(cx, |hub, cx| hub.system(request, host.native_handle, cx));
                }, cx);
            let row = div().id(("history-visit", node))
                .w_full().min_w_0().flex().items_center().gap(px(4.))
                .py(px(2.)).rounded(px(ui_style::CornerRadii::new(&theme).row))
                .border_1().border_color(if checked { rgba((theme.accent << 8) | 0x70).into() } else { transparent_black() })
                .hover(|row| row.bg(ui_style::command_hover_surface(&theme, checked)))
                .when(checked, |row| row.bg(ui_style::role_surface(&theme, ui_style::SurfaceRole::FileSelected)))
                .child(super::list_selection::control(choose))
                .child(div().w(px(design.field * 3.4)).flex_none().text_size(px(design.description))
                    .text_color(rgb(theme.muted)).child(time))
                .child(div().min_w_0().flex_1().child(action));
            rows = rows.child(list.row(key, self.with_recent_file_actions(row, node, 998_000 + 2 * index as u64,
                design.control_height, context, window, frame, cx)
                .child(super::list_selection::control(self.management_action(
                    85300 + index as u64, tr("删除记录"), Glyph::Close, writable,
                    move |host, cx| host.remove_history(&removal, &remove, cx), cx)))));
        }
        if total == 0 { rows = rows.child(div().py(px(design.card_gap * 1.5))
            .child(self.settings_note(tr(if count == 0 && query.is_empty() && range == HistoryRange::All {
                "暂无打开记录"
            } else { "没有匹配的记录" }), cx))); }
        let inner = design.panel(width - rail_width.map_or(0., |rail| rail + design.column_gap)).content;
        let heading = self.settings_management_header(inner,
            self.settings_management_title(tr("访问记录"), cx), selection_tools, cx);
        let results = self.settings_collection_card("history-visits", heading, cx)
            .child(list.viewport(self.settings_collection_scroll("history-visits-scroll", results_scroll).child(rows),
                results_scroll, &theme));
        list.bind_shortcuts(filter.read(cx).buffer.marked.is_some(), cx);
        div().w(px(width)).max_w_full().min_w_0().min_h_0().flex_1().flex().flex_col().gap(px(design.card_gap))
            .child(controls)
            .child(self.settings_collection_panes(rail_width, dates, results, cx)).into_any_element()
    }

    fn remove_history(&mut self, page: &Entity<SettingsUi>, keys: &BTreeSet<VisitKey>, cx: &mut Context<Self>) {
        if keys.is_empty() || !self.preferences.read(cx).sidebar_writable() { return; }
        let before = self.preferences.read(cx).prefs.workspace.home.recent_used.len();
        self.preferences.update(cx, |state, cx| state.change(|prefs| {
            prefs.workspace.home.recent_used.retain(|record| !keys.contains(&VisitKey::from(record)));
        }, cx));
        if self.preferences.read(cx).prefs.workspace.home.recent_used.len() < before {
            page.update(cx, |ui, cx| {
                ui.history_selection.retain(|key| !keys.contains(key));
                cx.notify();
            });
        }
    }
}

fn set_period(page: &Entity<SettingsUi>, period: Option<Period>, results: &ScrollHandle, cx: &mut Context<Browser>) {
    page.update(cx, |ui, cx| {
        if ui.history_period != period { results.set_offset(point(px(0.), px(0.))); }
        ui.history_period = period;
        if let Some((day,_))=period { ui.history_expanded.insert(day); }
        ui.history_selection.clear();
        cx.notify();
    });
}
