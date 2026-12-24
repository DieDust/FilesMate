//! Clear the GPUI gesture before crossing into native OLE; foreign execution is never retried.
use crate::*;

/// A delayed acknowledgement is not a failed file operation. Debounce fast
/// Explorer drops and never persist this hint in the shared history/error slot.
#[derive(Default)]
pub(super) struct DropNotice {
    since: Option<std::time::Instant>,
    pub(super) visible: bool,
}

impl DropNotice {
    fn update(&mut self, waiting: bool, now: std::time::Instant) -> bool {
        let visible = if waiting {
            let elapsed = now.saturating_duration_since(*self.since.get_or_insert(now));
            (Duration::from_millis(500)..Duration::from_secs(5)).contains(&elapsed)
        } else {
            self.since = None;
            false
        };
        std::mem::replace(&mut self.visible, visible) != visible
    }
}

/// Keep the detailed receipt in the shared operation hub. A separate, short
/// status fits next to History even when the full explanation spans several lines.
#[derive(Clone, Copy)]
pub(super) struct DropMessage {
    summary: &'static str,
    reason: &'static str,
}

impl DropMessage {
    fn from_receipt(receipt: fm_platform_windows::native_drag::TransferAssessment) -> Option<Self> {
        use fm_platform_windows::native_drag::TransferStatus::*;
        let reason = receipt.message()?;
        let summary = match receipt.status {
            ConfirmedCopy | ConfirmedTargetMove | ConfirmedLink | CancelledUnchanged => return None,
            TargetFailed | HandoffFailed => "drag.summary.failed",
            TargetCancelled => "drag.summary.cancelled",
            CompletionTimedOut => "drag.summary.timeout",
            WaitStopped => "drag.summary.stopped",
            MoveIncomplete => "drag.summary.move_incomplete",
            SourceCleanupUnsupported => "drag.summary.unsupported",
            InvalidFeedback | HandoffUnconfirmed | NonFinalSuccessCode | SourcesUnverified
            | Unverified => "drag.summary.verify",
        };
        Some(Self { summary, reason })
    }

    pub(super) fn feedback(self, current: &str) -> Option<operation_feedback_model::Feedback> {
        use fm_settings::localization::{is_text, tr};
        // A later operation may have replaced the message. Never abbreviate
        // another error, a user path, or a receipt with appended diagnostics.
        is_text(self.reason, current).then(|| operation_feedback_model::Feedback {
            kind: operation_feedback_model::Kind::Notice,
            label: tr(self.summary).to_owned(),
            details: Some(tr(self.reason).to_owned()),
        })
    }
}

fn drag_error(error: String) -> String {
    use fm_settings::localization::{current, format as localize, lookup};
    for (prefix, key) in [
        ("拖出来源身份核实失败：", "drag.verify_failed"),
        ("Native drag input queue attachment failed: ", "drag.input_failed"),
    ] {
        if let Some(reason) = error.strip_prefix(prefix) {
            return localize(key, &[("error", reason.to_owned())]);
        }
    }
    lookup(current(), &error).map(str::to_owned).unwrap_or(error)
}

/// Virtual files can come from archives or mail. The inherited TEMP may point
/// to Windows\Temp where a standard user cannot reopen the parent chain.
/// Use the application's current profile and keep the lease until completion.
pub(crate) fn stage_attachments(files: &ExternalAttachments) -> Result<(tempfile::TempDir, Vec<PathBuf>), String> {
    let staged = (|| {
        let root = fm_application::data_directory();
        let staging = tempfile::Builder::new().prefix("FilesMate-attachments-").tempdir_in(&root)
            .map_err(|e| e.to_string())?;
        let paths = files.materialize(staging.path())?;
        if paths.is_empty() {
            return Err(fm_settings::localization::tr("没有可接收的附件").to_owned());
        }
        Ok((staging, paths))
    })();
    staged.map_err(|error| {
        if crate::record_enabled() {
            record(serde_json::json!({"event":"attachment_staging_failed","error":error}));
        }
        fm_settings::localization::format("无法暂存拖入的文件：{error}", &[("error", error)])
    })
}

pub(crate) fn watch_drag_boundary(
    source: FileDrag,
    owner: WeakEntity<Browser>,
    window: &Window,
    cx: &mut App,
) {
    if source.native_press.borrow().is_none() {
        return;
    }
    let handle = window.window_handle();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| probe_drag_boundary(source, owner, window, cx));
    });
}

fn probe_drag_boundary(
    source: FileDrag,
    owner: WeakEntity<Browser>,
    window: &mut Window,
    cx: &mut App,
) {
    use fm_platform_windows::native_drag;
    if !cx.has_active_drag() || !source.claim.available() || !native_drag::left_button_down() {
        return;
    }
    let Some(host) = owner.upgrade() else { return; };
    let Some(press) = source.native_press.borrow().clone() else { return; };
    let browser = host.read(cx);
    if press.press_for(host.entity_id().as_u64(), press.ticket, &browser.item_interaction).is_none() {
        return;
    }
    if native_drag::cursor_outside_client(browser.native_handle) {
        host.update(cx, |host, cx| host.begin_external_drag_handoff(source.clone(), window, cx));
    }
    window.on_next_frame(move |window, cx| probe_drag_boundary(source, owner, window, cx));
}

fn reference_drop_target(surface: fm_settings::bookmarks::Surface, before: Option<u64>) -> crate::navigation_drop::ReferenceDropTarget {
    use crate::{navigation_drop::ReferenceDropTarget, settings_tab::bookmarks::BookmarkKey};
    use fm_settings::bookmarks::Surface;
    match surface {
        Surface::Sidebar => ReferenceDropTarget::Sidebar(before),
        Surface::Bar => ReferenceDropTarget::Bar(before.map(|id| (BookmarkKey::Bookmark(id), false))),
    }
}

/// Transfers only stage copies. An inbound move belongs to the file operation
/// coordinator. Confirmed copies never modify the message of the receiving UI.
pub(crate) fn transfer_drop_paths(paths: &ExternalPaths) -> Vec<PathBuf> {
    if paths.move_transfer().is_some() {
        return Vec::new();
    }
    paths.paths().to_vec()
}

#[derive(Clone)]
pub(crate) struct BoundPress {
    owner: u64,
    ticket: Ticket,
    query_generation: u64,
    press: crate::item_interaction::DragPress,
    files: Vec<LocatedFile>,
}
impl BoundPress {
    fn press_for(&self,owner:u64,ticket:Ticket,state:&crate::item_interaction::State)->Option<crate::item_interaction::DragPress>{
        (self.owner==owner&&self.ticket==ticket&&state.accepts_drag_press(&self.press)).then(||self.press.clone())
    }
}

fn source_tuple_matches(
    expected: (Ticket, u64, u64, u64),
    actual: Option<(Ticket, u64, u64, u64)>,
    current: bool,
    pending: bool,
    exact_files: bool,
) -> bool {
    current && !pending && actual.is_some_and(|actual| {
        actual == expected || exact_files && actual.0 == expected.0 && actual.2 == expected.2
    })
}

/// One pending handoff from the existing Browser press and actor generation.
/// It grants no filesystem authority; the actor and platform still verify files.
pub(crate) struct CaptureBinding {
    pub ticket: Ticket,
    revision: u64,
    query_generation: u64,
    selection_revision: u64,
    expected_count: usize,
    exact_files: bool,
    preview: Option<std::sync::Arc<fm_platform_windows::native_drag::preview::Preview>>,
    pub press: crate::item_interaction::DragPress,
    window: AnyWindowHandle,
    source_cancel: Cancel,
    source_claim:host_collection::bridge::DropClaim,
}
impl CaptureBinding {
    fn accepts(&self, owner: &Browser, reply: Ticket) -> bool {
        if reply != self.ticket || self.source_cancel.is_cancelled() || !self.source_claim.valid()
            || !owner.item_interaction.accepts_drag_press(&self.press) {return false;}
        let Some(tab)=owner.tabs.iter().find(|tab|tab.session.id==self.ticket.session)else{return false;};
        source_tuple_matches((self.ticket,self.revision,self.query_generation,self.selection_revision),
            tab.view.as_ref().map(|v|(v.ticket,v.revision,v.query_generation,v.selection_revision)),
            tab.directory_projection_current(),
            tab.click_intent.is_some() || tab.sibling_restore.is_some() || tab.sibling_restore_ack.is_some() || tab.sibling_restore_wait_view,
            self.exact_files)
    }
}
impl Browser {
    pub(crate) fn bind_native_drag_press(&self,source:&FileDrag,owner:u64){
        source.native_press.borrow_mut().take();
        if let FileDragSource::Collection(reference) = &source.source {
            if !source.claim.valid() { return; }
            if let Some(press) = self.item_interaction.drag_press() {
                let files = reference.files().to_vec();
                if !files.is_empty() {
                    let ticket = Ticket { session: 0, lane: Lane::Directory, generation: 0 };
                    *source.native_press.borrow_mut() = Some(BoundPress { owner, ticket, query_generation: 0, press, files });
                }
            }
            return;
        }
        let FileDragSource::Directory{ticket,revision,selection_revision,one,..}=&source.source else{return;};
        let tab=&self.tabs[self.active];
        if !source.claim.valid()||self.selection_intent_pending()||!tab.directory_projection_current()
            ||!tab.view.as_ref().is_some_and(|v|v.ticket==*ticket&&v.revision==*revision&&v.selection_revision==*selection_revision){return;}
        self.capture_drag_hint(source, *one);
        if let Some(press) = self.item_interaction.drag_press() {
            // A complete painted selection already carries the file identities.
            // Keep them through harmless directory refreshes. The native handoff
            // verifies every identity before any path is exposed to Windows.
            let mut files = Vec::new();
            if tab.kind == TabKind::Directory && tab.options.query.is_none() && tab.options.search.is_none() {
                files.extend(tab.cache.iter().filter(|(index, row)| {
                    self.directory_selection_is_fresh(**index) && row.available
                        && !matches!(row.entry.details.verification, fm_contracts::EntryVerification::Failed(_))
                        && row.entry.file.id.object != 0
                        && one.map_or(row.selected, |id| row.id == id)
                }).take(fm_contracts::DIRECTORY_OPERATION_LIMIT).map(|(_, row)| row.entry.file.clone()));
                if files.len() != source.count { files.clear(); }
            }
            let query_generation = tab.query_generation;
            *source.native_press.borrow_mut() = Some(BoundPress { owner, ticket: *ticket, query_generation, press, files });
        }
    }

    pub(crate) fn drop_directory_internal(&mut self, source: &FileDrag, target: PathBuf,
        expected: Option<FileId>, modifiers: Modifiers, origin: CommandOrigin, row: Option<RowId>, cx: &mut Context<Self>) {
        if let Some(id) = expected {
            self.receive_internal_drop(source,
                host_collection::drag::DropDestination::Directory {file: LocatedFile { id, path: target }, origin, row}, modifiers, cx);
            return;
        }
        match fm_application::file_drop::capture(next(),origin,OperationKind::Copy,vec![],&target,expected) {
            Ok(intent) => self.receive_internal_drop(source,
                host_collection::drag::DropDestination::Directory {file:intent.target,origin,row},modifiers,cx),
            Err(error) => self.operation_error(error,cx),
        }
    }

    pub(crate) fn drop_external_attachments(
        &mut self, files: &ExternalAttachments, target: LocatedFile, cx: &mut Context<Self>,
    ) {
        let Some((root, _)) = self.ready_paste_target(cx) else { return; };
        if target != root && target.path.parent() != Some(root.path.as_path()) {
            return;
        }
        if self.session_closing.is_some() || self.collection_busy(cx) {
            self.operation_error(fm_settings::localization::tr("请等待当前文件操作结束").into(), cx);
            return;
        }
        let staged = (|| {
            let (staging, paths) = stage_attachments(files)?;
            if paths.len() > fm_contracts::DIRECTORY_OPERATION_LIMIT {
                return Err(fm_settings::localization::format("一次最多可拖入 {limit} 项", &[("limit", fm_contracts::DIRECTORY_OPERATION_LIMIT.to_string())]));
            }
            let sources = paths.into_iter()
                .map(|path| fm_platform_windows::locate(&path).map_err(|error| error.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            let request = OperationIntent {
                id: next(), origin: CommandOrigin::ExternalDrop, kind: OperationKind::Copy, sources, target,
            };
            Ok((staging, request))
        })();
        match staged {
            Ok((staging, request)) => {
                let admitted = self.operations.update(cx, |hub, cx| {
                    if !hub.admit_file_request(request.into(), None, cx) { return false; }
                    hub.attachment_staging = Some(staging);
                    true
                });
                if admitted { files.accept_copy(); }
            }
            Err(error) => self.operation_error(error, cx),
        }
    }

    pub(crate) fn drop_directory_external(&mut self, paths: &ExternalPaths, target: PathBuf,
        expected: Option<FileId>, origin: CommandOrigin, row: Option<RowId>, cx: &mut Context<Self>) {
        if let Some(id) = expected {
            self.receive_external_drop(paths,
                host_collection::drag::DropDestination::Directory {file: LocatedFile { id, path: target }, origin, row}, Modifiers::default(), cx);
            return;
        }
        match fm_application::file_drop::capture(next(),origin,OperationKind::Copy,vec![],&target,expected) {
            Ok(intent) => self.receive_external_drop(paths,
                host_collection::drag::DropDestination::Directory {file:intent.target,origin,row},Modifiers::default(),cx),
            Err(error) => self.operation_error(error,cx),
        }
    }

    pub(crate) fn drop_bookmark_internal(&mut self, source: &FileDrag, before: Option<u64>, cx: &mut Context<Self>) {
        self.drop_reference_internal(fm_settings::bookmarks::Surface::Bar,source,before,cx);
    }

    pub(crate) fn drop_bookmark_external(&mut self, paths: &ExternalPaths, before: Option<u64>, cx: &mut Context<Self>) {
        self.drop_reference_external(fm_settings::bookmarks::Surface::Bar,paths,before,cx);
    }
    /// A pin uses the identities captured on this very drag, just like a
    /// Windows handoff. A background directory refresh can advance the actor
    /// revision before the drop without changing any of those identities.
    pub(crate) fn bound_reference_files(&self, source: &FileDrag, owner: u64) -> Option<Vec<LocatedFile>> {
        let FileDragSource::Directory { ticket, .. } = &source.source else { return None; };
        let bound = source.native_press.borrow();
        let bound = bound.as_ref()?;
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        if bound.owner != owner || bound.ticket != *ticket || view.ticket != *ticket
            || view.query_generation != bound.query_generation || tab.task.is_cancelled()
            || self.selection_intent_pending() || !source.claim.valid()
            || bound.files.len() != source.count || bound.files.is_empty()
        {
            return None;
        }
        Some(bound.files.clone())
    }

    pub(crate) fn drop_reference_internal(&mut self, surface:fm_settings::bookmarks::Surface, source:&FileDrag, before:Option<u64>, cx:&mut Context<Self>) {
        self.receive_internal_drop(source,host_collection::drag::DropDestination::References(reference_drop_target(surface, before)),Modifiers::default(),cx);
    }
    pub(crate) fn drop_reference_external(&mut self, surface:fm_settings::bookmarks::Surface, paths:&ExternalPaths, before:Option<u64>, cx:&mut Context<Self>) {
        self.receive_external_drop(paths,host_collection::drag::DropDestination::References(reference_drop_target(surface, before)),Modifiers::default(),cx);
    }

    pub(super) fn external_drag_move(
        &mut self,
        event: &DragMoveEvent<FileDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // This listener also runs on sibling panes. Event bounds describe the
        // listener's view, while the pointer uses window client coordinates.
        let client = Bounds::new(point(px(0.), px(0.)), window.viewport_size());
        if client.contains(&event.event.position) || event.event.pressed_button != Some(MouseButton::Left)
        {
            return;
        }
        let source = event.drag(cx).clone();
        self.begin_external_drag_handoff(source, window, cx);
    }
    fn begin_external_drag_handoff(
        &mut self,
        source: FileDrag,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let FileDragSource::Collection(reference) = &source.source {
            if source.count == 0
                || !source.claim.available()
                || !reference.current(cx)
                || !fm_platform_windows::native_drag::left_button_down()
                || self.session_closing.is_some()
                || !self.operations.read(cx).shell_available()
            {
                return;
            }
            let capture = source.native_press.borrow();
            let Some(bound) = capture.as_ref() else { return; };
            let Some(press) = bound.press_for(cx.entity_id().as_u64(), bound.ticket, &self.item_interaction) else { return; };
            let files = reference.files().to_vec();
            if files.is_empty() || !fm_platform_windows::native_drag::ensure_capture(self.native_handle) {
                return;
            }
            let h = self.operations.read(cx);
            let roots = h.roots.clone();
            let user_operations = h.user_operations;
            if !source.claim.take() {
                return;
            }
            let preview = source.preview.borrow().upgrade();
            let source_cancel = Cancel::default();
            let press_cancel = press.cancel.clone();
            let handoff = if user_operations {
                fm_platform_windows::native_drag::start_captured_guarded_with_preview(
                    self.native_handle, files, press_cancel, source_cancel, preview,
                )
            } else {
                fm_platform_windows::native_drag::start_guarded_with_preview(
                    self.native_handle, files, roots, press_cancel, source_cancel, preview,
                )
            };
            drop(capture);
            match handoff {
                Ok(task) => {
                    self.native_drags.push(task);
                    let owner = cx.weak_entity();
                    let wh = window.window_handle();
                    cx.defer(move |cx| {
                        if owner.upgrade().is_some_and(|owner| owner.read(cx).item_interaction.accepts_drag_press(&press)) {
                            let _ = wh.update(cx, |_, window, cx| cx.stop_active_drag(window));
                        }
                    });
                }
                Err(e) => self.operation_error(drag_error(e), cx),
            }
            return;
        }
        let FileDragSource::Directory { client, ticket, revision, selection_revision, one } = &source.source else {
            return;
        };
        if source.count == 0 || !source.claim.available() || !fm_platform_windows::native_drag::left_button_down() {
            return;
        }
        if self.session_closing.is_some()
            || self
                .pending_operations
                .values()
                .any(|a| matches!(a, CapturedAction::NativeDrag(_)))
        {
            return;
        }
        if self.pending_operations.len() >= 4 || !self.operations.read(cx).shell_available() {
            return;
        }
        let capture = source.native_press.borrow();
        let Some(bound) = capture.as_ref() else { return; };
        let Some(press) = bound.press_for(cx.entity_id().as_u64(), *ticket, &self.item_interaction) else { return; };
        let Some(tab) = self.tabs.iter().find(|tab| tab.session.id == ticket.session) else { return; };
        let exact_files = !bound.files.is_empty();
        let binding = CaptureBinding { ticket: *ticket, revision: *revision,
            query_generation: bound.query_generation, selection_revision: *selection_revision,
            expected_count: source.count, exact_files, preview:source.preview.borrow().upgrade(), press,
            window: window.window_handle(), source_cancel: tab.task.clone(), source_claim:source.claim.clone() };
        // Keep receiving pointer events while the actor resolves the selection.
        if !binding.accepts(self, *ticket)
            || !fm_platform_windows::native_drag::ensure_capture(self.native_handle)
        {
            return;
        }
        if exact_files {
            let files = bound.files.clone();
            drop(capture);
            record(serde_json::json!({"event":"native_drag_exact_selection","ticket":ticket,"count":files.len()}));
            self.begin_native_drag(*ticket, binding, files, cx);
            return;
        }
        let request = next();
        match client.send(DirectoryCommand::CaptureSelection {
            ticket:*ticket,
            revision:*revision,
            expected_selection_revision:*selection_revision,
            request,
            one:*one,
            reply: self.directories.reply.clone(),
        }) {
            Ok(()) => {
                self.pending_operations
                    .insert(request, CapturedAction::NativeDrag(binding));
                record(
                    serde_json::json!({"event":"native_drag_capture","request":request,"ticket":ticket,"revision":revision,"hwnd":self.native_handle}),
                );
            }
            Err(e) => self.operation_error(e, cx),
        }
    }
    pub(super) fn cancel_native_drag_capture(&mut self) {
        self.item_interaction.cancel_drag_press();
        self.pending_operations.retain(|_, action| !matches!(action, CapturedAction::NativeDrag(_)));
    }
    pub(super) fn native_drag_capture_failed(&mut self, binding: CaptureBinding, error: String, cx: &mut Context<Self>) {
        record(serde_json::json!({"event":"native_drag_capture_failed","ticket":binding.ticket,"error":error}));
        if !self.item_interaction.accepts_drag_press(&binding.press) { return; }
        let changed = matches!(error.as_str(),
            "captured source session/revision changed; no partial operation"
            | "captured source selection changed; no partial operation");
        self.operation_error(if changed {
            fm_settings::localization::tr("drag.source_changed").into()
        } else { error }, cx);
    }

    pub(super) fn begin_native_drag(&mut self, reply: Ticket, binding: CaptureBinding, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        use fm_platform_windows::native_drag;
        if !binding.accepts(self, reply) || files.len() != binding.expected_count {
            record(serde_json::json!({"event":"native_drag_capture_discarded","ticket":reply,"reason":"press_owner_or_selection_changed"}));
            return;
        }
        if self.session_closing.is_some() || !cx.has_active_drag()
            || !native_drag::cursor_outside_client(self.native_handle)
            || !native_drag::ensure_capture(self.native_handle) {
            return;
        }
        let h = self.operations.read(cx);
        if !h.shell_available() {
            self.operation_error(fm_settings::localization::tr("文件操作或待核验结果阻止了原生拖出").into(), cx);
            return;
        }
        let roots = h.roots.clone();
        if !binding.source_claim.take() {
            return;
        }
        let count = files.len();
        let press = binding.press.clone();
        let handoff = if h.user_operations {
            fm_platform_windows::native_drag::start_captured_guarded_with_preview(self.native_handle, files, binding.press.cancel, binding.source_cancel, binding.preview)
        } else {
            fm_platform_windows::native_drag::start_guarded_with_preview(self.native_handle, files, roots, binding.press.cancel, binding.source_cancel, binding.preview)
        };
        match handoff {
            Ok(task) => {
                self.native_drags.push(task);
                let owner = cx.weak_entity();
                let window = binding.window;
                cx.defer(move |cx| {
                    if owner.upgrade().is_some_and(|owner| owner.read(cx).item_interaction.accepts_drag_press(&press)) {
                        let _ = window.update(cx, |_, window, cx| cx.stop_active_drag(window));
                    }
                });
                record(
                    serde_json::json!({"event":"native_drag_started","hwnd":self.native_handle,"count":count,"allowed":7,
                        "source_cleanup_supported":false,"move_mode":"target_owned_only"}),
                );
            }
            Err(e) => {
                record(
                    serde_json::json!({"event":"native_drag_rejected","hwnd":self.native_handle,"error":e}),
                );
                self.operation_error(drag_error(e), cx);
            }
        }
    }
    pub(super) fn poll_native_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let ready = self.native_drags.drain_ready();
        let changed = self.drop_notice.update(self.native_drags.waiting(), std::time::Instant::now());
        if ready.is_empty() {
            return changed;
        }
        // Completion order is independent of input order. Apply every receipt
        // and refresh all changed sources, without letting a successful copy or
        // cancellation hide another operation's error or transfer feedback.
        let mut paths = Vec::new();
        let mut notice = None;
        for result in ready {
            let assessment = result.as_ref().ok().map(|outcome| outcome.assessment());
            record(serde_json::json!({
                "event":"native_drag_terminal", "hwnd":self.native_handle, "result":result,
                "completion_scope":"local_handoff", "assessment":assessment,
            }));
            match result {
                Ok(outcome) => {
                    if let Some(receipt) = assessment.and_then(DropMessage::from_receipt) {
                        notice = Some((fm_settings::localization::tr(receipt.reason).to_owned(), Some(receipt)));
                    }
                    paths.extend(outcome.sources.into_iter()
                        .filter(|(_, state)| state != "Unchanged")
                        .map(|(file, _)| file.path));
                }
                Err(error) => notice = Some((drag_error(error), None)),
            }
        }
        if notice.is_some() || !paths.is_empty() {
            self.operations.update(cx, |h, cx| {
                if let Some((message, receipt)) = notice {
                    h.message = message;
                    h.drop_message = receipt;
                }
                if !paths.is_empty() {
                    h.changed_paths = paths;
                    h.resync_required = true;
                    h.revision = h.revision.saturating_add(1);
                }
                cx.notify();
            });
        }
        true
    }
}

#[cfg(test)]mod source_binding_tests {
 use super::*;
 #[test]fn source_view_is_required_not_target_view(){let t=Ticket{session:7,lane:Lane::Directory,generation:3};let source=(t,4,5,6);assert!(source_tuple_matches(source,Some(source),true,false,false));let target=(Ticket{session:8,lane:Lane::Directory,generation:3},4,5,6);assert!(!source_tuple_matches(source,Some(target),true,false,false));assert!(!source_tuple_matches(source,None,true,false,false));}
 #[test]fn stale_query_selection_navigation_or_pending_source_is_rejected(){let t=Ticket{session:7,lane:Lane::Directory,generation:3};let e=(t,4,5,6);for a in [(t,9,5,6),(t,4,9,6),(t,4,5,9)]{assert!(!source_tuple_matches(e,Some(a),true,false,false));}assert!(!source_tuple_matches(e,Some(e),false,false,false));assert!(!source_tuple_matches(e,Some(e),true,true,false));}
 #[test]
 fn exactly_captured_files_survive_background_revision_but_not_navigation() {
    let ticket = Ticket { session: 7, lane: Lane::Directory, generation: 3 };
    let original = (ticket, 4, 5, 6);
    assert!(source_tuple_matches(original, Some((ticket, 9, 5, 6)), true, false, true));
    assert!(!source_tuple_matches(original, Some((ticket, 9, 6, 6)), true, false, true));
    assert!(!source_tuple_matches(original, Some((Ticket { generation: 4, ..ticket }, 9, 5, 6)), true, false, true));
 }
 #[test]fn original_press_survives_context_change_but_not_next_press_or_release(){let mut s=crate::item_interaction::State::default();s.pointer_down();let p=s.drag_press().unwrap();s.cancel_context();assert!(s.accepts_drag_press(&p));s.pointer_down();assert!(!s.accepts_drag_press(&p));let p=s.drag_press().unwrap();s.pointer_up();assert!(!s.accepts_drag_press(&p));}
}

#[cfg(test)]mod handoff_sequence_tests {
 use super::*;
 fn ticket(session:u64)->Ticket{Ticket{session,lane:Lane::Directory,generation:3}}
 #[test]fn bound_original_press_rejects_target_owner_ticket_and_new_press(){
    let mut state=crate::item_interaction::State::default();state.pointer_down();
    let bound=BoundPress{owner:11,ticket:ticket(7),query_generation:0,press:state.drag_press().unwrap(),files:Vec::new()};
    let session=Cancel::default();let intent=Cancel::default();
    let claim=host_collection::bridge::DropClaim::bound(session,intent);
    state.cancel_context(); // actual interaction context retirement used by navigation; not a new press
    assert!(bound.press_for(11,ticket(7),&state).is_some());
    assert!(bound.press_for(11,ticket(8),&state).is_none());
    assert!(bound.press_for(12,ticket(7),&state).is_none());assert!(claim.available());
    state.pointer_down();assert!(bound.press_for(11,ticket(7),&state).is_none());
    assert!(claim.available(),"rejected press must not consume the separate drop claim");
 }
 #[test]fn release_and_source_cancellation_remain_independent_gates(){
    let mut state=crate::item_interaction::State::default();state.pointer_down();
    let bound=BoundPress{owner:11,ticket:ticket(7),query_generation:0,press:state.drag_press().unwrap(),files:Vec::new()};
    let session=Cancel::default();let intent=Cancel::default();let claim=host_collection::bridge::DropClaim::bound(session.clone(),intent.clone());
    assert!(bound.press_for(11,ticket(7),&state).is_some()&&claim.available());
    intent.cancel();assert!(!claim.available());assert!(bound.press_for(11,ticket(7),&state).is_some());
    let claim=host_collection::bridge::DropClaim::bound(session.clone(),Cancel::default());session.cancel();assert!(!claim.available());
    state.pointer_up();assert!(bound.press_for(11,ticket(7),&state).is_none());
 }
}

#[cfg(test)]
mod drop_notice_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn native_drag_receipts_and_waiting_feedback_have_all_four_translations() {
        use fm_settings::localization::{Language, lookup};
        use fm_platform_windows::native_drag::{TransferAssessment, TransferStatus::*, SourceCounts};
        let mut reasons = vec![
            "drag.waiting_for_target", "drag.input_failed", "drag.verify_failed",
            "原生拖出工作线程异常退出；结果需核验", "原生拖出交接前已取消", "已有原生拖出尚未结束",
        ];
        for status in [
            CompletionTimedOut, WaitStopped, InvalidFeedback, TargetCancelled, TargetFailed,
            NonFinalSuccessCode, HandoffFailed, HandoffUnconfirmed, SourceCleanupUnsupported,
            MoveIncomplete, SourcesUnverified, Unverified,
        ] {
            for source_cleanup_rejected in [false, true] {
                for same_identity in [0, 1] {
                    let receipt = TransferAssessment {
                        status, confirmed_effect: None, source_cleanup_rejected, source_cleanup_supported: false,
                        target_end_received: false, local_wait_abandoned: false,
                        sources: SourceCounts { total: 1, same_identity, missing: 1 - same_identity, ..Default::default() },
                    };
                    let message = super::DropMessage::from_receipt(receipt).unwrap();
                    assert_eq!(message.reason, receipt.message().unwrap());
                    reasons.extend([message.reason, message.summary]);
                    for language in Language::ALL {
                        let full = lookup(language, message.reason).unwrap();
                        let brief = lookup(language, message.summary).unwrap();
                        assert!(brief.chars().count() <= 36 && !brief.contains('…'), "{brief}");
                        let feedback = message.feedback(full).unwrap();
                        assert_eq!(feedback.label, fm_settings::localization::tr(message.summary));
                        assert_eq!(feedback.details.as_deref(), Some(fm_settings::localization::tr(message.reason)));
                        assert!(message.feedback(&format!("{full} (os error 5)")).is_none());
                        assert!(message.feedback("report.zip").is_none());
                    }
                }
            }
        }
        for key in reasons {
            for language in Language::ALL {
                assert!(lookup(language, key).is_some(), "{} {key}", language.tag());
            }
        }
        let raw = r"C:\user\路径\file.zip (os error 2)";
        assert_eq!(drag_error(raw.into()), raw);
        assert!(drag_error(format!("拖出来源身份核实失败：{raw}")).contains(raw));
    }

    #[test]
    fn waiting_is_debounced_temporary_and_cleared_on_completion() {
        let mut notice = DropNotice::default();
        let now = Instant::now();
        assert!(!notice.update(true, now));
        assert!(!notice.update(false, now + Duration::from_millis(400)));
        assert!(!notice.update(true, now + Duration::from_secs(1)));
        assert!(notice.update(true, now + Duration::from_secs(2)));
        assert!(notice.visible);
        assert!(notice.update(false, now + Duration::from_secs(3)));
        assert!(!notice.visible);
        assert!(!notice.update(true, now + Duration::from_secs(4)));
        assert!(notice.update(true, now + Duration::from_secs(5)));
        assert!(notice.update(true, now + Duration::from_secs(10)));
        assert!(!notice.visible);
        assert!(!notice.update(true, now + Duration::from_secs(100)));
    }
}
