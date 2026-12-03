//! Approved B: authoritative receipt details expand directly inside their row.
use super::*;
use crate::ui_catalog::Glyph;
use fm_settings::localization::{format, tr};

pub(super) fn time_caption(at: Option<u64>, full: bool) -> String {
    let time = at.map(crate::columns::format_local_timestamp).unwrap_or_default();
    match time.get(11..16) {
        Some(_) if full => time,
        Some(clock) => clock.into(),
        None => tr("history.card.time_unknown").into(),
    }
}

fn time_group(at: Option<u64>, today: Option<u32>) -> usize {
    match at.and_then(crate::columns::local_calendar_day) {
        Some(day) if Some(day) == today => 0,
        Some(_) => 1,
        None => 2,
    }
}
fn local_today() -> Option<u32> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .and_then(crate::columns::local_calendar_day)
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
        let key = (operation, 0);
        let group = self.snapshot.as_ref().and_then(|snapshot| {
            let entry = selection::unique(&snapshot.recent, key)?;
            self.visible_receipts(&snapshot.recent)
                .any(|(_, row)| selection::key(row) == key)
                .then(|| time_group(entry.recorded_at_ms, local_today()))
        });
        self.pending_hide = None;
        self.pending_reveal = None;
        if let Some(group) = group {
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
        self.feedback = Some("记录已变化，请重新选择。".into());
        cx.notify();
    }

    pub(crate) fn record_count(&self) -> usize {
        self.snapshot.as_ref().map_or(0, |history| history.recent.len().min(128))
            + self.settings_activity.len()
    }
    pub(crate) fn active_operation(&mut self,active:bool){self.active_operation=active;}
    fn disclosure(&self,node:u64,label:&str,action:HistoryAction,expanded:bool,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let button=self.button(("history-disclosure",node),"",action.clone(),true,t,cx)
            .size(px(25.)).p_0().border_0().bg(rgba(0)).flex().items_center().justify_center()
            .child(crate::ui_style::glyph(if expanded{Glyph::ChevronDown}else{Glyph::ChevronRight},12.,t.muted));
        if let Some(frame)=&self.semantic_frame{
            let target=cx.entity().downgrade();let run:crate::semantic::Command=std::rc::Rc::new(move|_,cx|{let _=target.update(cx,|s,cx|s.dispatch(action.clone(),cx));});
            crate::semantic::element(button,node,1,fm_platform_windows::accessibility::Role::Button,label,Some(crate::semantic::Route::Button{key:"receipt-disclosure",run}),None,frame).expanded(expanded).into_any_element()
        }else{button.into_any_element()}
    }
    pub(super) fn render_groups(&self,t:&ThemeSnapshot,cx:&mut Context<Self>)->Stateful<Div>{
        let mut rows=div().id("history-popup-records").w_full().min_w_0().flex_none().flex().flex_col().gap(px(4.));
        let mut pending_redo = self.settings_redo;
        for (index, activity) in self.settings_activity.iter().rev().enumerate() {
            let title = if activity.redo { "已重做设置更改" } else { "已撤回设置更改" };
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
        if self.snapshot.as_ref().is_none_or(|v|v.recent.is_empty()) {
            if !self.settings_activity.is_empty() { return rows; }
            return rows.child(div().py(px(24.)).px(px(12.)).flex().flex_col().items_center().gap(px(10.))
                .child(crate::ui_style::glyph(Glyph::History,26.,t.muted))
                .child(div().font_weight(FontWeight::MEDIUM).child("暂无操作记录"))
                .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child("复制、移动和重命名等文件操作会显示在这里。")));
        }
        let view=self.snapshot.as_ref().unwrap();
        let today = local_today();
        for group in 0..3{
            let entries=self.visible_receipts(&view.recent).filter(|(_,e)|time_group(e.recorded_at_ms,today)==group).collect::<Vec<_>>();
            if entries.is_empty(){continue;}
            let name=tr(["history.card.group_today","history.card.group_earlier","history.card.time_unknown"][group]);let open=self.groups[group];
            rows=rows.child(div().flex().items_center().gap(px(6.)).py(px(3.))
                .child(self.disclosure(9_200_020+group as u64,&format("history.card.group_title",&[("group",name.to_owned()),("count",entries.len().to_string())]),HistoryAction::ToggleGroup(group),open,t,cx))
                .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(name))
                .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(entries.len().to_string())));
            if open{for(index,entry)in entries{rows=rows.child(self.render_compact_row(index,entry,t,cx));}}
        }
        rows
    }
    pub(super) fn render_compact_row(&self,index:usize,entry:&HistoryEntry,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let k = selection::key(entry);
        let expanded = self.receipt_selection.key == Some(k);
        let visible = |index| !self.hidden_records.contains_key(&(k, Some(index)));
        let summary = card_summary::filtered(entry, visible);
        let operation = title(entry);
        let items = &entry.report.items;
        let completed = items.iter().filter(|item| matches!(item.state, ItemState::Complete)).count();
        let complete = completed == items.len();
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
        let dark=((t.canvas>>16)&255)*299+((t.canvas>>8)&255)*587+(t.canvas&255)*114<128000;
        let accent=if dark{t.accent}else{0x3d739f};
        let icon = operation_glyph(FileOperationKind::for_command(&entry.report.command));
        let description = div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
            .child(div().min_w_0().flex().items_center().gap(px(6.))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(operation))
                .when(summary.has_filename, |line| line.child(div().flex_1().min_w_0().truncate().child(summary.name.clone()))))
            .when(!complete, |description| description.child(
                div().w_full().min_w_0().overflow_hidden()
                    .text_size(px(t.details_font_size)).line_height(px((t.details_font_size * 1.25).ceil()))
                    .text_color(rgb(color)).child(crate::ui_elided_label::label(
                        status.clone(), t.details_font_size, crate::ui_elided_label::Elide::Tail,
                    ).with_inherited_line_height())));
        let line=div().w_full().min_w_0().flex().items_center().gap(px(7.)).p(px(7.))
            .child(self.record_selector((k, None), 9_250_000 + index as u64, t, cx))
            .child(div().size(px(24.)).flex_none().rounded(px(crate::ui_style::Metrics::new(t).control_radius)).bg(rgba((accent<<8)|0x12)).flex().items_center().justify_center().child(crate::ui_style::glyph(icon,16.,accent)))
            .child(description)
            .child(crate::ui_style::glyph(if complete { Glyph::Check } else if danger { Glyph::Info } else { Glyph::History },13.,color))
            .child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(time_caption(entry.recorded_at_ms,false)))
            .child(self.disclosure(9_200_300+index as u64,&format!("{}记录 #{}：{}",if expanded{"收起"}else{"展开"},k.0,summary.name),HistoryAction::SelectReceipt(k,self.receipt_selection.snapshot_revision),expanded,t,cx));
        let anchor = self.pending_reveal.as_ref()
            .filter(|(target, _)| *target == k)
            .map(|(_, anchor)| anchor.clone());
        let row=div().id(("history-compact-row",index)).w_full().min_w_0().flex_none().rounded(px(crate::ui_style::Metrics::new(t).card_radius)).border_1()
            .anchor_scroll(anchor)
            .border_color(if expanded{rgba((accent<<8)|0x70)}else{rgba((t.border<<8)|0x60)})
            .bg(if expanded{rgba((accent<<8)|0x0a)}else{rgba(0)}).flex().flex_col().child(line)
            .when(expanded,|d|d.child(self.render_receipt_details(entry,t,cx)));
        if let Some(frame)=&self.semantic_frame{
            let caption = if summary.has_filename { format!("{operation} · {}", summary.name) } else { operation.into() };
            crate::semantic::element(row,9_200_100+index as u64,1,fm_platform_windows::accessibility::Role::Group,
                format!("{caption} · {status}"),None,None,frame).description(Some(summary.tooltip)).into_any_element()
        }else{row.into_any_element()}
    }
    fn detail_line(&self,index:usize,row:usize,label:&str,icon:Glyph,value:String,location:card_summary::Endpoint<'_>,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement{
        let accessible=format!("{label}：{value}");let hint=value.clone();let theme=t.clone();
        let mut line=div().w_full().min_w_0().flex().items_center().gap(px(6.)).min_h(px(27.))
            .child(crate::ui_style::glyph(icon,12.,t.muted))
            .child(div().w(px(31.)).flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(label.to_owned()));
        line=line.child(div().id(("history-path-value",index*4+row)).flex_1().min_w_0().overflow_hidden().h(px(22.)).child(middle_ellipsis::render(value.clone(),t))
            .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:theme.clone()}).into()));
        let base=9_220_000+index as u64*16+row as u64*2;
        if let card_summary::Endpoint::Path { file, .. }=location {
            line=line.child(self.row_action(base,fm_settings::localization::tr("复制"),HistoryAction::CopyPath(file.clone()),true,t,cx));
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
        let label = if pick.1.is_some() { "选择这条文件记录" } else { "选择整条操作记录" };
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
                    .child(self.detail_line(index,0,fm_settings::localization::tr("来源"),Glyph::Folder,view.source.text(),view.source,t,cx)))
                .when(!matches!(view.destination, card_summary::Endpoint::Missing), |detail| detail
                    .child(self.detail_line(index,1,fm_settings::localization::tr("目标"),Glyph::Folder,view.destination.text(),view.destination,t,cx)))
                .child(self.detail_line(index,2,fm_settings::localization::tr("结果"),Glyph::Info,result,card_summary::Endpoint::Missing,t,cx));
            details=details.child(detail);
        }
        if entry.report.items.is_empty(){details=details.child(div().text_color(rgb(t.muted)).child("没有文件明细；请核对操作结果。"));}
        let can_undo=self.snapshot.as_ref().and_then(|s|undo_target(s,self.busy))==Some(k.0);let can_redo=self.snapshot.as_ref().and_then(|s|redo_target(s,self.busy))==Some(k.0);
        let mut footer=div().w_full().min_w_0().flex().flex_wrap().items_center().justify_start().gap(px(5.));
        if pages>1{footer=footer.child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(format!("文件明细 {} / {}",page+1,pages)))
            .child(self.row_action(9_201_300,"上一页",HistoryAction::ReceiptPage(k,self.receipt_selection.revision,false),page>0,t,cx))
            .child(self.row_action(9_201_301,"下一页",HistoryAction::ReceiptPage(k,self.receipt_selection.revision,true),page+1<pages,t,cx));}
        if can_redo{footer=footer.child(self.row_action(9_200_500,fm_settings::localization::tr("history.card.redo"),HistoryAction::RedoOperation(k.0),true,t,cx));}
        footer=footer.child(div().flex_1());
        if can_undo{footer=footer.child(self.row_action(9_200_400,fm_settings::localization::tr("history.card.undo"),HistoryAction::UndoOperation(k.0),true,t,cx));}
        footer=footer.child(self.row_action(9_201_410,"隐藏记录",HistoryAction::AskHide(k,self.receipt_selection.revision),true,t,cx));
        details=details.child(footer);
        if self.pending_hide==Some((k,self.receipt_selection.revision)){
            details=details.child(div().flex().flex_col().gap(px(5.)).child("本次运行中隐藏这条操作记录。可用“显示隐藏记录”恢复。")
                .child(div().flex().gap(px(5.))
                    .child(self.row_action(9_201_411,"取消",HistoryAction::CancelHide,true,t,cx))
                    .child(self.row_action(9_201_412,"确认隐藏",HistoryAction::ConfirmHide(k,self.receipt_selection.revision),true,t,cx))));
        }
        details.into_any_element()
    }
}
