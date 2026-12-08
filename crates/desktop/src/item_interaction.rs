//! Thin host adapter. Existing selection, capture, rename, preview and scroll owners remain authoritative.
use crate::{Browser, TabKind};
use fm_contracts::{item_interaction::*, *};
use gpui::{prelude::*, *};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

pub type NameHit = Rc<RefCell<Vec<Bounds<Pixels>>>>;
pub fn name_contains(hit: &NameHit, position: Option<Point<Pixels>>) -> bool {
    position.is_some_and(|point| {
        let (x, y) = (f32::from(point.x), f32::from(point.y));
        x.is_finite() && y.is_finite() && hit.borrow().iter().any(|rect| {
            let (left, top, width, height) = (f32::from(rect.origin.x), f32::from(rect.origin.y),
                f32::from(rect.size.width), f32::from(rect.size.height));
            let (right, bottom) = (left + width, top + height);
            [left, top, width, height, right, bottom].iter().all(|value| value.is_finite())
                && width > 0. && height > 0. && x >= left && x < right && y >= top && y < bottom
        })
    })
}
/// Record only painted text, clipped by both its allocated cell and viewport.
pub fn record_name_hit(
    hit: &NameHit,
    bounds: Bounds<Pixels>,
    lines: impl IntoIterator<Item = Bounds<Pixels>>,
    window: &Window,
) {
    let clip = bounds.intersect(&window.content_mask().bounds);
    *hit.borrow_mut() = lines
        .into_iter()
        .map(|line| line.intersect(&clip))
        .filter(|line| line.size.width > px(0.) && line.size.height > px(0.))
        .collect();
}

/// Filename hover uses the same clipped painted text as NameClick. Normal
/// hitboxes respect covering menus and never consume selection or drag events.
pub fn name_hover_hitboxes(enabled: bool, hit: &NameHit, window: &mut Window) -> Vec<Hitbox> {
    if !enabled { return Vec::new(); }
    hit.borrow().iter().map(|rect| window.insert_hitbox(*rect, HitboxBehavior::Normal)).collect()
}
pub fn name_hovered(hitboxes: &[Hitbox], window: &mut Window) -> bool {
    if hitboxes.is_empty() { return false; }
    let hovered = hitboxes.iter().any(|hit| hit.is_hovered(window));
    let ids: Vec<_> = hitboxes.iter().map(|hit| hit.id).collect();
    let view = window.current_view();
    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Capture
            && ids.iter().any(|id| id.is_hovered(window)) != hovered {
            cx.notify(view);
        }
    });
    hovered
}
pub fn paint_name_underline(line: &ShapedLine, origin: Point<Pixels>, height: Pixels,
    name_end: usize, bounds: Bounds<Pixels>, window: &mut Window) {
    let clip = bounds.intersect(&window.content_mask().bounds);
    let left = origin.x.max(clip.left());
    let right = (origin.x + line.x_for_index(name_end)).min(clip.right());
    let y = origin.y + (height - line.ascent - line.descent) / 2.
        + line.ascent + line.descent * 0.618;
    if right > left && y >= clip.top() && y + px(1.) <= clip.bottom() {
        window.paint_underline(point(left, y), right - left,
            &UnderlineStyle { thickness: px(1.), color: Some(window.text_style().color), wavy: false });
    }
}

#[derive(Clone)]
pub(crate) struct DragPress {
    pub epoch: u64,
    pub cancel: Cancel,
}
#[derive(Clone)]
struct CtrlDirectoryGesture {
    key: ItemKey,
    file: LocatedFile,
    mode: ItemOpeningMode,
    time: u64,
    position: [f32; 2],
    opened: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlDirectoryClick {
    Select,
    Open,
    Ignore,
}

fn ctrl_directory_modifiers(press: Modifiers, release: Modifiers) -> bool {
    matches!(press, Modifiers {
        control: true, shift: false, alt: false, platform: false, function: false,
    }) && !release.shift && !release.alt && !release.platform && !release.function
}

fn ctrl_directory_click(
    previous: &mut Option<CtrlDirectoryGesture>,
    click: ItemClick,
    file: LocatedFile,
    timing: ClickTiming,
) -> CtrlDirectoryClick {
    if click.click_count == 0 || click.position.iter().any(|value| !value.is_finite()) {
        *previous = None;
        return CtrlDirectoryClick::Ignore;
    }
    if click.mode == ItemOpeningMode::NameClick && !click.name_hit {
        *previous = None;
        return CtrlDirectoryClick::Select;
    }
    if click.click_count == 1 {
        let opened = click.mode != ItemOpeningMode::DoubleClick;
        *previous = Some(CtrlDirectoryGesture {
            key: click.key,
            file,
            mode: click.mode,
            time: click.time_ms,
            position: click.position,
            opened,
        });
        return if opened { CtrlDirectoryClick::Open } else { CtrlDirectoryClick::Select };
    }
    if let Some(first) = previous.as_mut().filter(|first| {
        first.key == click.key && first.file == file && first.mode == click.mode
            && click.time_ms.checked_sub(first.time).is_some_and(|elapsed| elapsed <= timing.interval_ms)
            && (click.position[0] - first.position[0]).abs() <= timing.tolerance_x
            && (click.position[1] - first.position[1]).abs() <= timing.tolerance_y
    }) {
        if first.opened {
            return CtrlDirectoryClick::Ignore;
        }
        if click.click_count == 2 {
            first.opened = true;
            return CtrlDirectoryClick::Open;
        }
    }
    *previous = None;
    CtrlDirectoryClick::Select
}
pub struct State {
    ctrl_directory:Option<CtrlDirectoryGesture>,
    drag_epoch: u64,
    drag_held: bool,
    drag_cancel: Cancel,
    clock: Instant,
    tracker: ItemClickTracker,
    pending: Option<Task<()>>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            ctrl_directory:None,
            drag_epoch: 0,
            drag_held: false,
            drag_cancel: Cancel::default(),
            clock: Instant::now(),
            tracker: Default::default(),
            pending: None,
        }
    }
}
impl State {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
    pub fn pointer_down(&mut self) {
        self.cancel_drag_press();
        self.drag_epoch = self.drag_epoch.wrapping_add(1).max(1);
        self.drag_cancel = Cancel::default();
        self.drag_held = true;
        self.pending = None;
        self.tracker.cancel_pending();
    }
    pub fn pointer_up(&mut self) {
        self.cancel_drag_press();
    }
    pub fn cancel_drag_press(&mut self) {
        self.drag_held = false;
        self.drag_cancel.cancel();
    }
    pub(crate) fn drag_press(&self) -> Option<DragPress> {
        (self.drag_held && !self.drag_cancel.is_cancelled()).then(|| DragPress {
            epoch: self.drag_epoch,
            cancel: self.drag_cancel.clone(),
        })
    }
    pub(crate) fn accepts_drag_press(&self, press: &DragPress) -> bool {
        self.drag_held && self.drag_epoch == press.epoch
            && !self.drag_cancel.is_cancelled() && !press.cancel.is_cancelled()
    }
    pub fn cancel_context(&mut self) {
        self.ctrl_directory=None;
        self.pending = None;
        self.tracker.cancel_context();
    }
}

pub(crate) fn click_timing(scale: f32) -> ClickTiming {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetDoubleClickTime() -> u32;
            fn GetSystemMetrics(index: i32) -> i32;
        }
        let scale = if scale.is_finite() && scale > 0. {
            scale
        } else {
            1.
        };
        // Match GPUI's Windows completed-click tolerances in logical pixels.
        unsafe {
            ClickTiming {
                interval_ms: u64::from(GetDoubleClickTime()),
                tolerance_x: GetSystemMetrics(36).max(1) as f32 / scale,
                tolerance_y: GetSystemMetrics(37).max(1) as f32 / scale,
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = scale;
        ClickTiming::default()
    }
}
impl Browser {
    /// Icon selection is an explicit toggle intent, never a modified folder-open
    /// gesture. Keep it out of recursive-click, opening and slow-rename routing.
    pub(crate) fn toggle_item_selection(&mut self,index:usize,expected:ItemKey,cx:&mut Context<Self>){
        if self.interaction_key(index)!=Some(expected){return;}
        let Some(row)=self.row(index).filter(|row|row.available).cloned()else{return;};
        self.pending_tree_left234=None;
        self.item_interaction.cancel_context();
        self.cancel_inline_rename("icon-selection",false,cx);
        self.workspace_policy.cancel_rename();
        self.accessibility_epoch+=1;
        self.selection_intent_started();
        let tab=&mut self.tabs[self.active];
        let Some(view)=&tab.view else{return;};
        let command=if view.cache_epoch!=0&&row.entry.file.id.volume!=0&&row.entry.file.id.object!=0 {
            fm_application::DirectoryCommand::ToggleVisibleRow{ticket:view.ticket,revision:view.revision,
                query_generation:view.query_generation,row:row.id,expected:row.entry.file.clone()}
        }else{
            fm_application::DirectoryCommand::Select{ticket:view.ticket,revision:view.revision,
                selection:SelectionCommand::One{row:row.id,toggle:true},primary:Some(row.id)}
        };
        if let Err(error)=tab.send_directory_command(&self.directories.client,command,cx){tab.preview=error.into();cx.notify();return;}
        tab.selection_fresh.clear();
        tab.defer_restored_media=false;tab.keep_anchor=false;tab.anchor=Some(row.id);
        tab.primary=Some((row.id,row.entry.file.clone()));tab.panes.inspector_entry=Some(row.entry.clone());
        crate::record(serde_json::json!({"event":"item_icon_selection_toggle","session":tab.session.id,"row":row.id,"ticket":view.ticket}));
        tab.note_memory_selection_queued();
        cx.notify();
    }
    pub(crate) fn interaction_key(&self, index: usize) -> Option<ItemKey> {
        if !self.directory_projection_current() { return None; }
        let tab = &self.tabs[self.active];
        let view = tab.view.as_ref()?;
        let row = self.row(index)?;
        Some(ItemKey {
            ticket: view.ticket,
            query_generation: view.query_generation,
            row: row.id,
            file: row.entry.file.id,
        })
    }
    pub(crate) fn open_directory_on_double_press(&mut self, index: usize, key: ItemKey,
        event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        if event.click_count != 2 || event.first_mouse || event.modifiers.modified() || cx.has_active_drag()
            || self.file_context_requested() || self.view_menu.open || self.approved_chrome.has_popup()
            || self.interaction_key(index) != Some(key) {
            return false;
        }
        let mode = self.preferences.read(cx).prefs.opening.mode(true);
        let Some(row) = self.row(index).filter(|row| self.opens_directory_in_place(row, cx)) else { return false; };
        let directory = row.entry.file.clone();
        let press = ItemClick {
            key, mode, name_hit: false, available: true, selected_alone: false,
            modifiers: SelectionModifiers::default(), click_count: event.click_count,
            time_ms: self.item_interaction.now(),
            position: [f32::from(event.position.x), f32::from(event.position.y)],
        };
        if !self.item_interaction.tracker.accept_double_press(press, click_timing(window.scale_factor())) {
            return false;
        }
        self.item_interaction.pending = None;
        self.item_interaction.cancel_drag_press();
        if fm_contracts::directory_timing::enabled() {
            let tab = &self.tabs[self.active];
            fm_contracts::directory_timing::emit("ui_row_double_press", &tab.session.directory,
                serde_json::json!({"session": tab.session.id, "row": key.row, "index": index}));
        }
        self.route_verified_directory(self.active, directory,
            Some(fm_settings::workspace_policy::OpenTarget::CurrentTab), cx);
        true
    }

    pub(crate) fn route_item_click(
        &mut self,
        index: usize,
        expected: ItemKey,
        name_hit: bool,
        event: &ClickEvent,
        scale: f32,
        cx: &mut Context<Self>,
    ) {
        if self.interaction_key(index) != Some(expected) {
            self.item_interaction.cancel_context();
            return;
        }
        let Some(row) = self.row(index).cloned() else {
            return;
        };
        let ClickEvent::Mouse(mouse) = event else {
            // GPUI synthesizes Enter/Space Click on key-up. File rows already
            // route those keys on key-down; this adapter owns mouse gestures only.
            self.item_interaction.cancel_context();
            return;
        };
        let tab = &self.tabs[self.active];
        let modifiers = mouse.up.modifiers;
        let timing = click_timing(scale);
        let now = self.item_interaction.now();
        let position = mouse.up.position;
        let click = ItemClick {
            key: expected,
            mode: self.preferences.read(cx).prefs.opening.mode(row.entry.is_dir),
            name_hit,
            available: row.available,
            selected_alone: row.selected
                && tab.view.as_ref().is_some_and(|view| view.selected == 1)
                && tab.primary.as_ref().is_some_and(|(id, _)| *id == row.id),
            modifiers: SelectionModifiers {
                control: modifiers.control,
                shift: modifiers.shift,
                alt: modifiers.alt,
                command: modifiers.platform,
            },
            click_count: event.click_count(),
            time_ms: now,
            position: [f32::from(position.x), f32::from(position.y)],
        };
        let ctrl_directory = ctrl_directory_modifiers(mouse.down.modifiers, modifiers)
            && self.is_primary && row.available && row.entry.is_dir && !row.entry.is_link
            && tab.kind == TabKind::Directory
            && tab.options.query.is_none() && tab.options.search.is_none();
        if ctrl_directory {
            self.item_interaction.tracker.cancel_context();
            match ctrl_directory_click(
                &mut self.item_interaction.ctrl_directory, click, row.entry.file.clone(), timing,
            ) {
                CtrlDirectoryClick::Select => self.select_model(index, mouse.down.modifiers, cx),
                CtrlDirectoryClick::Open => {
                    // An admitted gesture uses the exact-row selection ACK.
                    self.select_model(index, Modifiers::default(), cx);
                    self.queue_clicked_new_tab(index, expected, cx);
                }
                CtrlDirectoryClick::Ignore => {}
            }
            return;
        }
        self.item_interaction.ctrl_directory=None;
        let repeat_open=self.repeated_deferred_open(expected,&row.entry.file,click.click_count,click.modifiers,cx);
        if event.click_count()==1 && self.modified_folder_click(index,modifiers,cx) {return;}
        let decision = self.item_interaction.tracker.click(click, timing);
        self.item_interaction.pending = None;
        // A third native click in the same gesture must not replace the pending
        // first-click ACK receiver and discard the already accepted double-open.
        if repeat_open {return;}
        // Capture the explicit row at the rendered revision before Select can
        // advance it on the directory actor. Never open a stale selection.
        if decision.open {
            self.open_clicked_item(index, expected, event.click_count() >= 2, cx);
        }
        // A modified click clears the opening tracker, but the native mouse
        // counter can still report the following ordinary click as a repeat.
        // Select that row when no opening gesture was accepted.
        if event.click_count() > 0
            && (event.click_count() == 1 || !decision.open)
            && (!row.selected
                || self.tabs[self.active].click_intent.as_ref().is_some_and(|p|p.entry.file!=row.entry.file)
                || modifiers.control
                || modifiers.shift
                || self.tabs[self.active]
                    .view
                    .as_ref()
                    .is_some_and(|v| v.selected > 1))
        {
            self.select_model(index, modifiers, cx);
        }
        if let Some(pending) = decision.rename {
            if !self
                .preferences
                .read(cx)
                .prefs
                .opening
                .slow_rename_allowed(row.entry.is_dir)
            {
                self.item_interaction.cancel_context();
                return;
            }
            let preferences_revision = self.preferences.read(cx).revision;
            let delay = pending.deadline_ms.saturating_sub(now);
            let timer = cx.background_executor().timer(Duration::from_millis(delay));
            self.item_interaction.pending = Some(cx.spawn(async move |host, cx| {
                timer.await;
                let _ = host.update(cx, |host, cx| {
                    host.finish_name_rename(index, pending, preferences_revision, cx)
                });
            }));
        }
    }
    fn finish_name_rename(
        &mut self,
        index: usize,
        pending: PendingRename,
        preferences_revision: u64,
        cx: &mut Context<Self>,
    ) {
        let current = self.interaction_key(index);
        let row = self.row(index);
        let mode = self
            .preferences
            .read(cx)
            .prefs
            .opening
            .mode(row.is_some_and(|r| r.entry.is_dir));
        let selected = self.preferences.read(cx).revision == preferences_revision
            && self
                .preferences
                .read(cx)
                .prefs
                .opening
                .slow_rename_allowed(row.is_some_and(|r| r.entry.is_dir))
            && !self.menu
            && !self.view_menu.open
            && self.naming.is_none()
            && matches!(
                self.tabs[self.active].kind,
                TabKind::Directory | TabKind::Search
            )
            && row.is_some_and(|r| r.available && r.selected)
            && self.tabs[self.active]
                .view
                .as_ref()
                .is_some_and(|v| v.selected == 1)
            && self.tabs[self.active]
                .primary
                .as_ref()
                .is_some_and(|(id, _)| *id == pending.key.row);
        let now = self.item_interaction.now();
        if self
            .item_interaction
            .tracker
            .finish_rename(pending, now, current, mode, selected)
        {
            self.request_item_rename(CommandOrigin::List, cx);
        }
    }
    /// F2 and delayed name clicks share the existing captured rename command.
    /// Do not select index zero, reveal an index, or change any scroll offset here.
    pub(crate) fn request_item_rename(&mut self, origin: CommandOrigin, cx: &mut Context<Self>) {
        self.item_interaction.cancel_context();
        self.selected_command(
            FileCommand::Rename {
                name: String::new(),
            },
            origin,
            cx,
        );
    }
    pub(crate) fn route_preview_trigger(
        &mut self,
        trigger: PreviewTrigger,
        cx: &mut Context<Self>,
    ) {
        self.item_interaction.cancel_context();
        match preview_command(trigger) {
            Some(PreviewCommand::ToggleCard) => self.preview_popup(cx),
            Some(PreviewCommand::ToggleDetails) => {
                if self.remote_drawer_visible(cx) {
                    self.close_remote_drawer(cx);
                    if !crate::workspace_host::inspector_visible(self) {
                        crate::workspace_host::toggle_inspector(self, cx);
                    }
                } else {
                    crate::workspace_host::toggle_inspector(self, cx);
                }
            }
            None => {}
        }
    }
    pub(crate) fn render_opening_settings(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let preferences = self.preferences.read(cx).prefs.opening;
        let mut rows = Vec::new();
        for (directory, title, base) in [
            (false, fm_settings::localization::tr("文件打开方式"), 52980u64),
            (true, fm_settings::localization::tr("文件夹打开方式"), 52990),
        ] {
            let choices = div()
                .flex()
                .flex_wrap()
                .gap(px(self.theme.read(cx).gap))
                .children(
                    ItemOpeningMode::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(index, mode)| {
                            self.view_choice(
                                base + index as u64,
                                fm_settings::localization::tr(mode.label()),
                                preferences.mode(directory) == mode,
                                move |host, cx| {
                                    host.item_interaction.cancel_context();
                                    host.preferences.update(cx, |state, cx| {
                                        state.change(
                                            |p| {
                                                if directory {
                                                    p.opening.folders = mode;
                                                } else {
                                                    p.opening.files = mode;
                                                }
                                            },
                                            cx,
                                        )
                                    });
                                },
                                cx,
                            )
                        }),
                );
            rows.push(self.settings_row(
                title,
                fm_settings::localization::tr("单击名称模式只响应名称；双击模式支持慢速再次点击名称重命名。"),
                choices.into_any_element(),
                width,
                cx,
            ));
        }
        self.settings_group("item-opening-settings", rows, cx)
            .into_any_element()
    }
}

#[cfg(test)]
mod drag_press_tests {
    use super::State;

    #[::core::prelude::v1::test]
    fn release_and_repress_rejects_the_old_resolver_lease() {
        let mut state = State::default();
        state.pointer_down();
        let captured = state.drag_press().expect("first held press");
        let worker_guard = captured.cancel.clone();
        state.pointer_up();
        state.pointer_down();
        let current = state.drag_press().expect("second held press");
        assert_ne!(captured.epoch, current.epoch);
        assert!(worker_guard.is_cancelled());
        assert!(!state.accepts_drag_press(&captured));
        assert!(state.accepts_drag_press(&current));
        assert!(!current.cancel.is_cancelled());
    }

    #[::core::prelude::v1::test]
    fn observed_new_down_revokes_old_lease_even_if_up_was_not_observed() {
        let mut state = State::default();
        state.pointer_down();
        let old = state.drag_press().unwrap();
        state.pointer_down();
        let new = state.drag_press().unwrap();
        assert!(old.cancel.is_cancelled());
        assert!(!state.accepts_drag_press(&old));
        assert!(state.accepts_drag_press(&new));
        state.pointer_up();
        assert!(new.cancel.is_cancelled());
        assert!(state.drag_press().is_none());
    }

    #[::core::prelude::v1::test]
    fn click_context_reset_preserves_modifier_drag_but_explicit_cancel_does_not() {
        let mut state = State::default();
        state.pointer_down();
        let held = state.drag_press().unwrap();
        state.cancel_context();
        assert!(state.accepts_drag_press(&held));
        state.cancel_drag_press();
        assert!(!state.accepts_drag_press(&held));
        assert!(held.cancel.is_cancelled());
        assert!(state.drag_press().is_none());
        state.pointer_down();
        assert!(state.accepts_drag_press(&state.drag_press().unwrap()));
        assert!(held.cancel.is_cancelled());
    }
}

#[cfg(test)] mod ctrl_directory_tests {
 use super::*;
 fn sample(mode: ItemOpeningMode) -> (ItemClick, LocatedFile) {
     let file = LocatedFile { id: FileId { volume: 1, object: 2 }, path: "C:/owned/中文".into() };
     let ticket = Ticket { session: 1, lane: Lane::Directory, generation: 1 };
     let click = ItemClick {
         key: ItemKey { ticket, query_generation: 0, row: RowId(2), file: file.id },
         mode,
         name_hit: true,
         available: true,
         selected_alone: false,
         modifiers: SelectionModifiers { control: true, ..Default::default() },
         click_count: 1,
         time_ms: 0,
         position: [1., 1.],
     };
     (click, file)
 }

 #[::core::prelude::v1::test]
 fn ctrl_gesture_rejects_selection_and_recursive_combinations() {
     let ctrl = Modifiers { control: true, ..Default::default() };
     assert!(ctrl_directory_modifiers(ctrl, ctrl));
     assert!(ctrl_directory_modifiers(ctrl, Modifiers::default()));
     assert!(!ctrl_directory_modifiers(Modifiers::default(), ctrl));
     for other in [
         Modifiers { alt: true, ..ctrl },
         Modifiers { shift: true, ..ctrl },
         Modifiers { platform: true, ..ctrl },
         Modifiers { function: true, ..ctrl },
     ] {
         assert!(!ctrl_directory_modifiers(other, ctrl));
         assert!(!ctrl_directory_modifiers(ctrl, other));
     }
 }

 #[::core::prelude::v1::test]
 fn first_click_selects_second_opens_third_suppressed() {
     let (first, file) = sample(ItemOpeningMode::DoubleClick);
     let mut gesture = None;
     let timing = ClickTiming::default();
     assert_eq!(ctrl_directory_click(&mut gesture, first, file.clone(), timing), CtrlDirectoryClick::Select);
     let second = ItemClick { click_count: 2, time_ms: 10, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, second, file.clone(), timing), CtrlDirectoryClick::Open);
     let third = ItemClick { click_count: 3, time_ms: 20, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, third, file, timing), CtrlDirectoryClick::Ignore);
 }

 #[::core::prelude::v1::test]
 fn single_click_opens_across_the_item_and_native_repeats_keep_its_intent() {
     let (first, file) = sample(ItemOpeningMode::SingleClick);
     let outside = ItemClick { name_hit: false, ..first };
     let mut gesture = None;
     let timing = ClickTiming::default();
     assert_eq!(ctrl_directory_click(&mut gesture, outside, file.clone(), timing), CtrlDirectoryClick::Open);
     let repeat = ItemClick { click_count: 2, time_ms: 10, ..outside };
     assert_eq!(ctrl_directory_click(&mut gesture, repeat, file.clone(), timing), CtrlDirectoryClick::Ignore);
     let next = ItemClick { time_ms: 1000, ..outside };
     assert_eq!(ctrl_directory_click(&mut gesture, next, file, timing), CtrlDirectoryClick::Open);
 }

 #[::core::prelude::v1::test]
 fn name_click_opens_printed_name_and_selects_the_remaining_item() {
     let (first, file) = sample(ItemOpeningMode::NameClick);
     let mut gesture = None;
     let timing = ClickTiming::default();
     let outside = ItemClick { name_hit: false, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, outside, file.clone(), timing), CtrlDirectoryClick::Select);
     let second = ItemClick { click_count: 2, time_ms: 10, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, second, file.clone(), timing), CtrlDirectoryClick::Select);
     let fresh = ItemClick { time_ms: 1000, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, fresh, file.clone(), timing), CtrlDirectoryClick::Open);
     let repeat = ItemClick { click_count: 2, time_ms: 1010, ..fresh };
     assert_eq!(ctrl_directory_click(&mut gesture, repeat, file.clone(), timing), CtrlDirectoryClick::Ignore);
     let outside_again = ItemClick { name_hit: false, click_count: 3, time_ms: 1020, ..fresh };
     assert_eq!(ctrl_directory_click(&mut gesture, outside_again, file, timing), CtrlDirectoryClick::Select);
 }

 #[::core::prelude::v1::test]
 fn native_second_click_requires_the_same_identity_and_mode() {
     let (first, file) = sample(ItemOpeningMode::DoubleClick);
     let mut gesture = None;
     let timing = ClickTiming::default();
     let second = ItemClick { click_count: 2, time_ms: 10, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, second, file.clone(), timing), CtrlDirectoryClick::Select);
     ctrl_directory_click(&mut gesture, first, file.clone(), timing);
     let mut replaced = file.clone();
     replaced.path = "C:/owned/replaced".into();
     assert_eq!(ctrl_directory_click(&mut gesture, second, replaced, timing), CtrlDirectoryClick::Select);
     let name_open = ItemClick { mode: ItemOpeningMode::NameClick, ..first };
     ctrl_directory_click(&mut gesture, name_open, file.clone(), timing);
     assert_eq!(ctrl_directory_click(&mut gesture, second, file, timing), CtrlDirectoryClick::Select);
 }

 #[::core::prelude::v1::test]
 fn cancelled_context_or_old_timing_cannot_open() {
     let (first, file) = sample(ItemOpeningMode::DoubleClick);
     let mut gesture = None;
     let timing = ClickTiming::default();
     ctrl_directory_click(&mut gesture, first, file.clone(), timing);
     let late = ItemClick { click_count: 2, time_ms: 900, ..first };
     assert_eq!(ctrl_directory_click(&mut gesture, late, file.clone(), timing), CtrlDirectoryClick::Select);
     ctrl_directory_click(&mut gesture, ItemClick { time_ms: 1000, ..first }, file, timing);
     let mut state = State::default();
     state.ctrl_directory = gesture;
     state.cancel_context();
     assert!(state.ctrl_directory.is_none());
 }
}
