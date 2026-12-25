//! Functional adapters only; surfaces reuse the existing theme, controls and actor capture.
#[path="folder_size_order_bridge.rs"]
mod folder_size_order_bridge;
#[cfg(test)]
impl State {
    pub(crate) fn test_size_order_confirmed_count(&self,session:u64,binding:fm_application::folder_sizes::Binding,query:u64)->Option<usize>{
        self.size_order_bridge.get(&session).and_then(|bridge|bridge.test_confirmed_count(binding,query))
    }
}
#[path="reference_feedback.rs"]
pub(crate) mod reference_feedback;
#[path = "bookmark_bar_selection.rs"]
mod bookmark_bar_selection;
use crate::*;
use fm_application::folder_sizes::{
    Binding as SizeBinding, Controller, Failure as SizeFailure, Limits, Mode, Snapshot, Stage as SizeStage, Status,
};
use fm_settings::{bookmarks, toolbar_layout::Plan};
use std::{cell::RefCell, sync::mpsc::TryRecvError};

#[path="toolbar_edit_state.rs"]
pub(crate) mod toolbar_edit;
#[derive(Default)]
pub(crate) struct State {
    pub sizes: Controller,
    pub size_catalog_waits:std::collections::BTreeMap<u64,u64>,
    pub size_auto_revision_waits: std::collections::BTreeMap<u64,(SizeBinding,u64)>,
    pub size_cancel_waits: std::collections::BTreeMap<u64,(SizeBinding,u64)>,
    // Explicit retained-row refresh only: accepted rebind ticket, exact root, previous display binding.
    pub size_refresh_display: std::collections::BTreeMap<u64,(Ticket,LocatedFile,SizeBinding)>,
    pub auto_sizes: bool,
    size_invalidation_revision: u64,
    pub size_expiry: std::collections::BTreeMap<u64,(SizeBinding,u64,Instant)>,
    pub size_pumps: std::collections::BTreeMap<u64,(SizeBinding,u64)>,
    pub size_scanned: std::collections::BTreeMap<u64,SizeBinding>,
    size_discovery_retries: std::collections::BTreeMap<u64,folder_size_continuous::DiscoveryRetry>,
    pub size_order_bridge: std::collections::BTreeMap<u64,folder_size_order_bridge::Bridge>,
    pub size_auto_status: std::collections::BTreeMap<u64,String>,
    pub toolbar: RefCell<Plan>,
    pub label_edit: Option<(String, Entity<input::Input>)>,
    pub toolbar_inline_edit: bool,
    pub popup_context: Option<(u64,PathBuf,TabKind)>,
    pub toolbar_selected: Option<&'static str>,
    pub toolbar_options_anchor: Option<Point<Pixels>>,
    pub toolbar_drag: Option<crate::toolbar_functionality::EditorDrag>,
    pub toolbar_editor_bounds: std::rc::Rc<RefCell<crate::toolbar_functionality::EditorBounds>>,
    pub toolbar_focus_label: bool,
    pub toolbar_focus_editor: bool,
    pub focus_path: bool,
    pub hotkey_details: RefCell<Option<(isize,std::rc::Rc<std::cell::Cell<bool>>)>>,
    pub modified_depth_input: RefCell<Option<Entity<input::Input>>>,
    pub modified_depth_seen: std::cell::Cell<Option<u16>>,
    pub size_intents: std::collections::BTreeMap<u64, u64>,
    size_notice: Option<(folder_size_status::NoticeOwner, String, Option<String>)>,
    pub pin_picker: bool,
    pub bookmark_save_revision: Option<u64>,
    pub bookmark_context: Option<u64>,
    bookmark_bar_selection: bookmark_bar_selection::State,
    pub bookmark_folder_context: Option<u64>,
    pub bookmark_folder_hover: Option<(u64, u64)>,
    pub bookmark_folder_editor: Option<(crate::settings_tab::bookmarks::FolderAction, Entity<input::Input>, Point<Pixels>)>,
    pub reference_menu_generation: u64,
    pub reference_rename: Option<(u64,crate::main_menu::reference_context::Capture)>,
    pub navigation_drop_notice: Option<(u64,String)>,
    // Animation belongs to one exact committed order, never a later preference edit.
    pub pin_drop_motion: Option<(u64,Vec<u64>,Vec<u64>)>,
    pub reference_kinds: crate::reference_surfaces::ReferenceKinds,
    pub insertion: crate::insertion_motion::Motion,
    pub file_tab_hover: crate::file_tab_hover::State,
    pub system_toggles: fm_platform_windows::system_integration::toggle_controls::Controls,
    pub integration_busy: bool,
    pub integration_snapshot: Option<fm_platform_windows::system_integration::Snapshot>,
    pub integration_notice: Option<String>,
    pub integration_confirm: Option<fm_platform_windows::system_integration::Kind>,
}
#[path="selection_status.rs"]
mod selection_status;
#[path="folder_size_status.rs"]
mod folder_size_status;
#[path="folder_size_continuous.rs"]
mod folder_size_continuous;
impl Browser {
    /// Constant geometry for pending, failed and acknowledged persistence. Never
    /// insert a flow row on queue/ACK; the full diagnostic remains in the tooltip.
    pub(crate) fn render_reference_save_status(&self,id:&'static str,cx:&mut Context<Self>)->AnyElement {
        self.reference_save_badge(id, None, cx)
    }

    pub(crate) fn reference_save_badge(
        &self, id: &'static str, idle_icon: Option<Div>, cx: &mut Context<Self>,
    ) -> AnyElement {
        let p=self.preferences.read(cx);
        let state=reference_feedback::save_state(self.functionality.bookmark_save_revision,p.saved,
            p.last_save_failure.as_ref().map(|(revision,_)|*revision));
        let t=self.theme.read(cx).clone();
        use fm_settings::localization::{format, tr};
        let detail = [("detail", p.notice.clone())];
        let (glyph,message)=match state {
            reference_feedback::SaveState::Idle=>("", tr("已保存").to_owned()),
            reference_feedback::SaveState::Pending=>("…",format("正在保存位置：{detail}", &detail)),
            reference_feedback::SaveState::Failed=>("!",format("未能保存位置：{detail}", &detail)),
        };
        let danger=state==reference_feedback::SaveState::Failed;
        // Keep the same fixed-size painted badge, but expose its full diagnostic
        // to assistive technology instead of a tooltip-only exclamation mark.
        let label=message.clone();
        let content = match (state, idle_icon) {
            (reference_feedback::SaveState::Idle, Some(icon)) => icon.into_any_element(),
            _ => glyph.into_any_element(),
        };
        let badge=div().id(id).flex_none().w(px(20.)).h(px(20.)).flex().items_center().justify_center()
            .text_size(px(t.details_font_size)).text_color(rgb(if danger {t.danger}else{t.muted}))
            .child(content).tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:message.clone(),theme:t.clone()}).into());
        let frame=self.accessibility_frame.as_ref().expect("current browser frame");
        let node=reference_feedback::status_node(id);
        semantic::element(badge,node,1,fm_platform_windows::accessibility::Role::Label,label,
            None,None,frame).into_any_element()
    }
    pub(super) fn selection_size_label(&self)->String {
        let tab=&self.tabs[self.active];let Some(view)=tab.view.as_ref().filter(|view|Some(view.ticket)==tab.directory_ticket) else{return String::new();};
        if view.selected==0 {return String::new();}
        let s=&view.selection_size;
        let observed = if view.selected > tab.cache.len() {
            None
        } else {
            selection_status::cached_totals(view.selected, tab.cache.iter().map(|(index,row)| selection_status::Observation {
                selected: row.selected,
                fresh: row.selected && tab.selection_fresh.contains(index),
                folder: row.entry.is_dir,
                known_bytes: (!row.entry.is_dir && fm_contracts::SelectionSize::has_display_size(
                    &row.entry.details, row.available, row.entry.is_link)).then_some(row.entry.size),
            }))
        };
        let observed_complete=observed.is_some();
        let mut total=observed.unwrap_or(selection_status::Totals {bytes:s.bytes,known:s.files,unknown_files:s.unknown_files,
            unknown_folders:s.folders,pending:0,overflow:s.overflow});
        if !observed_complete && s.files+s.unknown_files+s.folders!=view.selected {total.unknown_files+=view.selected.saturating_sub(s.files+s.unknown_files+s.folders);}
        if !s.folder_ids.is_empty() && let Some(binding) = self.size_binding(tab.session.id) {
            let measurements = self.functionality.sizes.measurements(binding);
            let snapshot = self.functionality.sizes.snapshot(binding);
            for id in &s.folder_ids {
                let measuring = matches!(snapshot, Some(Snapshot::Measuring { directories, .. })
                    if directories.iter().any(|d| d.id == *id));
                let measured = measurements.iter().find(|m| m.directory.id == *id)
                    .and_then(|m| m.known_bytes().map(|bytes| (bytes, m.status == Status::Complete)));
                total.folder(measuring, measured);
            }
        }
        format!(" · {}",total.label(columns::format_size))
    }

    // Actor content epochs can advance before the next UI view event. Both the
    // view consumer and the manual timer must preserve the same target-proven
    // pending request before considering a restart. Never authorize new IO here.
    fn retain_pending_size_revision(&mut self, binding: SizeBinding, cx: &mut Context<Self>) {
        let session=binding.ticket.session;
        if let Some(tab)=self.tabs.iter().find(|t|t.session.id==session) {
            if let Some(root)=tab.view.as_ref().and_then(|v|v.root_file.as_ref()).filter(|r|tab.root_file.as_ref()==Some(*r)&&r.path==tab.session.directory) {
                let mut targets=tab.cache.values().filter(|r|r.available&&r.entry.is_dir&&!r.entry.is_link).map(|r|r.entry.file.clone()).collect::<Vec<_>>();
                targets.push(root.clone());
                if self.functionality.sizes.adopt_manual_revision(binding,root,&targets)
                    && self.functionality.sizes.automatic_request_id(binding).is_some(){
                    self.await_retained_auto_size_result(binding,cx);
                } else if self.functionality.sizes.retain_manual_pending_revision(binding,root,&targets) {
                    // Existing manual future consumes the original response; no new worker or intent.
                } else if self.functionality.sizes.hold_automatic_revision(binding,root){
                    self.await_size_catalog_validation(binding,cx);
                    self.await_retained_auto_size_result(binding,cx);
                }
            }
        }
    }

    pub(super) fn synchronize_functionality(&mut self, cx: &mut Context<Self>) {
        let live = self
            .tabs
            .iter()
            .filter(|tab| tab.kind == TabKind::Directory)
            .map(|tab| tab.session.id)
            .collect::<Vec<_>>();
        self.functionality.sizes.retain_sessions(&live);
        self.functionality.size_order_bridge.retain(|id,_|live.contains(id));
        self.functionality.size_pumps.retain(|id,_|live.contains(id));
        self.functionality.size_expiry.retain(|id,_|live.contains(id));
        self.functionality.size_scanned.retain(|id,_|live.contains(id));
        self.functionality.size_discovery_retries.retain(|id,_|live.contains(id));
        self.functionality.size_auto_status.retain(|id,_|live.contains(id));
        self.functionality
            .size_intents
            .retain(|id, _| live.contains(id));
        for session in live {
            if let Some(binding) = self.size_binding(session) {
                self.retain_pending_size_revision(binding,cx);
                let _ = self.functionality.sizes.synchronize(binding);
                // A native continuity loss can hide a result without changing
                // the actor binding. Retire it once before the scanned gate.
                self.functionality.retire_folder_size_results(binding);
                self.synchronize_folder_size_order(session,cx);
            } else {
                // New view generation may briefly have no accepted snapshot.
                // Keep identity-keyed history; only a closed tab drops the session.
                self.functionality.sizes.suspend(session);
                self.functionality.size_pumps.remove(&session);
                self.functionality.size_scanned.remove(&session);
                self.functionality.size_discovery_retries.remove(&session);
            }
        }
        if self.functionality.auto_sizes {self.ensure_folder_size_pump(cx);}
    }

    pub(super) fn poll_folder_size_invalidation(&mut self, cx: &mut Context<Self>) {
        if !self.functionality.auto_sizes { return; }
        let revision = fm_application::folder_sizes::invalidation_revision();
        if self.functionality.size_invalidation_revision == revision { return; }
        self.functionality.size_invalidation_revision = revision;

        let session = self.tabs[self.active].session.id;
        if let Some(binding) = self.size_binding(session)
            && self.functionality.retire_folder_size_results(binding)
        {
            self.accessibility_epoch = self.accessibility_epoch.wrapping_add(1);
            cx.notify();
        }
    }
    pub(super) fn apply_bookmark(
        &mut self,
        command: bookmarks::Command,
        cx: &mut Context<Self>,
    ) -> bool {
        self.apply_reference(bookmarks::Surface::Sidebar, command, cx)
    }
    pub(super) fn apply_reference(&mut self, surface: bookmarks::Surface, command: bookmarks::Command, cx: &mut Context<Self>) -> bool {
        self.apply_reference_commands([(surface, command)], cx)
    }

    pub(crate) fn rename_reference(&mut self, surface: bookmarks::Surface, id: u64,
        label: String, cx: &mut Context<Self>) -> bool {
        let unchanged = self.preferences.read(cx).prefs.navigation.references(surface).iter()
            .any(|pin| pin.id == id && crate::known_folder_labels::pin_caption(pin) == label.trim());
        unchanged || self.apply_reference(surface, bookmarks::Command::Rename { id, label }, cx)
    }

    pub(crate) fn apply_reference_commands(
        &mut self,
        commands: impl IntoIterator<Item = (bookmarks::Surface, bookmarks::Command)>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.try_apply_reference_commands(commands, cx).unwrap_or_else(|error| {
            self.operation_error(error, cx);
            false
        })
    }

    pub(crate) fn try_apply_reference_commands(
        &mut self,
        commands: impl IntoIterator<Item = (bookmarks::Surface, bookmarks::Command)>,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        if !self.preferences.read(cx).sidebar_writable() {
            return Err(fm_settings::localization::tr("当前配置为只读，书签未修改").into());
        }
        let mut preferences = self.preferences.read(cx).prefs.clone();
        let mut applied = None;
        for (surface, command) in commands {
            applied = Some((surface, preferences.reference_command(surface, command)?));
        }
        let Some((surface, changed)) = applied else { return Ok(false); };
        let expected_navigation = preferences.navigation.clone();
        let expected_visibility = preferences.bookmark_bar_visible;
        self.preferences.update(cx, |state, cx| {
            state.change(|p| {
                p.navigation = preferences.navigation;
                p.bookmark_bar_visible = preferences.bookmark_bar_visible;
                p.bookmark_next_id = preferences.bookmark_next_id;
            }, cx);
        });
        let persisted = self.preferences.read(cx);
        if persisted.prefs.navigation != expected_navigation || persisted.prefs.bookmark_bar_visible != expected_visibility {
            return Err("设置正在处理其他保存事务，请稍后重试".into());
        }
        self.functionality.bookmark_save_revision = Some(persisted.revision);
        if let (bookmarks::Surface::Sidebar, bookmarks::Changed::Selected(id)) = (surface, changed) {
            self.selected_pin = Some(id);
        }
        if self.selected_pin.is_some_and(|id| persisted.prefs.navigation.pins.iter().all(|pin| pin.id != id)) {
            self.selected_pin = None;
            self.pin_edit = None;
        }
        self.accessibility_epoch += 1;
        cx.notify();
        Ok(true)
    }

    pub(super) fn bookmark_current(&mut self, cx: &mut Context<Self>) {
        self.reference_current(bookmarks::Surface::Bar,cx);
    }
    pub(super) fn reference_current(&mut self, surface: bookmarks::Surface, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        if tab.kind != TabKind::Directory || tab.unavailable || tab.relocating || tab.sleeping {
            self.operation_error(
                fm_settings::localization::tr("\u{5f53}\u{524d}\u{76ee}\u{5f55}\u{5c1a}\u{672a}\u{5c31}\u{7eea}").into(),
                cx,
            );
            return;
        }
        let Some(directory) = tab
            .view
            .as_ref()
            .filter(|view| Some(view.ticket) == tab.directory_ticket)
            .and_then(|view| view.root_file.clone())
        else {
            return;
        };
        let label = directory
            .path
            .file_name()
            .unwrap_or(directory.path.as_os_str())
            .to_string_lossy()
            .chars()
            .take(64)
            .collect();
        self.apply_reference(surface, bookmarks::Command::Add { directory, label }, cx);
    }
    pub(crate) fn current_bookmark_directory(&self) -> Option<&LocatedFile> {
        let tab=&self.tabs[self.active];
        if tab.kind!=TabKind::Directory || tab.unavailable || tab.relocating || tab.sleeping {return None;}
        tab.view.as_ref().filter(|view|Some(view.ticket)==tab.directory_ticket)?.root_file.as_ref()
    }
    pub(crate) fn current_bookmark_id(&self,cx:&App)->Option<u64> {
        let identity=self.current_bookmark_directory()?.id;
        self.preferences.read(cx).prefs.navigation.references(bookmarks::Surface::Bar)
            .iter().find(|r|r.location().is_some_and(|file|file.id==identity)).map(|r|r.id)
    }
    pub(crate) fn toggle_current_bookmark(&mut self,cx:&mut Context<Self>) {
        if self.current_bookmark_directory().is_none() || !self.preferences.read(cx).sidebar_writable(){return;}
        if let Some(id)=self.current_bookmark_id(cx) {
            self.apply_reference(bookmarks::Surface::Bar,bookmarks::Command::Remove(id),cx);
        } else {
            self.bookmark_current(cx);
        }
    }
    pub(crate) fn bookmark_strip_visible(&self,cx:&App)->bool {
        self.preview_bookmark_bar(cx)
            && (matches!(self.tabs[self.active].kind, TabKind::Directory | TabKind::Search | TabKind::Home | TabKind::Recycle)
                || self.tabs[self.active].kind == TabKind::Space && crate::workspace_host::panel_mode(self))
    }
    pub(crate) fn begin_bookmark_folder_editor(&mut self, action: crate::settings_tab::bookmarks::FolderAction,
        cx: &mut Context<Self>) {
        use crate::settings_tab::bookmarks::{FolderAction, Folders};
        if !self.preferences.read(cx).sidebar_writable() { return; }
        let (key, name) = match action {
            FolderAction::Create(_) => ("bookmark-bar-menu", String::new()),
            FolderAction::Rename(id) => {
                let folders = Folders::read(&self.preferences.read(cx).prefs);
                let Some(name) = folders.names.get(&id) else { return; };
                ("bookmark-folder-context-menu", name.clone())
            }
        };
        let anchor = self.approved_chrome.anchors.get(key).copied()
            .unwrap_or(point(px(18.), px(84.)));
        let field = cx.new(|cx| {
            let mut field = input::Input::new("书签文件夹名称", self.theme.clone(), cx);
            field.buffer.selection = 0..name.len();
            field.buffer.text = name;
            field
        });
        cx.subscribe(&field, |host, source, _: &input::Submitted, cx| {
            if host.functionality.bookmark_folder_editor.as_ref().is_some_and(|(_, input, _)| *input == source) {
                host.finish_bookmark_folder_editor(cx);
            }
        }).detach();
        self.functionality.bookmark_folder_editor = Some((action, field, anchor));
        cx.notify();
    }

    fn finish_bookmark_folder_editor(&mut self, cx: &mut Context<Self>) {
        let Some((action, field, _)) = &self.functionality.bookmark_folder_editor else { return; };
        let field = field.read(cx);
        if field.buffer.marked.is_some() { return; }
        let name = field.buffer.text.clone();
        if self.update_named_bookmark_folder(*action, &name, cx).is_some() {
            self.functionality.bookmark_folder_editor = None;
            cx.notify();
        }
    }

    fn render_bookmark_folder_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use fm_settings::localization::tr;
        use crate::settings_tab::bookmarks::FolderAction;
        let (action, field, position) = self.functionality.bookmark_folder_editor.clone()?;
        let (title, submit) = match action {
            FolderAction::Create(_) => ("新建书签文件夹", "新建"),
            FolderAction::Rename(_) => ("重命名文件夹", "保存"),
        };
        let t = self.theme.read(cx).clone();
        let focus = field.read(cx).focus.clone();
        let focused = std::rc::Rc::new(std::cell::Cell::new(false));
        let body = crate::notification_card::popover(&t, "bookmark-folder-editor", 265.)
            .relative().p(px(12.)).gap(px(9.))
            .child(self.settings_subtitle(tr(title), cx))
            .child(field)
            .child(div().flex().items_center().justify_end().gap(px(8.))
                .child(self.settings_button(74215, tr("取消"), true, |host, cx| {
                    host.functionality.bookmark_folder_editor = None;
                    cx.notify();
                }, cx))
                .child(self.settings_primary_button(74216, tr(submit), true, Self::finish_bookmark_folder_editor, cx)))
            .child(canvas(|_, _, _| (), move |_, _, window, cx| {
                if !focused.replace(true) && !focus.is_focused(window) {
                    let focus = focus.clone();
                    window.defer(cx, move |window, _| window.focus(&focus));
                }
            }).absolute().inset_0().size_full())
            .on_key_down(cx.listener(|host, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    host.functionality.bookmark_folder_editor = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|host, _, _, cx| {
                host.functionality.bookmark_folder_editor = None;
                cx.notify();
            }));
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(position)
            .snap_to_window_with_margin(px(10.)).child(body)).with_priority(91).into_any_element())
    }

    pub(super) fn render_bookmark_bar(&self, width:f32, sidebar_width:f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if !self.bookmark_strip_visible(cx) {return div().into_any_element();}
        let t = self.theme.read(cx).clone();
        let frame=self.accessibility_frame.as_ref().expect("current browser frame");
        let mut items:Vec<AnyElement>=Vec::new();
        let selection = bookmark_bar_selection::Layout::default();
        let chrome=crate::chrome_ui::metrics(&t);
        let gap = crate::chrome_ui::ChromeRoles::BOOKMARK_GAP;
        let chrome_controls = crate::chrome_ui::action_min_width(&t) + 5.;
        let end_drop_width = 18.;
        let mut available = (width - sidebar_width - 2. * chrome.gap
            - chrome_controls - gap - end_drop_width).max(0.);
        let slot = crate::reference_surfaces::BOOKMARK_SLOT_WIDTH;
        let prefs = &self.preferences.read(cx).prefs;
        let pins = self.preferences.read(cx).bookmark_drag_source();
        let folders = crate::settings_tab::bookmarks::Folders::read(prefs);
        let mut has_bar_items = !pins.is_empty() || !folders.names.is_empty();
        let mut clipped = false;
        let mut last_visible = None;
        use crate::settings_tab::bookmarks::{BookmarkKey, FolderItem};
        for item in folders.items(None, &pins) {
            let pin = match item {
                FolderItem::Folder(id, label) => {
                    let desired = crate::chrome_ui::bookmark_chip_width(label, &t, window);
                    let Some(width) = crate::chrome_ui::fit_bookmark_chip(available - gap, desired) else { clipped = true; break; };
                    available -= width + gap;
                    let key = BookmarkKey::Folder(id);
                    let chip = self.bookmark_folder_chip(id, label, width, &t, frame, cx);
                    let chip = self.bookmark_insert_edges(key, chip, cx);
                    items.push(selection.chip(key, chip, self.bookmark_bar_selected(key), &t));
                    last_visible = Some(key);
                    continue;
                }
                FolderItem::Bookmark(pin) => pin,
            };
            let desired = crate::chrome_ui::bookmark_chip_width(crate::known_folder_labels::pin_caption(pin), &t, window);
            let overhead = slot + gap * 2.;
            let Some(width) = crate::chrome_ui::fit_bookmark_chip(available - overhead, desired) else { clipped = true; break; };
            available -= width + overhead;
            let id=pin.id;
            let pin_drag=navigation::PinDrag {source:cx.entity_id(),surface:bookmarks::Surface::Bar,id,original:pins.clone(),
                label:crate::known_folder_labels::pin_caption(pin).to_owned(),directory:self.reference_directory_kind(pin,cx),theme:self.theme.clone()};
            let key = BookmarkKey::Bookmark(id);
            let slot = self.reference_drop_slot(bookmarks::Surface::Bar, Some(id), cx);
            let insert = self.bookmark_insert_target(div().absolute().inset_0().size_full(), Some((key, false)), false, cx);
            items.push(div().relative().flex_none().child(slot).child(insert).into_any_element());

            let focus=self.semantic_focus(1_100_000+id,cx).tab_stop(true);
            let click_focus=focus.clone();
            let key_focus=focus.clone();
            let run:semantic::Command=std::rc::Rc::new(move |s,cx|s.open_reference(bookmarks::Surface::Bar,id,cx));
            let item=semantic::element(
                crate::chrome_ui::bookmark_with_icon(("bookmark",id),crate::known_folder_labels::pin_caption(pin).to_owned(),self.reference_icon(pin,cx),&t)
                    .w(px(width)).max_w(px(width)).overflow_hidden()
                    .when(navigation::pin_source_placeholder(cx.entity_id(),bookmarks::Surface::Bar,id,cx), |d| d.opacity(0.35))
                    .track_focus(&focus)
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                        if !event.modifiers.modified() {
                            s.open_reference_in_tab(bookmarks::Surface::Bar, id, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,_,cx|{
                        if s.bookmark_bar_selected(crate::settings_tab::bookmarks::BookmarkKey::Bookmark(id)) {
                            s.open_bookmark_bar_context(e.position, cx);
                        } else {
                            s.show_reference_menu(bookmarks::Surface::Bar, id, e.position, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_drag(pin_drag, |d:&navigation::PinDrag,_,_,cx|navigation::pin_drag_view(d,cx))
                    .on_click(cx.listener(move |s,e:&ClickEvent,w,cx|{
                        if e.is_keyboard() || e.click_count() != 1 {cx.stop_propagation();return;}
                        w.focus(&click_focus);
                        s.click_reference(bookmarks::Surface::Bar, id, e.modifiers(), cx);
                        cx.stop_propagation();
                    }))
                    .on_action(cx.listener(move |s, _: &crate::PropertiesSelected, _, cx| {
                        s.show_reference_properties(bookmarks::Surface::Bar, id, cx);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |s,e:&KeyDownEvent,w,cx|{
                        if !key_focus.is_focused(w) { return; }
                        if s.handle_reference_menu_key(bookmarks::Surface::Bar, id, 1_100_000 + id, e, w, cx) { return; }
                        if e.keystroke.key == "f2" && !e.keystroke.modifiers.modified() {
                            if !e.is_held { s.open_bookmark_editor(Some(id), cx); }
                            cx.stop_propagation();
                            return;
                        }
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.keystroke.modifiers.modified() {
                            // Consume first: navigation may move focus back to the directory list.
                            cx.stop_propagation();
                            if !e.is_held {s.open_reference(bookmarks::Surface::Bar,id,cx);}
                        }
                    })),
                1_100_000+id,1,fm_platform_windows::accessibility::Role::Button,crate::known_folder_labels::pin_caption(pin).to_owned(),
                Some(semantic::Route::Button{key:"bookmark",run}),Some(focus),frame).into_any_element();
            let chip = self.reference_drop_item(bookmarks::Surface::Bar, Some(id), item, cx);
            let chip = self.bookmark_insert_edges(key, chip, cx);
            items.push(selection.chip(key, chip, self.bookmark_bar_selected(key), &t));
            last_visible = Some(key);
        }
        if !clipped {
            // The growing end drop target is added once, after all visible items.
            // Display verified migrated root leaves too, if they are not already
            // represented in the native Bar. Nested groups keep the actual
            // hierarchy in the overflow menu, rather than flattening it.
            if let Some(state)=self.profile_compat.state.as_ref() {
                let mut leaves=state.bookmarks.iter().enumerate().filter(|(_,b)|b.parent.is_none()
                    && !b.is_group()&&!b.needs_confirmation()
                    && b.path.as_ref().is_some_and(|path|!pins.iter().filter_map(fm_settings::Pin::location).any(|file|file.path==*path)))
                    .collect::<Vec<_>>();
                has_bar_items |= !leaves.is_empty();
                leaves.sort_by_key(|(_,b)|b.ordinal);
                for (index,bookmark) in leaves {
                    let desired = crate::chrome_ui::bookmark_chip_width(&bookmark.label, &t, window);
                    let Some(width) = crate::chrome_ui::fit_bookmark_chip(available - gap, desired) else { break; };
                    available -= width + gap;
                    let id=bookmark.legacy_id.clone();
                    let run:semantic::Command=std::rc::Rc::new(move|s,cx|s.compat_bookmark_action(id.clone(),cx));
                    let mouse=run.clone();let keyboard=run.clone();
                    let node=3_000_000+index as u64;
                    let focus=self.semantic_focus(node,cx).tab_stop(true);
                    let key_focus=focus.clone();
                    let label=bookmark.label.clone();
                    let chip=crate::chrome_ui::bookmark(("migrated-bookmark",index as u64),label.clone(),&t)
                        .w(px(width)).max_w(px(width)).overflow_hidden().track_focus(&focus)
                        .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){mouse(s,cx);}cx.stop_propagation();}))
                        .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                            if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space") {
                                if !e.is_held{keyboard(s,cx);}cx.stop_propagation();
                            }
                        }));
                    items.push(semantic::element(chip,node,1,fm_platform_windows::accessibility::Role::Button,label,
                        Some(semantic::Route::Button{key:"migrated-bookmark",run}),Some(focus),frame).into_any_element());
                }
            }
        }
        // Keep migrated hierarchy and additional bookmarks in the same drawer.
        // Empty strip can still accept a drag via the existing reference guard.
        let drop_area=div().h(px(chrome.control_height)).flex().items_center()
            .when(has_bar_items, |d| d.w(px(end_drop_width)))
            .when(!has_bar_items, |d| d.px(px(chrome.gap)).text_color(rgb(t.muted))
                .text_size(px(t.details_font_size)).child(fm_settings::localization::tr("书签栏")));
        let spacer = self.reference_drop_item(bookmarks::Surface::Bar, None, drop_area.into_any_element(), cx);
        // The blank strip continues after the last visible entry, even when
        // more siblings are already in the overflow menu.
        items.push(self.bookmark_insert_target(div().flex_1().min_w_0().flex().child(spacer),
            last_visible.map(|key| (key, true)), false, cx).into_any_element());
        let more=self.render_main_popup_button("bookmark-menu",68713,fm_settings::localization::tr("所有书签"),
            crate::chrome_ui::Icon::BookmarkOverflow,cx);
        let controls = div().relative().flex().items_center().child(more)
            .child(div().absolute().right(px(21.)).top(px(-6.))
                .child(self.render_reference_save_status("bookmark-save-status", cx))).into_any_element();
        let bar = crate::chrome_ui::bookmarks(items, controls, &t).id("bookmark-reference-drop")
            .on_mouse_down(MouseButton::Right, cx.listener(|host, event: &MouseDownEvent, _, cx| {
                host.open_bookmark_bar_context(event.position, cx);
                cx.stop_propagation();
            }));
        let bar = selection.attach(bar, chrome_controls, &t, self, cx);
        div().w_full().flex_none().child(bar).children(self.render_bookmark_folder_editor(cx)).into_any_element()
    }

    fn bookmark_folder_chip(&self, id: u64, label: &str, width: f32, theme: &ThemeSnapshot,
        frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let node = 1_200_000 + id;
        let focus = self.semantic_focus(node, cx).tab_stop(true);
        let keyboard = focus.clone();
        let measured = std::rc::Rc::new(std::cell::Cell::new(None));
        let measure = measured.clone();
        let pin_drop = measured.clone();
        let group_drop = measured.clone();
        let external_drop = measured.clone();
        let run: semantic::Command = std::rc::Rc::new(move |host, cx| {
            if let Some(bounds) = measured.get() { host.toggle_bookmark_folder(id, bounds, cx); }
        });
        let click = run.clone();
        let key = run.clone();
        let open = self.bookmark_folder_is_open(id);
        let hover_ink = theme.selected;
        let icon = crate::chrome_ui::Icon::BookmarkFolder.render(theme, 18., theme.text).into_any_element();
        let item = crate::chrome_ui::bookmark_with_icon(("bookmark-folder", id), label.to_owned(), icon, theme)
            .w(px(width)).relative().track_focus(&focus).when(open, |row| row.bg(rgb(hover_ink)))
            .child(canvas(move |bounds, _, _| measure.set(Some(bounds)), |_, _, _, _| {}).absolute().size_full())
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, _, cx| {
                if host.bookmark_bar_selected(crate::settings_tab::bookmarks::BookmarkKey::Folder(id)) {
                    host.open_bookmark_bar_context(event.position, cx);
                } else {
                    host.open_bookmark_folder_context(id, event.position, cx);
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { click(host,cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if keyboard.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                    if !event.is_held { key(host, cx); }
                    cx.stop_propagation();
                }
            }))
            .drag_over::<navigation::PinDrag>(move |style, _, _, _| style.bg(rgb(hover_ink)))
            .on_drag_move::<navigation::PinDrag>(self.bookmark_folder_drag(id, false, |_: &navigation::PinDrag| true, cx))
            .on_drag_move::<FileDrag>(self.bookmark_folder_drag(id, true, |drag: &FileDrag| drag.count > 0, cx))
            .on_drag_move::<ExternalPaths>(self.bookmark_folder_drag(id, true,
                |drag: &ExternalPaths| drag.move_transfer().is_none() && !drag.paths().is_empty(), cx))
            .on_drop(cx.listener(move |host, drag: &navigation::PinDrag, _, cx| {
                host.keep_bookmark_folder_open(id, pin_drop.get(), cx);
                host.bookmark_group_drop_from_pin(drag, id, cx);
                host.refresh_bookmark_drop_folder(id, cx);
                cx.stop_propagation();
            }))
            .drag_over::<FileDrag>(move |style, _, _, _| style.bg(rgb(hover_ink)))
            .drag_over::<ExternalPaths>(move |style, paths, _, _| {
                if paths.move_transfer().is_none() { style.bg(rgb(hover_ink)) } else { style }
            })
            .on_drop(cx.listener(move |host, files: &FileDrag, _, cx| {
                host.keep_bookmark_folder_open(id, group_drop.get(), cx);
                host.receive_internal_drop(files, crate::host_collection::drag::DropDestination::bookmark_group(id),
                    Modifiers::default(), cx);
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(move |host, files: &ExternalPaths, _, cx| {
                if files.move_transfer().is_none() {
                    host.keep_bookmark_folder_open(id, external_drop.get(), cx);
                    host.receive_external_drop(files, crate::host_collection::drag::DropDestination::bookmark_group(id),
                        Modifiers::default(), cx);
                }
                cx.stop_propagation();
            }));
        semantic::element(item, node, 1, fm_platform_windows::accessibility::Role::Button, label,
            Some(semantic::Route::Button { key: "bookmark-folder", run }), Some(focus), frame)
            .expanded(open).into_any_element()
    }

    fn bookmark_folder_drag<T: 'static>(&self, id: u64, center_only: bool, accepts: impl Fn(&T) -> bool + 'static,
        cx: &Context<Self>) -> impl Fn(&DragMoveEvent<T>, &mut Window, &mut App) + 'static {
        let owner = cx.weak_entity();
        move |event, _, cx| {
            let mut target = event.bounds;
            if center_only {
                let edge = target.size.width * crate::reference_surfaces::BOOKMARK_FOLDER_EDGE;
                target.origin.x += edge;
                target.size.width -= edge * 2.;
            }
            let hovered = target.contains(&event.event.position) && accepts(event.drag(cx));
            let _ = owner.update(cx, |host, cx| {
                if !hovered {
                    if host.functionality.bookmark_folder_hover.is_some_and(|(folder, _)| folder == id) {
                        host.functionality.bookmark_folder_hover = None;
                    }
                    return;
                }
                if host.bookmark_folder_is_open(id) || host.functionality.bookmark_folder_hover.is_some_and(|(folder, _)| folder == id)
                    || !host.preferences.read(cx).sidebar_writable() || host.session_closing.is_some() {
                    return;
                }
                let token = next();
                let bounds = event.bounds;
                host.functionality.bookmark_folder_hover = Some((id, token));
                cx.spawn(async move |owner, cx| {
                    Timer::after(Duration::from_millis(240)).await;
                    let _ = owner.update(cx, |host, cx| {
                        if host.functionality.bookmark_folder_hover != Some((id, token)) { return; }
                        host.functionality.bookmark_folder_hover = None;
                        if cx.has_active_drag() && host.bookmark_strip_visible(cx)
                            && crate::settings_tab::bookmarks::Folders::read(&host.preferences.read(cx).prefs).names.contains_key(&id) {
                            host.open_bookmark_folder(id, bounds, cx);
                        }
                    });
                }).detach();
            });
        }
    }

    fn bookmark_folder_is_open(&self, id: u64) -> bool {
        self.functionality.bookmark_folder_context == Some(id)
            && (self.approved_chrome.pending_main == Some("bookmark-folder-menu")
                || self.approved_chrome.current_main == Some("bookmark-folder-menu"))
    }
    pub(crate) fn bookmark_row_behavior(&self, cx: &Context<Self>) -> crate::chrome_ui::menu::RowBehavior {
        use std::{cell::Cell, rc::Rc};
        let prefs = &self.preferences.read(cx).prefs;
        let bookmarks: Rc<[fm_settings::Pin]> = prefs.navigation.references(bookmarks::Surface::Bar).into();
        let folders = crate::settings_tab::bookmarks::Folders::read(prefs);
        let owner = cx.weak_entity();
        let source = cx.entity_id();
        let theme = self.theme.clone();
        let kinds = self.functionality.reference_kinds.clone();
        let colors = theme.read(cx).clone();
        let radius = ui_style::CornerRadii::new(&colors).control;
        let accent = colors.selected;
        let motion = self.functionality.insertion.clone();
        let menu = self.current_chrome_menu().map(|menu| menu.downgrade());
        let reduced = colors.reduce_motion || colors.animation_ms == 0;
        let pitch = crate::chrome_ui::metrics(&colors).menu_height;
        Rc::new(move |row, node| {
            let item = bookmarks.iter().enumerate()
                .find(|(_, bookmark)| (1u64 << 44) + 70_000_000 + bookmark.id * 4 == node);
            let empty_folder = folders.names.keys().copied()
                .find(|&folder| crate::main_menu::bookmark_empty_folder_node(folder) == node);
            if item.is_none() && empty_folder.is_none() { return row; }
            let before = item.map(|(_, bookmark)| bookmark.id);
            let folder = before.and_then(|id| folders.location(id)).or(empty_folder);
            let after = item.and_then(|(index, _)| bookmarks[index + 1..].iter()
                .find(|candidate| folders.location(candidate.id) == folder).map(|candidate| candidate.id));
            let bounds = Rc::new(Cell::new(None));
            let measure = bounds.clone();
            let target = move |window: &Window| {
                if bounds.get().is_some_and(|b: Bounds<Pixels>| window.mouse_position().y > b.center().y) {
                    after
                } else {
                    before
                }
            };
            let ordered = bookmarks.iter().filter(|pin| folders.location(pin.id) == folder)
                .map(|pin| pin.id).collect::<Vec<_>>();
            let moving = motion.clone();
            let mover = owner.clone();
            let popup = menu.clone();
            let redraw = menu.clone();
            let row_id = before.unwrap_or(0);
            let (offset, animating, lifted) = {
                let mut layout = motion.borrow_mut();
                let (offset, animating) = layout.reorder_offset(3, row_id, Instant::now(), reduced);
                (offset, animating, layout.source_lifted(3, row_id))
            };
            let pin_owner = owner.clone();
            let file_owner = owner.clone();
            let external_owner = owner.clone();
            let file_can_drop = item.is_none_or(|(_, bookmark)| {
                bookmark.unavailable.is_none() && bookmark.location().is_some_and(|file| kinds.borrow()
                    .get(&(file.id, file.path.clone()))
                    .and_then(crate::reference_surfaces::ReferenceKind::value) != Some(false))
            });
            let face = row.relative().top(px(offset))
                .when(lifted, |face| face.opacity(0.))
                .when_some(item, |row, (_, bookmark)| {
                    let payload = navigation::PinDrag { source, surface: bookmarks::Surface::Bar, id: bookmark.id,
                        original: bookmarks.clone(), label: bookmark.label.clone(),
                        directory: bookmark.location().and_then(|file| kinds.borrow().get(&(file.id, file.path.clone()))
                            .and_then(crate::reference_surfaces::ReferenceKind::value)),
                        theme: theme.clone() };
                    row.on_drag(payload, |drag: &navigation::PinDrag, _, _, cx| navigation::pin_drag_view(drag, cx))
                });
            // The animated face can move while the drop boundary stays put.
            let mut target_row = div().id(("bookmark-folder-drag-row", node)).relative().w_full().flex_none()
                .rounded(px(radius))
                .child(face)
                .child(canvas(move |b, _, _| measure.set(Some(b)), |_, _, _, _| {}).absolute().inset_0().size_full())
                .on_drag_move::<navigation::PinDrag>(move |event, _, cx| {
                    let drag = event.drag(cx);
                    let mut order = ordered.clone();
                    if drag.surface != bookmarks::Surface::Bar || drag.source != source { return; }
                    if !order.contains(&drag.id) { order.push(drag.id); }
                    let area = crate::insertion_policy::Zone { surface: 3, id: row_id, slot: before.is_none() };
                    let edge = if event.event.position.y > event.bounds.center().y { crate::insertion_policy::Edge::After }
                        else { crate::insertion_policy::Edge::Before };
                    if moving.borrow_mut().hover_order(area, drag.id, &order, edge, pitch,
                        event.bounds.contains(&event.event.position), Instant::now()) {
                        if let Some(popup) = &popup { let _ = popup.update(cx, |_, cx| cx.notify()); }
                        let _ = mover.update(cx, |_, cx| cx.notify());
                    }
                })
                .drag_over::<navigation::PinDrag>(move |style, drag, _, _| {
                    if drag.surface == bookmarks::Surface::Bar && Some(drag.id) != before { style.bg(rgb(accent)) } else { style }
                })
                .drag_over::<FileDrag>(move |style, _, _, _| if file_can_drop { style.bg(rgb(accent)) } else { style })
                .drag_over::<ExternalPaths>(move |style, paths, _, _| {
                    if file_can_drop && (before.is_some() || paths.move_transfer().is_none()) { style.bg(rgb(accent)) } else { style }
                })
                .can_drop(move |value, _, _| {
                    value.downcast_ref::<navigation::PinDrag>().is_some_and(|drag| drag.surface == bookmarks::Surface::Bar)
                        || file_can_drop && (value.is::<FileDrag>()
                            || value.downcast_ref::<ExternalPaths>().is_some_and(|paths| before.is_some() || paths.move_transfer().is_none()))
                })
                .on_drop({ let target = target.clone(); move |drag: &navigation::PinDrag, window, cx| {
                    let before = target(window);
                    let _ = pin_owner.update(cx, |host, cx| {
                        host.functionality.insertion.borrow_mut().commit(3);
                        host.drop_bookmark_in_group(drag, folder, before, cx);
                    });
                    cx.stop_propagation();
                }})
                .on_drop(move |drag: &FileDrag, window, cx| {
                    let _ = file_owner.update(cx, |host, cx| {
                        if let Some(id) = before {
                            if let Some(target) = host.reference_drop_directory(bookmarks::Surface::Bar, id, cx) {
                                host.drop_files_checked(drag, target.path, Some(target.id), window.modifiers(), CommandOrigin::Sidebar, cx);
                            }
                        } else {
                            use crate::navigation_drop::ReferenceDropTarget;
                            use crate::host_collection::drag::DropDestination;
                            let target = folder.map_or(ReferenceDropTarget::Bar(None), ReferenceDropTarget::Folder);
                            host.receive_internal_drop(drag, DropDestination::References(target), Modifiers::default(), cx);
                        }
                    });
                    cx.stop_propagation();
                })
                .on_drop(move |paths: &ExternalPaths, _, cx| {
                    let _ = external_owner.update(cx, |host, cx| {
                        if let Some(id) = before {
                            if let Some(target) = host.reference_drop_directory(bookmarks::Surface::Bar, id, cx) {
                                host.drop_directory_external(paths, target.path, Some(target.id), CommandOrigin::Sidebar, None, cx);
                            }
                        } else {
                            use crate::navigation_drop::ReferenceDropTarget;
                            use crate::host_collection::drag::DropDestination;
                            let target = folder.map_or(ReferenceDropTarget::Bar(None), ReferenceDropTarget::Folder);
                            host.receive_external_drop(paths, DropDestination::References(target), Modifiers::default(), cx);
                        }
                    });
                    cx.stop_propagation();
                });
            if animating {
                target_row = target_row.child(canvas(|_, _, _| (), move |_, _, window, cx| {
                    window.request_animation_frame();
                    if let Some(popup) = &redraw {
                        let popup = popup.clone();
                        cx.defer(move |cx| { let _ = popup.update(cx, |_, cx| cx.notify()); });
                    }
                }).absolute().inset_0().size_full());
            }
            target_row
        })
    }

    fn toggle_bookmark_folder(&mut self, id: u64, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.sync_navigation_popups(cx);
        if self.bookmark_folder_is_open(id) && self.close_same_main_menu("bookmark-folder-menu", cx) { return; }
        self.open_bookmark_folder(id, bounds, cx);
    }

    fn open_bookmark_folder(&mut self, id: u64, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        let key = "bookmark-folder-menu";
        self.functionality.bookmark_folder_hover = None;
        self.functionality.bookmark_folder_context = Some(id);
        self.approved_chrome.anchors.insert(key, bounds.bottom_left());
        self.approved_chrome.trigger_bounds.insert(key, bounds);
        self.refresh_main_menu(key, cx);
    }

    pub(crate) fn open_bookmark_folder_context(&mut self, id: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
        let key = "bookmark-folder-context-menu";
        self.functionality.bookmark_folder_context = Some(id);
        self.approved_chrome.anchors.insert(key, position);
        self.refresh_main_menu(key, cx);
    }

    pub(crate) fn refresh_bookmark_drop_folder(&mut self, folder: u64, cx: &mut Context<Self>) {
        if self.bookmark_folder_is_open(folder) {
            self.refresh_main_menu("bookmark-folder-menu", cx);
        }
    }

    fn keep_bookmark_folder_open(&mut self, id: u64, bounds: Option<Bounds<Pixels>>, cx: &mut Context<Self>) {
        if let Some(bounds) = bounds.filter(|_| !self.bookmark_folder_is_open(id)) {
            self.open_bookmark_folder(id, bounds, cx);
        }
    }

    pub(super) fn size_binding(&self, session: u64) -> Option<SizeBinding> {
        let tab = self.tabs.iter().find(|tab| tab.session.id == session)?;
        if tab.kind != TabKind::Directory || tab.unavailable || tab.sleeping || tab.relocating {
            return None;
        }
        let view = tab.view.as_ref()?;
        if tab.directory_ticket != Some(view.ticket) || !tab.session.accepts(view.ticket) {
            return None;
        }
        if view.root_file.is_none() || !self.directories.client.owns_session(session) {return None;}
        Some(SizeBinding {
            ticket: view.ticket,
            revision: self.directories.client.folder_size_epoch(view.root)?,
        })
    }
    pub(super) fn measure_current_folder(&mut self, cx: &mut Context<Self>) {
        let session = self.tabs[self.active].session.id;
        self.functionality.size_intents.insert(session, next());
        let Some(binding) = self.size_binding(session) else {
            self.folder_size_failure(SizeFailure::product(SizeStage::Session,
                Some(&self.tabs[self.active].session.directory), "目录会话尚未就绪，请等待目录读取完成后重试"), cx);
            return;
        };
        let Some(directory) = self.tabs[self.active]
            .view
            .as_ref()
            .and_then(|view| view.root_file.clone())
        else {
            self.folder_size_failure(SizeFailure::product(SizeStage::Identity,
                Some(&self.tabs[self.active].session.directory), "尚未取得当前目录身份，请刷新后重新统计"), cx);
            return;
        };
        self.begin_folder_sizes(binding, Mode::Single, vec![directory], cx);
    }
    pub(super) fn measure_primary_folder(&mut self, cx: &mut Context<Self>) {
        if self.selection_intent_pending() {
            self.operation_error("Selection is still being confirmed; retry this action when it finishes".into(),cx);
            return;
        }
        let session = self.tabs[self.active].session.id;
        let Some(binding) = self.size_binding(session) else {
            self.folder_size_failure(SizeFailure::product(SizeStage::Session,
                Some(&self.tabs[self.active].session.directory), "目录会话尚未就绪，请等待目录读取完成后重试"), cx);
            return;
        };
        let Some(directory) = self.tabs[self.active]
            .view
            .as_ref()
            .and_then(|view| view.primary.as_ref())
            .filter(|(_, entry)| entry.is_dir && !entry.is_link)
            .map(|(_, entry)| entry.file.clone())
        else {
            self.folder_size_failure(SizeFailure::product(SizeStage::Request, None,
                "请选择一个普通文件夹；链接不跟随统计"), cx);
            return;
        };
        self.functionality.size_intents.insert(session, next());
        self.begin_folder_sizes(binding, Mode::Single, vec![directory], cx);
    }
    pub(super) fn measure_selected_folders(&mut self, cx: &mut Context<Self>) {
        if self.selection_intent_pending() {
            self.operation_error("Selection is still being confirmed; retry this action when it finishes".into(),cx);
            return;
        }
        let session = self.tabs[self.active].session.id;
        let Some(binding) = self.size_binding(session) else {
            self.folder_size_failure(SizeFailure::product(SizeStage::Session,
                Some(&self.tabs[self.active].session.directory), "目录会话尚未就绪，请等待目录读取完成后重试"), cx);
            return;
        };
        if self.tabs[self.active]
            .view
            .as_ref()
            .is_none_or(|v| v.selected == 0 || v.selected > fm_directory_batch_limit())
        {
            self.operation_error(
                fm_settings::localization::tr("\u{8bf7}\u{9009}\u{62e9} 1\u{2013}64 \u{4e2a}\u{76ee}\u{5f55}").into(),
                cx,
            );
            return;
        }
        let request = next();
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        self.functionality.size_intents.insert(session, request);
        if let Err(error) = self.directories.client.send(DirectoryCommand::Capture {
            ticket: binding.ticket,
            revision: self.tabs[self.active].view.as_ref().unwrap().revision,
            request,
            one: None,
            reply,
        }) {
            self.operation_error(error, cx);
            return;
        }
        cx.spawn(async move |owner, cx| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match rx.try_recv() {
                    Ok(DirectoryUpdate::Captured {
                        ticket,
                        request: received,
                        result,
                    }) if ticket == binding.ticket && received == request => {
                        let _ = owner.update(cx, |s, cx| {
                            if s.size_binding(session) != Some(binding)
                                || s.functionality.size_intents.get(&session) != Some(&request)
                            {
                                return;
                            }
                            match result {
                                Ok(files) => s.begin_folder_sizes(binding, Mode::Batch, files, cx),
                                Err(error) => s.operation_error(error, cx),
                            }
                        });
                        break;
                    }
                    Ok(_) | Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) if Instant::now() < deadline => {}
                    Err(TryRecvError::Empty) => {
                        let _ = owner.update(cx, |s, cx| {
                            if s.size_binding(session) == Some(binding) {
                                s.operation_error("Folder selection capture timed out".into(), cx);
                            }
                        });
                        break;
                    }
                }
                if owner
                    .update(cx, |s, _| {
                        s.size_binding(session) == Some(binding)
                            && s.functionality.size_intents.get(&session) == Some(&request)
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
                Timer::after(Duration::from_millis(50)).await;
            }
        })
        .detach();
    }
    /// Main row, overflow, keyboard and UIA all dispatch this same persistent toggle.
    pub(super) fn measure_folder_size_default(&mut self, cx: &mut Context<Self>) {
        self.toggle_folder_sizes(cx);
    }
    pub(super) fn cancel_folder_sizes(&mut self,cx:&mut Context<Self>) {
        if self.functionality.auto_sizes {self.toggle_folder_sizes(cx);}
        else {let session=self.tabs[self.active].session.id;self.functionality.size_intents.insert(session,next());self.functionality.sizes.cancel(session);self.await_folder_size_cancel(session,cx);cx.notify();}
    }
    fn folder_size_notice(&mut self, message: String, cx: &mut Context<Self>) {
        self.folder_size_feedback(message, None, cx);
    }
    fn folder_size_feedback(&mut self, message: String, details: Option<String>, cx: &mut Context<Self>) {
        let hub = self.operations.read(cx);
        if hub.busy || hub.system_pending != 0 || hub.conflict.is_some()
            || hub.operation_policy.pending_delete().is_some() || hub.history_pending.is_some()
            || hub.history.as_ref().is_some_and(|history| history.outcome_unknown) {
            return;
        }
        // A calculation belongs to one directory view. Never overwrite the
        // operation center shared by unrelated panes, tabs or windows.
        let Some(tab) = self.tabs.get(self.active).filter(|t| t.kind == TabKind::Directory) else { return; };
        let owner = folder_size_status::NoticeOwner::new(tab, hub);
        let text = fm_settings::localization::format("文件夹大小 · {message}", &[("message", message)]);
        self.functionality.size_notice = Some((owner, text, details));
        cx.notify();
    }
    pub(crate) fn current_folder_size_notice(&self, hub: &OperationHub) -> Option<(&str, Option<&str>)> {
        let (owner, text, details) = self.functionality.size_notice.as_ref()?;
        let tab = self.tabs.get(self.active)?;
        (tab.kind == TabKind::Directory && !tab.unavailable && !tab.sleeping && !tab.relocating
            && owner.matches(tab, hub)).then_some((text.as_str(), details.as_deref()))
    }
    fn folder_size_failure(&mut self, error: SizeFailure, cx: &mut Context<Self>) {
        self.folder_size_job_failure(self.tabs[self.active].session.id, error, cx);
    }
    fn folder_size_job_failure(&mut self, session: u64, error: SizeFailure, cx: &mut Context<Self>) {
        if crate::record_enabled() {
            record(serde_json::json!({"event":"folder_size_request_failed",
                "kind":format!("{:?}",error.kind),"stage":format!("{:?}",error.stage),
                "path":error.path.as_ref().map(|path|path.to_string_lossy()),
                "os_code":error.os_code,"message":error.message}));
        }
        if self.tabs.get(self.active).is_some_and(|t| t.session.id == session) {
            self.folder_size_feedback(fm_settings::localization::tr("统计失败").into(), Some(folder_size_status::failure(&error)), cx);
        }
    }
    fn publish_folder_size_result(&mut self, binding: SizeBinding, cx: &mut Context<Self>) {
        let Some(snapshot) = self.functionality.sizes.snapshot(binding) else { return; };
        let visible = self.tabs.get(self.active).is_some_and(|t|
            t.session.id == binding.ticket.session && t.directory_ticket == Some(binding.ticket));
        if !visible && !crate::record_enabled() { return; }
        let (message, details) = match snapshot {
            Snapshot::Ready { measurements, .. } => {
                if crate::record_enabled() {
                    record(serde_json::json!({"event":"folder_size_terminal","ticket":binding.ticket,
                        "revision":binding.revision,"measurements":measurements.iter().map(|value| {
                            let problems = match &value.status {
                                Status::Failed(error) => vec![error], _ => value.problems.iter().collect(),
                            };
                            serde_json::json!({"path":value.directory.path.to_string_lossy(),
                                "status":match value.status { Status::Complete=>"complete",Status::Partial=>"partial",Status::Cancelled=>"cancelled",Status::Failed(_)=>"failed" },
                                "known_bytes":value.known_bytes(),"files":value.files,"skipped_links":value.skipped_links,
                                "problems":problems.iter().map(|error|serde_json::json!({
                                    "kind":format!("{:?}",error.kind),"stage":format!("{:?}",error.stage),
                                    "path":error.path.as_ref().map(|path|path.to_string_lossy()),
                                    "os_code":error.os_code,"message":error.message})).collect::<Vec<_>>()})
                        }).collect::<Vec<_>>()}));
                }
                (folder_size_status::compact(measurements, columns::format_size),
                 folder_size_status::summary(measurements, columns::format_size))
            }
            Snapshot::Failed(error) if visible => { self.folder_size_failure(error.clone(), cx); return; }
            _ => return,
        };
        if visible {
            self.folder_size_feedback(message, Some(details), cx);
        }
    }
    pub(super) fn begin_folder_sizes(
        &mut self,
        binding: SizeBinding,
        mode: Mode,
        directories: Vec<LocatedFile>,
        cx: &mut Context<Self>,
    ) {
        self.begin_folder_sizes_with_policy(binding,mode,directories,true,cx);
    }
    pub(super) fn begin_property_folder_size(&mut self,binding:SizeBinding,file:LocatedFile,cx:&mut Context<Self>){
        self.begin_folder_sizes_with_policy(binding,Mode::Single,vec![file],false,cx);
    }
    fn begin_folder_sizes_with_policy(&mut self,binding:SizeBinding,mode:Mode,directories:Vec<LocatedFile>,allow_restart:bool,cx:&mut Context<Self>){
        if self.size_binding(binding.ticket.session) != Some(binding) {
            return;
        }
        let recovery_root=self.tabs.iter().find(|t|t.session.id==binding.ticket.session)
            .and_then(|t|t.view.as_ref()).and_then(|v|v.root_file.clone());
        let Some(manual_root)=recovery_root.clone() else {self.folder_size_failure(SizeFailure::product(SizeStage::Identity,None,"当前目录身份尚未就绪，请刷新后重试"),cx);return;};
        if let Some(root)=recovery_root.as_ref() {
            // Register recursive invalidation for retained explicit values as well.
            let _=self.directories.client.size_candidates(binding,root.clone(),0);
        }
        let intent=self.functionality.size_intents.get(&binding.ticket.session).copied();
        let recovery_deadline=Instant::now()+Duration::from_secs(5);
        match self
            .functionality
            .sizes
            .begin_in_root(binding, mode, directories.clone(), Limits::default(), manual_root.clone())
        {
            Err(error) => self.folder_size_failure(error, cx),
            Ok(id) => {
                
                self.folder_size_notice(fm_settings::localization::tr("已开始统计").into(), cx);
                cx.notify();
                cx.spawn(async move |owner, cx| {
                    let mut binding=binding;
                    let mut id=id;
                    let mut restarts=0;
                    let mut awaiting_view_since:Option<Instant>=None;
                    loop {
                        Timer::after(Duration::from_millis(50)).await;
                        let pending = owner
                            .update(cx, |s, cx| {
                                
                                if s.functionality.size_intents.get(&binding.ticket.session).copied()!=intent {
                                    // Explicit cancellation has a dedicated acknowledgement consumer.
                                    // Do not let this retired manual producer discard its still-live receiver.
                                    let awaiting_cancel = s.size_binding(binding.ticket.session)==Some(binding)
                                        && s.functionality.sizes.cancellation_requested(binding)
                                        && matches!(s.functionality.sizes.snapshot(binding),Some(Snapshot::Measuring{id:current,..}) if *current==id);
                                    if !awaiting_cancel {s.functionality.sizes.pause_request(binding,id);}
                                    
                                    return false;
                                }
                                let current=s.size_binding(binding.ticket.session);
                                if let Some(now)=current.filter(|now|*now!=binding) {
                                    s.retain_pending_size_revision(now,cx);
                                }
                                if let Some(now)=current.filter(|now|s.functionality.sizes.manual_request_adopted(binding,*now,id)) {binding=now;}
                                if current != Some(binding) {
                                    // Retire only this obsolete request, not unrelated completed totals.
                                    s.functionality.sizes.pause_request(binding,id);
                                    if !allow_restart{return false;}
                                    let tab=s.tabs.iter().find(|tab|tab.session.id==binding.ticket.session);
                                    let rebind=tab.and_then(|tab| {
                                        let root=tab.view.as_ref()?.root_file.as_ref()?;
                                        // A retained previous view must not authorize a different navigation target.
                                        if root.path!=tab.session.directory {return None;}
                                        folder_size_status::manual_rebind_kind(
                                            binding,current,recovery_root.as_ref(),root,
                                            intent.is_some() && s.functionality.size_intents.get(&binding.ticket.session).copied()==intent)
                                    });
                                    let Some(presentation_only)=rebind else{return false;};
                                    if current.is_none() {
                                        let since=awaiting_view_since.get_or_insert_with(Instant::now);
                                        if since.elapsed()<Duration::from_secs(5) {return true;}
                                        s.folder_size_job_failure(binding.ticket.session, SizeFailure::product(SizeStage::Session,None,
                                            "目录视图尚未就绪，请稍后重试统计"),cx);return false;
                                    }
                                    awaiting_view_since=None;
                                    if !presentation_only && (restarts>=2 || Instant::now()>=recovery_deadline) {
                                        s.folder_size_job_failure(binding.ticket.session, SizeFailure::product(SizeStage::Session,None,
                                            "目录内容持续变化，统计未完成；请在目录稳定后重试"),cx);
                                        
                                        return false;
                                    }
                                    let settled=tab.and_then(|tab|tab.view.as_ref()).is_some_and(|view|
                                        matches!(view.state,LoadState::Complete|LoadState::Empty|LoadState::Partial(_)));
                                    let Some(next_binding)=current.filter(|_|settled||presentation_only)else{return true;};
                                    // Rebind only this still-current explicit intent after watch setup/content refresh.
                                    // Old replies remain rejected by Controller; cancel/navigation/replacement never retry.
                                    match s.functionality.sizes.begin_in_root(next_binding,mode,directories.clone(),Limits::default(),manual_root.clone()) {
                                        Ok(next_id)=>{
                                            record(serde_json::json!({"event":"folder_size_manual_rebound",
                                                "ticket":next_binding.ticket,"old_revision":binding.revision,
                                                "revision":next_binding.revision,"attempt":restarts+1}));
                                            binding=next_binding;id=next_id;
                                            
                                            if !presentation_only {restarts+=1;}
                                            cx.notify();return true;
                                        }
                                        Err(error)=>{s.folder_size_job_failure(binding.ticket.session, error,cx);return false;}
                                    }
                                }
                                if !matches!(s.functionality.sizes.snapshot(binding),Some(Snapshot::Measuring{id:current,..}) if *current==id) {return false;}
                                match s.functionality.sizes.poll(binding) {
                                    Ok(true) => {
                                        s.publish_folder_size_result(binding, cx);
                                        
                                        s.schedule_folder_size_expiry(binding,cx);
                                        cx.notify();
                                    }
                                    Err(error) => {
                                        s.folder_size_job_failure(binding.ticket.session, error, cx);
                                        return false;
                                    }
                                    _ => {}
                                }
                                matches!(
                                    s.functionality.sizes.snapshot(binding),
                                    Some(Snapshot::Measuring { .. })
                                )
                            })
                            .unwrap_or(false);
                        if !pending {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
    }
    // Presentation only during a retained-view refresh. Never use for dispatch or sorting.
    fn folder_size_display_binding(&self) -> Option<(SizeBinding, bool)> {
        let tab = &self.tabs[self.active];
        if let Some(binding) = self.size_binding(tab.session.id) { return Some((binding, false)); }
        if tab.kind != TabKind::Directory || tab.unavailable || tab.sleeping { return None; }
        let view = tab.view.as_ref()?;
        if tab.relocating {
            let (ticket,root,binding)=self.functionality.size_refresh_display.get(&tab.session.id)?;
            if !tab.session.accepts(*ticket) || tab.root_file.as_ref()!=Some(root)
                || view.root_file.as_ref()!=Some(root) || tab.session.directory!=root.path
                || !self.directories.client.owns_session(tab.session.id) {return None;}
            return Some((*binding,true));
        }
        let root = tab.root_file.as_ref()?;
        if view.root_file.as_ref() != Some(root) || root.path != tab.session.directory
            || !self.directories.client.owns_session(tab.session.id) { return None; }
        let ticket = tab.directory_ticket?;
        if !tab.session.accepts(ticket) || ticket.session != view.ticket.session
            || ticket.lane != view.ticket.lane || ticket.generation < view.ticket.generation { return None; }
        Some((SizeBinding { ticket, revision: self.directories.client.folder_size_epoch(view.root)? }, true))
    }
    pub(super) fn folder_size_label(&self, entry: &Entry) -> Option<String> {
        if !entry.is_dir {return None;}
        let Some((binding, waiting)) = self.folder_size_display_binding() else { return Some("—".into()); };
        let sizes = &self.functionality.sizes;
        if !waiting && !entry.is_link && sizes.display_pending(binding, &entry.file) {
            return Some(fm_settings::localization::tr("folder_size.cell.reading").into());
        }
        let displayed = sizes.display_measurement(binding, &entry.file).map(|(value, _)| value);
        if displayed.is_none() && self.folder_size_queued(binding, entry, waiting) {
            return Some(fm_settings::localization::tr("排队中").into());
        }
        Some(folder_size_status::cell(displayed, columns::format_size))
    }
    fn folder_size_queued(&self, binding: SizeBinding, entry: &Entry, waiting: bool) -> bool {
        !waiting && !entry.is_link && self.functionality.auto_sizes
            && self.functionality.size_pumps.get(&binding.ticket.session).is_some_and(|(b, _)| *b == binding)
            && entry.file.path.parent() == Some(self.tabs[self.active].session.directory.as_path())
    }
    pub(super) fn folder_size_hint(&self,entry:&Entry)->Option<String> {
        if !entry.is_dir||entry.is_link{return None;}
        let (binding,waiting)=self.folder_size_display_binding()?;
        let displayed=self.functionality.sizes.display_measurement(binding,&entry.file).map(|(m,stale)|(m,stale||waiting));
        let mut text=displayed.map(|(m,stale)| {
            let value=folder_size_status::measurement(m,columns::format_size);
            if stale {fm_settings::localization::format("上次统计 {}", &[("0",value)])} else {value}
        }).unwrap_or_else(||fm_settings::localization::tr("尚未统计").into());
        if !waiting && self.functionality.sizes.display_pending(binding, &entry.file) {
            if displayed.is_some() { text.push_str(fm_settings::localization::tr(" · 统计中")); }
            else { text = fm_settings::localization::tr("统计中…").into(); }
        } else if displayed.is_none() && self.folder_size_queued(binding, entry, waiting) {
            text = fm_settings::localization::tr("排队中").into();
        } else if self.functionality.auto_sizes
            && let Some(retry) = self.functionality.sizes.terminal_retry_hint(binding, &entry.file)
        {
            text.push_str(" · ");
            text.push_str(&retry);
        }
        if waiting {text.push_str(fm_settings::localization::tr(" · 正在刷新列表，完成后可重新统计"));}
        else {text.push_str(fm_settings::localization::tr(" · 点击统计此文件夹大小"));}Some(text)
    }
    pub(super) fn render_folder_size_commands(&self, cx: &mut Context<Self>) -> AnyElement {
        let bound = self.size_binding(self.tabs[self.active].session.id);
        let pending = bound.is_some_and(|b| {
            matches!(
                self.functionality.sizes.snapshot(b),
                Some(Snapshot::Measuring { .. })
            )
        });
        let selected = self.tabs[self.active]
            .view
            .as_ref()
            .map_or(0, |v| v.selected);
        let primary_folder = self.tabs[self.active]
            .view
            .as_ref()
            .and_then(|view| view.primary.as_ref())
            .is_some_and(|(_, entry)| entry.is_dir && !entry.is_link);
        let status = bound.and_then(|b| self.functionality.sizes.snapshot(b)).map(|s| match s {
            Snapshot::Ready { measurements, .. } => folder_size_status::summary(measurements, columns::format_size),
            Snapshot::Measuring { .. } if bound.is_some_and(|b|self.functionality.sizes.cancellation_requested(b)) => fm_settings::localization::tr("正在停止统计，等待当前读取结束…").into(),
            Snapshot::Measuring { .. } => fm_settings::localization::tr("\u{7edf}\u{8ba1}\u{4e2d}\u{2026}").into(),
            Snapshot::Failed(error) => folder_size_status::failure(error), Snapshot::Idle => String::new(),
        }).unwrap_or_default();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(self.view_available_control(
                56000,
                fm_settings::localization::tr("\u{7edf}\u{8ba1}\u{5f53}\u{524d}\u{76ee}\u{5f55}\u{5927}\u{5c0f}"),
                bound.is_some(),
                |s, cx| s.measure_current_folder(cx),
                cx,
            ))
            .child(self.view_available_control(
                56003,
                fm_settings::localization::tr("\u{7edf}\u{8ba1}\u{9009}\u{4e2d}\u{6587}\u{4ef6}\u{5939}\u{5927}\u{5c0f}"),
                bound.is_some() && primary_folder,
                |s, cx| s.measure_primary_folder(cx),
                cx,
            ))
            .child(self.view_available_control(
                56001,
                fm_settings::localization::tr("\u{6279}\u{91cf}\u{7edf}\u{8ba1}\u{9009}\u{4e2d}\u{76ee}\u{5f55}"),
                bound.is_some() && selected > 0 && selected <= 64,
                |s, cx| s.measure_selected_folders(cx),
                cx,
            ))
            .child(self.view_available_control(
                56002,
                fm_settings::localization::tr("\u{53d6}\u{6d88}\u{7edf}\u{8ba1}"),
                pending,
                |s, cx| {
                    s.cancel_folder_sizes(cx);
                },
                cx,
            ))
            .child(status)
            .into_any_element()
    }
    pub(super) fn configured_command_content(
        &self,
        key: &str,
        presentation: &ui_catalog::Presentation,
        show_label: bool,
        cx: &App,
    ) -> Div {
        let t = self.theme.read(cx);
        let item = self.preview_toolbar(cx).item(key);
        let mut content = div().flex().items_center().gap(px(t.gap * 0.5)).min_w_0();
        if let Some(glyph) = presentation.spec.icon {
            content = content.child(ui_style::glyph(
                glyph,
                16.,
                if presentation.state.enabled {
                    t.text
                } else {
                    t.muted
                },
            ));
        }
        if show_label || presentation.spec.icon.is_none() {
            content = content.child(
                item.label
                    .unwrap_or_else(|| presentation.spec.label.to_owned()),
            );
        }
        content
    }
    pub(super) fn configurable_toolbar_command(
        &self,
        key: &'static str,
        label: &str,
        command: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = self.preview_toolbar(cx).item(key);
        if !item.visible {
            return div().into_any_element();
        }
        self.command_button(key, label, command, item.text_visible(), cx)
    }
    pub(crate) fn modified_depth_input(&self,cx:&mut Context<Self>)->Entity<input::Input> {
        let depth=self.preferences.read(cx).prefs.recursive_click.depth;
        let existing=self.functionality.modified_depth_input.borrow().clone();
        let input=existing.unwrap_or_else(||{
            let input=cx.new(|cx|input::Input::new("0 = 全部层级",self.theme.clone(),cx));
            cx.subscribe(&input,|s,_,_:&input::Submitted,cx|s.apply_recursive_depth_settings(cx)).detach();
            cx.observe(&input,|_,_,cx|cx.notify()).detach();
            *self.functionality.modified_depth_input.borrow_mut()=Some(input.clone());input
        });
        let design=self.settings_design(cx);let changed=self.functionality.modified_depth_seen.get()!=Some(depth);
        input.update(cx,|input,_|{
            input.role=input::InputRole::SettingsOverviewControl;
            input.settings_overview_metrics=Some((design.field,design.control_height));
            if changed {input.buffer.text=depth.to_string();input.buffer.selection=input.buffer.text.len()..input.buffer.text.len();}
        });
        self.functionality.modified_depth_seen.set(Some(depth));input
    }
    pub(crate) fn apply_recursive_depth_settings(&mut self,cx:&mut Context<Self>) {
        let modified=self.modified_depth_input(cx);
        if self.pref_depth.read(cx).buffer.marked.is_some() || modified.read(cx).buffer.marked.is_some(){return;}
        let normal=self.pref_depth.read(cx).buffer.text.trim().parse::<u16>();
        let special=modified.read(cx).buffer.text.trim().parse::<u16>();
        match (normal,special) {
            (Ok(normal),Ok(special)) if normal>0=>{
                self.preferences.update(cx,|state,cx|state.change(|p|{p.recursive_depth=normal;p.recursive_click.depth=special;},cx));
                self.sync_depth_settings(cx);
            }
            _=>self.preferences.update(cx,|state,cx|{state.notice=fm_settings::localization::tr("默认层数为 1–65535；修饰点击层数为 0–65535，0 表示全部。").into();cx.notify();}),
        }
    }
    pub(super) fn edit_toolbar_label(&mut self, key: &'static str, cx: &mut Context<Self>) {
        self.change_toolbar_item(key, |_| {}, cx);
        let item = self.effective_toolbar_item(key,cx);
        let design = self.settings_design(cx);
        let initial = item.label.unwrap_or_else(|| {
            ui_catalog::from_action_key(key)
                .unwrap()
                .spec()
                .label
                .into()
        });
        let input = cx.new(|cx| {
            input::Input::new(
                fm_settings::localization::tr("仅图标"),
                self.theme.clone(),
                cx,
            )
        });
        let observed=std::rc::Rc::new(RefCell::new(initial.clone()));
        input.update(cx, |value, _| {
            value.role = input::InputRole::SettingsOverviewControl;
            value.settings_overview_metrics=Some((design.field,design.control_height));
            value.buffer.text = initial;
            value.buffer.selection = 0..value.buffer.text.len();
        });
        cx.subscribe(&input, |s, _, _: &input::Submitted, cx| {
            s.submit_toolbar_label(cx)
        })
        .detach();
        cx.observe(&input, move |s, entity, cx| {
            let text=entity.read(cx).buffer.text.clone();
            if *observed.borrow()!=text {
                *observed.borrow_mut()=text;s.preview_toolbar_label(key,&entity,cx);
            }
            cx.notify();
        }).detach();
        self.functionality.toolbar_selected=Some(key);
        self.functionality.toolbar_focus_label=true;
        self.functionality.label_edit = Some((key.to_owned(), input));
        cx.notify();
    }
    pub(super) fn submit_toolbar_label(&mut self, cx: &mut Context<Self>) {
        let Some((key, input)) = &self.functionality.label_edit else {
            return;
        };
        let mut item = self.effective_toolbar_item(key,cx);
        let label = input.read(cx).buffer.text.trim().to_owned();
        let default=ui_catalog::from_action_key(key).unwrap().spec().label;
        if item.display_text(default)==label {
            self.functionality.label_edit=None;cx.notify();return;
        }
        item.rename(&label);
        if let Err(error) = item.validate() {
            self.operation_error(error, cx);
            return;
        }
        self.edit_toolbar_config(|toolbar|{toolbar.set_item(item).expect("validated item");},cx);
        self.functionality.label_edit = None;
        cx.notify();
    }
}
fn fm_directory_batch_limit() -> usize {
    64
}
