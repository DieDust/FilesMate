//! Owned navigation commands; files keep the existing coordinator and capture rules.
use crate::ui_style;
use crate::{Browser, FileDrag, TabKind, next, record, semantic};
use fm_application::{DirectoryCommand, SearchScope};
use fm_contracts::*;
use fm_settings::{HISTORY_LIMIT, Pin, SavedTab, TAB_LIMIT};
use gpui::{prelude::*, *};
use std::{path::PathBuf, time::{Duration, Instant}};

#[derive(PartialEq, Eq)]
enum SaveReason { Maintenance, Explicit, TabClosed }

// A picker can temporarily show folders only ("/") or a file-type glob.
// Older profiles saved these constraints with ordinary tabs and history.
// The live window owns the filter, including when it has no active filter.
fn for_current_window(saved: &SavedTab, patterns: Vec<String>) -> std::borrow::Cow<'_, SavedTab> {
    if saved.options.allowed_file_patterns == patterns {
        return std::borrow::Cow::Borrowed(saved);
    }
    let mut tab = saved.clone();
    tab.options.allowed_file_patterns = patterns;
    // Its captured selection and offset belong to a different projection.
    tab.view = None;
    std::borrow::Cow::Owned(tab)
}

#[cfg(test)]
mod picker_navigation_tests {
    use super::*;

    fn saved_with(pattern: &str) -> SavedTab {
        SavedTab::from_point(fm_settings::NavigationPoint {
            directory: SavedRoot { id: None, path: PathBuf::from(r"C:\Projects") },
            options: ViewOptions {
                allowed_file_patterns: vec![pattern.into()],
                sort: SortKey::Modified, descending: true, show_hidden: false,
                ..Default::default()
            },
            scope: fm_settings::SearchScope::Subtree, depth: 1, recursive: Some(false),
            sleeping: false, unavailable: None,
            view: Some(fm_settings::ViewReference { key: None, notice: None }),
        })
    }

    #[::core::prelude::v1::test]
    fn legacy_picker_history_cannot_hide_received_files() {
        for pattern in ["/", "*.pdf"] {
            let saved = saved_with(pattern);
            let history = SavedTab::from_point(saved.point());
            let clean = for_current_window(&history, vec![]);
            assert!(clean.view.is_none());
            for name in ["新建TXT 文本.env", "最终效果.png"] {
                assert!(matches_allowed_file_patterns(false, name, &clean.options.allowed_file_patterns));
            }
            let mut expected = saved.clone();
            expected.options.allowed_file_patterns.clear();
            expected.view = None;
            assert_eq!(*clean, expected);
            assert!(matches!(for_current_window(&clean, vec![]), std::borrow::Cow::Borrowed(_)));
        }
    }

    #[::core::prelude::v1::test]
    fn live_picker_filter_takes_precedence_over_history() {
        let saved = saved_with("/");
        let folders = for_current_window(&saved, vec!["/".into()]);
        assert_eq!(*folders, saved);
        assert!(!matches_allowed_file_patterns(false, "photo.png", &folders.options.allowed_file_patterns));
        let images = for_current_window(&saved, vec!["*.png".into()]);
        let patterns = &images.options.allowed_file_patterns;
        assert!(matches_allowed_file_patterns(true, "Folder", patterns));
        assert!(matches_allowed_file_patterns(false, "photo.PNG", patterns));
        assert!(!matches_allowed_file_patterns(false, "notes.txt", patterns));
    }
}

// Only selection changes may wait. Keep a deadline even when cycling through
// many tabs, and reuse the browser's maintenance wake instead of a new timer.
pub(super) struct TabCheckpoint {
    session: u64,
    first: Instant,
    changed: Instant,
}

impl TabCheckpoint {
    fn waiting(slot: &mut Option<Self>, session: u64, now: Instant) -> bool {
        let pending = slot.get_or_insert(Self { session, first: now, changed: now });
        if pending.session != session {
            pending.session = session;
            pending.changed = now;
        }
        now.duration_since(pending.changed) < Duration::from_millis(950)
            && now.duration_since(pending.first) < Duration::from_secs(3)
    }
}

#[cfg(test)]
mod polish390_tests {
    use super::{TabCheckpoint, Instant, Duration};

    #[test]
    fn tab_checkpoint_waits_for_quiet_but_caps_continuous_switching() {
        let mut pending = None;
        let start = Instant::now();
        let mut wait = |session, ms| TabCheckpoint::waiting(&mut pending, session, start + Duration::from_millis(ms));
        assert!(wait(1, 0));
        assert!(wait(1, 850));
        assert!(wait(2, 900));
        assert!(wait(2, 1100));
        assert!(!wait(2, 1850));
        assert!(wait(3, 2000));
        assert!(wait(4, 2900));
        assert!(!wait(5, 3000));
    }
}


#[cfg(windows)]
pub(crate) fn seed_default_pins(prefs: &mut fm_settings::Preferences) {
    prefs.seed_default_pins(known_pin_location);
}

#[cfg(windows)]
pub(crate) fn known_pin_location(folder: fm_settings::DefaultPinnedFolder) -> Option<LocatedFile> {
    let path = crate::known_folder_labels::current_path(folder).ok()?;
    let entry = fm_platform_windows::inspect(&path).ok()?;
    entry.is_dir.then_some(entry.file)
}

fn folder_opens_on_press(event: &MouseDownEvent) -> bool {
    event.click_count == 1 && !event.first_mouse && !event.modifiers.modified()
}

/// Immediate activation for folder controls that do not own a drag gesture.
/// A focusing or modified click keeps the ordinary release behavior.
pub(crate) fn folder_navigation_button(
    row: Stateful<Div>,
    run: semantic::Command,
    focus: Option<FocusHandle>,
    cx: &Context<Browser>,
) -> Stateful<Div> {
    let press = run.clone();
    let press_focus = focus.clone();
    row.on_mouse_down(MouseButton::Left, cx.listener(move |host, event: &MouseDownEvent, window, cx| {
        if folder_opens_on_press(event) && !cx.has_active_drag() {
            cx.stop_propagation();
            if let Some(focus) = &press_focus { window.focus(focus); }
            press(host, cx);
        }
    }))
    .on_click(cx.listener(move |host, event: &ClickEvent, window, cx| {
        if let ClickEvent::Mouse(click) = event
            && click.down.click_count == 1 && !folder_opens_on_press(&click.down)
        {
            if let Some(focus) = &focus { window.focus(focus); }
            run(host, cx);
        }
        cx.stop_propagation();
    }))
}

#[derive(Clone)]
pub(crate) struct TabDrag {
    pub source: WeakEntity<Browser>,
    pub handled: std::rc::Rc<std::cell::Cell<bool>>,
    pub ticket: Option<Ticket>,
    pub revision: Option<u64>,
    pub bound: Option<LocatedFile>,
    pub sleeping: bool,
    pub session: u64,
    pub label: String,
    pub theme: Entity<ThemeSnapshot>,
}
#[derive(Clone)]
pub(crate) struct PinDrag {
    pub source:EntityId,
    pub surface: fm_settings::bookmarks::Surface,
    pub id: u64,
    pub original: std::rc::Rc<[fm_settings::Pin]>,
    pub label: String,
    pub directory: Option<bool>,
    pub theme: Entity<ThemeSnapshot>,
}
/// Visual snapshot of the real strip face, separate from the transfer payload.
/// No source entity, focus handle, element ID or close command is mounted here.
#[derive(Clone)]
pub(crate) struct TabDragPreview {
    pub pick_x:f32,
    #[cfg(windows)]
    pub pick_y:f32,
    pub label: String,
    pub kind: TabKind,
    pub drive_letter: Option<char>,
    pub show_icon: bool,
    pub active: bool,
    pub width: f32,
    pub show_separator: bool,
    pub theme: ThemeSnapshot,
    #[cfg(windows)]
    pub overlay: Option<std::rc::Rc<std::cell::RefCell<crate::tab_drag_overlay::Overlay>>>,
}

#[cfg(windows)]
impl TabDragPreview {
    pub(crate) fn face_width(&self) -> f32 {
        if self.active { self.width } else { (self.width - 6.75).max(76.) }
    }
}

pub(crate) fn tab_icon(kind: TabKind) -> (crate::chrome_ui::Icon, f32) {
    use crate::chrome_ui::Icon;
    let icon = match kind {
        TabKind::Settings => Icon::Shared(crate::ui_catalog::Glyph::Settings),
        TabKind::Home => Icon::Home,
        TabKind::Space => Icon::Shared(crate::ui_catalog::Glyph::SpaceMap),
        _ => Icon::File { name: "", directory: true },
    };
    (icon, crate::chrome_ui::ChromeRoles::TAB_ICON)
}

pub(crate) fn tab_icon_slot(kind: TabKind, drive_letter: Option<char>, t: &ThemeSnapshot) -> AnyElement {
    tab_location_slot(kind, drive_letter, None, t)
}

pub(crate) fn tab_location_slot(kind: TabKind, drive_letter: Option<char>,
    folder: Option<fm_settings::DefaultPinnedFolder>, t: &ThemeSnapshot) -> AnyElement {
    let (icon, size) = tab_icon(kind);
    let icon = match kind {
        TabKind::Recycle if t.explorer => crate::chrome_ui::Icon::RecycleBin,
        TabKind::Search if t.explorer => crate::chrome_ui::Icon::Shared(crate::ui_catalog::Glyph::Search),
        _ => icon,
    };
    let glyph = if let Some(folder) = folder {
        crate::ui_icons::locations::folder(folder, size).into_any_element()
    } else if kind == TabKind::Directory {
        crate::ui_icons::navigation_directory(drive_letter, size, t)
    } else {
        icon.render(t, size, t.muted).into_any_element()
    };
    div().size(px(crate::chrome_ui::ChromeRoles::TAB_ICON_SLOT)).flex_shrink_0().flex().items_center().justify_center()
        .child(glyph).into_any_element()
}

impl Render for TabDragPreview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // An inactive receiver paints its own insertion mark at the native
        // drop coordinate. Its last mouse position does not belong to this drag.
        if !window.is_window_active() { return div().size(px(0.)).into_any_element(); }
        #[cfg(windows)]
        if self.overlay.as_ref().is_some_and(|overlay| overlay.borrow().tab_visible()) {
            return div().size(px(0.)).into_any_element();
        }
        crate::chrome_ui::tab_drag_preview(self.label.clone(),
            self.show_icon.then(|| tab_icon_slot(self.kind, self.drive_letter, &self.theme)),
            self.active, self.width, &self.theme, self.show_separator).into_any_element()
    }
}
#[cfg(test)]
mod tab_drag_visual_tests {
    use ::core::prelude::v1::test;
    use super::*;
    #[test]
    fn icon_policy_matches_every_existing_tab_kind() {
        use crate::chrome_ui::Icon;
        assert!(matches!(tab_icon(TabKind::Settings).0, Icon::Shared(crate::ui_catalog::Glyph::Settings)));
        assert!(matches!(tab_icon(TabKind::Home).0, Icon::Home));
        for kind in [TabKind::Directory, TabKind::Search, TabKind::Recycle] {
            assert!(matches!(tab_icon(kind).0, Icon::File { name: "", directory: true }));
        }
        for kind in [TabKind::Settings, TabKind::Home, TabKind::Directory, TabKind::Search, TabKind::Recycle] {
            assert_eq!(tab_icon(kind).1, crate::chrome_ui::ChromeRoles::TAB_ICON);
        }
    }
}

struct PinPreview{source:EntityId,surface:fm_settings::bookmarks::Surface,id:u64,view:WeakEntity<PinDrag>}
impl Global for PinPreview{}
pub(crate) fn pin_drag_view(drag:&PinDrag,cx:&mut App)->Entity<PinDrag>{
    let view=cx.new(|_|drag.clone());cx.set_global(PinPreview{source:drag.source,surface:drag.surface,id:drag.id,view:view.downgrade()});view
}
pub(crate) fn pin_source_placeholder(source:EntityId,surface:fm_settings::bookmarks::Surface,id:u64,cx:&App)->bool{
    cx.has_active_drag()&&cx.try_global::<PinPreview>().is_some_and(|p|p.source==source&&p.surface==surface&&p.id==id&&p.view.upgrade().is_some())
}
impl Render for PinDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.read(cx);
        let original = self.original.iter().find(|pin| pin.id == self.id);
        let icon = original.and_then(Pin::location).zip(self.directory).map(|(file, directory)| {
            let name = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy();
            crate::ui_icons::file_icon(&name, directory, 16.).into_any_element()
        }).unwrap_or_else(|| ui_style::glyph(crate::ui_catalog::Glyph::Document, 16., theme.muted).into_any_element());
        reference_drag_chip_with_icon(&self.label, theme, icon, None)
    }
}
pub(crate) fn reference_drag_chip(label: &str, theme: &ThemeSnapshot, offset: Option<Point<Pixels>>) -> Div {
    let icon = crate::chrome_ui::Icon::Bookmark.render(theme, 16., theme.muted).into_any_element();
    reference_drag_chip_with_icon(label, theme, icon, offset)
}
pub(crate) fn reference_drag_chip_with_icon(label: &str, theme: &ThemeSnapshot, icon: AnyElement, offset: Option<Point<Pixels>>) -> Div {
    let chip = div().w(px(160.)).h(px(32.)).rounded(px(ui_style::CornerRadii::new(theme).control)).border_1().border_color(rgb(theme.border))
        .bg(ui_style::surface(theme, theme.panel)).flex().items_center().px(px(10.)).gap(px(7.)).text_size(px(12.))
        .text_color(rgb(theme.text)).child(icon)
        .child(div().flex_1().min_w_0().truncate().child(label.to_owned()));
    if let Some(offset) = offset {
        // The drag layer subtracts the pick offset of the whole source row.
        div().relative().w(px(160.)).h(px(32.))
            .child(chip.absolute().left(offset.x - px(13.)).top(offset.y - px(12.)))
    } else {
        chip
    }
}
pub(super) fn pending_root_notice(known:bool,restored:Option<&str>)->Option<String>{
    restored.filter(|s|!s.is_empty()).map(str::to_owned).or_else(||(!known).then(||fm_settings::localization::tr("目录身份尚未确认，待重试").to_owned()))
}
fn special_saved_panes(p:Option<&fm_settings::SavedPanes>)->bool{
    p.is_some_and(|v|v.layout!=fm_settings::SavedPaneLayout::Single||!v.peers.is_empty())
}
fn reusable_pin_projection(current:bool,state:Option<&LoadState>,recursive:bool,multiple_panes:bool,
        actual:&ViewOptions,plain:&ViewOptions)->bool {
    current && matches!(state,Some(LoadState::Complete|LoadState::Empty)) && !recursive && !multiple_panes && actual==plain
}
#[cfg(test)] mod pending_pin_tests{
    #[test] fn pin_reuse_needs_a_current_finished_plain_projection(){
        use super::*; let plain=ViewOptions::default(); let allowed=|current,recursive,split:bool,o:&ViewOptions,state:&LoadState|
            reusable_pin_projection(current,Some(state),recursive,split,o,&plain);
        let mut panes=fm_settings::SavedPanes{layout:fm_settings::SavedPaneLayout::Single,ratios:[0.5,0.5],active:0,peers:vec![],order:fm_settings::DEFAULT_PANE_ORDER,peer_kinds:vec![],peer_tags:Default::default(),peer_titles:Default::default(),folder_tabs:None};
        assert!(!special_saved_panes(None)); assert!(!special_saved_panes(Some(&panes)));
        panes.layout=fm_settings::SavedPaneLayout::LeftRight;assert!(special_saved_panes(Some(&panes)));
        assert!(allowed(true,false,false,&plain,&LoadState::Complete));
        assert!(allowed(true,false,false,&plain,&LoadState::Empty));
        for (current,recursive,split) in [(false,false,false),(true,true,false),(true,false,true)]{
            assert!(!allowed(current,recursive,split,&plain,&LoadState::Complete));
        }
        assert!(!allowed(true,false,false,&plain,&LoadState::Loading));
        for o in [ViewOptions{query_subtree:true,..plain.clone()},ViewOptions{filter:"x".into(),..plain.clone()},ViewOptions{show_hidden:!plain.show_hidden,..plain.clone()}]{
            assert!(!allowed(true,false,false,&o,&LoadState::Complete));
        }
    }
    #[test]fn incomplete_history_is_valid_without_inventing_an_identity(){
        assert!(super::pending_root_notice(false,None).is_some());assert!(super::pending_root_notice(true,None).is_none());
        assert_eq!(super::pending_root_notice(false,Some("已停止")).as_deref(),Some("已停止"));
        assert!(super::pending_root_notice(false,Some("")).is_some());
    }
}
impl Browser {
    /// Reuse the verified, unfiltered destination for an ordinary folder open.
    pub(super) fn reuse_open_directory(&mut self,index:usize,file:&LocatedFile,dest:fm_settings::workspace_policy::OpenTarget,cx:&mut Context<Self>)->bool {
        use fm_settings::workspace_policy::OpenTarget;
        let p=&self.preferences.read(cx).prefs;
        let plain=crate::folder_view_memory::options(p,Some(file.path.as_path()));
        let ready=|t:&crate::Tab|t.kind==TabKind::Directory&&!t.sleeping&&!t.unavailable&&!t.relocating
            &&t.pending_navigation.is_none()&&t.pending_tab_admission.is_none()&&t.navigation_frame.is_none()
            &&t.session.directory==file.path&&t.root_file.as_ref()==Some(file)
            &&reusable_pin_projection(t.directory_projection_current(),t.view.as_ref().map(|v|&v.state),
                p.view.default_recursive||t.recursive==Some(true),special_saved_panes(t.panes.restore.as_ref())||special_saved_panes(t.panes.saved.as_ref())||
                t.panes.model.geometry.layout!=crate::workspace_host::pane_geometry::Layout::Single,&t.options,&plain);
        if matches!(dest,OpenTarget::CurrentTab) {return ready(&self.tabs[index]);}
        if !matches!(dest,OpenTarget::NewTab) {return false;}
        let Some(i)=self.tabs.iter().position(ready) else{return false;};
        self.activate_page_host(self.tabs[i].session.id,cx)
    }
    pub(super) fn navigate_parent(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.space_content(cx) {
            page.update(cx, |s, cx| s.up(cx));
            return;
        }
        let tab = &self.tabs[self.active];
        match crate::navigation_shortcuts::parent_target(
            &tab.session.directory, tab.kind == TabKind::Directory, tab.navigation_frame.is_some(),
        ) {
            crate::navigation_shortcuts::ParentTarget::Stay => {},
            crate::navigation_shortcuts::ParentTarget::Home => self.open_home_page(cx),
            crate::navigation_shortcuts::ParentTarget::Directory(parent) => {
                let child=self.parent_return_selection(self.active,&parent,false);
                if self.open_pinned_path(self.active, &parent, child.clone(), cx) { return; }
                // Up is new navigation, but reuses this parent's own presentation.
                let saved=self.tabs[self.active].back.iter().rev().find(|saved|
                    saved.directory.path==parent && saved.options.query.is_none()
                    && saved.options.search.is_none() && !saved.sleeping).cloned();
                #[cfg(feature="experimental-compact-index")]
                if self.experimental_active(cx){self.experimental_navigate_with(self.active,parent,None,saved,true,None,child,cx);return;}
                self.navigate_configured_with_identity(self.active,parent,saved,true,None,child,cx);
            },
        }
    }

    // Capture only a verified current root, never the passive previous frame.
    fn parent_return_selection(&self,index:usize,target:&std::path::Path,forward:bool)->Option<LocatedFile>{
        let tab=&self.tabs[index];
        if tab.navigation_frame.is_some() || tab.kind!=TabKind::Directory {return None;}
        tab.root_file.as_ref().filter(|file|file.path==tab.session.directory
            && crate::navigation_shortcuts::return_selects_child(&file.path,target,forward)).cloned()
    }
    pub(super) fn restore_input_child(&mut self,index:usize,child:Option<LocatedFile>){
        if child.is_some() && index == self.active { self.restore_list_focus = true; }
        self.restore_returned_child(index,child.clone());
        self.tabs[index].sibling_reveal=self.tabs[index].directory_ticket.zip(child);
    }
    pub(crate) fn restore_admitted_input(&mut self, index: usize, input: fm_application::input_path::Target) {
        if input.selected.is_none() { return; }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_attach_input(index, &input) { return; }
        self.restore_input_child(index, input.selected);
    }
    pub(super) fn restore_returned_child(&mut self,index:usize,child:Option<LocatedFile>){
        let Some(child)=child else{return;};
        let tab=&mut self.tabs[index];
        if tab.options.query.is_some()||tab.options.search.is_some(){return;}
        // Restore the parent's view first. Only selection is superseded below;
        // revoking memory here also discards its scroll and expansion state.
        tab.sibling_restore=tab.directory_ticket.map(|ticket|(ticket,child));
    }

    pub(super) fn focus_address(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.remote_drawer_is_active(cx) {
            self.begin_remote_address_edit(window, cx);
            return;
        }
        let inline_edit = self.workspace_policy.inline_rename.is_some()
            || self.workspace_policy.inline_create.is_some();
        // On a dedicated global tab, the address slot is its own query, not path_input.
        // Never retarget Quick, interrupt an inline edit/IME, submit, or overwrite the draft.
        if self.is_primary && self.tabs[self.active].kind == TabKind::Search {
            if inline_edit || self.tabs[self.active].sleeping { return; }
            let Some(page) = self.tabs[self.active].search_page.as_ref() else { return; };
            let editor = page.editor.read(cx);
            let query = editor.visible_query(cx);
            if query.read(cx).buffer.marked.is_some()
                || (editor.body_view().is_none() && editor.panel().read(cx).composing(cx)) { return; }
            query.update(cx, |input, cx| {
                input.buffer.selection = 0..input.buffer.text.len();
                input.buffer.anchor = 0;
                cx.notify();
            });
            window.focus(&query.read(cx).focus);
            return;
        }
        let input = self.path_input.read(cx);
        if self.tabs[self.active].space_page.is_some() && !inline_edit
            && !input.focus.is_focused(window) && input.buffer.marked.is_none()
        {
            self.reset_address_input(cx);
        }
        let input = self.path_input.read(cx);
        let selection = crate::navigation_shortcuts::address_selection(
            self.tabs[self.active].kind.has_address(), inline_edit || input.buffer.marked.is_some(),
            &input.buffer.text,
        );
        let Some(selection) = selection else { return; };
        self.path_input.update(cx, |input, cx| {
            input.buffer.selection = selection;
            input.buffer.anchor = 0;
            cx.notify();
        });
        window.focus(&self.path_input.read(cx).focus);
        cx.notify();
    }

    pub(crate) fn address_directory(&self, cx: &App) -> PathBuf {
        let tab = &self.tabs[self.active];
        tab.space_page.as_ref().and_then(|p| p.read(cx).directory())
            .map_or_else(|| tab.session.directory.clone(), |d| d.path)
    }

    pub(super) fn reset_address_input(&self, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let text = crate::typed_navigation::AddressPage::of(tab.kind)
            .map_or_else(|| self.address_directory(cx).display().to_string(), |page| page.caption().into());
        let end = text.len();
        self.path_input.update(cx, |input, cx| {
            input.buffer = fm_contracts::TextBuffer { text, selection: end..end, anchor: end, ..Default::default() };
            input.validation_error = None;
            cx.notify();
        });
    }

    pub(super) fn cancel_address_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.path_input.read(cx).focus.is_focused(window) {
            return false;
        }
        let session = self.tabs[self.active].session.id;
        self.operations.update(cx, |hub, _| hub.navigation_intents.navigated(session));
        self.reset_address_input(cx);
        window.focus(&self.focus);
        cx.notify();
        true
    }

    pub(super) fn initialize_navigation(&mut self, restore_tabs: bool, cx: &mut Context<Self>) {
        if self.workspace.is_some() { return; }
        let prefs = &self.preferences.read(cx).prefs;
        let nav = if self.is_primary { &prefs.navigation } else { &prefs.search_navigation };
        // Keep a snapshot only of the tabs we will restore. The closed list is
        // converted directly from the live preferences before any pin updates.
        let restore = (restore_tabs && nav.initialized && !nav.tabs.is_empty())
            .then(|| (nav.tabs.clone(), nav.active));
        let limit = prefs.workspace.navigation.recent_closed_limit;
        let closed = (limit > 0).then(|| nav.closed.iter()
            .skip(nav.closed.len().saturating_sub(limit))
            .map(crate::tab_lifecycle::ClosedTab::from_saved)
            .collect());
        if self.is_primary && !nav.initialized && nav.pins.is_empty()
            && nav.bookmarks.as_ref().is_none_or(Vec::is_empty) {
            let mut pins = Vec::new();
            for (id, label, path) in [
                (1, fm_settings::localization::tr("收件目录"), self.root.join("inbox")),
                (2, fm_settings::localization::tr("操作目标"), self.target.clone()),
            ] {
                if let Ok(directory) = fm_platform_windows::locate(&path) {
                    pins.push(Pin {
                        id,
                        label: label.into(),
                        target: fm_settings::BookmarkTarget::Local { directory },
                        unavailable: None,
                        default_folder: None,
                        custom_label: false,
                    });
                }
            }
            self.preferences.update(cx, |s, cx| {
                s.change(
                    |p| {
                        p.navigation.initialized = true;
                        p.navigation.pins = pins;
                    },
                    cx,
                )
            });
        }
        let previous_closed=if restore_tabs{Some(std::mem::take(&mut self.closed_tabs))}else{None};
        if let Some(closed) = closed { self.closed_tabs = closed; }
        if let Some((tabs, active)) = restore {
            // Admit the whole saved batch before releasing even one existing actor.
            if let Err(error)=self.preflight_tab_snapshot(tabs.clone(),cx){if let Some(old)=previous_closed{self.closed_tabs=old;}self.operation_error(error,cx);return;}
            let mut replacement=Vec::new();
            if replacement.try_reserve(tabs.len()).is_err(){if let Some(old)=previous_closed{self.closed_tabs=old;}self.operation_error("Not enough memory to restore tabs; existing pages retained".into(),cx);return;}
            let previous_active=self.active;
            let previous=std::mem::replace(&mut self.tabs,replacement);self.active=0;
            for saved in &tabs {
                self.insert_tab_saved_record(saved.directory.path.clone(),
                    if saved.page_kind==fm_settings::SavedPageKind::Search{TabKind::Search}else{TabKind::Directory},Some(saved),true,cx);
            }
            let normalized=self.tabs.iter().enumerate().map(|(i,_)|self.saved_tab(i)).collect::<Option<Vec<_>>>();
            let check=normalized.ok_or_else(||"Restored record is incomplete".to_string()).and_then(|records|self.preflight_tab_snapshot(records,cx));
            if let Err(error)=check {
                self.tabs=previous;self.active=previous_active;if let Some(old)=previous_closed{self.closed_tabs=old;}self.operation_error(error,cx);return;
            }
            for t in previous {t.task.cancel();let _=self.directories.client.send(DirectoryCommand::Close(t.session.id));}
            // All logical records survive global actor refusal. Start reads only now.
            for (i,saved) in tabs.iter().enumerate(){self.start_inserted_tab_io(i,Some(saved),cx);}
            self.active = active.min(self.tabs.len() - 1);
            self.resume_tab(self.active, cx);
            if crate::record_enabled() {
                record(serde_json::json!({"event":"workspace_restored","primary":self.is_primary,"tabs":tabs,"active":self.active}));
            }
        }
    }
    pub(crate) fn active_folder_view<'a>(&self, cx: &'a App)
        -> std::borrow::Cow<'a, fm_settings::view_preferences::ViewPreferences> {
        if let Some(picker) = &self.picker_session {
            return std::borrow::Cow::Borrowed(picker.view.read(cx));
        }
        crate::folder_view_memory::view(&self.preferences.read(cx).prefs,
            self.tabs[self.active].folder_view_path(self.is_primary))
    }

    pub(crate) fn change_folder_view(
        &mut self, edit: impl FnOnce(&mut fm_settings::view_preferences::ViewPreferences),
        cx: &mut Context<Self>,
    ) {
        if let Some(picker) = &self.picker_session {
            picker.view.update(cx, |view, _| edit(view));
            cx.notify();
            return;
        }
        let path = self.tabs[self.active].folder_view_path(self.is_primary).map(std::path::Path::to_owned);
        self.preferences.update(cx, |state, cx| {
            let mut proposed = state.prefs.clone();
            match crate::folder_view_memory::change_view(&mut proposed, path.as_deref(), edit) {
                Ok(()) => state.change(|prefs| *prefs = proposed, cx),
                Err(error) => { state.notice = error; cx.notify(); }
            }
        });
    }

    pub(crate) fn persist_active_directory_sort(&mut self,cx:&mut Context<Self>){
        use crate::folder_view_memory as memory;
        let t=&self.tabs[self.active];
        if !self.is_primary || t.kind!=TabKind::Directory || t.options.query.is_some() || t.options.search.is_some()
            || t.sleeping || t.unavailable || t.relocating || t.navigation_frame.is_some() {return;}
        let Some(root)=t.root_file.as_ref().filter(|root|root.path==t.session.directory) else{return;};
        if !t.view.as_ref().is_some_and(|v|t.directory_ticket==Some(v.ticket)&&v.root_file.as_ref()==Some(root)){return;}
        let path=root.path.clone();let sort=memory::Sort::read(&t.options);
        self.preferences.update(cx,move |state,cx|{
            let mut proposed=state.prefs.clone();
            match memory::remember_sort(&mut proposed,&path,sort){
                Ok(())=>state.change(|p|*p=proposed,cx),
                Err(error)=>{state.notice=error;cx.notify();}
            }
        });
    }
    pub(super) fn install_saved(&mut self, i: usize, saved: &SavedTab) {
        let restored = for_current_window(saved, self.picker_active_file_patterns());
        let saved = restored.as_ref();
        let show_hidden=self.applied_preferences.show_hidden;
        let prefs=&self.applied_preferences;
        let sort=(self.is_primary && saved.page_kind==fm_settings::SavedPageKind::Directory
            && saved.options.query.is_none() && saved.options.search.is_none()
            && prefs.sort.has_memory())
            .then(||prefs.sort.folder_sort(&saved.directory.path));
        let default_recursive=self.is_primary && self.applied_preferences.default_recursive;
        let t = &mut self.tabs[i];
        if let Some(panes)=&saved.panes {
            t.panes.restore=Some(panes.clone());
            t.panes.saved=Some(panes.clone());
        }
        t.options = saved.options.clone();
        t.options.show_hidden=show_hidden;
        if let Some(sort)=sort {sort.apply(&mut t.options);}

        t.query_generation = u64::from(t.options.query.is_some());
        t.depth = saved.depth;
        let has_memory=saved.view.as_ref().is_some_and(|v|v.key.is_some());
        (t.recursive,t.initial_recursive_depth)=crate::recursive_defaults::initial(default_recursive,saved.recursive,has_memory,saved.depth);
        t.sleeping = saved.sleeping;
        t.navigation_expected = saved.directory.id;
        t.root_file = saved.directory.located();
        t.unavailable = saved.unavailable.is_some();
        if saved.directory.id.is_none() {
            t.session.state = LoadState::Failed(
                saved
                    .unavailable
                    .clone()
                    .unwrap_or_else(|| fm_settings::localization::tr("根身份尚未确认，待重试").into()),
            );
        }
        t.search_scope = match saved.scope {
            fm_settings::SearchScope::Directory => SearchScope::Directory,
            fm_settings::SearchScope::Subtree => SearchScope::Subtree,
            fm_settings::SearchScope::Global => SearchScope::Global,
        };
        self.install_view_reference(i, saved);
    }
    pub(super) fn saved_tab(&self, i: usize) -> Option<SavedTab> {
        self.tabs[i].pending_tab_admission.is_none().then(|| self.navigation_record(i, true)).flatten()
    }

    pub(crate) fn saved_folder_tab(&self, i: usize) -> Option<SavedTab> {
        let tab = self.tabs.get(i)?;
        (tab.kind == TabKind::Directory && tab.pending_tab_admission.is_none())
            .then(|| self.navigation_record(i, false)).flatten()
    }

    /// Count unconfirmed directory tabs against the same budget without publishing them.
    pub(crate) fn admission_records(&self) -> Vec<SavedTab> {
        (0..self.tabs.len()).filter_map(|i| self.navigation_record(i, true)).collect()
    }

    fn navigation_record(&self, i: usize, include_panes: bool) -> Option<SavedTab> {
        let t = &self.tabs[i];
        if !matches!(t.kind,TabKind::Directory|TabKind::Search) {
            return None;
        }
        Some(SavedTab {
            page_kind: if t.kind==TabKind::Search {fm_settings::SavedPageKind::Search}else{fm_settings::SavedPageKind::Directory},
            pinned: t.top_pinned,
            custom_title: if include_panes { t.custom_title.clone() } else { None },
            panes: (include_panes && t.kind == TabKind::Directory).then(|| t.panes.saved.clone()).flatten(),
            directory: fm_contracts::SavedRoot {
                id: t.root_file.as_ref().map(|f| f.id).or(t.navigation_expected),
                path: t.session.directory.clone(),
            },
            options: t.options.clone(),
            scope: match t.search_scope {
                SearchScope::Directory => fm_settings::SearchScope::Directory,
                SearchScope::Subtree => fm_settings::SearchScope::Subtree,
                SearchScope::Global => fm_settings::SearchScope::Global,
            },
            depth: t.depth,
            recursive: t.recursive,
            sleeping: t.sleeping,
            view: t.view_reference.clone(),
            unavailable: match &t.session.state {
                LoadState::Failed(e) => Some(e.chars().take(512).collect()),
                _ if t.root_file.is_none() => Some(fm_settings::localization::tr("目录身份尚未确认，待重试").into()),
                _ => None,
            },
            back: t.back.iter().map(SavedTab::point).collect(),
            forward: t.forward.iter().map(SavedTab::point).collect(),
        })
    }
    pub(super) fn checkpoint_workspace(&mut self, cx: &mut Context<Self>) {
        self.persist_workspace_state(SaveReason::Maintenance, cx);
    }

    pub(super) fn persist_workspace(&mut self, cx: &mut Context<Self>) {
        self.persist_workspace_state(SaveReason::Explicit, cx);
    }

    pub(super) fn persist_workspace_after_tab_close(&mut self, cx: &mut Context<Self>) {
        self.persist_workspace_state(SaveReason::TabClosed, cx);
    }

    fn persist_workspace_state(&mut self, reason: SaveReason, cx: &mut Context<Self>) {
        // Pickers share the primary browser's preferences, never its tab session.
        if self.is_picker() { return; }
        let _timing=fm_contracts::directory_timing::Span::new("ui_workspace_snapshot_queue",std::path::Path::new(""));
        if crate::workspace_host::persist_pane_owner(self,cx) { return; }
        // New hosts stay in memory until persistence and GC support keyed windows.
        if self.workspace.is_some() { return; }
        crate::workspace_host::snapshot_panes(self,cx);
        let indexes = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.pending_tab_admission.is_none() && t.options.index_directory.is_none()
                && matches!(t.kind,TabKind::Directory|TabKind::Search))
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let Some(saved) = indexes
            .iter()
            .map(|i| self.saved_tab(*i))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        if saved.is_empty() && (reason != SaveReason::TabClosed || self.tabs.iter().any(|tab| tab.pending_tab_admission.is_some())) {
            return;
        }
        let session = if matches!(self.tabs[self.active].kind,TabKind::Directory|TabKind::Search) {
            self.tabs[self.active].session.id
        } else {
            self.settings_return_session
                .unwrap_or(self.tabs[self.active].session.id)
        };
        let active = indexes
            .iter()
            .position(|i| self.tabs[*i].session.id == session)
            .unwrap_or(0);
        let primary = self.is_primary;
        let old = if primary {
            &self.preferences.read(cx).prefs.navigation
        } else {
            &self.preferences.read(cx).prefs.search_navigation
        };
        if old.tabs == saved && self.closed_history_matches(&old.closed) {
            if old.active == active {
                self.tab_checkpoint = None;
                self.bind_initial_navigation_publications(cx);
                return;
            }
            if reason == SaveReason::Maintenance && self.session_closing.is_none()
                && !self.navigation_close_publication_pending()
                && TabCheckpoint::waiting(&mut self.tab_checkpoint, session, Instant::now())
            {
                return;
            }
        }
        self.tab_checkpoint = None;
        let snapshot = match self.fitted_navigation(saved, self.saved_closed_tabs(), active, cx) {
            Ok(snapshot) => snapshot,
            Err(error) => { self.operation_error(error, cx); return; }
        };
        self.preferences.update(cx, |s, cx| s.save_workspace(snapshot, primary, cx));
        record(
            serde_json::json!({"event":"workspace_changed","primary":self.is_primary,"sessions":indexes.iter().map(|i|self.tabs[*i].session.id).collect::<Vec<_>>(),"active":active}),
        );
        self.bind_initial_navigation_publications(cx);
    }
    pub(super) fn new_navigation_tab(&mut self, cx: &mut Context<Self>) {
        self.create_home_tab(cx);
    }
    pub(super) fn move_tab(&mut self, session: u64, before: u64, cx: &mut Context<Self>) {
        let Some((from, to)) = fm_settings::tab_move_indices(&self.tabs, session, Some(before), |tab| tab.session.id)
        else {
            return;
        };
        let active = self.tabs[self.active].session.id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self
            .tabs
            .iter()
            .position(|t| t.session.id == active)
            .unwrap();
        self.accessibility_epoch += 1;
        self.update_path(cx);
        record(
            serde_json::json!({"event":"tabs_reordered","sessions":self.tabs.iter().map(|t|t.session.id).collect::<Vec<_>>(),"active_session":active}),
        );
        cx.notify();
    }
    pub(super) fn shift_tab(&mut self, right: bool, cx: &mut Context<Self>) {
        let target = if right {
            self.active.checked_add(1).filter(|i| *i < self.tabs.len())
        } else {
            self.active.checked_sub(1)
        };
        if let Some(i) = target {
            self.move_tab(
                self.tabs[self.active].session.id,
                self.tabs[i].session.id,
                cx,
            );
        }
    }

    pub(crate) fn shift_tab_from_focus(&mut self, right: bool, window: &Window, cx: &mut Context<Self>) {
        if !crate::workspace_host::shift_focused_folder_tab(self, right, window, cx) {
            self.shift_tab(right, cx);
        }
    }
    // History follows the latest requested point, even while its predecessor is
    // retained on screen. The retained frame is never a history cursor.
    fn navigation_point(&self, index: usize) -> Option<SavedTab> {
        self.tabs[index].pending_navigation.as_ref()
            .filter(|saved| saved.directory.path == self.tabs[index].session.directory)
            .cloned()
            .map(|mut saved| {
                // The pending point owns the destination identity, not later
                // user presentation choices made after its first View arrived.
                saved.recursive = self.tabs[index].recursive;
                saved.depth = self.tabs[index].depth;
                saved
            })
            .or_else(|| self.saved_tab(index).map(|saved| saved.navigation_only()))
    }
    pub(super) fn remember_return_viewport(&mut self,index:usize) {
        let tab=&mut self.tabs[index];
        if tab.navigation_frame.is_some() || tab.options.query.is_some() || tab.options.search.is_some() {return;}
        let Some(live)=tab.live_anchor() else{return;};
        let Some(root)=tab.root_file.clone().filter(|root|path_key(&root.path)==path_key(&tab.session.directory)) else{return;};
        let snapshot=crate::ReturnViewport {root:root.clone(),top:live.top,
            anchor:tab.cache.get(&live.top).map(|row|row.entry.file.clone()),
            ratio:(live.fractional_offset/tab.geometry.band_height).clamp(0.,0.999999)};
        tab.return_viewports.retain(|saved|saved.root.path!=root.path);
        tab.return_viewports.push(snapshot);
        if tab.return_viewports.len()>HISTORY_LIMIT {tab.return_viewports.remove(0);}
    }
    pub(super) fn queue_history_viewport(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        if tab.sleeping || tab.unavailable || tab.options.query.is_some() || tab.options.search.is_some() {
            return;
        }
        tab.history_viewport = tab.directory_ticket.zip(tab.root_file.as_ref().and_then(|root|
            tab.return_viewports.iter().rfind(|saved| saved.root == *root).cloned()));
    }

    pub(super) fn poll_history_viewport(&mut self, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[self.active];
        let Some((ticket, saved)) = &tab.history_viewport else { return; };
        if tab.directory_ticket != Some(*ticket) || !tab.session.accepts(*ticket) || tab.query_generation != 0
            || matches!(tab.session.state, LoadState::Failed(_) | LoadState::Cancelled) {
            tab.history_viewport = None;
            return;
        }
        if !tab.directory_projection_current() || !tab.memory_loaded || tab.memory_pending.is_some()
            || tab.scroll_restore.is_some() || tab.restored_viewport_pending()
            || tab.sibling_restore.is_some() || tab.sibling_restore_ack.is_some() || tab.sibling_restore_wait_view {
            return;
        }
        // The normal actor and saved selection finish first. Let the freshly
        // measured viewport own the live offset without changing selection.
        let Some(view) = tab.view.as_ref() else { return; };
        if !matches!(view.state, LoadState::Complete | LoadState::Empty | LoadState::Partial(_)) {
            return;
        }
        if view.root_file.as_ref() != Some(&saved.root) || view.rows == 0 {
            tab.history_viewport = None;
            return;
        }
        let base = tab.scroll.0.borrow().base_handle.clone();
        let g = tab.geometry;
        if f32::from(base.bounds().size.height) <= 0. || !g.band_height.is_finite() || g.band_height <= 0. {
            return;
        }
        let rank = saved.anchor.as_ref().and_then(|file|
            tab.cache.iter().find_map(|(rank, row)| (row.entry.file == *file).then_some(*rank)))
            .unwrap_or(saved.top).min(view.rows - 1);
        let y = g.offset_for(rank, saved.ratio).min(f32::from(base.max_offset().height).max(0.));
        let x = g.horizontal_offset_for(rank).min(f32::from(tab.horizontal.max_offset().width).max(0.));
        tab.history_viewport = None;
        tab.restored_viewport = None;
        base.set_offset(gpui::point(base.offset().x, px(-y)));
        if g.kind == crate::views::LayoutKind::List {
            tab.horizontal.set_offset(gpui::point(px(-x), tab.horizontal.offset().y));
        }
        cx.notify();
    }

    pub(super) fn remember_navigation(&mut self, index: usize) {
        self.remember_return_viewport(index);
        let _timing=fm_contracts::directory_timing::Span::new("ui_navigation_history_snapshot",&self.tabs[index].session.directory);
        if let Some(saved) = self.navigation_point(index) {
            let t = &mut self.tabs[index];
            if t.back.last() != Some(&saved) {
                t.back.push(saved);
            }
            if t.back.len() > HISTORY_LIMIT {
                t.back.remove(0);
            }
            t.forward.clear();
        }
    }
    pub(super) fn history(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(page) = self.space_content(cx) {
            page.update(cx, |s, cx| s.travel(forward, cx));
            return;
        }
        let tab = &self.tabs[self.active];
        if tab.kind != TabKind::Directory { return; }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx) {
            // This route already commits history only after owner admission.
            self.commit_history(forward, cx);
            return;
        }
        let history = if forward { &tab.forward } else { &tab.back };
        let Some(saved) = history.last().cloned() else { return; };
        if saved.sleeping || saved.options.query.is_some() || saved.options.search.is_some() {
            self.commit_history(forward, cx);
            return;
        }
        let source = (tab.session.id, tab.directory_ticket, tab.session.directory.clone());
        let request = next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(source.0, request));
        let destination = saved.directory.path.clone();
        let check = cx.background_executor().spawn(async move {
            fm_application::activation_directory(&destination)
        });
        cx.spawn(async move |host, cx| {
            let result = check.await;
            let _ = host.update(cx, |s, cx| {
                if !s.operations.read(cx).navigation_intents.current(source.0, request) { return; }
                s.operations.update(cx, |hub, _| hub.navigation_intents.submitted(source.0, request));
                let tab = &s.tabs[s.active];
                let history = if forward { &tab.forward } else { &tab.back };
                if s.session_closing.is_some() || tab.kind != TabKind::Directory
                    || tab.session.id != source.0 || tab.directory_ticket != source.1
                    || tab.session.directory != source.2 || history.last() != Some(&saved) {
                    return;
                }
                // Keep the current directory, selection and history intact if
                // the stored destination is missing or now names another object.
                match result {
                    Ok(file) if Some(file.id) == saved.directory.id => s.commit_history(forward, cx),
                    Ok(_) => s.operation_error(fm_settings::localization::tr(
                        "\u{5386}\u{53f2}\u{76ee}\u{5f55}\u{8eab}\u{4efd}\u{5df2}\u{53d8}\u{66f4}\u{ff0c}\u{5df2}\u{4fdd}\u{7559}\u{5f53}\u{524d}\u{76ee}\u{5f55}").into(), cx),
                    Err(error) => s.operation_error(error, cx),
                }
            });
        }).detach();
    }

    fn commit_history(&mut self, forward: bool, cx: &mut Context<Self>) {
        let i = self.active;
        if self.tabs[i].kind != TabKind::Directory {
            return;
        }
        self.remember_return_viewport(i);
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx){
            let before=match serde_json::to_vec(&(&self.tabs[i].back,&self.tabs[i].forward)){Ok(v)=>v,Err(e)=>{self.operation_error(e.to_string(),cx);return}};
            let mut back=self.tabs[i].back.clone();let mut ahead=self.tabs[i].forward.clone();
            let saved=if forward{ahead.pop()}else{back.pop()};let Some(saved)=saved else{return};
            if let Some(current)=self.navigation_point(i){let opposite=if forward{&mut back}else{&mut ahead};opposite.push(current);if opposite.len()>HISTORY_LIMIT{opposite.remove(0);}}
            let history=crate::experimental_browser::HistoryCommit{before,back,forward:ahead};
            let child=self.parent_return_selection(i,&saved.directory.path,forward);
            self.experimental_navigate_with(i,saved.directory.path.clone(),saved.directory.id,Some(saved),false,Some(history),child,cx);return;
        }
        let current = self.navigation_point(i);
        let destination = if forward {
            self.tabs[i].forward.pop()
        } else {
            self.tabs[i].back.pop()
        };
        let Some(saved) = destination else {
            return;
        };
        if let Some(current) = current {
            let opposite = if forward {
                &mut self.tabs[i].back
            } else {
                &mut self.tabs[i].forward
            };
            opposite.push(current);
            if opposite.len() > HISTORY_LIMIT {
                opposite.remove(0);
            }
        }
        let child=self.parent_return_selection(i,&saved.directory.path,forward);
        self.navigate_configured_with_identity(
            i,
            saved.directory.path.clone(),
            Some(saved.clone()),
            false,
            None,
            child,
            cx,
        );
        self.queue_history_viewport(i);
        record(
            serde_json::json!({"event":"history_navigated","session":self.tabs[i].session.id,"forward":forward,"directory":saved.directory,"back":self.tabs[i].back.len(),"ahead":self.tabs[i].forward.len()}),
        );
    }
    pub(super) fn pin_current(&mut self, cx: &mut Context<Self>) {
        self.reference_current(fm_settings::bookmarks::Surface::Sidebar,cx);
    }
    fn pick_pinned_folder(&mut self, cx: &mut Context<Self>) {
        if self.functionality.pin_picker || !self.preferences.read(cx).sidebar_writable() { return; }
        self.functionality.pin_picker = true;
        cx.notify();
        let picker = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false, prompt: Some(fm_settings::localization::tr("选择要固定的文件夹").into()),
        }, cx);
        let worker = cx.background_executor().clone();
        cx.spawn(async move |host, cx| {
            let picked = match picker.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                _ => None,
            };
            let command = if let Some(path) = picked {
                Some(worker.spawn(async move {
                    fm_platform_windows::inspect(&path).map_err(|error| error.to_string()).and_then(|entry| {
                        if !entry.is_dir { return Err(fm_settings::localization::tr("请选择一个文件夹").into()); }
                        let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
                            .chars().filter(|c| !c.is_control()).take(64).collect();
                        Ok(fm_settings::bookmarks::Command::Add { directory: entry.file, label })
                    })
                }).await)
            } else { None };
            let _ = host.update(cx, |host, cx| {
                host.functionality.pin_picker = false;
                if let Some(command) = command {
                    match command {
                        Ok(command) => { host.apply_bookmark(command, cx); }
                        Err(error) => host.operation_error(error, cx),
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn open_pin(&mut self, id: u64, cx: &mut Context<Self>) {
        self.open_reference(fm_settings::bookmarks::Surface::Sidebar,id,cx);
    }
    pub(super) fn open_reference(&mut self, surface: fm_settings::bookmarks::Surface, id:u64, cx:&mut Context<Self>) {
        if self.session_closing.is_some() { return; }
        let Some(pin) = self
            .preferences
            .read(cx)
            .prefs
            .navigation
            .references(surface)
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return;
        };
        let kind = self.tabs[self.active].kind;
        let manager = kind == TabKind::Settings && surface == fm_settings::bookmarks::Surface::Bar
            && self.settings_category(cx) == crate::settings_tab::category::Category::Bookmarks.index();
        if !manager && !matches!(kind, TabKind::Directory | TabKind::Home | TabKind::Search | TabKind::Recycle) { return; }
        if surface == fm_settings::bookmarks::Surface::Sidebar { self.selected_pin = Some(id); }
        let explicit = manager.then_some(fm_settings::workspace_policy::OpenTarget::NewTab);
        if let Some(url) = pin.website() {
            if fm_settings::bookmarks::valid_website(url) { cx.open_url(url); }
            return;
        }
        let Some(expected) = pin.location().cloned() else { return; };
        let available = pin.unavailable.is_none();
        let cached_kind = available.then(|| self.cached_reference_kind(&expected)).flatten();
        record(serde_json::json!({"event":"directory_reference_clicked","session":self.tabs[self.active].session.id,
            "reference":id,"surface":format!("{surface:?}"),"available":available,"cached_directory":cached_kind}));
        let default_folder = pin.default_folder.filter(|_| self.is_primary);
        if fm_contracts::directory_timing::enabled() {
            fm_contracts::directory_timing::emit("ui_reference_open", &expected.path,
                serde_json::json!({"surface": if surface == fm_settings::bookmarks::Surface::Sidebar { "sidebar" } else { "bookmark" },
                    "cached_folder":cached_kind,"known_folder":default_folder.is_some()}));
        }
        if default_folder.is_none() {
            match cached_kind {
                Some(true) => {
                    self.route_verified_directory(self.active, expected, explicit, cx);
                    return;
                }
                Some(false) => {
                    self.open_reference_with_shell(expected, cx);
                    return;
                }
                None if !available => {
                    self.open_reference_with_shell(expected, cx);
                    return;
                }
                None => {}
            }
        }
        let tab = &self.tabs[self.active];
        let (session, ticket, task) = (tab.session.id, tab.directory_ticket, tab.task.clone());
        let request = next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(session, request));
        cx.notify();
        let probe = (available && cached_kind.is_none())
            .then(|| self.probe_reference_kind(&expected, true, cx));
        let resolved = cx.background_executor().spawn(async move {
            let redirected = default_folder.and_then(|folder| {
                let path = crate::known_folder_labels::current_path(folder).ok()?;
                (!available || fm_contracts::path_key(&path) != fm_contracts::path_key(&expected.path))
                    .then_some(path)
            });
            let directory = redirected.is_none() && available && if let Some(probe) = probe {
                probe.wait().await == Some(true)
            } else {
                cached_kind == Some(true)
            };
            (expected, redirected, directory)
        });
        cx.spawn(async move |host, cx| {
            let (file, redirected, directory) = resolved.await;
            let _ = host.update(cx, |browser, cx| {
                if !browser.operations.read(cx).navigation_intents.current(session, request) {
                    record(serde_json::json!({"event":"directory_reference_superseded","session":session,"request":request}));
                    return;
                }
                browser.operations.update(cx, |hub, _| hub.navigation_intents.submitted(session, request));
                let active = &browser.tabs[browser.active];
                if browser.session_closing.is_some() || task.is_cancelled()
                    || active.session.id != session || active.directory_ticket != ticket || active.kind != kind
                    || !browser.preferences.read(cx).prefs.navigation.references(surface).contains(&pin)
                {
                    return;
                }
                if let Some(path) = redirected {
                    if kind == TabKind::Recycle { browser.open_address_directory(path, None, cx); }
                    else { browser.navigate(path, cx); }
                } else if directory {
                    browser.route_verified_directory(browser.active, file, explicit, cx);
                } else {
                    browser.open_reference_with_shell(file, cx);
                }
            });
        }).detach();
    }
    fn open_reference_with_shell(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if self.session_closing.is_some() {
            return;
        }
        let request = SystemRequest {
            schema: SYSTEM_COMMAND_SCHEMA,
            id: next(),
            origin: CommandOrigin::Sidebar,
            session: self.tabs[self.active].session.id,
            command: SystemCommand::Open,
            files: vec![file],
        };
        self.operations
            .update(cx, |h, cx| h.system(request, self.native_handle, cx));
        cx.notify();
    }
    pub(super) fn unpin(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_pin {
            self.apply_bookmark(fm_settings::bookmarks::Command::Remove(id), cx);
        }
    }
    pub(super) fn rename_pin(&mut self, cx: &mut Context<Self>) {
        let Some(pin) = self
            .selected_pin
            .and_then(|id| {
                self.preferences
                    .read(cx)
                    .prefs
                    .navigation
                    .pins
                    .iter()
                    .find(|p| p.id == id)
            })
            .cloned()
        else {
            self.operation_error(fm_settings::localization::tr("请先选择一个固定目录").into(), cx);
            return;
        };
        self.pin_edit = Some(pin.id);
        self.pin_name.update(cx, |i, cx| {
            i.buffer.text = crate::known_folder_labels::pin_caption(&pin).to_owned();
            i.buffer.selection = 0..i.buffer.text.len();
            cx.notify();
        });
        cx.notify();
    }
    pub(super) fn submit_pin_name(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.pin_edit else { return; };
        let label = self.pin_name.read(cx).buffer.text.trim().to_owned();
        if self.rename_reference(fm_settings::bookmarks::Surface::Sidebar, id, label, cx) {
            self.pin_edit = None; cx.notify();
        }
    }
    pub(super) fn move_pin(&mut self, id: u64, before: u64, cx: &mut Context<Self>) {
        self.apply_bookmark(fm_settings::bookmarks::Command::MoveBefore { id, before }, cx);
    }
    pub(super) fn shift_pin(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_pin {
            self.apply_bookmark(fm_settings::bookmarks::Command::Shift { id, down }, cx);
        }
    }
    pub(super) fn drop_on_pin(&mut self, id: u64, files: &FileDrag, _modifiers: Modifiers, cx: &mut Context<Self>) {
        self.drop_reference_internal(fm_settings::bookmarks::Surface::Sidebar,files,Some(id),cx);
    }
    pub(super) fn external_on_pin(&mut self, id: u64, files: &ExternalPaths, cx: &mut Context<Self>) {
        self.drop_reference_external(fm_settings::bookmarks::Surface::Sidebar,files,Some(id),cx);
    }
    pub(super) fn render_pins(
        &mut self,
        compact: bool,
        sidebar_width: f32,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::sidebar::presentation::{PIN_GRID_GAP, PIN_TILE_ICON, pin_grid_columns, pin_tile_body};
        let t = self.theme.read(cx).clone();
        let density=if compact {crate::chrome_ui::Density::Rail} else {crate::chrome_ui::Density::Full};
        let enabled = self.preferences.read(cx).sidebar_writable() && !self.functionality.pin_picker;
        let label = fm_settings::localization::tr("添加固定文件夹");
        let focus = self.semantic_focus(62412, cx).tab_stop(true);
        let key_focus = focus.clone();
        let add = crate::chrome_ui::sidebar_heading_action("pin-add", crate::ui_catalog::Glyph::Add, label, &t)
            .track_focus(&focus)
            .on_click(cx.listener(|host, event: &ClickEvent, _, cx| {
                if !event.is_keyboard() { host.pick_pinned_folder(cx); }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |host, event: &KeyDownEvent, window, cx| {
                if key_focus.is_focused(window) && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                    if !event.is_held { host.pick_pinned_folder(cx); }
                    cx.stop_propagation();
                }
            }));
        let add = semantic::element(add, 62412, 1, fm_platform_windows::accessibility::Role::Button, label,
            Some(semantic::Route::Button { key: "pin-add", run: std::rc::Rc::new(|host, cx| host.pick_pinned_folder(cx)) }),
            Some(focus), frame).disabled(!enabled);
        let mut list=div().id("pin-reference-drop").flex().flex_col()
            .child(self.sidebar_group_heading(fm_settings::sidebar::Group::Pins,fm_settings::localization::tr("已固定"),crate::ui_catalog::Glyph::Pin.into(),
                Some(add.into_any_element()),density,frame,cx));
        if self.sidebar_collapsed(fm_settings::sidebar::Group::Pins,cx) {return list.into_any_element();}
        let pins: std::rc::Rc<[Pin]> = self.preferences.read(cx).prefs.navigation.pins.as_slice().into();
        let order=pins.iter().map(|pin|pin.id).collect::<Vec<_>>();
        let active_path = self.is_primary.then(|| fm_contracts::path_key(&self.tabs[self.active].session.directory));
        let grid = !compact && self.preferences.read(cx).prefs.workspace.pinned_grid;
        let columns = pin_grid_columns(sidebar_width, t.details_font_size);
        let surface = fm_settings::bookmarks::Surface::Sidebar;
        let make_row = || div().w_full().min_w_0().flex().flex_none().gap(px(PIN_GRID_GAP));
        let mut grid_row = make_row();
        for (index, pin) in pins.iter().enumerate() {
            let id = pin.id;
            let node = 6000 + id;
            let focus = self.semantic_focus(node, cx).tab_stop(true);
            let click_focus = focus.clone();
            let key_focus = focus.clone();
            let selected = active_path.as_ref().map_or(self.selected_pin == Some(id), |path|
                pin.location().is_some_and(|file| *path == fm_contracts::path_key(&file.path)));
            let caption = crate::known_folder_labels::pin_caption(pin);
            let label = if pin.unavailable.is_some() {
                fm_settings::localization::format("{} · 不可用", &[("0", caption.to_owned())])
            } else {
                caption.to_owned()
            };
            let drag = PinDrag {
                source:cx.entity_id(),
                surface: fm_settings::bookmarks::Surface::Sidebar,
                id, original: pins.clone(),
                label: caption.to_owned(),
                directory: self.reference_directory_kind(pin, cx),
                theme: self.theme.clone(),
            };
            let body = if grid {
                let target = pin.location().map(|file| file.path.to_string_lossy().into_owned())
                    .or_else(|| pin.website().map(str::to_owned));
                let hint = target.filter(|path| path != &label)
                    .map_or_else(|| label.clone(), |path| format!("{label}\n{path}"));
                pin_tile_body(("pinned", id), label.clone(), hint,
                    self.reference_icon_sized(pin, PIN_TILE_ICON, cx), selected, &t)
            } else {
                crate::sidebar::presentation::item_body(("pinned", id), label.clone(),
                    self.reference_icon(pin, cx), density, &t)
                    .when(t.explorer && !compact && !selected, |d| d.child(
                        ui_style::glyph(crate::ui_catalog::Glyph::Pin, 13., t.muted).opacity(0.66)))
            };
            let row = semantic::element(
                body
                    // The outer complete row owns the only hover fill, including sibling actions.
                    .track_focus(&focus)
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if event.is_keyboard() || event.click_count() == 1 {
                            w.focus(&click_focus);
                            s.click_reference(fm_settings::bookmarks::Surface::Sidebar, id, event.modifiers(), cx);
                        }
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                        if !event.modifiers.modified() {
                            s.open_reference_in_tab(fm_settings::bookmarks::Surface::Sidebar, id, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,_,cx|{
                        s.show_reference_menu(fm_settings::bookmarks::Surface::Sidebar, id, e.position, cx);
                        cx.stop_propagation();
                    }))
                    .on_action(cx.listener(move |s, _: &crate::PropertiesSelected, _, cx| {
                        s.show_reference_properties(fm_settings::bookmarks::Surface::Sidebar, id, cx);
                        cx.stop_propagation();
                    }))
                    .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                        if key_focus.is_focused(w) {
                            s.handle_reference_menu_key(fm_settings::bookmarks::Surface::Sidebar, id, node, e, w, cx);
                        }
                    }))
                    .on_drag(drag, |d: &PinDrag, _, _, cx| pin_drag_view(d,cx)),
                node,
                1,
                fm_platform_windows::accessibility::Role::Button,
                label,
                Some(semantic::Route::Pinned(id)),
                Some(focus),
                frame,
            ).sidebar_row_focus();
            // Grid tiles use the whole hit target for opening and the context menu.
            // Only list rows have a separate action button.
            let item=div().id(("pinned-item",id)).relative().flex().items_center().w_full().min_w_0()
                .when(pin_source_placeholder(cx.entity_id(),fm_settings::bookmarks::Surface::Sidebar,id,cx), |d| {
                    d.opacity(if self.functionality.insertion.borrow().source_lifted(1,id) { 0. } else { 0.35 })
                })
                .rounded(px(crate::sidebar::presentation::metrics(&t).radius))
                .when(selected, |d| d.bg(ui_style::surface(&t, ui_style::explorer::sidebar_selection(&t))))
                .when(selected && t.explorer && !grid, |d| d.child(div().absolute().left_0()
                    .top(relative(0.24)).h(relative(0.52)).w(px(3.)).rounded_full().bg(rgb(t.accent))))
                .hover(|d| d.bg(if selected && t.explorer {
                    ui_style::surface(&t, ui_style::explorer::sidebar_selection(&t))
                } else {
                    ui_style::role_surface(&t, if selected {ui_style::SurfaceRole::FileSelectedHover}
                        else {ui_style::SurfaceRole::FileHover})
                }))
                .child(div().flex_1().min_w(px(if compact {28.}else{0.})).child(row))
                .when(!grid && self.is_primary && selected, |d| d.child(div()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |s,_,_,_| s.selected_pin = Some(id)))
                    .child(self.render_pin_tools_button(compact, cx))));
            let item=if let Some((generation,before,_))=self.functionality.pin_drop_motion.as_ref()
                .filter(|(_,before,expected)|!grid && crate::host_functionality::reference_feedback::sidebar_motion_matches(before,expected,&order)) {
                let pitch=crate::navigation_drop::pin_row_pitch(&t);
                let shift=crate::navigation_drop::pin_shift(before,&order,id);
                let offset=crate::navigation_drop::pin_motion_offset(shift,pitch,0.);
                if offset.abs()>0.5 && !t.reduce_motion && t.animation_ms>0 {
                    item.with_animation(("pin-drop-shift",generation.wrapping_mul(1_000_001).wrapping_add(id)),
                        Animation::new(std::time::Duration::from_millis(u64::from(t.animation_ms.min(160)))),
                        move|d,p|d.top(px(crate::navigation_drop::pin_motion_offset(shift,pitch,p)))).into_any_element()
                }else{item.into_any_element()}
            }else{item.into_any_element()};
            let slot = self.reference_drop_slot(surface, Some(id), cx);
            let item = self.reference_drop_item(surface, Some(id), item, cx);
            if grid {
                grid_row = grid_row.child(div().flex_1().min_w_0().flex().flex_col().child(slot).child(item));
                let used = index % columns + 1;
                if used == columns || index + 1 == pins.len() {
                    // Keep the last row aligned with the previous rows.
                    for _ in used..columns {
                        grid_row = grid_row.child(div().flex_1().min_w_0());
                    }
                    // Leave widths and click targets unchanged during a drag.
                    let first = index + 1 - used;
                    if let Some(overlay) = self.pin_grid_insert_overlay(&order[first..], columns, cx) {
                        grid_row = grid_row.relative().child(overlay);
                    }
                    list = list.child(grid_row);
                    grid_row = make_row();
                }
            } else {
                list = list.child(slot).child(item);
            }
        }

        if pins.is_empty() {
            // Keep a usable target for dropping the first folder.
            let empty = div().w_full().min_h(px(t.font_size * 1.8)).into_any_element();
            list = list.child(self.reference_drop_item(surface, None, empty, cx));
        } else if !grid {
            list = list.child(self.reference_drop_slot(surface, None, cx));
        }
        if self.selected_pin.is_some() && !self.is_primary {
            list = list.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(self.button("pin-rename", fm_settings::localization::tr("改名"), |s, cx| s.rename_pin(cx), cx))
                    .child(self.button("pin-remove", fm_settings::localization::tr("取消固定"), |s, cx| s.unpin(cx), cx))
                    .child(self.button("pin-up", fm_settings::localization::tr("上移"), |s, cx| s.shift_pin(false, cx), cx))
                    .child(self.button("pin-down", fm_settings::localization::tr("下移"), |s, cx| s.shift_pin(true, cx), cx)),
            );
        }
        if self.pin_edit.is_some() {
            list = list
                .child(
                    semantic::element(
                        self.pin_name.clone(),
                        914,
                        1,
                        fm_platform_windows::accessibility::Role::TextInput,
                        fm_settings::localization::tr("固定目录名称"),
                        Some(semantic::Route::Input(semantic::InputKind::PinName)),
                        Some(self.pin_name.read(cx).focus.clone()),
                        frame,
                    )
                    .value(self.pin_name.read(cx).buffer.text.clone()),
                )
                .child(self.button("pin-apply", fm_settings::localization::tr("保存名称"), |s, cx| s.submit_pin_name(cx), cx))
                .child(self.button(
                    "pin-cancel",
                    fm_settings::localization::tr("取消改名"),
                    |s, cx| {
                        s.pin_edit = None;
                        cx.notify();
                    },
                    cx,
                ));
        }
        list.into_any_element()
    }
}

impl Browser {
    pub(crate) fn locate_captured_file(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if !self.is_primary {
            self.locate_quick_file(file, cx);
            return;
        }
        if self.session_closing.is_some() { return; }
        let tab = &self.tabs[self.active];
        let (session, ticket) = (tab.session.id, tab.directory_ticket);
        let request = next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(session, request));
        let probe = cx.background_executor().spawn(async move { fm_application::input_path::resolve_reveal(&file) });
        cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |s, cx| {
                let tab = &s.tabs[s.active];
                if s.session_closing.is_some() || tab.session.id != session || tab.directory_ticket != ticket
                    || !s.operations.read(cx).navigation_intents.current(session, request) { return; }
                s.operations.update(cx, |hub, _| hub.navigation_intents.submitted(session, request));
                match result {
                    Ok(target) => {
                        s.show_history = false;
                        s.close_chrome_menu();
                        s.navigate_input_target(s.active, target, cx);
                    }
                    Err(error) => s.operation_error(error, cx),
                }
            });
        }).detach();
    }

    pub(crate) fn submit_captured_system(&mut self, request: SystemRequest, cx: &mut Context<Self>) {
        if request.command != SystemCommand::Reveal {
            self.operations.update(cx, |hub, cx| hub.system(request, self.native_handle, cx));
            return;
        }
        if let Err(error) = request.validate() {
            self.operation_error(error, cx);
            return;
        }
        if let Some(file) = request.files.into_iter().next() { self.locate_captured_file(file, cx); }
    }
    pub(super) fn open_address_directory(
        &mut self, path: PathBuf, expected: Option<FileId>, cx: &mut Context<Self>,
    ) -> Option<usize> {
        let index = match self.add_tab_saved_expected(path, TabKind::Directory, None, expected, cx) {
            Ok(index) => index,
            Err(error) => {
                self.operation_error(error, cx);
                return None;
            }
        };
        self.activate_page_host(self.tabs[index].session.id, cx).then_some(index)
    }

    pub(crate) fn navigate_input_target(&mut self,index:usize,target:fm_application::input_path::Target,cx:&mut Context<Self>){
        if let Some(destination) = self.pinned_open_destination(index, &target.directory.path, cx) {
            self.open_from_pinned_tab(index, destination, target, cx);
            return;
        }
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx)&&self.experimental_attach_input(index,&target){return;}
        let tab = &self.tabs[index];
        if target.selected.is_some() && tab.kind == TabKind::Directory
            && tab.session.directory == target.directory.path && tab.directory_ticket.is_some()
            && !tab.sleeping && !tab.unavailable && !tab.relocating
            && (tab.root_file.as_ref() == Some(&target.directory) || tab.navigation_expected == Some(target.directory.id))
            && tab.options.query.is_none() && tab.options.search.is_none() && tab.options.filter.is_empty()
        {
            self.restore_input_child(index, target.selected);
            // There is no directory-open event to drive a same-folder reveal.
            self.poll_sibling_restore(cx);
            cx.notify();
            return;
        }
        let fm_application::input_path::Target{directory,selected}=target;
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx)&&self.tabs[index].kind==TabKind::Directory{
            self.experimental_navigate_with_reveal(index,directory.path,Some(directory.id),None,true,None,selected,true,cx);return;
        }
        let target_index = if matches!(self.tabs[index].kind, TabKind::Home | TabKind::Recycle | TabKind::Search | TabKind::Settings | TabKind::Space) {
            // Virtual pages retain their own tab state. The typed location opens
            // a normal browsing tab through the same identity-bound admission.
            let Some(index) = self.open_address_directory(directory.path.clone(), Some(directory.id), cx) else { return; };
            index
        } else {
            self.navigate_expected_at(index, directory.path.clone(), Some(directory.id), cx);
            index
        };
        #[cfg(feature="experimental-compact-index")]
        if self.experimental_active(cx)&&self.experimental_attach_input(target_index,&fm_application::input_path::Target{directory,selected:selected.clone()}){return;}
        self.restore_input_child(target_index,selected);
    }
    pub(crate) fn submit_address_path(&mut self, path: String, cx: &mut Context<Self>) {
        use crate::typed_navigation::{AddressPage, AddressTarget, address_target};
        let route = address_target(&path);
        self.path_input.update(cx, |input, cx| { input.validation_error = None; cx.notify(); });
        if let AddressTarget::Page(page) = route {
            let session = self.tabs[self.active].session.id;
            self.operations.update(cx, |hub, _| hub.navigation_intents.navigated(session));
            self.reset_address_input(cx);
            self.restore_list_focus = true;
            match page {
                AddressPage::Recycle => self.open_recycle_page(cx),
                AddressPage::Home => self.open_home_page(cx),
                AddressPage::Settings => self.open_settings(cx),
            }
            return;
        }
        let tab = &self.tabs[self.active];
        let (session, ticket, origin) = (tab.session.id, tab.directory_ticket, self.address_directory(cx));
        let base = if origin.is_absolute() { origin.clone() } else { self.root.clone() };
        let request = next();
        self.operations.update(cx, |hub, _| hub.navigation_intents.begin(session, request));
        let input = path.clone();
        let probe = cx.background_executor().spawn(async move {
            use fm_application::input_path;
            match route {
                AddressTarget::Known(folder) => {
                    let location = folder.resolve().map_err(|error| UiText::format(
                        "无法打开此位置：{error}", &[("error", error)]
                    ))?;
                    input_path::resolve_literal(&location)
                }
                AddressTarget::Path => input_path::resolve(std::path::Path::new(&input), &base),
                AddressTarget::UnknownShellLocation => Err(UiText::message("无法识别此系统位置")),
                AddressTarget::Page(_) => unreachable!("in-app locations are handled synchronously"),
            }
        });
        cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |s, cx| {
                if s.session_closing.is_some() || !s.operations.read(cx).navigation_intents.current(session, request) { return; }
                let current = s.tabs.get(s.active).is_some_and(|t|
                    t.session.id == session && t.directory_ticket == ticket && s.address_directory(cx) == origin);
                s.operations.update(cx, |hub, _| hub.navigation_intents.submitted(session, request));
                if !current || s.path_input.read(cx).buffer.text != path { return; }
                match result {
                    Ok(target) => {
                        if target.selected.is_none() && let Some(page) = s.space_content(cx)
                            && page.update(cx, |p, cx| p.breadcrumb(&target.directory.path, cx))
                        {
                            s.restore_list_focus = true;
                        } else {
                            s.navigate_input_target(s.active, target, cx)
                        }
                    }
                    Err(error) => s.path_input.update(cx, |input, cx| {
                        input.validation_error = Some((path, error));
                        cx.notify();
                    }),
                }
                cx.notify();
            });
        }).detach();
    }
}
