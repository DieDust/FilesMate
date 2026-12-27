//! Passive history surface; all writes remain in the shared OperationHub.
use fm_contracts::{
    FileCommand, FileOperationKind, FileOperationProgress, FileProgressStatus, FileReport, ItemState,
    LocatedFile, OperationKind, OperationProgress, ThemeSnapshot,
};
use fm_operations::coordinator::history::{
    HistoryDirection, HistoryEntry, HistorySnapshot, RecoveryReview, RecoveryStatus,
};
use gpui::{prelude::*, *};
use std::path::PathBuf;
#[path="popup_policy.rs"] mod popup_policy;
mod card_summary;
mod compact_row;
pub(crate) mod middle_ellipsis;
mod popup_scroll;
mod selection;
pub(crate) mod scroll_rail;
mod recovery;
mod transfers;
pub(crate) use compact_row::card_description as notification_description;
pub(crate) use transfers::TransferNotification;
pub(crate) use popup_policy::{undo_target,redo_target};

actions!(operation_history, [UndoHistory, RedoHistory, CancelHistory]);
#[derive(Clone, Debug)]
pub enum HistoryAction {
    Undo,
    AskHide(selection::Key,u64),
    ConfirmHide(selection::Key,u64),
    CancelHide,
    RestoreHidden,
    ToggleRecoveryTools,
    Redo,
    UndoOperation(u64),
    RedoOperation(u64),
    RedoSettings(u64),
    UndoWorkspace(WorkspaceKey),
    RemoveWorkspaceRecord(WorkspaceKey),
    ClearRecords,
    Cancel,
    CancelTransfer(String),
    SelectTransfer(String),
    HideTransfer(String),
    OpenTransferFolder(PathBuf),
    CopyTransferPath(String),
    Open(LocatedFile),
    Locate(LocatedFile),
    OpenRecycleBin,
    SelectOperation(u64),
    SelectReceipt(selection::Key,u64),
    PickRecord(selection::Pick, u64),
    ClearPickedRecords,
    HidePickedRecords,
    ReceiptPage(selection::Key,u64,bool),
    ToggleGroup(usize),
    CopyPath(LocatedFile),
    FilesPage(bool),
    ReviewJournal(PathBuf),
    ResumeJournal(PathBuf),
    ContinueFileOperations,
    JournalFolder(PathBuf),
}
#[derive(Clone)]
pub struct JournalReview {
    pub path: PathBuf,
    pub review: RecoveryReview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum WorkspaceKey {
    DeletedTag(i64),
    ClosedTab(u64),
    DisplaySettings(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceRecord {
    pub key: WorkspaceKey,
    pub title: &'static str,
    pub subject: String,
    pub at_ms: Option<u64>,
    pub restored: bool,
    pub can_undo: bool,
}

pub(crate) fn recorded_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

#[derive(Clone)]
pub(crate) struct SettingsActivity {
    edit: u64,
    redo: bool,
    at: u64,
}
impl SettingsActivity {
    pub(crate) fn new(edit: u64, redo: bool) -> Self {
        let at = recorded_now();
        Self { edit, redo, at }
    }
}

pub struct HistoryPanel {
    pub(crate) workspace_records: Vec<WorkspaceRecord>,
    pub(crate) settings_activity: std::collections::VecDeque<SettingsActivity>,
    pub(crate) settings_redo: Option<u64>,
    transfers: transfers::Records,
    theme: Entity<ThemeSnapshot>,
    snapshot: Option<HistorySnapshot>,
    busy: bool,
    progress: Option<OperationProgress>,
    journals: Vec<JournalReview>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scroll_grab:std::rc::Rc<std::cell::Cell<Option<f32>>>,
    selected: Option<u64>,
    hidden_records: std::collections::BTreeMap<selection::Pick, Vec<u8>>,
    cleared_receipts: std::collections::BTreeSet<(selection::Key, Option<u64>)>,
    hidden_workspace: std::collections::BTreeSet<WorkspaceKey>,
    pending_hide: Option<(selection::Key,u64)>,
    receipt_selection:selection::Selection,
    pending_reveal: Option<(selection::Key, ScrollAnchor)>,
    picked_records: std::collections::BTreeMap<selection::Pick, Vec<u8>>,
    groups:[bool;3],
    scroll_focus:FocusHandle,
    file_page: usize,
    feedback: Option<String>,
    compact: bool,
    popup_rows: usize,
    active_operation:bool,
    pub(crate) can_continue_files: bool,
    live_progress: Option<FileOperationProgress>,
    recovery_tools:bool,
    popup_open:bool,
    focus_on_open: bool,
    time_generation:u64,
    pub(crate) semantic_frame: Option<crate::semantic::Frame>,
}
impl EventEmitter<HistoryAction> for HistoryPanel {}
impl Focusable for HistoryPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl HistoryPanel {
    pub fn new(theme: Entity<ThemeSnapshot>, cx: &mut Context<Self>) -> Self {
        cx.observe(&theme, |_, _, cx| cx.notify()).detach();
        Self {
            workspace_records: Vec::new(),
            settings_activity: Default::default(),
            settings_redo: None,
            transfers: Default::default(),
            theme,
            snapshot: None,
            busy: false,
            progress: None,
            journals: vec![],
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scroll_grab:Default::default(),
            selected: None,
            hidden_records: Default::default(),
            cleared_receipts: Default::default(),
            hidden_workspace: Default::default(),
            pending_hide: None,
            receipt_selection:Default::default(),
            pending_reveal: None,
            picked_records: Default::default(),
            groups:[true;3],
            scroll_focus:cx.focus_handle(),
            file_page: 0,
            feedback: None,
            compact: true,
            popup_rows: 1,
            active_operation:false,
            can_continue_files: false,
            live_progress: None,
            recovery_tools:false,
            popup_open:false,
            focus_on_open: false,
            time_generation:0,
            semantic_frame: None,
        }
    }
    pub(crate) fn popup_scroll(&self) -> ScrollHandle { self.scroll.clone() }
    pub(crate) fn popup_entry_id(&self) -> (&'static str, u64) {
        ("operation-history-entry", self.time_generation)
    }
    pub(crate) fn configure_popup(&mut self,expanded:bool,cx:&mut Context<Self>) {
        let changed=self.popup_open!=expanded;
        let reset_scroll=popup_scroll::should_reset_on_open(self.popup_open,expanded);
        self.popup_open=expanded;self.compact=true;self.popup_rows=if expanded{128}else{1};
        if changed{
            self.scroll_grab.set(None);
            self.focus_on_open = expanded;
            self.time_generation=self.time_generation.wrapping_add(1);
            if reset_scroll{self.scroll.set_offset(point(px(0.),px(0.)));}
            if !expanded {
                self.recovery_tools = false;
                self.picked_records.clear();
                self.pending_reveal = None;
            }
            if expanded{self.refresh_popup_time(self.time_generation,cx);}
            cx.notify();
        }
    }
    fn refresh_popup_time(&self,generation:u64,cx:&mut Context<Self>){
        cx.spawn(async move|panel,cx|{
            Timer::after(std::time::Duration::from_secs(60)).await;
            let _=panel.update(cx,|panel,cx|{
                if panel.popup_open&&panel.time_generation==generation{
                    cx.notify();panel.refresh_popup_time(generation,cx);
                }
            });
        }).detach();
    }
    pub(crate) fn clear_matching_feedback(&mut self, original: &str, cx: &mut Context<Self>) {
        if self.feedback.as_deref() == Some(original) {
            self.feedback(None, cx);
        }
    }
    pub(crate) fn feedback(&mut self,feedback:Option<String>,cx:&mut Context<Self>) {
        self.feedback=feedback;cx.notify();
    }
    /// Snapshots come from the one central coordinator worker, never UI filesystem I/O.
    pub fn update(
        &mut self,
        snapshot: HistorySnapshot,
        busy: bool,
        progress: Option<OperationProgress>,
        journals: Vec<JournalReview>,
        cx: &mut Context<Self>,
    ) {
        let before=self.receipt_selection.key;
        self.receipt_selection.reconcile(&snapshot.recent);
        for records in [&mut self.hidden_records, &mut self.picked_records] {
            records.retain(|pick, content| selection::picked_content(&snapshot.recent, *pick)
                .as_deref() == Some(content.as_slice()));
        }
        self.cleared_receipts.retain(|identity| snapshot.recent.iter()
            .any(|entry| (selection::key(entry), entry.recorded_at_ms) == *identity));
        self.hidden_workspace.retain(|key| self.workspace_records.iter().any(|entry| entry.key == *key));
        if before!=self.receipt_selection.key {self.pending_hide=None;}
        self.selected=self.receipt_selection.key.map(|k|k.0);
        if before!=self.receipt_selection.key{self.file_page=0;}
        self.snapshot = Some(snapshot);
        self.busy = busy;
        self.progress = progress;
        self.journals = journals.into_iter().take(32).collect();
        cx.notify();
    }
    fn dispatch(&mut self, action: HistoryAction, cx: &mut Context<Self>) {
        match action {
            HistoryAction::AskHide(key,revision)=>{
                if self.receipt_selection.page_allowed(key,revision){self.pending_hide=Some((key,revision));cx.notify();}return;
            }
            HistoryAction::ConfirmHide(key, revision) => {
                if self.pending_hide == Some((key, revision)) && self.receipt_selection.page_allowed(key, revision) {
                    self.hide_records(vec![(key, None)]);
                }
                self.pending_hide = None;
                cx.notify();
                return;
            }
            HistoryAction::CancelHide => { self.pending_hide = None; cx.notify(); return; }
            HistoryAction::RestoreHidden => {
                self.hidden_records.clear();
                self.cleared_receipts.clear();
                self.hidden_workspace.clear();
                cx.notify();
                return;
            }
            HistoryAction::RemoveWorkspaceRecord(key @ WorkspaceKey::DeletedTag(_)) => {
                self.hidden_workspace.insert(key);
                cx.emit(action);
                cx.notify();
                return;
            }
            HistoryAction::ReviewJournal(_) if self.compact && !self.busy => self.open_review_tools(cx),
            HistoryAction::ToggleRecoveryTools => { self.recovery_tools = !self.recovery_tools; cx.notify(); return; }
            HistoryAction::SelectTransfer(id) => {
                self.select_transfer_record(id, cx);
                return;
            }
            HistoryAction::HideTransfer(id) => {
                self.hide_transfer_record(&id, cx);
                return;
            }
            HistoryAction::SelectReceipt(key, revision) => {
                self.transfers.expanded = None;
                if !self.snapshot.as_ref().is_some_and(|s| self.receipt_selection.toggle_at(&s.recent, key, revision)) {
                    self.feedback = Some(fm_settings::localization::tr("history.card.changed").into());
                }
                self.selected = self.receipt_selection.key.map(|key| key.0);
                self.file_page = 0;
                cx.notify();
                return;
            }
            HistoryAction::PickRecord(pick, revision) => {
                if self.receipt_selection.snapshot_revision != revision { return; }
                if self.picked_records.remove(&pick).is_none() {
                    if let Some(content) = self.snapshot.as_ref()
                        .and_then(|snapshot| selection::picked_content(&snapshot.recent, pick))
                    {
                        if pick.1.is_none() { self.picked_records.retain(|(key, _), _| *key != pick.0); }
                        let size = self.picked_records.values().map(Vec::len).sum::<usize>();
                        if size.saturating_add(content.len()) <= 1024 * 1024 {
                            self.picked_records.insert(pick, content);
                        } else { self.feedback = Some(fm_settings::localization::tr("history.card.too_many_selected").into()); }
                    }
                }
                cx.notify();
                return;
            }
            HistoryAction::ClearPickedRecords => { self.picked_records.clear(); cx.notify(); return; }
            HistoryAction::HidePickedRecords => {
                self.hide_records(self.picked_records.keys().copied().collect());
                cx.notify();
                return;
            }
            HistoryAction::ReceiptPage(key,revision,forward)=>{
                if self.receipt_selection.page_allowed(key,revision){
                    self.file_page=if forward{self.file_page.saturating_add(1)}else{self.file_page.saturating_sub(1)};cx.notify();
                }return;
            }
            HistoryAction::ToggleGroup(group)=>{
                if let Some(open)=self.groups.get_mut(group){*open=!*open;cx.notify();}return;
            }

            HistoryAction::SelectOperation(id) => {
                self.selected = Some(id);
                self.file_page = 0;
                cx.notify();
                return;
            }
            HistoryAction::FilesPage(forward) => {
                self.file_page = if forward {
                    self.file_page.saturating_add(1)
                } else {
                    self.file_page.saturating_sub(1)
                };
                cx.notify();
                return;
            }
            _ => {}
        }
        let enabled = match &action {
            HistoryAction::Undo => self.snapshot.as_ref().and_then(|s|undo_target(s,self.busy)).is_some(),
            HistoryAction::UndoOperation(id) => self.snapshot.as_ref().and_then(|s|undo_target(s,self.busy))==Some(*id),
            HistoryAction::RedoOperation(id) => self.snapshot.as_ref().and_then(|s|redo_target(s,self.busy))==Some(*id),
            HistoryAction::RedoSettings(edit) => self.settings_redo == Some(*edit),
            HistoryAction::UndoWorkspace(key) => self.workspace_records.iter().any(|row| row.key == *key && row.can_undo),
            HistoryAction::Redo => self.snapshot.as_ref().and_then(|s|redo_target(s,self.busy)).is_some(),
            HistoryAction::Cancel => self.busy,
            HistoryAction::ContinueFileOperations => self.can_continue_files,
            HistoryAction::ResumeJournal(path) => {
                !self.busy
                    && self
                        .journals
                        .iter()
                        .any(|j| &j.path == path && j.review.status == RecoveryStatus::Ready)
            }
            _ => true,
        };
        if enabled {
            cx.emit(action);
        }
    }
    fn button(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        action: HistoryAction,
        enabled: bool,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let click_action = action.clone();
        div()
            .id(id)
            .px(px(t.gap))
            .py(px(t.gap * 0.5))
            .rounded(px(crate::ui_style::Metrics::new(t).control_radius))
            .border_1()
            .border_color(rgb(t.border))
            .bg(crate::ui_style::surface(&t, t.raised))
            .text_color(rgb(if enabled { t.text } else { t.muted }))
            .child(label.to_owned())
            .when(enabled, |d| {
                d.cursor_pointer()
                    .tab_index(0)
                    .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {if !event.is_keyboard(){
                        let action=click_action.clone();
                        s.dispatch(action,cx);
                    }}))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                        match e.keystroke.key.as_str() {
                            "enter" | "space" => {if !e.is_held {s.dispatch(action.clone(), cx);}},
                            "tab" => {
                                if e.keystroke.modifiers.shift {
                                    window.focus_prev();
                                } else {
                                    window.focus_next();
                                }
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
            })
    }
    fn hide_records(&mut self, picks: Vec<selection::Pick>) {
        let Some(snapshot) = &self.snapshot else { return; };
        let mut hidden = self.hidden_records.clone();
        for pick in &picks {
            let Some(content) = selection::picked_content(&snapshot.recent, *pick) else { return; };
            if pick.1.is_none() { hidden.retain(|(key, _), _| *key != pick.0); }
            hidden.insert(*pick, content);
        }
        if hidden.len() > 1024 || hidden.values().map(Vec::len).sum::<usize>() > 1024 * 1024 {
            self.feedback = Some(fm_settings::localization::tr("已隐藏的记录过多，请先恢复部分记录。").into());
            return;
        }
        self.hidden_records = hidden;
        for pick in picks { self.picked_records.remove(&pick); }
        if self.receipt_selection.key.and_then(|key| selection::unique(&snapshot.recent, key))
            .is_some_and(|entry| self.record_hidden(entry))
        {
            self.receipt_selection.clear();
            self.selected = None;
        }
    }
    pub(crate) fn clear_records(&mut self, cx: &mut Context<Self>) {
        if self.record_count() == 0 { return; }
        if let Some(snapshot) = &self.snapshot {
            self.cleared_receipts.extend(snapshot.recent.iter()
                .map(|entry| (selection::key(entry), entry.recorded_at_ms)));
        }
        self.hidden_workspace.extend(self.workspace_records.iter()
            .filter_map(|entry| matches!(entry.key, WorkspaceKey::DeletedTag(_)).then_some(entry.key)));
        self.hidden_records.clear();
        self.picked_records.clear();
        self.transfers.clear_finished();
        self.pending_hide = None;
        self.pending_reveal = None;
        self.receipt_selection.clear();
        self.selected = None;
        self.file_page = 0;
        self.feedback = None;
        self.scroll.set_offset(Point::default());
        cx.emit(HistoryAction::ClearRecords);
        cx.notify();
    }
    fn has_hidden_records(&self) -> bool {
        !self.hidden_records.is_empty() || !self.cleared_receipts.is_empty() || !self.hidden_workspace.is_empty()
    }
    fn record_hidden(&self, entry: &HistoryEntry) -> bool {
        let key = selection::key(entry);
        self.cleared_receipts.contains(&(key, entry.recorded_at_ms)) || self.hidden_records.contains_key(&(key, None))
            || !entry.report.items.is_empty() && (0..entry.report.items.len())
                .all(|index| self.hidden_records.contains_key(&(key, Some(index))))
    }
    fn row_action(&self,node:u64,label:&str,action:HistoryAction,enabled:bool,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement {
        let body=self.button(("history-action",node),label,action.clone(),enabled,t,cx)
            .when(self.compact,|d|d.h(px(22.)).py(px(0.)).px(px(6.))
                .border_0().bg(rgba(0)).text_color(rgb(t.accent))
                .text_size(px(t.details_font_size)).flex().items_center().justify_center()
                .hover(|d|d.bg(crate::ui_style::surface(t,t.hover))))
            .when(matches!(&action, HistoryAction::UndoOperation(_) | HistoryAction::RedoOperation(_)),
                |d| d.border_1().border_color(rgb(t.border)));
        if let Some(frame)=&self.semantic_frame {
            let target=cx.entity().downgrade();
            let run:crate::semantic::Command=std::rc::Rc::new(move|_,cx|{let _=target.update(cx,|panel,cx|panel.dispatch(action.clone(),cx));});
            crate::semantic::element(body,node,1,fm_platform_windows::accessibility::Role::Button,label.to_owned(),Some(crate::semantic::Route::Button{key:"history-card-action",run}),None,frame).disabled(!enabled).into_any_element()
        }else{body.into_any_element()}
    }
    fn row(
        &self,
        index: usize,
        entry: &HistoryEntry,
        t: &ThemeSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.compact{return self.render_compact_row(index,entry,t,cx);}
        let (label, danger) = state_label(entry);
        let id=entry.report.operation;
        let can_undo=self.snapshot.as_ref().and_then(|s|undo_target(s,self.busy))==Some(id);
        let can_redo=self.snapshot.as_ref().and_then(|s|redo_target(s,self.busy))==Some(id);
        let dependent=self.snapshot.as_ref().is_some_and(|s|popup_policy::dependent(s,id));
        let complete = entry
            .report
            .items
            .iter()
            .filter(|i| matches!(i.state, ItemState::Complete))
            .count();
        let details = entry
            .report
            .items
            .iter()
            .filter_map(crate::operation_feedback_model::file_failure)
            .take(3)
            .collect::<Vec<_>>()
            .join(" · ");
        let availability=if can_undo {fm_settings::localization::tr("history.availability.undo")}
            else if can_redo {fm_settings::localization::tr("history.availability.redo")}
            else if dependent {fm_settings::localization::tr("需先撤销后续操作")}
            else if self.busy {fm_settings::localization::tr("history.availability.busy")}
            else {fm_settings::localization::tr("history.availability.none")};
        let undo_reason=self.snapshot.as_ref().and_then(|s|popup_policy::undo_reason(s,id,self.busy));
        let summary=card_summary::for_entry(entry);
        let accessible=format!("#{} · {} · {} · {} · {}",id,summary.name,summary.destination,label,availability);
        let hint=summary.tooltip.clone();let theme=t.clone();
        let card=div().id(("history-card",index)).w_full().min_w_0().flex().flex_col()
            .gap(px(t.gap*0.5)).p(px(t.gap)).rounded(px(crate::ui_style::Metrics::new(t).card_radius)).border_1().border_color(rgb(t.border))
            .bg(crate::ui_style::surface(t,t.raised))
            .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:hint.clone(),theme:theme.clone()}).into())
            .child(div().min_w_0().flex().items_center().gap(px(t.gap))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(summary.name))
                .child(div().text_color(rgb(if danger {t.danger}else{t.muted})).child(label))
                .child(self.row_action(9_200_400+index as u64,fm_settings::localization::tr("history.card.undo"),HistoryAction::UndoOperation(id),can_undo,t,cx))
                .when(can_redo,|d|d.child(self.row_action(9_200_500+index as u64,fm_settings::localization::tr("history.card.redo"),HistoryAction::RedoOperation(id),true,t,cx)))
                .when_some(summary.locate.clone(),|d,(label,action)|d.child(self.row_action(9_200_200+index as u64,label,action,true,t,cx))))
            .child(div().min_w_0().flex().items_center().gap(px(t.gap))
                .child(div().flex_1().min_w_0().truncate().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(summary.destination))
                .child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(compact_row::time_caption(entry.recorded_at_ms, true)))
                .child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(fm_settings::localization::format("history.card.count",&[("complete",complete.to_string()),("total",entry.report.items.len().to_string())]))))
            .when(!self.compact,|d|d.child(self.row_action(9_200_300+index as u64,
                fm_settings::localization::tr("history.card.inspect"),HistoryAction::SelectOperation(id),self.selected!=Some(id),t,cx)))
            .when_some(undo_reason,|d,key|d.child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(fm_settings::localization::tr(key))))
            .when(!details.is_empty(),|d|d.child(div().text_color(rgb(if danger {t.danger} else {t.muted})).text_size(px(t.details_font_size)).child(details)));

        if let Some(frame)=&self.semantic_frame {
            crate::semantic::element(card,9_200_100+index as u64,1,fm_platform_windows::accessibility::Role::Group,
                accessible,None,None,frame).description(Some(summary.tooltip)).into_any_element()
        } else {card.into_any_element()}
    }

}
pub(crate) fn compact_summary(entry:&HistoryEntry)->String {
    let (state,_)=state_label(entry);
    fm_settings::localization::format("最近操作：{} {} 项 · {}", &[("0", format!("{}", title(entry))), ("1", format!("{}", entry.report.items.len())), ("2", format!("{}", state))])
}
pub(crate) fn operation_glyph(kind: FileOperationKind) -> crate::ui_catalog::Glyph {
    use crate::ui_catalog::Glyph;
    match kind {
        FileOperationKind::Copy => Glyph::Copy,
        FileOperationKind::Move | FileOperationKind::CreateFolder => Glyph::Folder,
        FileOperationKind::Recycle | FileOperationKind::Delete => Glyph::Recycle,
        FileOperationKind::Undo | FileOperationKind::Redo => Glyph::History,
        FileOperationKind::Rename | FileOperationKind::BatchRename | FileOperationKind::CreateFile => Glyph::Document,
    }
}
pub(crate) fn recycle_view_changed(report: &FileReport) -> bool {
    report.items.iter().any(|item| {
        let uncertain = matches!(item.state, ItemState::OutcomeUnknown(_));
        if matches!(report.command, FileCommand::Recycle) {
            return item.source_removed || uncertain;
        }
        (item.source_removed || uncertain || matches!(item.state, ItemState::Complete))
            && [item.source.as_ref(), item.destination.as_ref()].into_iter()
                .any(|file| matches!(card_summary::Endpoint::from_file(file, false), card_summary::Endpoint::RecycleBin))
    })
}
pub(crate) fn command_label(command: &FileCommand) -> &'static str {
    match command {
        FileCommand::Transfer(OperationKind::Copy) => fm_settings::localization::tr("复制"),
        FileCommand::Transfer(OperationKind::Move) => fm_settings::localization::tr("移动"),
        FileCommand::Rename { .. } => fm_settings::localization::tr("重命名"),
        FileCommand::BatchRename { .. } => fm_settings::localization::tr("批量重命名"),
        FileCommand::Create {
            directory: true, ..
        } => fm_settings::localization::tr("新建文件夹"),
        FileCommand::Create { .. } => fm_settings::localization::tr("新建文件"),
        FileCommand::CreateFromTemplate { format, .. } => fm_settings::localization::tr(format.label()),
        FileCommand::Recycle => fm_settings::localization::tr("移到回收站"),
        FileCommand::DeleteNetwork { .. } => fm_settings::localization::tr("operation.network_delete"),
        FileCommand::DeletePermanent => fm_settings::localization::tr("operation.permanent_delete"),
        FileCommand::RestoreRecycleBin => fm_settings::localization::tr("恢复所选"),
        FileCommand::EmptyRecycleBin => fm_settings::localization::tr("清空回收站"),
        FileCommand::Undo => fm_settings::localization::tr("撤销"),
        FileCommand::Redo => fm_settings::localization::tr("重做"),
    }
}
fn title(entry: &HistoryEntry) -> &'static str {
    match entry.direction {
        Some(HistoryDirection::Undo) => fm_settings::localization::tr("撤销"),
        Some(HistoryDirection::Redo) => fm_settings::localization::tr("重做"),
        None => command_label(&entry.report.command),
    }
}
fn state_label(entry: &HistoryEntry) -> (&'static str, bool) {
    let items = &entry.report.items;
    if items.is_empty() {
        return (fm_settings::localization::tr("history.card.no_details"), false);
    }
    if items.iter().any(|i| matches!(&i.state, ItemState::OutcomeUnknown(reason)
        if reason != fm_operations::coordinator::permission_history::RETRY_UNKNOWN)) {
        return (fm_settings::localization::tr("结果不明 · 已暂停"), true);
    }
    if items.iter().any(|i| matches!(i.state, ItemState::OutcomeUnknown(_))) {
        return (fm_settings::localization::tr("结果待核对"), true);
    }
    if matches!(entry.report.command, FileCommand::Recycle)
        && items.iter().all(crate::operation_feedback_model::recycle_in_use)
    {
        return (fm_settings::localization::tr("文件正被占用"), true);
    }
    // Older journals and interrupted prompts can contain the capacity check
    // without a later deletion. It never implies that deletion failed.
    if matches!(entry.report.command, FileCommand::Recycle)
        && items.iter().all(crate::operation_feedback_model::capacity_check)
    {
        return (fm_settings::localization::tr("未移到回收站"), false);
    }
    if items.iter().any(|i| matches!(i.state, ItemState::Complete))
        && items
            .iter()
            .any(|i| !matches!(i.state, ItemState::Complete))
    {
        let danger = items.iter().any(|i| matches!(i.state, ItemState::Failed(_))
            && !crate::operation_feedback_model::capacity_check(i));
        return (fm_settings::localization::tr("部分完成"), danger);
    }
    if items.iter().any(|i| matches!(i.state, ItemState::Failed(_))
        && !crate::operation_feedback_model::capacity_check(i))
    {
        return (fm_settings::localization::tr("未执行 / 失败"), true);
    }
    if items
        .iter()
        .any(|i| matches!(i.state, ItemState::Cancelled))
    {
        return (fm_settings::localization::tr("已取消"), false);
    }
    if items.iter().all(|i| matches!(i.state, ItemState::Skipped)
        || crate::operation_feedback_model::capacity_check(i)) {
        return (fm_settings::localization::tr("已跳过"), false);
    }
    (fm_settings::localization::tr("已完成"), false)
}
impl HistoryPanel {
    fn interrupted_operations(&self, theme: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        use fm_settings::localization::tr;
        div().flex().flex_col().gap(px(theme.gap * 0.6))
            .child(div().child(tr("history.file_operations_paused")))
            .child(div().text_color(rgb(theme.muted)).child(tr("history.continue_note")))
            .child(self.row_action(9_720_019, tr("history.continue_file_operations"),
                HistoryAction::ContinueFileOperations, self.can_continue_files, theme, cx))
    }

    pub(crate) fn open_review_tools(&mut self, cx: &mut Context<Self>) {
        self.recovery_tools = true;
        cx.notify();
    }

    fn running_row(&self, t: &ThemeSnapshot, cx: &mut Context<Self>) -> Div {
        use fm_settings::localization::tr;
        let progress = self.live_progress.as_ref();
        let recycle_stage = progress.and_then(crate::operation_feedback_model::recycle_stage);
        let title = recycle_stage.unwrap_or_else(|| tr(match progress.map(|progress| progress.status) {
            Some(FileProgressStatus::Paused) => "已暂停",
            Some(FileProgressStatus::WaitingForConflict) => "history.card.waiting_conflict",
            Some(FileProgressStatus::CancelRequested) => "history.card.cancelling",
            _ => "操作进行中…",
        }));
        // The item fraction is not the progress of the current tree scan.
        let percent = progress.filter(|_| recycle_stage.is_none())
            .and_then(|progress| progress.percentage).map(|percent| percent.value.min(100));
        let icon = progress.map_or(crate::ui_catalog::Glyph::History, |progress| operation_glyph(progress.kind));
        let source = progress.and_then(|p| {
            let name = p.source.as_ref()?.path.file_name()?.to_string_lossy();
            if recycle_stage.is_some() && p.source_count > 1 && let Some(index) = p.current_index {
                Some(format!("{}/{} · {name}", index + 1, p.source_count))
            } else {
                Some(name.into_owned())
            }
        });
        let cancellable = progress.is_none_or(|progress| progress.controls.cancel.supported);
        div().w_full().min_w_0().flex().flex_col().gap(px(5.)).p(px(t.gap))
            .rounded(px(crate::ui_style::Metrics::new(t).row_radius))
            .bg(crate::ui_style::role_surface(t, crate::ui_style::SurfaceRole::ControlHover))
            .child(div().flex().items_center().gap(px(t.gap))
                .child(crate::ui_style::glyph(icon, 15., t.accent))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .when_some(percent, |row, value| row.child(div().text_size(px(t.details_font_size)).child(format!("{value}%"))))
                .child(self.row_action(9_200_050, tr("取消操作"), HistoryAction::Cancel, cancellable, t, cx)))
            // Measure after the deferred popup has its width, as in completed cards.
            .when_some(source, |row, source| row.child(div().w_full().min_w_0().overflow_hidden()
                .text_color(rgb(t.muted)).child(crate::ui_elided_label::label(
                    source, t.details_font_size, crate::ui_elided_label::Elide::Middle,
                ).with_clipped_tooltip(Some(t)))))
            .when_some(percent, |row, value| row.child(div().w_full().h(px(3.)).rounded_full().bg(rgb(t.border))
                .child(div().w(relative(f32::from(value) / 100.)).h_full().rounded_full().bg(rgb(t.accent)))))
    }

    fn render_compact(&self,t:&ThemeSnapshot,cx:&mut Context<Self>)->AnyElement {
        use fm_settings::localization::{format, tr};
        let rows=self.render_groups(t,cx);
        let mut root=div().id("history-popup-panel").w_full().flex_none().min_h_0().flex().flex_col().gap(px(8.))
            .font(crate::ui_style::font(t)).text_size(px(t.font_size))
            .when(self.active_operation, |d| d.child(self.running_row(t, cx)))
            .when(!self.active_operation && self.snapshot.as_ref().is_some_and(|s| s.outcome_unknown),
                |panel| panel.child(self.interrupted_operations(t, cx)))

            .when(!self.picked_records.is_empty(), |panel| panel.child(div().flex().items_center().gap(px(6.))
                .child(div().flex_1().child(format("history.card.selection_count", &[("count", self.picked_records.len().to_string())])))
                .child(self.row_action(9_720_011, tr("history.card.clear_selection"), HistoryAction::ClearPickedRecords, true, t, cx))
                .child(self.row_action(9_720_012, tr("history.card.hide_selected"), HistoryAction::HidePickedRecords, true, t, cx))))
            .child(rows);
        if self.has_hidden_records(){root=root.child(self.row_action(9_720_010,tr("history.card.show_hidden"),HistoryAction::RestoreHidden,true,t,cx));}
        let interrupted = self.snapshot.as_ref().is_some_and(|s| s.outcome_unknown)
            || self.journals.iter().any(|j| j.review.snapshot.as_ref()
                .is_some_and(|s| s.outcome_unknown || !s.shell_recovery.is_empty()));
        // Opening the popup stays cheap. Read old journals only on request,
        // and leave selection and any subsequent undo to the user.
        if !self.recovery_tools && !interrupted && !self.active_operation
            && self.record_count() == 0 && !self.has_hidden_records()
        {
            root = root.child(self.row_action(9_720_000, tr("history.recovery.find"),
                HistoryAction::ReviewJournal(PathBuf::new()), !self.busy, t, cx));
        }
        if interrupted || self.recovery_tools {
            root = root.child(div().border_t_1().border_color(rgb(t.border)).pt(px(t.gap))
                .child(self.row_action(9_720_001,
                    tr(if self.recovery_tools { "history.recovery.collapse" } else { "history.recovery.interrupted" }),
                    HistoryAction::ToggleRecoveryTools, true, t, cx)));
        }
        if self.recovery_tools {
            root = root.child(self.row_action(9_720_000, tr("history.recovery.find"),
                HistoryAction::ReviewJournal(PathBuf::new()), !self.busy, t, cx));
            for (index, journal) in self.journals.iter().enumerate() {
                let ready = journal.review.status == RecoveryStatus::Ready;
                let recent = journal.review.snapshot.as_ref().map_or(0, |snapshot| snapshot.recent.len());
                let date = journal.path.file_stem().and_then(|s| s.to_str())
                    .and_then(|s| s.rsplit('-').next()).and_then(|value| value.parse::<u128>().ok())
                    .and_then(|ns| u64::try_from(ns / 1_000_000).ok())
                    .map(crate::columns::format_local_timestamp).filter(|date| !date.is_empty());
                let label = format("history.recovery.count", &[
                    ("date", date.unwrap_or_else(|| tr("history.recovery.archive").into())),
                    ("count", recent.to_string()),
                ]);
                root = root.child(div().w_full().min_w_0().flex().flex_col().gap(px(t.gap * 0.5))
                    .p(px(t.gap)).border_1().border_color(rgb(t.border))
                    .rounded(px(crate::ui_style::Metrics::new(t).card_radius))
                    .child(div().text_color(rgb(t.muted)).child(label))
                    .when(ready, |card| card.child(self.row_action(9_730_000 + index as u64,
                        tr("history.recovery.load"), HistoryAction::ResumeJournal(journal.path.clone()), !self.busy, t, cx)))
                    .when(!ready, |card| card.child(self.row_action(9_710_000 + index as u64,
                        fm_settings::localization::tr("history.recovery.open_folder"), HistoryAction::JournalFolder(journal.path.clone()), !self.busy, t, cx))));
                if let Some(snapshot) = journal.review.snapshot.as_ref().filter(|snapshot| !snapshot.shell_recovery.is_empty()) {
                    root = root.child(self.recovery_info(index + 1, snapshot, 1, t, cx));
                }
            }
        }
        if let Some(feedback) = &self.feedback {
            let ink = if crate::operation_feedback_model::is_collection_confirmation(feedback) {
                t.muted
            } else {
                t.danger
            };
            root = root.child(div().id("history-popup-feedback").w_full().min_w_0()
                .max_h(px((t.details_font_size * 7.).max(96.))).overflow_y_scroll()
                .text_size(px(t.details_font_size)).text_color(rgb(ink)).child(feedback.clone()));
        }
        root.into_any_element()
    }
}
impl Render for HistoryPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx).clone();
        if self.compact {
            if std::mem::take(&mut self.focus_on_open) && window.is_window_active() {
                window.focus(&self.focus);
            }
            let contents = self.render_compact(&t, cx);
            if let Some((key, anchor)) = self.pending_reveal.take()
                && self.popup_open && self.receipt_selection.key == Some(key)
            {
                anchor.scroll_to(window, cx);
                let panel = cx.weak_entity();
                let focus = self.focus.clone();
                let revision = self.receipt_selection.revision;
                window.on_next_frame(move |window, cx| {
                    if panel.upgrade().is_some_and(|panel| {
                        let panel = panel.read(cx);
                        panel.popup_open && panel.receipt_selection.page_allowed(key, revision)
                    }) {
                        window.focus(&focus);
                    }
                });
            }
            return contents;
        }
        let mut face = font(t.font.clone());
        face.fallbacks = Some(FontFallbacks::from_fonts(t.fallbacks.clone()));
        face.weight = FontWeight(t.font_weight as f32);
        let view = self.snapshot.clone();
        let mut content = div()
            .id("operation-history-content")
            .w_full()
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(t.gap));
        content=content.child(self.row_action(9_720_000,fm_settings::localization::tr("history.recovery.review"),HistoryAction::ReviewJournal(PathBuf::new()),!self.busy,&t,cx));
        let featured=self.journals.iter().enumerate().find(|(_,j)|j.review.status!=RecoveryStatus::Ready&&j.review.snapshot.as_ref().is_some_and(|v|!v.shell_recovery.is_empty()));
        if let Some((index,journal))=featured {
            content=content.child(self.row_action(9_710_000+index as u64,fm_settings::localization::tr("history.recovery.open_folder"),HistoryAction::JournalFolder(journal.path.clone()),true,&t,cx));
            if let Some(snapshot)=&journal.review.snapshot {content=content.child(self.recovery_info(index+1,snapshot,1,&t,cx));}
        }
        if let Some(feedback)=&self.feedback {
            content=content.child(div().w_full().min_w_0().child(feedback.clone()));
        }
        if let Some(view) = &view {
            content=content.child(self.recovery_info(0,view,4,&t,cx));
            if view.outcome_unknown && !self.active_operation {
                content = content.child(self.interrupted_operations(&t, cx));
            }
            content = content.child(
                div()
                    .text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size))
                    .child(fm_settings::localization::format("可撤销 {} · 可重做 {} · 历史涉及 {:.1} MiB", &[("0", format!("{}", view.undo.len())), ("1", format!("{}", view.redo.len())), ("2:.1", format!("{:.1}", view.retained_bytes as f64 / 1048576.0))])),
            );
            for (name, tx) in [
                (fm_settings::localization::tr("下一项撤销"), view.undo.last()),
                (fm_settings::localization::tr("下一项重做"), view.redo.last()),
            ] {
                if let Some(tx) = tx {
                    content = content.child(div().child(format!(
                        "{name}：{} · #{}{}",
                        command_label(&tx.command),
                        tx.operation,
                        if tx.completed_actions > 0 {
                            fm_settings::localization::tr(" · 继续未完成操作")
                        } else {
                            ""
                        }
                    )));
                }
            }
            if !view.preserved.is_empty() {
                content = content.child(
                    div()
                        .text_color(rgb(t.muted))
                        .child(fm_settings::localization::tr("新操作已关闭旧重做分支；回收副本仍保留，可定位检查。")),
                );
                for (index, tx) in view.preserved.iter().enumerate() {
                    for (location, file) in tx.locations.iter().take(4).enumerate() {
                        let endpoint = card_summary::Endpoint::from_file(Some(file), true);
                        let Some((label, action)) = endpoint.locate() else { continue; };
                        content = content.child(self.button(
                            ("history-preserved", index * 4 + location),
                            &format!("{label} · #{}", tx.operation),
                            action,
                            true,
                            &t,
                            cx,
                        ));
                    }
                }
            }
            if view.recent.is_empty() {
                content = content.child(div().text_color(rgb(t.muted)).child(fm_settings::localization::tr("暂无操作记录")));
            }
            for (index, entry) in view.recent.iter().rev().enumerate() {
                content = content.child(self.row(index, entry, &t, cx));
            }
            if let Some(entry) = view
                .recent
                .iter()
                .find(|e| Some(e.report.operation) == self.selected)
            {
                let files = entry
                    .report
                    .items
                    .iter()
                    .filter(|item| item.destination.is_some() || item.source.is_some())
                    .collect::<Vec<_>>();
                let pages = files.len().div_ceil(16).max(1);
                let page = self.file_page.min(pages - 1);
                content = content
                    .child(div().child(fm_settings::localization::format("#{} · 文件 {} 项 · 第 {} / {} 页", &[("0", format!("{}", entry.report.operation)), ("1", format!("{}", files.len())), ("2", format!("{}", page + 1)), ("3", format!("{}", pages))])))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(t.gap))
                            .child(self.button(
                                "history-files-prev",
                                fm_settings::localization::tr("上一页"),
                                HistoryAction::FilesPage(false),
                                page > 0,
                                &t,
                                cx,
                            ))
                            .child(self.button(
                                "history-files-next",
                                fm_settings::localization::tr("下一页"),
                                HistoryAction::FilesPage(true),
                                page + 1 < pages,
                                &t,
                                cx,
                            )),
                    );
                for (index, item) in files.into_iter().skip(page * 16).take(16).enumerate() {
                    let view = card_summary::ReceiptView::new(item, title(entry));
                    let endpoint = view.location();
                    let mut row = div().flex().flex_wrap().gap(px(t.gap))
                        .child(div().flex_1().min_w_0().text_ellipsis().child(view.name.clone()))
                        .child(div().text_color(rgb(t.muted)).child(endpoint.text()));
                    if let card_summary::Endpoint::Path { file, locatable: true } = endpoint {
                        row = row.child(self.button(
                                ("history-file-open", index),
                                fm_settings::localization::tr("打开"),
                                HistoryAction::Open(file.clone()),
                                true,
                                &t,
                                cx,
                        ));
                    }
                    if let Some((label, action)) = endpoint.locate() {
                        row = row.child(self.button(
                                ("history-file-locate", index),
                                label,
                                action,
                                true,
                                &t,
                                cx,
                        ));
                    }
                    content = content.child(row);
                }
            }
        } else {
            content = content.child(div().text_color(rgb(t.muted)).child(fm_settings::localization::tr("暂无操作记录")));
        }
        for (index, journal) in self.journals.iter().enumerate() {
            let ready = journal.review.status == RecoveryStatus::Ready;
            let mut card=div()
                    .flex()
                    .flex_col()
                    .gap(px(t.gap * 0.5))
                    .p(px(t.gap))
                    .rounded(px(crate::ui_style::Metrics::new(&t).card_radius))
                    .border_1()
                    .border_color(rgb(t.border))
                    .child(
                        div()
                            .text_color(rgb(if ready { t.muted } else { t.danger }))
                            .child(if ready {
                                fm_settings::localization::tr("日志已确认，可显式载入；载入不执行文件操作")
                            } else {
                                fm_settings::localization::tr("日志需要检查；恢复已禁用，文件与回收副本保留")
                            }),
                    )
                    .child(
                        div()
                            .text_ellipsis()
                            .child(journal.path.to_string_lossy().into_owned()),
                    )
                    .child(self.button(
                        ("history-review", index),
                        fm_settings::localization::tr("核对日志"),
                        HistoryAction::ReviewJournal(journal.path.clone()),
                        true,
                        &t,
                        cx,
                    ))
                    .child(self.button(
                        ("history-resume", index),
                        fm_settings::localization::tr("载入已确认日志"),
                        HistoryAction::ResumeJournal(journal.path.clone()),
                        ready && !self.busy,
                        &t,
                        cx,
                    ));
            if featured.is_none_or(|(featured,_)|featured!=index) {
                if let Some(snapshot)=&journal.review.snapshot {card=card.child(self.recovery_info(index+1,snapshot,4,&t,cx));}
                card=card.child(self.row_action(9_710_000+index as u64,fm_settings::localization::tr("history.recovery.open_folder"),HistoryAction::JournalFolder(journal.path.clone()),true,&t,cx));
            }
            content=content.child(card);
        }
        div()
            .id("operation-history")
            .key_context("OperationHistory")
            .track_focus(&self.focus)
            .tab_group()
            .w_full()
            .flex_none()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(t.gap))
            .p(px(t.gap))
            .bg(crate::ui_style::surface(&t, t.panel))
            .text_color(rgb(t.text))
            .font(face)
            .text_size(px(t.font_size))
            .on_action(cx.listener(|s, _: &UndoHistory, _, cx| s.dispatch(HistoryAction::Undo, cx)))
            .on_action(cx.listener(|s, _: &RedoHistory, _, cx| s.dispatch(HistoryAction::Redo, cx)))
            .on_action(
                cx.listener(|s, _: &CancelHistory, _, cx| s.dispatch(HistoryAction::Cancel, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(t.gap))
                    .child(div().flex_1().child(fm_settings::localization::tr("操作历史")))
                    .when(self.busy,|d|d.child(self.button(
                        "history-cancel",
                        fm_settings::localization::tr("取消"),
                        HistoryAction::Cancel,
                        self.busy,
                        &t,
                        cx,
                    ))),
            )
            .when_some(self.progress.clone(), |d, p| {
                d.child(div().text_color(rgb(t.muted)).child(format!(
                    "{} · {} / {} B",
                    p.phase, p.completed_bytes, p.total_bytes
                )))
            })
            .child(
                div()
                    .text_color(rgb(t.muted))
                    .text_size(px(t.details_font_size))
                    .child(
                        fm_settings::localization::tr("按顺序撤销或重做。身份、内容或目标变化时拒绝操作；活动历史最多 32 笔，已归档记录只供核对，不删除保留对象。"),
                    ),
            )
            .child(content).into_any_element()
    }
}
