//! Existing operation-center feedback styling, with explicit confirmation for captured deletes.
//! The host wiring patch mounts this in every Browser, not only on the Settings tab.
use crate::{Browser, TabKind, semantic, ui_style, operation_feedback_model};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};
#[path="history_popup_geometry.rs"] mod popup_geometry;

impl Browser {
    pub(crate) fn anchor_operation_panel(window: &Window, theme: &fm_contracts::ThemeSnapshot, body: impl IntoElement, priority: usize) -> AnyElement {
        crate::notification_card::place(window, crate::notification_card::Position::Operations(crate::chrome_ui::status_height(theme)), body, priority)
    }

    pub(crate) fn compact_operation_feedback(&self,cx:&App)->operation_feedback_model::Feedback {
        let hub=self.operations.read(cx);
        if !hub.busy && let Some(feedback) = hub.drop_message.and_then(|drop| drop.feedback(&hub.message)) {
            return feedback;
        }
        let recent=hub.history.as_ref().and_then(|h|h.recent.last()).map(crate::operation_history::compact_summary)
            .unwrap_or_else(||fm_settings::localization::tr("最近操作").into());
        let mut feedback=operation_feedback_model::feedback(&hub.message,hub.terminal_message.as_deref(),hub.busy,
            self.preferences.read(cx).prefs.operations.show_progress,&recent);
        if matches!(feedback.kind, operation_feedback_model::Kind::Idle | operation_feedback_model::Kind::Completion)
            && let Some((text, details)) = self.tabs.get(self.active).and_then(|tab| tab.session_limit_notice())
                .map(|label| (label, None)).or_else(|| self.current_folder_size_notice(hub))
        {
            feedback = operation_feedback_model::feedback(text, None, false, false, &recent);
            if let Some(details) = details { feedback.details = Some(details.to_owned()); }
        }
        if self.drop_notice.visible && !self.native_drags.dragging()
            && self.preferences.read(cx).prefs.operations.show_progress
            && matches!(feedback.kind, operation_feedback_model::Kind::Idle | operation_feedback_model::Kind::Completion)
        {
            feedback = operation_feedback_model::Feedback {
                kind: operation_feedback_model::Kind::Prepared,
                label: fm_settings::localization::tr("drag.waiting_for_target").into(),
                details: None,
            };
        }
        if hub.busy && hub.delete_feedback.running_id().is_some()
            && self.preferences.read(cx).prefs.operations.show_progress {
            feedback.label.clear();
            feedback.details = None;
        }
        if feedback.kind == operation_feedback_model::Kind::Notice
            && hub.delete_feedback.recycle_status.as_ref().is_some_and(|(_, original)| original == &hub.message)
        {
            feedback.label = fm_settings::localization::tr("文件正被占用").into();
            return feedback;
        }
        if feedback.kind==operation_feedback_model::Kind::Notice {
            if let Some(label)=crate::directory_read_status::native_operation_notice(&hub.message){
                feedback.label=label;
                feedback.details=Some(crate::directory_read_status::native_operation_details(&hub.message));
            }
        }
        feedback
    }
    pub(crate) fn toggle_operation_details(&mut self,cx:&mut Context<Self>) {
        self.request_operation_details(None, cx);
    }
    pub(crate) fn request_operation_details(&mut self, operation: Option<u64>, cx: &mut Context<Self>) {
        if crate::workspace_host::route_operation_details(self, operation, cx) { return; }
        self.operation_details_from(operation, cx);
    }
    pub(crate) fn operation_details_from(&mut self, operation: Option<u64>, cx: &mut Context<Self>) {
        if !self.file_history_visible(cx) { self.suspend_operation_details(cx); return; }
        if self.show_history && operation.is_none() {
            self.close_operation_details(None, cx);
            return;
        }
        self.show_history = true;
        if operation.is_some() {
            self.sync_history_panel(cx);
        }
        let details = operation.is_none().then(|| self.compact_operation_feedback(cx).details).flatten();
        self.history_panel.update(cx, |panel, cx| {
            panel.feedback(details, cx);
            panel.configure_popup(true, cx);
            if let Some(operation) = operation {
                panel.reveal_operation(operation, cx);
            }
        });
        self.accessibility_epoch+=1;cx.notify();
    }
    /// Close presentation on search/page transitions without acknowledging an
    /// operation notification or discarding any undo/recovery record.
    pub(crate) fn suspend_operation_details(&mut self,cx:&mut Context<Self>) {
        if !self.show_history { return; }
        self.show_history=false;
        self.restore_history_focus=false;
        self.history_panel.update(cx,|panel,cx|panel.configure_popup(false,cx));
        self.accessibility_epoch+=1;cx.notify();
    }
    pub(crate) fn close_operation_details(&mut self,notice:Option<u64>,cx:&mut Context<Self>) {
        let notice=notice.or_else(||self.show_history.then(||self.operation_notification(cx)).flatten());
        self.restore_history_focus = self.show_history;
        self.show_history=false;
        self.history_panel.update(cx,|panel,cx|panel.configure_popup(false,cx));
        if let Some(id)=notice {self.operations.update(cx,|h,cx|{if h.operation_effects.as_ref().is_some_and(|e|e.operation==id){h.take_operation_notification();cx.notify();}});}
        self.accessibility_epoch+=1;cx.notify();
    }
    pub(crate) fn operation_notification(&self,cx:&App)->Option<u64> {
        self.preferences.read(cx).prefs.operations.notify.then(||self.operations.read(cx).operation_effects.as_ref()
            .and_then(|e|e.notification.as_ref().map(|n|n.operation))).flatten()
    }
    pub(crate) fn render_operation_notification_dismiss(&self,operation:u64,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let focus=self.semantic_focus(53479,cx);let keyboard_focus=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(move|host,cx|{
            host.operations.update(cx,|hub,cx|{
                if hub.operation_effects.as_ref().is_some_and(|effects|effects.operation==operation) {
                    hub.take_operation_notification();cx.notify();
                }
            });
        });
        let mouse=run.clone();let keyboard=run.clone();
        semantic::element(div().id("operation-notice-dismiss").size(px(if self.is_primary {20.} else {24.})).flex_shrink_0().flex().items_center().justify_center()
            .rounded(px(crate::ui_style::CornerRadii::new(&t).control)).cursor_pointer().hover(|d|d.bg(ui_style::surface(&t,t.hover)))
            .child(ui_style::glyph(crate::ui_catalog::Glyph::Close,if self.is_primary {10.} else {12.},t.muted)).track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){mouse(s,cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if keyboard_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space") {
                    if !e.is_held{keyboard(s,cx);}cx.stop_propagation();
                }
            })),53479,1,Role::Button,fm_settings::localization::tr("关闭完成提醒"),Some(semantic::Route::Button{key:"operation-notice-dismiss",run}),Some(focus),frame).into_any_element()
    }
    pub(crate) fn cancel_settings_delete(&self, cx: &mut App) {
        self.operations.update(cx, |hub, cx| {
            if let Some(pending) = hub.operation_policy.pending_delete() {
                hub.operation_policy.cancel_delete();
                if pending.recycle_failure.is_some() {
                    hub.delete_feedback.cancel_choice(pending.operation);
                    hub.history_ui_revision = hub.history_ui_revision.wrapping_add(1);
                    if self.preferences.read(cx).prefs.operations.notify {
                        hub.delete_feedback.settings_result(
                            fm_settings::localization::tr("operation.permanent_delete_cancelled").into(),
                            String::new(), false,
                        );
                    }
                }
                hub.message = fm_settings::localization::tr(if pending.permanent { "operation.permanent_delete_cancelled" }
                    else if pending.network_count > 0 { "operation.network_delete_cancelled" }
                    else { "已取消待确认的回收操作。" }).into();
                cx.notify();
            }
        });
    }

    pub(crate) fn cancel_recycle_decision(&mut self, operation: u64, cx: &mut Context<Self>) {
        if self.operations.read(cx).operation_policy.pending_delete_operation() == Some(operation) {
            self.cancel_settings_delete(cx);
            self.restore_list_focus = true;
            cx.notify();
        }
    }

    pub(crate) fn render_recycle_confirmation(
        &self, operation: u64, window: &Window, frame: &semantic::Frame, cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::operation_dialog::{self as dialog, Tone};
        use fm_settings::localization::{format, tr};
        let hub = self.operations.read(cx);
        let pending = hub.operation_policy.pending_delete().filter(|p| p.operation == operation)?;
        let allowed = hub.settings_delete_available();
        let count = pending.files.len();
        let network = pending.network_count;
        let permanent = pending.permanent;
        let failure = pending.recycle_failure;
        let t = self.theme.read(cx).clone();
        let heading = format(if permanent {
            if count == 1 { "operation.recycle.confirm_one" } else { "operation.recycle.confirm_many" }
        } else if network > 0 {
            "operation.network_delete_confirm"
        } else {
            "将这 {} 个项目移入回收站？"
        }, &[("0", count.to_string())]);
        let header = semantic::element(dialog::heading(heading.clone(), crate::ui_catalog::Glyph::Recycle, &t),
            53480, 1, Role::Label, heading, None, None, frame);
        let row_height = (t.details_font_size * 1.25 + 9.).ceil().max(26.);
        let row_frame = frame.clone();
        let row_theme = t.clone();
        let files = uniform_list("recycle-confirmation-files", count, move |visible, _, _| {
            visible.map(|i| {
                let label = pending.files[i].path.display().to_string();
                let row = div().w_full().h(px(row_height)).px(px(8.)).flex().items_center()
                    .when(i % 2 == 1, |row| row.bg(rgb(row_theme.canvas)))
                    .child(dialog::line(("recycle-confirmation-path", i), label.clone(), &row_theme,
                        crate::ui_elided_label::Elide::Directory));
                semantic::element(row, 80000 + i as u64, 1, Role::Label, label, None, None, &row_frame)
            }).collect::<Vec<_>>()
        }).w_full().h(px(count.min(6) as f32 * row_height));
        let explanation = if let Some(reason) = failure {
            use fm_application::operation_policy::RecycleFailure;
            tr(match reason {
                RecycleFailure::TooLarge => "operation.recycle.too_large_warning",
                RecycleFailure::InsufficientSpace => "operation.recycle.space_warning",
                RecycleFailure::RemovableBin => "operation.recycle.removable_warning",
                RecycleFailure::Unavailable => "operation.permanent_delete_no_bin",
            }).to_owned()
        } else if permanent {
            tr(if self.preferences.read(cx).prefs.operations.permanent_delete {
                "operation.direct_permanent_delete_help"
            } else {
                "operation.permanent_delete_no_bin"
            }).to_owned()
        } else if network == 0 {
            tr("operation.recycle_restore").to_owned()
        } else if network == count {
            tr("operation.network_delete_no_bin").to_owned()
        } else {
            format("operation.network_delete_mixed", &[("network", network.to_string()), ("local", (count - network).to_string())])
        };
        let body = div().flex().flex_col().gap(px(8.))
            .child(semantic::element(dialog::subtitle(explanation.clone(), &t),
                53481, 1, Role::Label, explanation, None, None, frame))
            .child(div().w_full().min_w_0().overflow_hidden()
                .border_1().border_color(rgb(t.border)).rounded(px(ui_style::Metrics::new(&t).control_radius))
                .child(files));
        let cancel = dialog::button(self, dialog::CANCEL_RECYCLE, tr("取消"), Tone::Quiet, true,
            move |host, cx| host.cancel_recycle_decision(operation, cx), frame, cx);
        let confirm = dialog::button(self, dialog::RECYCLE,
            tr(if permanent { "operation.permanent_delete" }
                else if network > 0 { "operation.network_delete_button" } else { "确认移入回收站" }),
            if permanent || network > 0 { Tone::Danger } else { Tone::Primary }, allowed,
            move |host, cx| {
                let submitted = host.operations.update(cx, |hub, cx| {
                    if hub.operation_policy.pending_delete_operation() != Some(operation) { return false; }
                    if !hub.settings_delete_available() {
                        hub.message = tr("回收站任务仍在运行，待确认操作未执行。").into();
                        cx.notify();
                        return false;
                    }
                    hub.confirm_preference_delete(operation, cx);
                    hub.operation_policy.pending_delete_operation().is_none()
                });
                if submitted {
                    host.restore_list_focus = true;
                    cx.notify();
                }
            }, frame, cx);
        let footer = dialog::actions().child(cancel).child(confirm);
        Some(dialog::panel("recycle-confirmation-card", window, dialog::width(window, 530.), &t, header, body, footer))
    }

    pub(crate) fn render_settings_operation_feedback(&self, frame: &semantic::Frame, window:&Window, cx: &mut Context<Self>) -> Div {
        if self.workspace.as_ref().is_some_and(|b|b.embedded.is_some()) { return div(); }
        let t = self.theme.read(cx).clone();
        let mut result = div().relative().w_full().min_w_0().flex_none().flex().flex_col();
        if !crate::workspace_host::panel_mode(self) {
            result=result.child(self.render_quick_hotkey_details(frame,window,cx));
        }
        // Running transfers and recycle requests use the floating progress card.
        let standalone = !self.is_primary && !matches!(self.tabs[self.active].kind, TabKind::Home | TabKind::Recycle);
        if standalone && self.file_history_visible(cx) {
            let recent = self.render_main_recent(frame, cx);
            result = result.child(crate::chrome_ui::status("", recent, &t)
                .w(window.viewport_size().width)
                .bg(ui_style::surface(&t, t.panel)));
        }
        if self.tabs[self.active].panes.model.geometry.layout == crate::workspace_host::pane_geometry::Layout::Single {
            result=result.child(self.render_operation_notifications(frame,window,cx))
                .child(self.render_operation_history_popup(frame,window,cx))
                .child(self.render_update_popup(window,cx));
        }
        result
    }
    pub(crate) fn render_operation_history_popup(&self,frame:&semantic::Frame,window:&Window,cx:&mut Context<Self>)->Div {
        let mut result=div();
        if !self.show_history || !self.file_history_visible(cx){return result;}
        let notification=self.operation_notification(cx);let t=self.theme.read(cx).clone();
        let design = crate::chrome_ui::metrics(&t);
        // The rail lives in the outside gutter. Reserve the same inset on
        // both sides and leave a little paint room below the last border.
        let padding = crate::chrome_ui::popup_padding(&t).max(10.);
        let geometry=popup_geometry::Geometry::new(f32::from(window.viewport_size().width),f32::from(window.viewport_size().height),true,design.control_height,design.gap,padding);
        let panel = self.history_panel.read(cx);
        let (scroll, count, panel_focus, entry) = (panel.popup_scroll(), panel.record_count(), panel.focus_handle(cx), panel.popup_entry_id());
        let focus=self.semantic_focus(91201,cx);let keyboard_focus=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|s.close_operation_details(notification,cx));
        let mouse=run.clone();let keyboard=run.clone();
        let close=crate::chrome_ui::action("history-card-close",fm_settings::localization::tr("关闭"),crate::ui_catalog::Glyph::Close.into(),false,true,false,&t)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){mouse(s,cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){if !e.is_held{keyboard(s,cx);}cx.stop_propagation();}}));
        let close=semantic::element(close,91201,1,Role::Button,fm_settings::localization::tr("关闭"),Some(semantic::Route::Button{key:"operation-history-close",run}),Some(focus),frame);
        let label = fm_settings::localization::tr("history.card.clear_records");
        let clear_focus = self.semantic_focus(91202, cx);
        let clear_run: semantic::Command = std::rc::Rc::new(|s, cx| {
            s.history_panel.update(cx, |panel, cx| panel.clear_records(cx));
        });
        let mouse_clear = clear_run.clone();
        let keyboard_clear = clear_run.clone();
        let clear_key_focus = clear_focus.clone();
        let clear = crate::chrome_ui::action_face("history-card-clear", label, None, true, count > 0, false, false, false, true, &t)
            .track_focus(&clear_focus).tab_stop(count > 0)
            .when(count > 0, |clear| clear
                .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                    if !event.is_keyboard() { mouse_clear(s, cx); }
                    cx.stop_propagation();
                }))
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                    if clear_key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        if !event.is_held { keyboard_clear(s, cx); }
                        cx.stop_propagation();
                    }
                })));
        let clear = semantic::element(clear, 91202, 1, Role::Button, label,
            Some(semantic::Route::Button { key: "operation-history-clear", run: clear_run }),
            Some(clear_focus), frame).disabled(count == 0);
        let key_scroll=scroll.clone();
        let card=crate::notification_card::floating(&t,"operation-history-popup",geometry.width)
            .max_h(px(geometry.max_height)).p(px(padding)).gap(px(design.gap)).track_focus(&panel_focus)
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{
                if e.keystroke.key=="escape"{s.close_operation_details(notification,cx);cx.stop_propagation();}
                else if matches!(e.keystroke.key.as_str(),"pageup"|"pagedown"|"home"|"end"){
                    let max=key_scroll.max_offset().height;let mut offset=key_scroll.offset();
                    offset.y=match e.keystroke.key.as_str(){"home"=>px(0.),"end"=>-max,"pageup"=>(offset.y+px(geometry.body_max_height*0.8)).min(px(0.)),_=>(offset.y-px(geometry.body_max_height*0.8)).max(-max)};
                    key_scroll.set_offset(offset);cx.notify();cx.stop_propagation();
                }
            }))
            .child(div().flex_none().flex().items_center().gap(px(8.))
                .pb(px(8.)).border_b_1().border_color(rgba((t.border << 8) | 0x58))
                .child(div().size(px(26.)).flex_none().rounded(px(7.))
                    .bg(rgba((t.accent << 8) | 0x16))
                    .flex().items_center().justify_center()
                    .child(ui_style::glyph(crate::ui_catalog::Glyph::History, 13.5, t.accent)))
                .child(div().min_w_0().text_size(px(t.font_size.max(ui_style::Typography::BODY + 1.))).font_weight(FontWeight::SEMIBOLD)
                    .child(fm_settings::localization::tr("操作记录")))
                .child(div().px(px(8.)).py(px(1.5)).rounded_full()
                    .bg(rgba((t.accent << 8) | 0x14))
                    .text_size(px(t.details_font_size))
                    .font_weight(FontWeight::SEMIBOLD).text_color(rgb(t.accent))
                    .child(count.to_string()))
                .child(div().flex_1()).child(clear).child(close))
            .child(div().relative().w_full().min_w_0().flex_none()
              .child(div().id("operation-history-scroll").w_full().pb(px(3.)).flex_none().min_h_0().max_h(px(geometry.body_max_height))
                .overflow_y_scroll().track_scroll(&scroll).flex().flex_col().gap(px(8.))
                .children(self.render_transfer_requests(cx))
                .child(self.history_panel.clone()))
              .child(crate::operation_history::scroll_rail::render(self.history_panel.clone(),frame,&t,cx)));
        let card = ui_style::appear_menu(entry, card, &t, true);
        result.child(Self::anchor_operation_panel(window, &t, card, 100))
    }
}
