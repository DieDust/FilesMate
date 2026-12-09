//! A short-lived surface for the current recycle action, separate from the durable history.
use crate::*;
use fm_settings::localization::{current, Language};
use fm_platform_windows::accessibility::Role;
use std::time::{Duration,Instant};

fn label(zh:&'static str,tw:&'static str,en:&'static str,ja:&'static str)->&'static str {
    match current(){Language::ZhCn=>zh,Language::ZhTw=>tw,Language::En=>en,Language::Ja=>ja}
}
fn running()->&'static str {fm_settings::localization::tr("正在移到回收站")}
fn unsuccessful()->&'static str {label("未移到回收站","未移到資源回收筒","Not moved to the Recycle Bin","ごみ箱に移動できませんでした")}
fn successful()->&'static str {label("已移到回收站","已移到資源回收筒","Moved to the Recycle Bin","ごみ箱に移動しました")}
fn busy_hint()->&'static str {label("文件或文件夹被占用。请关闭正在使用它的程序后重试。","檔案或資料夾正在使用中。請先關閉使用它的程式再重試。","File or folder in use. Close the program using it, then try again.","ファイルまたはフォルダーは使用中です。使用中のアプリを閉じて再試行してください。")}
fn access_hint()->&'static str {label("访问被拒绝，请检查权限。","存取遭拒，請檢查權限。","Access denied. Check permissions.","アクセスが拒否されました。アクセス権を確認してください。")}
fn unknown_hint()->&'static str {label("结果未确认，请先检查原位置和回收站。","結果未確認，請先檢查原位置及資源回收筒。","Outcome unconfirmed. Check the original location and Recycle Bin first.","結果は未確認です。元の場所とごみ箱を先に確認してください。")}
fn lock(error:&str)->bool {
    let e=error.trim_end().to_ascii_lowercase();
    ["(os error 32)","(os error 33)","(0x80070020)","(0x80070021)"].iter().any(|suffix|e.ends_with(suffix))
}
fn denied(error:&str)->bool{
    let e=error.trim_end().to_ascii_lowercase();
    e.ends_with("(os error 5)")||e.ends_with("(0x80070005)")
}
fn target(file:&LocatedFile)->String {file.path.display().to_string()}
fn lines(s:String)->String {s.chars().map(|c|if c.is_control() && c!='\n'{' '}else{c}).take(1024).collect()}
#[derive(Clone)]
struct Notice {
    revision: u64,
    id: u64,
    title: String,
    details: String,
    path: Option<String>,
    explorer: Option<LocatedFile>,
    recycled_batch: Option<(String, usize)>,
    error: bool,
    expires: Option<Instant>,
    retry: bool,
    terminal: bool,
}

fn active_items(progress: &FileOperationProgress, total: u64) -> u64 {
    let items = &progress.items;
    items.completed.saturating_add(items.skipped).saturating_add(items.failed)
        .saturating_add(items.cancelled).saturating_add(items.outcome_unknown).min(total)
}
pub(super) fn active_transfer(progress: Option<&FileOperationProgress>) -> Option<&FileOperationProgress> {
    progress.filter(|progress| !progress.status.terminal()
        && matches!(progress.kind, FileOperationKind::Copy | FileOperationKind::Move))
}
#[derive(Default)]
pub(super) struct State {
    revision: u64,
    card: Option<Notice>,
    previous: Option<Notice>,
    active: Option<FileRequest>,
    retry: Option<FileRequest>,
    dismissed_transfer: Option<u64>,
}
impl State {
    fn put(&mut self,id:u64,title:String,details:String,error:bool,seconds:Option<u64>,retry:bool){
        self.revision = self.revision.wrapping_add(1);
        let now = Instant::now();
        if let Some(mut previous) = self.card.take().filter(|notice|
            notice.id != id && notice.terminal && notice.expires.is_some_and(|until| until > now))
        {
            previous.expires = Some(now + Duration::from_secs(8));
            previous.retry = false;
            self.previous = Some(previous);
        }
        self.card=Some(Notice{revision:self.revision,id,title,details:lines(details),path:None,explorer:None,recycled_batch:None,error,
            expires:seconds.map(|n|now+Duration::from_secs(n)),retry,terminal:false});
        if !retry {self.retry=None}
    }
    pub(super) fn started(&mut self,r:FileRequest){
        let id=r.captured.id;
        self.active = Some(r);
        self.put(id, running().into(), String::new(), false, None, false);
    }
    pub(super) fn running_id(&self)->Option<u64>{self.active.as_ref().map(|r|r.captured.id)}
    pub(super) fn preflight(&mut self,id:u64){self.put(id,fm_settings::localization::tr("正在核对选择，尚未移到回收站").into(),String::new(),false,Some(15),false)}
    pub(super) fn hide_preflight(&mut self,id:u64){if self.card.as_ref().is_some_and(|c|c.id==id){self.card=None;self.retry=None}}
    pub(super) fn error(&mut self,id:u64,detail:String){self.put(id,unsuccessful().into(),detail,true,Some(14),false)}
    pub(super) fn settings_result(&mut self, title: String, details: String, error: bool) {
        if self.active.is_none() {
            self.put(crate::next(),title,details,error,Some(if error { 8 } else { 4 }), false);
        }
    }
    pub(super) fn expire(&mut self) -> bool {
        let now = Instant::now();
        let expired = |notice: &Option<Notice>| notice.as_ref().and_then(|n| n.expires).is_some_and(|until| now >= until);
        let current = expired(&self.card);
        let previous = expired(&self.previous);
        if current { self.card = None; self.retry = None; }
        if previous { self.previous = None; }
        current || previous
    }
    fn dismiss(&mut self, rev: u64) {
        if self.card.as_ref().is_some_and(|n| n.revision == rev) {
            self.card = None;
            self.retry = None;
        }
        if self.previous.as_ref().is_some_and(|n| n.revision == rev) {
            self.previous = None;
        }
    }
    pub(super) fn finish(&mut self,r:&FileReport){
        if !matches!(r.command,FileCommand::Recycle)||self.running_id()!=Some(r.operation){return}
        let request=self.active.take().unwrap();
        let total=request.captured.sources.len();
        let done=r.items.iter().filter(|item|matches!(item.state,ItemState::Complete)&&item.source_removed).count();
        let complete=total>0 && done==total && r.items.len()==total &&
            r.items.iter().enumerate().all(|(i,item)|item.item==i && item.source.as_ref()==request.captured.sources.get(i));
        if complete {
            let recycled_batch = if total > 1 {
                request.captured.sources[0].path.file_name()
                    .map(|name| (lines(name.to_string_lossy().into_owned()), total))
            } else {
                None
            };
            let detail = if total > 1 && recycled_batch.is_none() {
                fm_settings::localization::format("{} 项", &[("0", total.to_string())])
            } else {
                String::new()
            };
            self.put(r.operation, successful().into(), detail, false, Some(4), false);
            if let Some(card) = &mut self.card {
                card.terminal = true;
                card.recycled_batch = recycled_batch;
                if total == 1 { card.path = request.captured.sources.first().map(target); }
            }
            return;
        }
        let uncertain=r.items.is_empty() || r.items.len()!=total || r.items.iter().any(|i|matches!(i.state,ItemState::OutcomeUnknown(_)) || (matches!(i.state,ItemState::Complete)!=i.source_removed));
        let title=if done>0 {format!("{} {done}/{total}",successful())}else if uncertain {label("移到回收站的结果未确认","移到資源回收筒的結果未確認","Recycle outcome unconfirmed","ごみ箱への移動結果は未確認です").into()}else{unsuccessful().into()};
        let bad=r.items.iter().find(|i|matches!(i.state,ItemState::OutcomeUnknown(_)))
            .or_else(||r.items.iter().find(|i|!matches!(i.state,ItemState::Complete)||!i.source_removed));
        let mut retry=false;let mut details=String::new();
        let path = bad.and_then(|item| item.source.as_ref()).map(target);
        if let Some(i)=bad {
            if !i.source_removed && matches!(&i.state, ItemState::Failed(e) if lock(e)) {
                details.push_str(busy_hint()); details.push('\n');
            }
            match &i.state {
                ItemState::Failed(e)=>{
                    if i.source_removed{details.push_str(unknown_hint());details.push('\n');}
                    else if lock(e) {
                        retry=total==1&&r.items.len()==1&&i.item==0&&i.source.is_some()&&i.source.as_ref()==request.captured.sources.first() && i.source.as_ref().is_some_and(|f|f.id.volume!=0&&f.id.object!=0);
                    } else if denied(e) {details.push_str(access_hint());details.push('\n');}
                    let friendly=crate::operation_feedback_model::recycle_error_details(r);
                    details.push_str(if friendly.len()==1{friendly[0].as_str()}else{e.as_str()});
                }
                ItemState::OutcomeUnknown(_)=>details.push_str(unknown_hint()),
                ItemState::Cancelled=>details.push_str(label("已取消","已取消","Cancelled","キャンセルされました")),
                ItemState::Skipped=>details.push_str(label("已跳过","已略過","Skipped","スキップしました")),
                ItemState::Complete=>details.push_str(unknown_hint()),
            }
        } else {details.push_str(unknown_hint());}
        self.put(r.operation,title,details,true,Some(14),retry);
        if let Some(card) = &mut self.card {
            card.path = path;
            card.explorer = bad.filter(|item| crate::operation_feedback_model::recycle_native_refusal(item))
                .and_then(|item| item.source.clone());
            card.terminal = true;
        }
        if retry {self.retry=Some(request);}
    }
}
impl Browser {
    pub(crate) fn render_delete_feedback(&self,frame:&semantic::Frame,window:&Window,cx:&mut Context<Self>)->Div {
        let hub = self.operations.read(cx);
        if self.show_history || self.operation_decision_open(cx) { return div(); }
        let show_progress = self.preferences.read(cx).prefs.operations.show_progress;
        let transfer = active_transfer(hub.file_progress.as_ref()).filter(|_| hub.busy).filter(|p|
            show_progress && hub.delete_feedback.dismissed_transfer != Some(p.operation)).cloned();
        let previous = hub.delete_feedback.previous.clone();
        let current = if let Some(progress) = transfer.as_ref() {
            let finishing = progress.phase == "copy-pause-window-ended"
                || progress.current_bytes.is_some_and(|bytes| bytes.total.is_some_and(|total| bytes.completed == total));
            let title = if finishing {
                label("正在校验并保存…", "正在驗證並儲存…", "Verifying and saving…", "検証して保存中…")
            } else if progress.kind == FileOperationKind::Copy {
                label("正在复制", "正在複製", "Copying files", "コピー中")
            } else { label("正在移动", "正在移動", "Moving files", "移動中") };
            Some(Notice { revision: progress.operation, id: progress.operation, title: title.into(),
                details: String::new(), path: progress.source.as_ref().map(target), explorer: None, error: false,
                recycled_batch: None, expires: None, retry: false, terminal: false })
        } else { hub.delete_feedback.card.clone() };
        let transfer_notice = self.preferences.read(cx).prefs.operations.notify
            .then(|| self.history_panel.read(cx).transfer_notification()).flatten();
        if previous.is_none() && current.is_none() && transfer_notice.is_none() { return div(); }
        let width = (f32::from(window.viewport_size().width) - 24.).clamp(1., 340.);
        let mut stack = div().flex().flex_col().gap(px(self.theme.read(cx).gap));
        if let Some(previous) = previous {
            stack = stack.child(self.render_file_notice(previous, None, 10, width, frame, cx));
        }
        if let Some(notice) = transfer_notice {
            let theme = self.theme.read(cx).clone();
            let accent = if notice.error { theme.danger } else { theme.accent };
            let dismiss_key = notice.key.clone();
            let close = self.management_action(897642, fm_settings::localization::tr("关闭"), ui_catalog::Glyph::Close,
                true, move |host, cx| {
                    host.history_panel.update(cx, |panel, cx| panel.dismiss_transfer_notification(&dismiss_key, cx));
                    cx.notify();
                }, cx);
            let title = semantic::element(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD)
                .child(notice.title.clone()), 897641, 1, Role::Label, notice.title, None, None, frame);
            let card = crate::notification_card::surface(&theme, "operation-transfer-notice", width)
                .gap(px((theme.gap * 0.85).max(8.))).p(px((theme.gap * 1.4).max(12.)))
                .child(crate::notification_card::heading(notice.icon, accent, title, close))
                .child(semantic::element(div().pl(px(42.)).min_w_0().truncate().text_color(rgb(theme.muted))
                    .child(notice.detail.clone()), 897643, 1, Role::Label, notice.detail, None, None, frame))
                .when(self.file_history_visible(cx), |body| body.child(div().w_full().flex().justify_end()
                    .child(self.settings_button(897644, fm_settings::localization::tr("history.card.view_activity"), true,
                        { let key = notice.key.clone(); move |host, cx| host.open_transfer_record(Some(&key), cx) }, cx))));
            let id: SharedString = format!("operation-transfer-notice-{}", notice.key).into();
            stack = stack.child(ui_style::appear_menu(id, card, &theme, true));
        }
        if let Some(current) = current {
            stack = stack.child(self.render_file_notice(current, transfer.as_ref(), 0, width, frame, cx));
        }
        div().child(Self::anchor_operation_panel(window, stack, 90))
    }

    fn render_file_notice(&self, n: Notice, transfer: Option<&FileOperationProgress>,
        offset: u64, width: f32, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.operations.read(cx);
        let show_progress = self.preferences.read(cx).prefs.operations.show_progress;
        let running = hub.delete_feedback.active.as_ref().filter(|request| request.captured.id == n.id);
        let live = hub.file_progress.as_ref().filter(|progress| progress.operation == n.id);
        let total = running.map(|request| request.captured.sources.len() as u64)
            .or_else(|| transfer.map(|progress| progress.source_count));
        let progress = total.filter(|_| show_progress).map(|total| {
            let done = live.map_or(0, |p| active_items(p, total));
            let item_ratio = if total == 0 { 0. } else { done as f32 / total as f32 };
            let fraction = transfer.map_or(0., |p| {
                if let Some(percent) = p.percentage.filter(|percent| percent.basis == ProgressBasis::Bytes) {
                    return f32::from(percent.value) / 100.;
                }
                p.current_bytes.and_then(|counter| counter.total.filter(|total| *total > 0)
                    .map(|total| counter.completed.min(total) as f32 / total as f32))
                    .filter(|_| total > 0 && done < total)
                    .map_or(item_ratio, |current| (done as f32 + current) / total as f32)
            });
            let items = live.filter(|p| p.counters_reliable && total > 1).map(|p| p.items);
            (done, total, item_ratio.max(fraction).clamp(0., if transfer.is_some() { 0.99 } else { 1. }), items)
        });
        let path = running.and_then(|request| live.and_then(|progress| progress.source.as_ref())
            .or_else(|| request.captured.sources.first())).map(target).or(n.path);
        let active = transfer.map(|progress| progress.kind).or(running.map(|_| FileOperationKind::Recycle));
        let record_kind = hub.history.as_ref().and_then(|history|
            history.recent.iter().find(|entry| entry.report.operation == n.id && entry.direction.is_none()))
            .map(|entry| FileOperationKind::for_command(&entry.report.command));
        let recorded = active.is_none() && record_kind.is_some() && self.file_history_visible(cx);
        let transferred = transfer.is_some();
        let identity = (if transferred { "transfer-notice-entry" } else { "delete-notice-entry" }, n.revision);
        let theme = self.theme.read(cx).clone();
        let rev = n.revision;
        let accent = if n.error { theme.danger } else { theme.accent };
        let close = self.management_action(897623 + offset, fm_settings::localization::tr("关闭"),
            ui_catalog::Glyph::Close, true, move |host, cx| {
                host.operations.update(cx, |hub, cx| {
                    if transferred { hub.delete_feedback.dismissed_transfer = Some(rev); }
                    else { hub.delete_feedback.dismiss(rev); }
                    cx.notify();
                });
            }, cx);
        let title = semantic::element(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD)
            .child(n.title.clone()),897621 + offset,1,Role::Label,n.title,None,None,frame);
        let mut body = crate::notification_card::surface(&theme, "delete-feedback", width)
            .gap(px((theme.gap * 0.85).max(8.))).p(px((theme.gap * 1.4).max(12.)))
            .child(crate::notification_card::heading(if n.error { ui_catalog::Glyph::Info } else {
                active.or(record_kind).map_or(ui_catalog::Glyph::Check, crate::operation_history::operation_glyph)
            }, accent, title, close));
        if let Some((done, total, ratio, items)) = progress {
            let count = label("已处理 {done}/{total} 项", "已處理 {done}/{total} 項",
                "{done}/{total} items processed", "{done}/{total} 件処理済み")
                .replace("{done}", &done.to_string()).replace("{total}", &total.to_string());
            let meter = div().id("recycle-progress").w_full().h(px(6.)).rounded_full().overflow_hidden()
                .bg(rgba((theme.border << 8) | 0x85)).child(div().h_full().w(relative(ratio)).rounded_full().bg(rgb(accent)));
            body = body.child(div().w_full().min_w_0().flex().flex_col().gap(px(5.))
                .child(semantic::element(div().font_family("Consolas").font_weight(FontWeight::MEDIUM).child(count.clone()),
                    897625 + offset, 1, Role::Label, count, None, None, frame))
                .when_some(items, |d, items|
                    d.child(crate::operation_dialog::subtitle(crate::operation_dialog::batch_status(items), &theme)))
                .child(meter));
        }
        if let Some(path) = path {
            let path_text = crate::operation_dialog::line("recycle-current-path", path.clone(), &theme,
                crate::ui_elided_label::Elide::Directory).text_color(rgb(theme.muted)).overflow_hidden();
            body = body.child(semantic::element(path_text, 897626 + offset, 1, Role::Label, path, None, None, frame));
        }
        if let Some((name, count)) = n.recycled_batch {
            let suffix = label("等 {count} 项", "等 {count} 項", "· {count} items", "など計 {count} 件")
                .replace("{count}", &count.to_string());
            let accessible = format!("{name} {suffix}");
            let summary = div().w_full().min_w_0().pl(px(42.)).flex().items_center().gap(px(4.))
                .text_size(px(theme.details_font_size)).text_color(rgb(theme.muted))
                .child(div().min_w_0().truncate().child(name))
                .child(div().flex_shrink_0().whitespace_nowrap().child(suffix));
            body = body.child(semantic::element(summary, 897622 + offset, 1, Role::Label,
                accessible, None, None, frame));
        } else if !n.details.is_empty() {
            let detail = div().whitespace_normal().text_color(rgb(theme.muted)).child(n.details.clone());
            body = body.child(div().id("delete-feedback-text").w_full().min_w_0().pl(px(32. + 10.))
                .max_h(px(82.)).overflow_y_scroll().child(
                    semantic::element(detail,897622 + offset,1,Role::Label,n.details,None,None,frame)));
        }
        let mut actions = div().w_full().pt(px(6.)).border_t_1().border_color(rgba((theme.border << 8) | 0x52))
            .flex().items_center().justify_end().gap(px(theme.gap));
        let show_explorer = n.explorer.is_some();
        if let Some(file) = n.explorer {
            actions = actions.child(self.settings_button(897628 + offset,
                fm_settings::localization::tr("operation.recycle.open_explorer"), true, move |host, cx| {
                    let request = SystemRequest {
                        schema: SYSTEM_COMMAND_SCHEMA, id: next(), origin: CommandOrigin::Menu,
                        session: host.tabs[host.active].session.id, command: SystemCommand::Explorer,
                        files: vec![file.clone()],
                    };
                    let owner = host.native_handle;
                    host.operations.update(cx, |hub, cx| hub.system(request, owner, cx));
                }, cx));
        }
        if n.retry{
            let allowed=self.operations.read(cx).settings_delete_available() && self.operations.read(cx).operation_policy.pending_delete().is_none();
            actions=actions.child(self.settings_button(897624 + offset,label("重试","重試","Retry","再試行"),allowed,move|host,cx|{
                host.operations.update(cx,|h,cx|{
                    if !h.settings_delete_available() || h.operation_policy.pending_delete().is_some() || !h.delete_feedback.card.as_ref().is_some_and(|n|n.revision==rev&&n.retry){return}
                    if let Some(mut r)=h.delete_feedback.retry.take(){
                        h.delete_feedback.dismiss(rev);r.captured.id=next();h.request(r,cx);
                    }
                });
            },cx));
        }
        if recorded {
            let operation = n.id;
            actions=actions.child(self.settings_button(897627 + offset,fm_settings::localization::tr("history.card.view_activity"),true,move|host,cx|{
                host.request_operation_details(Some(operation),cx);
            },cx));
        }
        if n.retry || recorded || show_explorer { body = body.child(actions); }
        ui_style::appear_menu(identity, body, &theme, true).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_terminal_card_keeps_its_operation_when_a_new_one_starts() {
        let mut state = State::default();
        state.put(11, "First".into(), String::new(), false, Some(4), false);
        state.card.as_mut().unwrap().terminal = true;
        state.preflight(12);
        state.put(12, "Second".into(), String::new(), false, Some(4), false);
        let first = state.previous.as_ref().unwrap();
        assert_eq!(first.id, 11);
        assert_eq!(state.card.as_ref().unwrap().id, 12);
        state.dismiss(first.revision);
        assert!(state.previous.is_none());
        assert_eq!(state.card.as_ref().unwrap().id, 12);
    }

    #[test]
    fn completed_batch_keeps_a_file_name_and_total_for_the_notice() {
        let sources: Vec<_> = ["Notes.txt", "Photo.jpg", "Draft.docx", "Archive.zip"]
            .iter().enumerate().map(|(index, name)| LocatedFile {
                id: fm_contracts::FileId { volume: 1, object: index as u64 + 1 },
                path: PathBuf::from(r"C:\Fixture").join(name),
            }).collect();
        let mut state = State::default();
        state.started(FileRequest {
            schema: fm_contracts::OPERATION_SCHEMA,
            captured: fm_contracts::OperationIntent {
                id: 21,
                origin: CommandOrigin::List,
                kind: fm_contracts::OperationKind::Move,
                sources: sources.clone(),
                target: sources[0].clone(),
            },
            command: FileCommand::Recycle,
        });
        state.finish(&FileReport {
            operation: 21,
            command: FileCommand::Recycle,
            items: sources.into_iter().enumerate().map(|(item, source)| fm_contracts::ItemReceipt {
                item, source: Some(source), destination: None, state: ItemState::Complete,
                source_removed: true, undoable: false,
            }).collect(),
            undo_depth: 0,
            changed: Vec::new(),
        });
        let notice = state.card.unwrap();
        assert_eq!(notice.recycled_batch, Some(("Notes.txt".into(), 4)));
        assert!(notice.details.is_empty());
    }
}
