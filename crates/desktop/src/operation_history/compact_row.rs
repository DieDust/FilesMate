//! Approved B: authoritative receipt details expand directly inside their row.
use super::*;
use crate::ui_catalog::Glyph;
use fm_settings::localization::{format, tr};
use super::transfers::Record as TransferRecord;

pub(crate) fn card_description(title: &str, subject: Option<&str>, subtitle: &str,
    subtitle_color: u32, t: &ThemeSnapshot) -> Div {
    // A percentage max-width inside an intrinsic wrapping row collapses to
    // a single glyph in deferred popovers. Give the title a definite line.
    let title_line = div().text_size(px(t.font_size)).line_height(px((t.font_size * 1.4).ceil()))
        .font_weight(FontWeight::SEMIBOLD).child(title.to_owned());
    let heading = if let Some(name) = subject.filter(|name| !name.is_empty()) {
        div().w_full().min_w_0().flex().items_center().gap(px(4.))
            .child(title_line.flex_none().whitespace_nowrap())
            .child(div().flex_1().min_w_0().overflow_hidden().text_color(rgb(t.muted))
                .child(crate::ui_elided_label::label(name.to_owned(), t.details_font_size,
                    crate::ui_elided_label::Elide::Middle).with_clipped_tooltip(Some(t))))
    } else {
        title_line.w_full().min_w_0().whitespace_normal()
    };
    div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
        .child(heading)
        .when(!subtitle.is_empty() && subtitle != title, |description| description.child(
            div().w_full().min_w_0().overflow_hidden()
                .text_size(px(t.details_font_size)).line_height(px((t.details_font_size * 1.25).ceil()))
                .text_color(rgb(subtitle_color)).child(crate::ui_elided_label::label(
                    subtitle.to_owned(), t.details_font_size, crate::ui_elided_label::Elide::Tail,
                ).with_inherited_line_height())))
}

pub(super) fn card_surface(id: SharedString, expanded: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    div().id(id).w_full().min_w_0().flex_none()
        .rounded(px(crate::ui_style::CornerRadii::new(t).surface)).border_1()
        .border_color(if expanded { rgba((t.accent << 8) | 0x68) } else { rgba((t.border << 8) | 0x58) })
        .bg(if expanded { Hsla::from(rgba((t.accent << 8) | 0x08)) } else { crate::ui_style::surface(t, t.canvas) })
        .flex().flex_col()
}

fn card_badge(glyph: Glyph, color: u32, status: bool) -> Div {
    div().size(px(if status { 20. } else { 26. })).flex_none().rounded(px(if status { 10. } else { 7. }))
        .bg(rgba((color << 8) | if status { 0x18 } else { 0x14 }))
        .flex().items_center().justify_center()
        .child(crate::ui_style::glyph(glyph, if status { 11. } else { 14. }, color))
}

pub(super) fn card_header(button: Stateful<Div>, icon: Glyph, description: Div, state: Glyph, color: u32,
    at: Option<u64>, expanded: bool, t: &ThemeSnapshot) -> Stateful<Div> {
    button.min_w_0().flex_1().flex().items_center().gap(px(8.)).px(px(6.)).py(px(5.))
        .rounded(px(crate::ui_style::CornerRadii::new(t).row))
        .border_0().bg(rgba(0)).hover(|row| row.bg(crate::ui_style::surface(t, t.hover)))
        .child(card_badge(icon, t.accent, false)).child(description).child(card_badge(state, color, true))
        .child(div().flex_none().text_size(px(t.details_font_size))
            .text_color(rgb(t.muted)).child(time_caption(at, false)))
        .child(crate::ui_style::glyph(if expanded { Glyph::ChevronDown } else { Glyph::ChevronRight }, 11., t.muted))
}

pub(super) fn time_caption(at: Option<u64>, full: bool) -> String {
    let time = at.map(crate::columns::format_local_timestamp).unwrap_or_default();
    match time.get(11..16) {
        Some(_) if full => time,
        Some(clock) => clock.into(),
        None => tr("history.card.time_unknown").into(),
    }
}

pub(super) fn time_group(at: Option<u64>, today: Option<u32>) -> usize {
    match at.and_then(crate::columns::local_calendar_day) {
        Some(day) if Some(day) == today => 0,
        Some(_) => 1,
        None => 2,
    }
}
pub(super) fn local_today() -> Option<u32> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .and_then(crate::columns::local_calendar_day)
}

enum Entry<'a> {
    File(usize, &'a HistoryEntry),
    Workspace(usize, &'a WorkspaceRecord),
    Transfer(usize, TransferRecord<'a>),
}

impl Entry<'_> {
    fn at(&self) -> Option<u64> {
        match self {
            Self::File(_, entry) => entry.recorded_at_ms,
            Self::Workspace(_, entry) => entry.at_ms,
            Self::Transfer(_, entry) => Some(entry.at()),
        }
    }
}

impl HistoryPanel{
    fn visible_receipts<'a>(&'a self, recent: &'a [HistoryEntry])
        -> impl Iterator<Item = (usize, &'a HistoryEntry)> + 'a
    {
        recent.iter().rev().enumerate()
            .filter(|(_, entry)| !self.record_hidden(entry))
            .take(self.popup_rows)
    }

    pub(crate) fn reveal_operation(&mut self, operation: u64, cx: &mut Context<Self>) {
        let target = self.snapshot.as_ref().and_then(|snapshot| {
            let (_, entry) = self.visible_receipts(&snapshot.recent)
                .find(|(_, entry)| entry.report.operation == operation)?;
            let key = selection::key(entry);
            selection::unique(&snapshot.recent, key)?;
            Some((key, time_group(entry.recorded_at_ms, local_today())))
        });
        self.pending_hide = None;
        self.pending_reveal = None;
        if let Some((key, group)) = target {
            if self.receipt_selection.key != Some(key) {
                self.dispatch(HistoryAction::SelectReceipt(key, self.receipt_selection.snapshot_revision), cx);
            }
            if self.receipt_selection.key == Some(key) {
                self.groups[group] = true;
                self.pending_reveal = Some((key, ScrollAnchor::for_handle(self.scroll.clone())));
                cx.notify();
                return;
            }
        }
        self.receipt_selection.clear();
        self.selected = None;
        self.file_page = 0;
        self.feedback = Some(tr("history.card.changed").into());
        cx.notify();
    }

    pub(crate) fn record_count(&self) -> usize {
        self.snapshot.as_ref().map_or(0, |history| history.recent.iter()
            .filter(|entry| !self.record_hidden(entry)).take(128).count())
            + self.settings_activity.len()
            + self.workspace_records.iter().filter(|entry| !self.hidden_workspace.contains(&entry.key)).count()
            + self.transfers.count()
    }
    pub(crate) fn active_operation(&mut self, active: bool, progress: Option<FileOperationProgress>) {
        self.active_operation = active;
        self.live_progress = progress;
    }
    pub(super) fn disclosure(&self, node: u64, label: &str, action: HistoryAction, expanded: bool,
        button: Stateful<Div>, cx: &mut Context<Self>) -> AnyElement {
        if let Some(frame)=&self.semantic_frame{
            let target=cx.entity().downgrade();let run:crate::semantic::Command=std::rc::Rc::new(move|_,cx|{let _=target.update(cx,|s,cx|s.dispatch(action.clone(),cx));});
            crate::semantic::element(button,node,1,fm_platform_windows::accessibility::Role::Button,label,Some(crate::semantic::Route::Button{key:"receipt-disclosure",run}),None,frame).expanded(expanded).into_any_element()
        }else{button.into_any_element()}
    }
    pub(super) fn render_groups(&self,t:&ThemeSnapshot,cx:&mut Context<Self>)->Stateful<Div>{
        let mut rows=div().id("history-popup-records").w_full().min_w_0().flex_none().flex().flex_col().gap(px(4.));
        let mut pending_redo = self.settings_redo;
        for (index, activity) in self.settings_activity.iter().rev().enumerate() {
            let title = tr(if activity.redo { "history.card.settings_redone" } else { "history.card.settings_undone" });
            let mut row = div().w_full().min_w_0().flex().items_center().gap(px(7.)).p(px(7.))
                .rounded(px(crate::ui_style::CornerRadii::new(t).surface))
                .border_1().border_color(rgba((t.border << 8) | 0x60))
                .child(div().size(px(24.)).flex_none().rounded(px(t.radius))
                    .bg(rgba((t.accent << 8) | 0x16)).flex().items_center().justify_center()
                    .child(crate::ui_style::glyph(Glyph::Settings, 14., t.accent)))
                .child(div().flex_1().min_w_0().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                    .child(time_caption(Some(activity.at), false)));
            if !activity.redo && pending_redo == Some(activity.edit) {
                pending_redo = None;
                let action = HistoryAction::RedoSettings(activity.edit);
                let label = fm_settings::localization::tr("重做");
                let button = self.button(("history-settings-redo", activity.edit), label, action.clone(), true, t, cx).flex_none();
                row = if let Some(frame) = &self.semantic_frame {
                    let panel = cx.weak_entity();
                    let run: crate::semantic::Command = std::rc::Rc::new(move |_, cx| {
                        let _ = panel.update(cx, |panel, cx| panel.dispatch(action.clone(), cx));
                    });
                    row.child(crate::semantic::element(button, 9_290_000 + index as u64, 1,
                        fm_platform_windows::accessibility::Role::Button, label,
                        Some(crate::semantic::Route::Button { key: "redo-settings", run }), None, frame))
                } else { row.child(button) };
            }
            rows = if let Some(frame) = &self.semantic_frame {
                rows.child(crate::semantic::element(row, 9_280_000 + index as u64, 1,
                    fm_platform_windows::accessibility::Role::Label, title, None, None, frame))
            } else { rows.child(row) };
        }
        if self.record_count() == 0 {
            if self.active_operation { return rows; }
            let title = if self.has_hidden_records() { tr("history.card.hidden_empty") } else { tr("暂无操作记录") };
            return rows.child(div().w_full().min_w_0().min_h(px(116.)).py(px(18.))
                .flex().flex_col().items_center().justify_center().text_center().gap(px(8.))
                .child(div().size(px(40.)).flex_none().rounded_full()
                    .flex().items_center().justify_center()
                    .bg(rgba((t.accent << 8) | 0x10))
                    .border_1().border_color(rgba((t.border << 8) | 0x55))
                    .child(crate::ui_style::glyph(Glyph::History, 18., t.muted)))
                .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(t.muted)).child(title)));
        }
        let today = local_today();
        let receipts = self.snapshot.as_ref().map(|view| view.recent.as_slice()).unwrap_or(&[]);
        let mut sorted: Vec<_> = self.visible_receipts(receipts).map(|(i, entry)| Entry::File(i, entry))
            .chain(self.workspace_records.iter().enumerate()
                .filter(|(_, entry)| !self.hidden_workspace.contains(&entry.key))
                .map(|(i, entry)| Entry::Workspace(i, entry)))
            .chain(self.transfers.records().enumerate().map(|(i, entry)| Entry::Transfer(i, entry)))
            .collect();
        sorted.sort_by_key(|entry| std::cmp::Reverse(entry.at()));
        for group in 0..3{
            let entries = sorted.iter().filter(|entry| time_group(entry.at(), today) == group).collect::<Vec<_>>();
            if entries.is_empty(){continue;}
            let name=tr(["history.card.group_today","history.card.group_earlier","history.card.time_unknown"][group]);let open=self.groups[group];
            let action = HistoryAction::ToggleGroup(group);
            let label = format("history.card.group_title", &[("group", name.to_owned()), ("count", entries.len().to_string())]);
            let header = self.button(("history-date-group", group), "", action.clone(), true, t, cx)
                .w_full().px(px(6.)).py(px(4.)).rounded(px(crate::ui_style::CornerRadii::new(t).row))
                .flex().items_center().gap(px(6.)).border_0().bg(rgba(0))
                .text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                .hover(|row| row.bg(crate::ui_style::surface(t, t.hover)))
                .child(crate::ui_style::glyph(if open { Glyph::ChevronDown } else { Glyph::ChevronRight }, 11., t.muted))
                .child(div().font_weight(FontWeight::MEDIUM).child(name))
                .child(div().px(px(6.)).py(px(0.5)).rounded_full()
                    .bg(crate::ui_style::surface(t, t.canvas))
                    .text_size(px((t.details_font_size - 1.).max(10.5)))
                    .child(entries.len().to_string()))
                .child(div().flex_1().h(px(1.)).bg(rgba((t.border << 8) | 0x45)));
            rows = rows.child(self.disclosure(9_200_020 + group as u64, &label, action, open, header, cx));
            if open {
                for entry in entries {
                    rows = rows.child(match entry {
                        Entry::File(index, entry) => self.render_compact_row(*index, entry, t, cx),
                        Entry::Workspace(index, entry) => self.render_workspace_row(*index, entry, t, cx),
                        Entry::Transfer(index, entry) => self.render_transfer_record(*index, *entry, t, cx),
                    });
                }
            }
        }
        rows
    }
    fn render_workspace_row(&self, index: usize, record: &WorkspaceRecord, t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let glyph = match record.key {
            WorkspaceKey::DeletedTag(_) => Glyph::Tag,
            WorkspaceKey::ClosedTab(_) => Glyph::Folder,
            WorkspaceKey::DisplaySettings(_) => Glyph::Settings,
        };
        let title = tr(record.title);
        let text = if record.subject.is_empty() { title.to_owned() } else { format!("{title} · {}", record.subject) };
        let mut row = div().w_full().min_w_0().flex().items_center().gap(px(7.)).p(px(7.))
            .rounded(px(crate::ui_style::CornerRadii::new(t).surface))
            .border_1().border_color(rgba((t.border << 8) | 0x60))
            .child(div().size(px(24.)).flex_none().rounded(px(t.radius))
                .bg(rgba((t.accent << 8) | 0x16)).flex().items_center().justify_center()
                .child(crate::ui_style::glyph(glyph, 14., t.accent)))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(text.clone()))
            .children(record.at_ms.map(|at| div().flex_none().text_size(px(t.details_font_size))
                .text_color(rgb(t.muted)).child(time_caption(Some(at), false))));
        if record.restored {
            if let WorkspaceKey::DisplaySettings(edit) = record.key
                && self.settings_redo == Some(edit)
            {
                row = row.child(self.row_action(9_420_000 + index as u64, tr("重做"),
                    HistoryAction::RedoSettings(edit), true, t, cx));
            } else {
                row = row.child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                    .child(tr("history.workspace.undone")));
            }
        } else {
            row = row.child(self.row_action(9_420_000 + index as u64, tr("history.card.undo"),
                HistoryAction::UndoWorkspace(record.key), record.can_undo, t, cx));
        }
        row = row.child(self.row_action(9_440_000 + index as u64, tr("history.workspace.remove_record"),
            HistoryAction::RemoveWorkspaceRecord(record.key), true, t, cx));
        if let Some(frame) = &self.semantic_frame {
            crate::semantic::element(row, 9_430_000 + index as u64, 1, fm_platform_windows::accessibility::Role::Label,
                &text, None, None, frame).into_any_element()
        } else {
            row.into_any_element()
        }
    }
    pub(super) fn render_compact_row(&self,index:usize,entry:&HistoryEntry,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let k = selection::key(entry);
        let expanded = self.receipt_selection.key == Some(k);
        let visible = |index| !self.hidden_records.contains_key(&(k, Some(index)));
        let summary = card_summary::filtered(entry, visible);
        let operation = title(entry);
        let items = &entry.report.items;
        let completed = items.iter().filter(|item| matches!(item.state, ItemState::Complete)).count();
        let complete = !items.is_empty() && completed == items.len();
        let (state, danger) = state_label(entry);
        let status = if items.iter().any(|item| matches!(item.state, ItemState::OutcomeUnknown(_))) {
            fm_settings::localization::tr("结果待核对").to_owned()
        } else if completed > 0 && !complete {
            format!("{state} {completed}/{}", items.len())
        } else {
            state.to_owned()
        };
        let color = if complete {
            if t.canvas < 0x808080 { 0xadd4bd } else { 0x008566 }
        } else if danger {
            t.danger
        } else {
            0xb77c24
        };
        let icon = operation_glyph(FileOperationKind::for_command(&entry.report.command));
        let subtitle = if complete { summary.transition.as_str() } else { status.as_str() };
        let description = card_description(operation, summary.has_filename.then_some(summary.name.as_str()),
            subtitle, if complete { t.muted } else { color }, t);
        let caption = if summary.has_filename { format!("{operation} · {} · {status}", summary.name) } else { format!("{operation} · {status}") };
        let action = HistoryAction::SelectReceipt(k, self.receipt_selection.snapshot_revision);
        let header_id: SharedString = format!("history-receipt-{}-{}", k.0, k.1).into();
        let state = if complete { Glyph::Check } else if danger { Glyph::Info } else { Glyph::History };
        let header = card_header(self.button(header_id.clone(), "", action.clone(), true, t, cx),
            icon, description, state, color, entry.recorded_at_ms, expanded, t);
        let line = div().w_full().min_w_0().flex().items_center().gap(px(3.)).p(px(3.))
            .child(self.record_selector((k, None), 9_250_000 + index as u64, t, cx))
            .child(self.disclosure(9_200_300 + index as u64, &caption, action, expanded, header, cx));
        let anchor = self.pending_reveal.as_ref()
            .filter(|(target, _)| *target == k)
            .map(|(_, anchor)| anchor.clone());
        let row = card_surface(header_id, expanded, t).anchor_scroll(anchor).child(line)
            .when(expanded,|d|d.child(self.render_receipt_details(entry,t,cx)));
        if let Some(frame)=&self.semantic_frame{
            crate::semantic::element(row,9_200_100+index as u64,1,fm_platform_windows::accessibility::Role::Group,
                caption,None,None,frame).description(Some(summary.tooltip)).into_any_element()
        }else{row.into_any_element()}
    }
    fn detail_line(&self,index:usize,row:usize,label:&str,icon:Glyph,value:String,location:card_summary::Endpoint<'_>,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let accessible=fm_settings::localization::format("history.detail.readout", &[("label", label.to_owned()), ("value", value.clone())]);let hint=value.clone();let theme=t.clone();
        let label_width = t.details_font_size * if label.is_ascii() { 6. } else { 4. };
        let mut line=div().w_full().min_w_0().flex().items_center().gap(px(6.)).min_h(px(27.))
            .child(crate::ui_style::glyph(icon,12.,t.muted))
            .child(div().min_w(px(label_width)).flex_none().whitespace_nowrap()
                .text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(label.to_owned()));
        line=line.child(div().id(("history-path-value",index*4+row)).flex_1().min_w_0().overflow_hidden().h(px((t.details_font_size * 1.5).ceil().max(22.))).child(middle_ellipsis::render(value,t))
            .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:theme.clone()}).into()));
        let base=9_220_000+index as u64*16+row as u64*2;
        if let card_summary::Endpoint::Path { file, .. }=location {
            line=line.child(self.row_action(base,tr("复制路径"),HistoryAction::CopyPath(file.clone()),true,t,cx));
        }
        if let Some((label,action))=location.locate() {
            line=line.child(self.row_action(base+1,label,action,true,t,cx));
        }
        if let Some(frame)=&self.semantic_frame{
            crate::semantic::element(line,9_230_000+index as u64*4+row as u64,1,fm_platform_windows::accessibility::Role::Label,accessible,None,None,frame).into_any_element()
        }else{line.into_any_element()}
    }
    fn record_selector(&self, pick: selection::Pick, node: u64, t: &ThemeSnapshot, cx: &mut Context<Self>) -> AnyElement {
        let whole_record = pick.1.is_some() && self.picked_records.contains_key(&(pick.0, None));
        let selected = whole_record || self.picked_records.contains_key(&pick);
        let label = tr(if pick.1.is_some() { "history.card.select_file" } else { "history.card.select_record" });
        let action = HistoryAction::PickRecord(pick, self.receipt_selection.snapshot_revision);
        let box_style=div().size(px(16.)).flex_none().rounded(px(crate::ui_style::inset_radius(crate::ui_style::Metrics::new(t).control_radius,3.))).border_1()
            .border_color(rgb(if selected{t.accent}else{t.border}))
            .bg(if selected{rgb(t.accent)}else{rgba(0)}).flex().items_center().justify_center()
            .when(selected,|d|d.child(crate::ui_style::glyph(Glyph::Check,11.,t.on_accent)));
        let body=self.button(("history-record-select",node),"",action.clone(),!whole_record,t,cx)
            .size(px(22.)).p_0().border_0().bg(rgba(0)).flex().items_center().justify_center().child(box_style);
        if let Some(frame)=&self.semantic_frame{
            let target=cx.entity().downgrade();let run:crate::semantic::Command=std::rc::Rc::new(move|_,cx|{let _=target.update(cx,|s,cx|s.dispatch(action.clone(),cx));});
            crate::semantic::element(body,node,1,fm_platform_windows::accessibility::Role::CheckBox,label,(!whole_record).then_some(crate::semantic::Route::Button{key:"history-record-select",run}),None,frame).disabled(whole_record).checked(selected).into_any_element()
        }else{body.into_any_element()}
    }
    fn render_receipt_details(&self,entry:&HistoryEntry,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let k = selection::key(entry);
        let visible = entry.report.items.iter().enumerate()
            .filter(|(index, _)| !self.hidden_records.contains_key(&(k, Some(*index)))).collect::<Vec<_>>();
        let range = card_summary::receipt_page(visible.len(), self.file_page);
        let page = range.start / 8;
        let pages = visible.len().div_ceil(8).max(1);
        let mut details=div().id("history-receipt-details").w_full().min_w_0().flex_none().px(px(9.)).pb(px(8.)).flex().flex_col().gap(px(6.));
        if entry.recorded_at_ms.is_some() {
            details = details.child(
                div().text_size(px(t.details_font_size)).text_color(rgb(t.muted))
                    .child(time_caption(entry.recorded_at_ms, true)),
            );
        }
        for (index, item) in &visible[range] {
            let index = *index;
            let view=card_summary::ReceiptView::new(item,title(entry));
            let result=card_summary::ReceiptView::result(item);
            let detail=div().w_full().min_w_0().border_t_1().border_color(rgba((t.border<<8)|0x65)).pt(px(7.)).flex().flex_col()
                .child(div().w_full().min_w_0().flex().items_center().gap(px(7.)).pb(px(6.))
                    .child(self.record_selector((k, Some(index)), 9_260_000 + index as u64, t, cx))
                    .child(crate::ui_style::glyph(Glyph::Document,16.,t.accent))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(view.name)))
                .when(!matches!(view.source, card_summary::Endpoint::Missing), |detail| detail
                    .child(self.detail_line(index,0,fm_settings::localization::tr("history.detail.source"),Glyph::Folder,view.source.text(),view.source,t,cx)))
                .when(!matches!(view.destination, card_summary::Endpoint::Missing), |detail| detail
                    .child(self.detail_line(index,1,fm_settings::localization::tr("history.detail.destination"),Glyph::Folder,view.destination.text(),view.destination,t,cx)))
                .child(self.detail_line(index,2,fm_settings::localization::tr("history.detail.result"),Glyph::Info,result,card_summary::Endpoint::Missing,t,cx));
            details=details.child(detail);
        }
        if entry.report.items.is_empty(){details=details.child(div().text_color(rgb(t.muted)).child(tr("history.card.no_details")));}
        let can_undo=self.snapshot.as_ref().and_then(|s|undo_target(s,self.busy))==Some(k.0);let can_redo=self.snapshot.as_ref().and_then(|s|redo_target(s,self.busy))==Some(k.0);
        let mut footer=div().w_full().min_w_0().flex().flex_wrap().items_center().justify_start().gap(px(5.));
        if pages>1{footer=footer.child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted))
            .child(format("history.card.file_page", &[("page", (page + 1).to_string()), ("pages", pages.to_string())])))
            .child(self.row_action(9_201_300,tr("上一页"),HistoryAction::ReceiptPage(k,self.receipt_selection.revision,false),page>0,t,cx))
            .child(self.row_action(9_201_301,tr("下一页"),HistoryAction::ReceiptPage(k,self.receipt_selection.revision,true),page+1<pages,t,cx));}
        if can_redo{footer=footer.child(self.row_action(9_200_500,fm_settings::localization::tr("history.card.redo"),HistoryAction::RedoOperation(k.0),true,t,cx));}
        footer=footer.child(div().flex_1());
        if can_undo{footer=footer.child(self.row_action(9_200_400,fm_settings::localization::tr("history.card.undo"),HistoryAction::UndoOperation(k.0),true,t,cx));}
        footer=footer.child(self.row_action(9_201_410,tr("history.card.hide"),HistoryAction::AskHide(k,self.receipt_selection.revision),true,t,cx));
        details=details.child(footer);
        if self.pending_hide==Some((k,self.receipt_selection.revision)){
            details=details.child(div().flex().flex_col().gap(px(5.)).child(tr("history.card.hide_hint"))
                .child(div().flex().gap(px(5.))
                    .child(self.row_action(9_201_411,tr("取消"),HistoryAction::CancelHide,true,t,cx))
                    .child(self.row_action(9_201_412,tr("history.card.hide_confirm"),HistoryAction::ConfirmHide(k,self.receipt_selection.revision),true,t,cx))));
        }
        details.into_any_element()
    }
}

#[cfg(test)]
mod localization_tests {
    use fm_settings::localization::{Language, format_at, lookup};

    #[::core::prelude::v1::test]
    fn localized_details_keep_paths_and_placeholder_like_filenames_verbatim() {
        const PATH: &str = r"C:\使用者\{label}\結果.txt";
        for language in Language::ALL {
            for key in ["history.detail.source", "history.detail.destination", "history.detail.result"] {
                let label = lookup(language, key).expect("history field label");
                let readout = format_at(language, "history.detail.readout",
                    &[("label", label.into()), ("value", PATH.into())]);
                assert!(readout.starts_with(label) && readout.ends_with(PATH));
            }
        }
        for (key, expected) in [
            ("history.detail.source", "Source"),
            ("history.detail.destination", "Destination"),
            ("history.detail.result", "Result"),
            ("以管理员身份重启", "Restart as administrator"),
            ("诊断与调试台", "Diagnostics and debugging"),
        ] {
            assert_eq!(lookup(Language::En, key), Some(expected));
        }
    }
}
