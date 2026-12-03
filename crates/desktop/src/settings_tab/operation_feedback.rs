//! Existing operation-center feedback styling, with explicit confirmation for captured deletes.
//! The host wiring patch mounts this in every Browser, not only on the Settings tab.
use crate::{Browser, TabKind, semantic, ui_style, operation_feedback_model};
use fm_platform_windows::accessibility::Role;
use gpui::{prelude::*, *};
#[path="history_popup_geometry.rs"] mod popup_geometry;

impl Browser {
    pub(crate) fn anchor_operation_panel(window: &Window, body: impl IntoElement, priority: usize) -> AnyElement {
        crate::notification_card::place(window, crate::notification_card::Position::Operations, body, priority)
    }

    pub(crate) fn compact_operation_feedback(&self,cx:&App)->operation_feedback_model::Feedback {
        let hub=self.operations.read(cx);
        let recent=hub.history.as_ref().and_then(|h|h.recent.last()).map(crate::operation_history::compact_summary)
            .unwrap_or_else(||fm_settings::localization::tr("最近操作").into());
        let mut feedback=operation_feedback_model::feedback(&hub.message,hub.terminal_message.as_deref(),hub.busy,
            self.preferences.read(cx).prefs.operations.show_progress,&recent);
        if hub.busy && (hub.delete_feedback.running_id().is_some()
            || crate::delete_feedback::active_transfer(hub.file_progress.as_ref()).is_some()) {
            feedback.label.clear();
            feedback.details = None;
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
        self.history_panel.update(cx,|panel,cx|panel.configure_popup(false,cx));
        self.accessibility_epoch+=1;cx.notify();
    }
    pub(crate) fn close_operation_details(&mut self,notice:Option<u64>,cx:&mut Context<Self>) {
        let notice=notice.or_else(||self.show_history.then(||self.operation_notification(cx)).flatten());
        if self.show_history && self.tabs[self.active].kind.has_address() {
            self.restore_list_focus = true;
        }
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
            if hub.operation_policy.pending_delete().is_some() {
                hub.operation_policy.cancel_delete();
                hub.message = fm_settings::localization::tr("已取消待确认的回收操作。").into();
                cx.notify();
            }
        });
    }

    pub(crate) fn render_settings_operation_feedback(&self, frame: &semantic::Frame, window:&Window, cx: &mut Context<Self>) -> Div {
        if self.workspace.as_ref().is_some_and(|b|b.embedded.is_some()) { return div(); }
        let t = self.theme.read(cx).clone();
        let hub = self.operations.read(cx);
        let pending = hub.operation_policy.pending_delete();
        let allowed = hub.settings_delete_available();

        let mut result = div().relative().w_full().min_w_0().flex_none().flex().flex_col();
        if !crate::workspace_host::panel_mode(self) {
            result=result.child(self.render_quick_hotkey_details(frame,window,cx));
        }
        if let Some(pending) = pending {
            let operation = pending.operation;
            let heading = fm_settings::localization::format("将这 {} 个项目移入回收站？", &[("0", format!("{}", pending.files.len()))]);
            let files = div().id("settings-captured-delete-files").w_full().min_w_0().max_h(px(160.))
                .overflow_y_scroll().children(pending.files.into_iter().enumerate().map(|(i, file)| {
                    let label = file.path.display().to_string();
                    semantic::element(div().w_full().min_w_0().child(crate::ui_elided_label::label(
                        label.clone(), t.details_font_size, crate::ui_elided_label::Elide::Middle)),
                        80000 + i as u64, 1, Role::Label, label, None, None, frame)
                }));
            let confirm = self.settings_button(53476, fm_settings::localization::tr("确认移入回收站"), allowed, move |host, cx| {
                host.operations.update(cx, |hub, cx| {
                    // Recheck every live host gate, including native Shell/drag and uncertain outcomes.
                    if !hub.settings_delete_available() {
                        hub.message = fm_settings::localization::tr("回收站任务仍在运行，待确认操作未执行。").into();
                        cx.notify();
                        return;
                    }
                    hub.confirm_preference_delete(operation, cx);
                });
            }, cx);
            let cancel = self.settings_button(53477, fm_settings::localization::tr("取消"), true, |host, cx| host.cancel_settings_delete(cx), cx);
            result = result.child(div().w_full().min_w_0().px_3().py_2().flex().flex_col().gap_2()
                .bg(ui_style::surface(&t, t.panel)).border_t_1().border_color(rgb(t.border))
                .child(semantic::element(div().child(heading.clone()), 53478, 1, Role::Label, heading, None, None, frame))
                .child(files).child(div().flex().flex_wrap().gap_2().child(cancel).child(confirm)));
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
            result=result.child(self.render_delete_feedback(frame,window,cx))
                .child(self.render_operation_history_popup(frame,window,cx))
                .child(self.render_update_popup(window,cx));
        }
        result
    }
    pub(crate) fn render_operation_history_popup(&self,frame:&semantic::Frame,window:&Window,cx:&mut Context<Self>)->Div {
        let mut result=div();
        if !self.show_history || !self.file_history_visible(cx){return result;}
        let notification=self.operation_notification(cx);let t=self.theme.read(cx).clone();
        let design=self.settings_design(cx);
        let geometry=popup_geometry::Geometry::new(f32::from(window.viewport_size().width),f32::from(window.viewport_size().height),true,design.control_height,design.card_gap,design.card_padding);
        let scroll=self.history_panel.read(cx).popup_scroll();let count=self.history_panel.read(cx).record_count();
        let focus=self.semantic_focus(91201,cx);let keyboard_focus=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|s.close_operation_details(notification,cx));
        let mouse=run.clone();let keyboard=run.clone();
        let close=crate::chrome_ui::action("history-card-close",fm_settings::localization::tr("关闭"),crate::ui_catalog::Glyph::Close.into(),false,true,false,&t)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){mouse(s,cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if keyboard_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){if !e.is_held{keyboard(s,cx);}cx.stop_propagation();}}));
        let close=semantic::element(close,91201,1,Role::Button,fm_settings::localization::tr("关闭"),Some(semantic::Route::Button{key:"operation-history-close",run}),Some(focus),frame);
        let key_scroll=scroll.clone();
        let card=crate::notification_card::surface(&t,"operation-history-popup",geometry.width)
            .max_h(px(geometry.max_height)).p(px(design.card_padding)).gap(px(design.card_gap))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{
                if e.keystroke.key=="escape"{s.close_operation_details(notification,cx);cx.stop_propagation();}
                else if matches!(e.keystroke.key.as_str(),"pageup"|"pagedown"|"home"|"end"){
                    let max=key_scroll.max_offset().height;let mut offset=key_scroll.offset();
                    offset.y=match e.keystroke.key.as_str(){"home"=>px(0.),"end"=>-max,"pageup"=>(offset.y+px(geometry.body_max_height*0.8)).min(px(0.)),_=>(offset.y-px(geometry.body_max_height*0.8)).max(-max)};
                    key_scroll.set_offset(offset);cx.notify();cx.stop_propagation();
                }
            }))
            .child(div().flex_none().flex().items_center().gap(px(t.gap))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(fm_settings::localization::tr("操作记录")))
                .child(div().px(px(t.gap)).rounded(px(crate::ui_style::CornerRadii::new(&t).row)).bg(ui_style::surface(&t,t.selected)).text_color(rgb(t.accent)).child(count.to_string()))
                .child(div().flex_1()).child(close))
            .child(div().relative().w_full().min_w_0().flex_none()
              .child(div().id("operation-history-scroll").w_full().pr(px(12.)).flex_none().min_h_0().max_h(px(geometry.body_max_height))
                .overflow_y_scroll().track_scroll(&scroll)
                .child(self.history_panel.clone()))
              .child(crate::operation_history::scroll_rail::render(self.history_panel.clone(),frame,&t,cx)));
        result.child(Self::anchor_operation_panel(window, card, 100))
    }
}
