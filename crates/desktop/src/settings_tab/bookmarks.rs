use super::{appearance::{SettingsActionState, SettingsUi}, category::Category, management::Action};
use crate::{chrome_context::Menu, chrome_ui::Icon};
use crate::{Browser, TabKind, input, semantic, ui_catalog::Glyph, ui_style};
use fm_platform_windows::accessibility::Role;
use fm_settings::{bookmarks::{Command, Surface}, localization::tr};
use gpui::{prelude::*, *};

pub(super) fn matches_filter(query: &str, name: &str, path: &str) -> bool {
    query.is_empty() || name.to_lowercase().contains(query) || path.to_lowercase().contains(query)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Group { #[default] All, Bar, Folder(u64) }
impl Group {
    fn folder(self) -> Option<u64> {
        match self { Self::Folder(id) => Some(id), _ => None }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FolderAction { Create(Option<u64>), Rename(u64) }

#[derive(Clone)]
pub(crate) struct FolderEdit {
    action: FolderAction,
    input: Entity<input::Input>,
    focus_once: bool,
}

#[derive(Clone, Copy)]
enum MenuTarget {
    Background(Group),
    Category(Group),
    Bookmark(u64, Group),
}

fn visible_bookmark_groups<'a>(folders: &'a Folders, collapsed: &std::collections::BTreeSet<u64>)
    -> Vec<(Group, &'a str, usize, Option<u64>)> {
    fn append<'a>(folders: &'a Folders, parent: Option<u64>, depth: usize,
        collapsed: &std::collections::BTreeSet<u64>, out: &mut Vec<(Group, &'a str, usize, Option<u64>)>) {
        for (id, name) in folders.children(parent) {
            let branch = folders.children(Some(id)).next().is_some().then_some(id);
            out.push((Group::Folder(id), name, depth, branch));
            if branch.is_some() && !collapsed.contains(&id) { append(folders, Some(id), depth + 1, collapsed, out); }
        }
    }
    let branch = folders.children(None).next().is_some().then_some(0);
    let mut out = vec![(Group::All, tr("全部书签"), 0, None), (Group::Bar, tr("书签栏"), 0, branch)];
    if branch.is_some() && !collapsed.contains(&0) { append(folders, None, 1, collapsed, &mut out); }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FolderDrop { Before, Into, After }

pub(crate) use super::bookmark_folders::{BookmarkKey, Folders, Item as FolderItem, FOLDERS};
#[derive(Clone)]
struct BookmarkDrag {
    key:BookmarkKey,
    title:String,
    theme:fm_contracts::ThemeSnapshot,
}

struct BookmarkDropRow {
    key: BookmarkKey,
    index: usize,
    ancestors: Vec<u64>,
}

impl BookmarkDropRow {
    fn placement(&self, scroll: &ScrollHandle, source: BookmarkKey, pointer: Point<Pixels>) -> Option<FolderDrop> {
        if source == self.key || !scroll.bounds().contains(&pointer)
            || matches!(source, BookmarkKey::Folder(id) if self.ancestors.contains(&id)) {
            return None;
        }
        let mut bounds = scroll.bounds_for_item(self.index)?;
        bounds.origin = bounds.origin + scroll.offset();
        if !bounds.contains(&pointer) || bounds.size.height <= px(0.) { return None; }
        let fraction = f32::from(pointer.y - bounds.top()) / f32::from(bounds.size.height);
        Some(if matches!(self.key, BookmarkKey::Folder(_)) && (0.25..0.75).contains(&fraction) {
            FolderDrop::Into
        } else if fraction < 0.5 {
            FolderDrop::Before
        } else {
            FolderDrop::After
        })
    }
}

fn scroll_bookmark_edge(scroll: &ScrollHandle, pointer: Point<Pixels>) -> bool {
    let bounds = scroll.bounds();
    if !bounds.contains(&pointer) || scroll.max_offset().height <= px(0.) { return false; }
    let height = f32::from(bounds.size.height);
    let edge = (height * 0.25).min(30.);
    if edge <= 0. { return false; }
    let y = f32::from(pointer.y - bounds.top());
    let direction = (1. - y / edge).max(0.) - (1. - (height - y) / edge).max(0.);
    let current = scroll.offset();
    let next = (current.y + px(direction * 14.)).clamp(-scroll.max_offset().height, px(0.));
    if next == current.y { return false; }
    scroll.set_offset(point(current.x, next));
    true
}

struct BookmarkPreview {
    offset: Point<Pixels>,
    drag: BookmarkDrag,
}
impl Render for BookmarkPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::navigation::reference_drag_chip(&self.drag.title, &self.drag.theme, Some(self.offset))
    }
}
pub(crate) struct Edit {
    surface: Surface,
    id: u64,
    input: Entity<input::Input>,
    focus_once: bool,
}

impl Browser {
    fn select_bookmark_group(&self, page: &Entity<SettingsUi>, group: Group, cx: &mut Context<Self>) {
        let ancestry = group.folder().map(|id| Folders::read(&self.preferences.read(cx).prefs).ancestry(id));
        if page.read(cx).bookmark_group != group {
            self.settings_scroll(Category::Bookmarks.index(), cx).set_offset(point(px(0.), px(0.)));
        }
        page.update(cx, |ui, cx| {
            ui.bookmark_group = group;
            ui.bookmark_edit = None;
            ui.bookmark_folder_edit = None;
            ui.bookmark_selection.clear();
            if let Some(ancestry) = ancestry {
                ui.bookmark_collapsed.remove(&0);
                for id in ancestry { ui.bookmark_collapsed.remove(&id); }
            }
            cx.notify();
        });
    }

    fn edit_bookmark_folder(&mut self, page: &Entity<SettingsUi>, action: FolderAction, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() { return; }
        let title = match action {
            FolderAction::Create(_) => String::new(),
            FolderAction::Rename(id) => {
                let folders = Folders::read(&self.preferences.read(cx).prefs);
                let Some(title) = folders.names.get(&id) else { return; };
                title.clone()
            }
        };
        let field = cx.new(|cx| {
            let mut field = input::Input::new("书签文件夹名称", self.theme.clone(), cx);
            field.role = input::InputRole::SettingsControl;
            field.buffer.selection = 0..title.len();
            field.buffer.text = title;
            field
        });
        let owner = page.clone();
        cx.subscribe(&field, move |host, source, _: &input::Submitted, cx| {
            if owner.read(cx).bookmark_folder_edit.as_ref().is_some_and(|edit| edit.input == source) {
                host.finish_bookmark_folder(&owner, true, cx);
            }
        }).detach();
        self.settings_scroll(Category::Bookmarks.index(), cx).set_offset(point(px(0.), px(0.)));
        page.update(cx, |ui, cx| {
            ui.bookmark_edit = None;
            ui.bookmark_folder_edit = Some(FolderEdit { action, input: field, focus_once: true });
            cx.notify();
        });
    }

    fn finish_bookmark_folder(&mut self, page: &Entity<SettingsUi>, accept: bool, cx: &mut Context<Self>) {
        if accept {
            let Some(edit) = page.read(cx).bookmark_folder_edit.clone() else { return; };
            let field = edit.input.read(cx);
            if !self.preferences.read(cx).sidebar_writable() || field.buffer.marked.is_some() { return; }
            let label = field.buffer.text.clone();
            let Some(id) = self.update_named_bookmark_folder(edit.action, &label, cx) else { return; };
            if matches!(edit.action, FolderAction::Create(_)) {
                self.select_bookmark_group(page, Group::Folder(id), cx);
            }
        }
        page.update(cx, |ui, cx| {
            ui.bookmark_folder_edit = None;
            cx.notify();
        });
        cx.notify();
    }

    pub(crate) fn update_named_bookmark_folder(&mut self, action: FolderAction, name: &str,
        cx: &mut Context<Self>) -> Option<u64> {
        let mut folders = Folders::read(&self.preferences.read(cx).prefs);
        let result = match action {
            FolderAction::Create(parent) => folders.add(name, parent),
            FolderAction::Rename(id) => folders.rename(id, name).map(|()| id),
        };
        match result {
            Ok(id) => self.save_bookmark_folders(folders, cx).then_some(id),
            Err(error) => { self.operation_error(tr(error).into(), cx); None }
        }
    }

    fn save_bookmark_folders(&mut self, folders: Folders, cx: &mut Context<Self>) -> bool {
        if !self.preferences.read(cx).sidebar_writable() { return false; }
        let value = serde_json::json!(folders);
        let saved = self.preferences.update(cx, |state, cx| {
            state.change(|p| { p.extensions.insert(FOLDERS.into(), value.clone()); }, cx);
            state.prefs.extensions.get(FOLDERS)==Some(&value)
        });
        if saved {
            self.functionality.bookmark_save_revision = Some(self.preferences.read(cx).revision);
            self.accessibility_epoch += 1;
            cx.notify();
        }
        saved
    }

    pub(crate) fn remove_bookmark_folder(&mut self, id: u64, cx: &mut Context<Self>) {
        self.remove_managed_bookmarks(&[BookmarkKey::Folder(id)].into(), cx);
    }
    fn drop_bookmark_into(&mut self, drag: &BookmarkDrag, group: Group, cx: &mut Context<Self>) {
        self.move_bookmark_to_group(drag.key, group, cx);
    }

    fn move_bookmark_to_group(&mut self, key: BookmarkKey, group: Group, cx: &mut Context<Self>) {
        if group == Group::All { return; }
        match key {
            BookmarkKey::Bookmark(id) => self.place_bookmark(id, group.folder(), cx),
            BookmarkKey::Folder(id) => {
                let folders = Folders::read(&self.preferences.read(cx).prefs);
                if folders.parent(id) != group.folder() {
                    self.move_managed_bookmark_folder(folders, id, group.folder(), None, cx);
                }
            }
        }
    }

    fn move_managed_bookmark_folder(&mut self, mut folders: Folders, id: u64,
        parent: Option<u64>, before: Option<u64>, cx: &mut Context<Self>) {
        match folders.move_folder(id, parent, before) {
            Ok(true) => { self.save_bookmark_folders(folders, cx); }
            Ok(false) => {}
            Err(error) => self.operation_error(tr(error).into(), cx),
        }
    }

    fn drop_between_bookmarks(&mut self, source: BookmarkKey, target: BookmarkKey, placement: FolderDrop,
        cx: &mut Context<Self>) {
        if source == target { return; }
        if placement == FolderDrop::Into {
            if let BookmarkKey::Folder(id) = target {
                self.move_bookmark_to_group(source, Group::Folder(id), cx);
            }
            return;
        }
        let prefs = &self.preferences.read(cx).prefs;
        let bar = prefs.navigation.references(Surface::Bar);
        let mut folders = Folders::read(prefs);
        let parent = match target {
            BookmarkKey::Folder(id) if folders.names.contains_key(&id) => folders.parent(id),
            BookmarkKey::Bookmark(id) if bar.iter().any(|pin| pin.id == id) => folders.location(id),
            _ => return,
        };
        let moved = match source {
            BookmarkKey::Bookmark(id) => folders.assign(id, parent).map_err(|_| "书签文件夹已移除"),
            BookmarkKey::Folder(id) => {
                if !folders.names.contains_key(&id) { return; }
                if folders.parent(id) == parent { Ok(()) }
                else {
                    match folders.move_folder(id, parent, None) {
                        Ok(true) => Ok(()),
                        Ok(false) => return,
                        Err(error) => Err(error),
                    }
                }
            }
        };
        if let Err(error) = moved {
            self.operation_error(tr(error).into(), cx);
            return;
        }
        if folders.place_item(parent, bar, source, Some((target, placement == FolderDrop::After))) {
            self.save_bookmark_folders(folders, cx);
        }
    }

    fn managed_bookmark_drag_icon(
        &self, icon: AnyElement, page: &Entity<SettingsUi>, key: BookmarkKey,
        node: u64, title: &str, writable: bool, cx: &App,
    ) -> AnyElement {
        if !writable { return icon; }
        let theme = self.theme.read(cx).clone();
        let page = page.clone();
        let source = div().id(("managed-bookmark-drag-icon", node)).flex_none()
            .cursor(CursorStyle::OpenHand).child(icon)
            .on_drag(BookmarkDrag { key, title: title.to_owned(), theme }, move |drag, offset, _, cx| {
                page.update(cx, |ui, cx| { ui.bookmark_drag_key = Some(drag.key); cx.notify(); });
                cx.new(|_| BookmarkPreview { offset, drag: drag.clone() })
            });
        super::list_selection::control(source).into_any_element()
    }

    fn managed_bookmark_drop_target(&self, row: Stateful<Div>, page: &Entity<SettingsUi>, target: BookmarkDropRow,
        writable: bool, scroll: &ScrollHandle, pointer: Point<Pixels>, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = row.flex_none();
        if !writable { return row; }
        let theme = self.theme.read(cx).clone();
        let marker = if cx.has_active_drag() {
            page.read(cx).bookmark_drag_key.and_then(|source| target.placement(scroll, source, pointer))
        } else {
            None
        };
        let scroll = scroll.clone();
        row.relative()
            .when(marker == Some(FolderDrop::Into), |row| row.bg(rgb(theme.hover)))
            .when_some(marker.filter(|place| *place != FolderDrop::Into), |row, place| {
                row.child(div().absolute().left(px(8.)).right(px(8.)).h(px(2.)).rounded_full()
                    .bg(rgb(theme.accent)).when(place == FolderDrop::Before, |d| d.top_0())
                    .when(place == FolderDrop::After, |d| d.bottom_0()))
            })
            .on_drop(cx.listener(move |host, drag: &BookmarkDrag, window, cx| {
                if let Some(placement) = target.placement(&scroll, drag.key, window.mouse_position()) {
                    host.drop_between_bookmarks(drag.key, target.key, placement, cx);
                }
                cx.stop_propagation();
            }))
    }

    fn remove_managed_bookmarks(&mut self, selection: &std::collections::BTreeSet<BookmarkKey>,
        cx: &mut Context<Self>) -> bool {
        let mut candidate = self.preferences.read(cx).prefs.clone();
        let mut folders = Folders::read(&candidate);
        folders.remove_items(&mut candidate, selection)
            && self.commit_dropped_pins(Surface::Bar, candidate, None, cx)
    }

    fn remove_bookmarks_from_page(&mut self, page: &Entity<SettingsUi>,
        selection: &std::collections::BTreeSet<BookmarkKey>, cx: &mut Context<Self>) {
        let current = page.read(cx).bookmark_group;
        let ancestors = current.folder().map(|id| Folders::read(&self.preferences.read(cx).prefs).ancestry(id));
        if self.remove_managed_bookmarks(selection, cx) {
            let group = ancestors.map_or(current, |ancestors| {
                let remaining = Folders::read(&self.preferences.read(cx).prefs);
                ancestors.into_iter().rev().find(|id| remaining.names.contains_key(id))
                    .map_or(Group::Bar, Group::Folder)
            });
            self.select_bookmark_group(page, group, cx);
        }
    }

    pub(crate) fn place_bookmark(&mut self, id: u64, folder: Option<u64>, cx: &mut Context<Self>) {
        let prefs = &self.preferences.read(cx).prefs;
        if !prefs.navigation.references(Surface::Bar).iter().any(|bookmark| bookmark.id == id) {
            return;
        }
        let mut folders = Folders::read(prefs);
        if folders.location(id) == folder || folders.assign(id, folder).is_err() { return; }
        self.save_bookmark_folders(folders, cx);
        cx.notify();
    }

    pub(crate) fn open_bookmark_management(&mut self, cx: &mut Context<Self>) {
        self.open_settings_category(Category::Bookmarks.index(), cx);
    }

    fn choose_managed_bookmark(&mut self, page: Entity<SettingsUi>, destination: Group, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() || page.read(cx).bookmark_picker { return; }
        page.update(cx, |state, _| state.bookmark_picker = true);
        let owner = self.tabs[self.active].session.id;
        let prompt = crate::file_dialog::prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false, prompt: Some(tr("选择书签文件夹").into()),
        }, cx);
        let worker = cx.background_executor().clone();
        cx.spawn(async move |host, cx| {
            let selection = match prompt.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => paths.pop(),
                _ => None,
            };
            let command = match selection {
                Some(path) => Some(worker.spawn(async move {
                    let directory = std::fs::metadata(&path)
                        .ok().filter(|metadata| metadata.is_dir())
                        .and_then(|_| fm_platform_windows::locate(&path).ok())
                        .ok_or_else(|| tr("无法访问所选文件夹").to_owned())?;
                    let label = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
                        .chars().take(64).collect();
                    Ok::<_,String>(Command::Add { directory, label })
                }).await),
                None => None,
            };
            let _ = host.update(cx, |host,cx| {
                page.update(cx, |state,_| state.bookmark_picker=false);
                if host.tabs[host.active].session.id == owner && host.tabs[host.active].kind == TabKind::Settings
                    && host.settings_category(cx) == Category::Bookmarks.index() {
                    match command {
                        Some(Ok(command)) => { host.add_managed_bookmark(&page, destination, command, cx); }
                        Some(Err(error)) => host.operation_error(error, cx),
                        None => {}
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn add_managed_bookmark(&mut self, page: &Entity<SettingsUi>, group: Group, command: Command, cx: &mut Context<Self>) {
        let mut candidate = self.preferences.read(cx).prefs.clone();
        let before = candidate.navigation.references(Surface::Bar).len();
        let id = match candidate.reference_command(Surface::Bar, command) {
            Ok(fm_settings::bookmarks::Changed::Selected(id)) => id,
            Ok(_) => return,
            Err(error) => { self.operation_error(error, cx); return; }
        };
        let mut folders = Folders::read(&candidate);
        let group = if candidate.navigation.references(Surface::Bar).len() == before {
            folders.location(id).map_or(Group::Bar, Group::Folder)
        } else {
            if let Err(error) = folders.assign(id, group.folder()) {
                self.operation_error(error, cx);
                return;
            }
            folders.write(&mut candidate);
            if !self.commit_dropped_pins(Surface::Bar, candidate, Some(id), cx) { return; }
            group
        };
        self.select_bookmark_group(page, group, cx);
    }

    fn begin_bookmark_name(&mut self, page: Entity<SettingsUi>, surface: Surface, id: u64, cx: &mut Context<Self>) {
        if !self.preferences.read(cx).sidebar_writable() { return; }
        let Some(label) = self.preferences.read(cx).prefs.navigation.references(surface)
            .iter().find(|bookmark|bookmark.id==id)
            .map(|bookmark|crate::known_folder_labels::pin_caption(bookmark).to_owned()) else { return; };
        let theme = self.theme.clone();
        let input = cx.new(|cx| {
            let mut field = input::Input::new("书签名称", theme, cx);
            field.role = input::InputRole::SettingsControl;
            field.buffer.text = label;
            field.buffer.selection = 0..field.buffer.text.len();
            field.buffer.anchor = 0;
            field
        });
        page.update(cx, |state, _| {
            state.bookmark_folder_edit = None;
            state.bookmark_edit = Some(Edit { surface, id, input, focus_once: true });
        });
        cx.notify();
    }

    fn finish_bookmark_name(&mut self, page: &Entity<SettingsUi>, accept: bool, cx: &mut Context<Self>) {
        if accept {
            let Some(edit) = page.read(cx).bookmark_edit.as_ref() else { return; };
            let draft = edit.input.read(cx);
            if draft.buffer.marked.is_some() { return; }
            let id = edit.id;
            let label = draft.buffer.text.clone();
            if !self.rename_reference(edit.surface, id, label, cx) { return; }
        }
        page.update(cx, |state,_| state.bookmark_edit=None);
        cx.notify();
    }

    fn bookmark_management_menu(&mut self, target: MenuTarget, page: Entity<SettingsUi>,
        position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.preferences.read(cx);
        let writable = state.sidebar_writable();
        let folders = Folders::read(&state.prefs);
        let bar = state.prefs.navigation.references(Surface::Bar);
        let mut menu = Menu::default();
        let group = match target {
            MenuTarget::Background(group) => group,
            MenuTarget::Category(group) => {
                if let Some(id) = group.folder().filter(|id| folders.names.contains_key(id)) {
                    let rename = page.clone();
                    menu.add(74603, tr("重命名文件夹"), Glyph::Rename.into(), writable, move |host, cx| {
                        host.edit_bookmark_folder(&rename, FolderAction::Rename(id), cx);
                    });
                    let removal = page.clone();
                    menu.add(74606, tr("删除书签文件夹"), Glyph::Close.into(), writable, move |host, cx| {
                        host.remove_bookmarks_from_page(&removal, &[BookmarkKey::Folder(id)].into(), cx);
                    });
                    menu.separator();
                }
                group
            }
            MenuTarget::Bookmark(id, displayed) => {
                let Some(bookmark) = bar.iter().find(|bookmark| bookmark.id == id) else { return; };
                let open = bookmark.unavailable.is_none();
                menu.add(74610, tr("打开"), Glyph::Open.into(), open, move |host, cx| {
                    host.open_reference(Surface::Bar, id, cx);
                });
                let rename = page.clone();
                menu.add(74611, tr("重命名书签"), Glyph::Rename.into(), writable, move |host, cx| {
                    host.begin_bookmark_name(rename.clone(), Surface::Bar, id, cx);
                });
                let path = bookmark.directory.path.to_string_lossy().into_owned();
                menu.add(74612, tr("复制路径"), Glyph::Copy.into(), true, move |_, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                });
                let location = folders.location(id);
                let mut destinations = Menu::default();
                for (index, destination) in std::iter::once(None).chain(folders.names.keys().copied().map(Some)).enumerate() {
                    let title = match destination {
                        None => tr("书签栏").to_owned(),
                        Some(folder) => folders.ancestry(folder).into_iter()
                            .filter_map(|id| folders.names.get(&id).map(String::as_str)).collect::<Vec<_>>().join(" / "),
                    };
                    destinations.add(74700+index as u64, &title, Glyph::Folder.into(),
                        writable && destination != location, move |host, cx| host.place_bookmark(id, destination, cx));
                }
                menu.submenu(74613, tr("移动到"), Glyph::Folder.into(), destinations);
                menu.add(74614, tr("移除书签"), Glyph::Close.into(), writable, move |host, cx| {
                    host.apply_reference(Surface::Bar, Command::Remove(id), cx);
                });
                menu.separator();
                if displayed == Group::All { location.map_or(Group::Bar, Group::Folder) } else { displayed }
            }
        };
        let create = page.clone();
        menu.add(74601, tr("新建书签文件夹"), Glyph::Add.into(), writable, move |host, cx| {
            host.edit_bookmark_folder(&create, FolderAction::Create(group.folder()), cx);
        });
        menu.add(74602, tr("添加文件夹为书签…"), Glyph::Folder.into(), writable, move |host, cx| {
            host.choose_managed_bookmark(page.clone(), group, cx);
        });
        menu.open(self, position, window, cx);
    }

    pub(crate) fn management_action(&self, node:u64, label:&str, icon:Glyph, enabled:bool,
        run:impl Fn(&mut Self,&mut Context<Self>)+'static, cx:&mut Context<Self>) -> AnyElement {
        let theme=self.theme.read(cx).clone();
        let hint=label.to_owned();
        let tooltip=theme.clone();
        let body=div().size(px(28.)).flex_none().flex().items_center().justify_center()
            .rounded(px(crate::ui_style::CornerRadii::new(&theme).control))
            .child(ui_style::glyph(icon,15.,theme.text));
        let button=self.settings_visual_action(node,label,Role::Button,SettingsActionState::Checked(false),enabled,body,run,cx);
        div().id(("management-action",node)).flex_none().child(button)
            .tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:hint.clone(),theme:tooltip.clone()}).into()).into_any_element()
    }

    pub(super) fn management_row_text(&self, name: &str, path: &str, cx: &App) -> Div {
        let theme = self.theme.read(cx);
        let design = self.settings_design(cx);
        div().flex_1().min_w_0().flex().flex_col().gap(px(1.))
            .child(div().min_w_0().w_full().font_weight(FontWeight::MEDIUM)
                .child(crate::ui_elided_label::label(name.to_owned(), design.field, crate::ui_elided_label::Elide::Tail)))
            .child(div().min_w_0().w_full().text_color(rgb(theme.muted))
                .child(crate::ui_elided_label::label(path.to_owned(), design.description, crate::ui_elided_label::Elide::Directory)))
    }

    pub(super) fn library_checkbox(&self, node: u64, title: &str, checked: bool, enabled: bool,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx);
        let mark = div().size(px(15.)).rounded(px(4.)).border_1()
            .border_color(rgb(if checked { theme.accent } else { theme.border }))
            .bg(rgb(if checked { theme.accent } else { theme.panel }))
            .flex().items_center().justify_center()
            .when(checked, |mark| mark.child(ui_style::glyph(Glyph::Check, 12., theme.on_accent)));
        let body = div().size(px(27.)).flex_none().flex().items_center().justify_center()
            .when(!enabled, |body| body.opacity(0.55)).child(mark);
        self.settings_visual_action(node, title, Role::CheckBox, SettingsActionState::Checked(checked), enabled, body, run, cx)
    }

    fn bookmark_row_checkbox(&self, node: u64, name: &str, key: BookmarkKey, checked: bool,
        writable: bool, page: &Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        let owner = page.clone();
        self.library_checkbox(node, &format!("{} {name}", tr("选中")), checked, writable, move |_, cx| {
            owner.update(cx, |ui, cx| {
                if !ui.bookmark_selection.remove(&key) { ui.bookmark_selection.insert(key); }
                cx.notify();
            });
        }, cx)
    }

    pub(super) fn library_scope_button(&self, node: u64, title: &str, count: usize, selected: bool, inset: f32,
        run: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx);
        let d = self.settings_design(cx);
        let body = ui_style::choice_card(theme, ui_style::ChoiceCardState { selected, enabled: true })
            .w_full().min_w_0().min_h(px(d.control_height - 4.)).flex_none().px(px(7.)).pl(px(7. + inset))
            .when(!selected, |body| body.border_color(transparent_black()).bg(transparent_black()))
            .rounded(px(ui_style::CornerRadii::new(theme).row)).flex().items_center().gap(px(4.))
            .child(div().flex_1().min_w_0().truncate().text_size(px(d.description)).child(title.to_owned()))
            .child(div().flex_none().text_size(px(d.description)).text_color(rgb(theme.muted)).child(count.to_string()));
        self.settings_visual_action(node, title, Role::RadioButton, SettingsActionState::Checked(selected), true, body, run, cx)
    }

    fn bookmark_tree_row(&self, page: &Entity<SettingsUi>, value: Group, label: &str, count: usize, depth: usize,
        branch: Option<u64>, selected: bool, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let radius = ui_style::CornerRadii::new(&theme).control;
        let node = (1u64 << 43) + 21_000 + match value {
            Group::All => 0, Group::Bar => 4, Group::Folder(id) => 8 + 4 * id,
        };
        let open = page.clone();
        let icon = match value {
            Group::All => Glyph::Pin.into(),
            Group::Bar => Glyph::Folder.into(),
            Group::Folder(_) => Icon::BookmarkFolder,
        };
        let hovered = ui_style::choice_tint(&theme, selected);
        let body = div().relative().min_w_0().w_full().h(px(design.control_height)).flex().items_center().gap(px(7.))
            .px(px(9.)).rounded(px(radius)).border_1().border_color(transparent_black())
            .hover(move |d| d.bg(hovered))
            .when(selected, |d| d.bg(ui_style::choice_tint(&theme, true))
                .child(div().absolute().left(px(1.)).top(px((design.control_height - 14.) / 2. - 1.))
                    .w(px(2.)).h(px(14.)).rounded_full().bg(rgb(theme.accent))))
            .child(icon.render(&theme, 16., if selected { theme.accent } else { theme.muted }))
            .child(div().flex_1().min_w_0().child(crate::ui_elided_label::label(
                label.to_owned(), design.description, crate::ui_elided_label::Elide::Tail)))
            .child(div().text_size(px(design.description)).text_color(rgb(theme.muted)).child(count.to_string()));
        let target = self.settings_visual_action(node, label, Role::RadioButton,
            SettingsActionState::Checked(selected), true, body, move |host, cx| {
                host.select_bookmark_group(&open, value, cx);
            }, cx);
        let trailing = branch.map(|id| {
            let folded = page.read(cx).bookmark_collapsed.contains(&id);
            let action = page.clone();
            self.management_action(node+1, &format!("{}{}", tr(if folded { "展开" } else { "折叠" }), label),
                if folded { Glyph::ChevronRight } else { Glyph::ChevronDown }, true, move |_, cx| {
                    action.update(cx, |ui, cx| {
                        if !ui.bookmark_collapsed.remove(&id) { ui.bookmark_collapsed.insert(id); }
                        cx.notify();
                    });
                }, cx)
        });
        let context = page.clone();
        let drag_page = page.clone();
        let hovered = theme.hover;
        let ancestors = value.folder().map_or_else(Vec::new, |id|
            Folders::read(&self.preferences.read(cx).prefs).ancestry(id));
        div().id(("bookmark-tree-row", node)).min_w_0().w_full().flex().items_center().flex_none()
            .pl(px((depth as f32 * 13.).min(78.)))
            .child(div().flex_1().min_w_0().child(target))
            .children(trailing)
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, w, cx| {
                host.bookmark_management_menu(MenuTarget::Category(value), context.clone(), e.position, w, cx);
                cx.stop_propagation();
            }))
            .when_some(value.folder().filter(|_| writable), |row, id| row
                .on_drag(BookmarkDrag { key: BookmarkKey::Folder(id), title: label.to_owned(), theme: theme.clone() },
                    move |drag, offset, _, cx| {
                        drag_page.update(cx, |ui, cx| { ui.bookmark_drag_key = Some(drag.key); cx.notify(); });
                        cx.new(|_| BookmarkPreview { offset, drag: drag.clone() })
                    }))
            .when(value != Group::All && writable, |row| row
                .drag_over::<BookmarkDrag>(move |row, drag, _, _| {
                    if matches!(drag.key, BookmarkKey::Folder(id) if ancestors.contains(&id)) { row }
                    else { row.rounded(px(radius)).bg(rgb(hovered)) }
                })
                .on_drop(cx.listener(move |host, drag: &BookmarkDrag, _, cx| {
                    host.drop_bookmark_into(drag, value, cx);
                    cx.stop_propagation();
                }))).into_any_element()
    }

    fn bookmark_folder_form(&self, edit: FolderEdit, page: &Entity<SettingsUi>, folders: &Folders, writable: bool,
        width: f32, window: &Window, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let owner = page.clone();
        let cancel = page.clone();
        let keyboard = page.clone();
        let focus = edit.input.read(cx).focus.clone();
        let key_focus = focus.clone();
        let value = edit.input.read(cx).buffer.text.clone();
        let title = match edit.action {
            FolderAction::Create(None) => tr("在书签栏新建文件夹").to_owned(),
            FolderAction::Create(Some(id)) => format!("在「{}」中新建文件夹",
                folders.names.get(&id).map_or(tr("书签文件夹"), String::as_str)),
            FolderAction::Rename(_) => tr("重命名书签文件夹").to_owned(),
        };
        let d = self.settings_design(cx);
        let submit = tr(if matches!(edit.action, FolderAction::Create(_)) { "新建" } else { "保存" });
        let cancel_label = tr("取消");
        let fields = self.settings_management_flow(width, [
            (220., semantic::element(edit.input.clone(), 85677, 1, Role::TextInput, tr("书签文件夹名称"),
                Some(semantic::Route::InputEntity(edit.input)), Some(focus), frame).value(value).into_any_element()),
            (self.settings_management_button_width(submit, Action::Primary, window, cx),
                self.settings_management_button(85678, submit, Action::Primary, writable,
                    move |host, cx| host.finish_bookmark_folder(&owner, true, cx), cx)),
            (self.settings_management_button_width(cancel_label, Action::Secondary, window, cx),
                self.settings_management_button(85679, cancel_label, Action::Secondary, true,
                    move |host, cx| host.finish_bookmark_folder(&cancel, false, cx), cx)),
        ], cx);
        div().id("bookmark-folder-form").flex().flex_col().gap(px(d.card_gap * 0.5)).pb(px(d.card_gap))
            .child(self.settings_subtitle(&title, cx))
            .child(fields)
            .capture_key_down(cx.listener(move |host, event: &KeyDownEvent, w, cx| {
                if key_focus.is_focused(w) && event.keystroke.key == "escape" {
                    host.finish_bookmark_folder(&keyboard, false, cx);
                    cx.stop_propagation();
                }
            })).into_any_element()
    }

    pub(crate) fn render_settings_bookmarks(&self, width: f32, page: Entity<SettingsUi>,
        results_scroll: &ScrollHandle, frame: &semantic::Frame, w: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use std::collections::BTreeSet;
        let theme = self.theme.read(cx).clone();
        let design = self.settings_design(cx);
        let state = self.preferences.read(cx);
        let writable = state.sidebar_writable();
        let visible = state.prefs.bookmark_bar_visible;
        let bar = state.prefs.navigation.references(Surface::Bar).to_vec();
        let folders=Folders::read(&state.prefs);
        let group = match page.read(cx).bookmark_group {
            Group::Folder(id) if !folders.names.contains_key(&id) => Group::Bar,
            value => value,
        };
        let collapsed = page.read(cx).bookmark_collapsed.clone();
        let folder_edit=page.read(cx).bookmark_folder_edit.clone();
        let selection = page.read(cx).bookmark_selection.clone();
        let filter = page.read(cx).bookmark_filter.clone();
        let query = filter.read(cx).buffer.text.trim().to_lowercase();
        let mut items = folders.items(group.folder(), &bar);
        if group == Group::All {
            items.extend(bar.iter().filter(|entry| folders.location(entry.id).is_some()).map(FolderItem::Bookmark));
        }
        items.retain(|item| match item {
            FolderItem::Folder(_, name) => matches_filter(&query, name, ""),
            FolderItem::Bookmark(pin) => matches_filter(&query, crate::known_folder_labels::pin_caption(pin), &pin.directory.path.to_string_lossy()),
        });
        let keys = items.iter().map(FolderItem::key).collect::<BTreeSet<_>>();
        let list = super::list_selection::List::new(page.clone(), keys.clone(),
            |ui| (&mut ui.bookmark_marquee, &mut ui.bookmark_selection), writable);
        let editing = folder_edit.is_some() || page.read(cx).bookmark_edit.is_some()
            || filter.read(cx).buffer.marked.is_some();
        let selected = keys.intersection(&selection).copied().collect::<BTreeSet<_>>();
        let count = keys.len();
        let selected_count = selected.len();
        let all = count > 0 && count == selected_count;
        let search = semantic::element(filter.clone(), 74203, 1, Role::TextInput, tr("搜索名称或路径"),
            Some(semantic::Route::InputEntity(filter.clone())), Some(filter.read(cx).focus.clone()), frame)
            .value(filter.read(cx).buffer.text.clone()).into_any_element();
        let picker = page.clone();
        let picking = page.read(cx).bookmark_picker;
        let new_folder=page.clone();
        let adding = Action::primary_when(folder_edit.is_none() && page.read(cx).bookmark_edit.is_none());
        let add_label = tr("添加文件夹为书签…");
        let folder_label = tr("新建书签文件夹");
        let display_label = tr("显示书签栏");
        let display = div().w_full().min_w_0().flex().items_center().gap(px(4.))
            .child(self.settings_labeled_toggle(74201, display_label, visible, writable, |host,cx| {
                let visible = host.preferences.read(cx).prefs.bookmark_bar_visible;
                host.apply_reference(Surface::Bar, Command::SetBarVisible(!visible), cx);
            },cx))
            .child(self.render_reference_save_status("bookmark-management-save",cx));
        let toolbar = self.settings_management_flow(width, [
            ((width * 0.32).clamp(160., 320.), search),
            (self.settings_management_button_width(add_label, adding, w, cx),
                self.settings_management_button(74200, add_label, adding, writable && !picking,
                    move |host, cx| host.choose_managed_bookmark(picker.clone(), group, cx), cx)),
            (self.settings_management_button_width(folder_label, Action::Secondary, w, cx),
                self.settings_management_button(74204, folder_label, Action::Secondary, writable, move |host, cx|
                    host.edit_bookmark_folder(&new_folder, FolderAction::Create(group.folder()), cx), cx)),
            (self.settings_management_toggle_width(display_label, w, cx) + 24., display.into_any_element()),
        ], cx);
        let timing = page.update(cx, |state,_| {
            if let Some(edit) = state.bookmark_folder_edit.as_mut() {
                return std::mem::take(&mut edit.focus_once).then(|| edit.input.clone());
            }
            state.bookmark_edit.as_mut().and_then(|edit| std::mem::take(&mut edit.focus_once).then(|| edit.input.clone()))
        });
        if let Some(field) = timing { w.focus(&field.read(cx).focus); }

        let label_width = [tr("全部书签"), tr("书签栏")].into_iter()
            .map(|text| self.settings_text_width(text, design.description, FontWeight::NORMAL, w, cx))
            .fold(0., f32::max);
        let rail_width = self.settings_collection_rail_width(width, label_width + 126. * design.text_scale, cx);
        let inner = design.panel(width - rail_width.map_or(0., |rail| rail + design.column_gap)).content;
        let rail_scroll = page.read(cx).bookmark_tree_scroll.clone();
        let rail_background = page.clone();
        let rail = self.settings_collection_scroll("managed-bookmark-tree", &rail_scroll).flex_auto().gap(px(3.))
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, window, cx| {
                host.bookmark_management_menu(MenuTarget::Background(Group::Bar), rail_background.clone(), e.position, window, cx);
                cx.stop_propagation();
            }))
            .children(visible_bookmark_groups(&folders, &collapsed).into_iter().map(|(value, label, depth, branch)| {
                let count = if value == Group::All { bar.len() + folders.children(None).count() }
                    else { bar.iter().filter(|bookmark| folders.location(bookmark.id) == value.folder()).count()
                        + folders.children(value.folder()).count() };
                self.bookmark_tree_row(&page, value, label, count, depth, branch, group == value, writable, cx)
            }));
        let groups = self.settings_collection_card("managed-bookmark-groups",
            self.settings_management_title(tr("书签分类"), cx), cx).child(rail);
        let pick = page.clone();
        let select_all = self.library_checkbox(85557, tr(if all { "取消全选" } else { "全选当前结果" }), all, writable && count > 0,
            move |_, cx| pick.update(cx, |ui, cx| {
                if all { ui.bookmark_selection.clear(); }
                else { ui.bookmark_selection = keys.clone(); }
                cx.notify();
            }), cx);
        let removal = page.clone();
        let remove_label = tr("移除选中项");
        let remove = self.settings_management_button(85558, remove_label, Action::Destructive, writable && selected_count > 0,
            move |host, cx| host.remove_bookmarks_from_page(&removal, &selected, cx), cx);
        let count_label = fm_settings::localization::format(
            if selected_count == 0 { "{count} 项" } else { "{count} 项 · 已选 {selected} 项" },
            &[("count", count.to_string()), ("selected", selected_count.to_string())]);
        let selection_tools = vec![
            (27., select_all),
            (self.settings_text_width(&count_label, design.description, FontWeight::NORMAL, w, cx),
                self.settings_note(&count_label, cx).into_any_element()),
            (self.settings_management_button_width(remove_label, Action::Destructive, w, cx), remove),
        ];
        let results_background = page.clone();
        let first_item = usize::from(folder_edit.is_some());
        let mut results = self.settings_collection_scroll("managed-bookmark-contents", results_scroll)
            .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, window, cx| {
                host.bookmark_management_menu(MenuTarget::Background(group), results_background.clone(), e.position, window, cx);
                cx.stop_propagation();
            }))
            .when_some(folder_edit, |panel, edit| panel.child(super::list_selection::control(
                self.bookmark_folder_form(edit, &page, &folders, writable, inner, w, frame, cx))));

        let dragging = cx.has_active_drag();
        if page.read(cx).bookmark_drag_key.is_some() {
            if dragging {
                let results_scroll = results_scroll.clone();
                w.on_next_frame(move |window, cx| {
                    let pointer = window.mouse_position();
                    if cx.has_active_drag() && (scroll_bookmark_edge(&results_scroll, pointer)
                        || scroll_bookmark_edge(&rail_scroll, pointer)) {
                        window.refresh();
                    }
                });
            } else {
                page.update(cx, |ui, _| ui.bookmark_drag_key = None);
            }
        }
        let pointer = w.mouse_position();
        for (index, item) in items.into_iter().enumerate() {
            let index = index + first_item;
            let bookmark = match item {
                FolderItem::Folder(id, name) => {
                    let key = BookmarkKey::Folder(id);
                    let checked = selection.contains(&key);
                    let go = page.clone();
                    let context = page.clone();
                    let value = Group::Folder(id);
                    let node = (1u64 << 43) + 4_200_000 + id;
                    let mark = super::list_selection::control(
                        self.bookmark_row_checkbox(node + 1_000_001, name, key, checked, writable, &page, cx));
                    let icon = self.managed_bookmark_drag_icon(
                        Icon::BookmarkFolder.render(&theme, 19., theme.accent).into_any_element(),
                        &page, key, node, name, writable, cx);
                    let label = div().w_full().min_w_0().flex().items_center().gap(px(design.card_gap / 2.))
                        .px(px(5.)).py(px(2.)).min_h(px(design.control_height))
                        .rounded(px(ui_style::CornerRadii::new(&theme).row))
                        .child(icon)
                        .child(div().flex_1().min_w_0().child(crate::ui_elided_label::label(
                            name.to_owned(), design.field, crate::ui_elided_label::Elide::Tail)))
                        .child(ui_style::glyph(Glyph::ChevronRight, 13., theme.muted));
                    let button = self.settings_visual_action(node, name, Role::Button,
                        SettingsActionState::Checked(false), true, label, move |host, cx| host.select_bookmark_group(&go, value, cx), cx);
                    let row = self.settings_management_row(checked, cx).id(("managed-child-folder", id))
                        .flex().items_center().gap(px(4.)).child(mark).child(div().flex_1().min_w_0().child(button))
                        .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, window, cx| {
                            host.bookmark_management_menu(MenuTarget::Category(value), context.clone(), event.position, window, cx);
                            cx.stop_propagation();
                        }));
                    let target = BookmarkDropRow { key, index, ancestors: folders.ancestry(id) };
                    results = results.child(list.row(key, self.managed_bookmark_drop_target(
                        row, &page, target, writable, results_scroll, pointer, cx)));
                    continue;
                }
                FolderItem::Bookmark(pin) => pin,
            };
            let surface = Surface::Bar;
            let id = bookmark.id;
            let key = BookmarkKey::Bookmark(id);
            let node = (1u64 << 44) + 71_000_000 + id * 10;
            let path = bookmark.directory.path.to_string_lossy().into_owned();
            let caption = crate::known_folder_labels::pin_caption(bookmark);
            let checked = selection.contains(&key);
            let mark = super::list_selection::control(
                self.bookmark_row_checkbox(node + 8, caption, key, checked, writable, &page, cx));
            let icon = self.reference_icon(bookmark, cx);
            let icon = self.managed_bookmark_drag_icon(icon, &page, key, node, caption, writable, cx);
            let path_hint=path.clone();
            let tooltip=theme.clone();
            let mut header=div().id(("managed-bookmark-path",node)).min_w_0().flex_1().flex().items_center().gap(px(design.card_gap / 2.))
                .child(icon)
                .child(self.management_row_text(caption, &path, cx))
                .tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:path_hint.clone(),theme:tooltip.clone()}).into());
            let mut row = self.settings_management_row(checked, cx).flex().flex_col().gap(px(4.));
            let active_edit = page.read(cx).bookmark_edit.as_ref().filter(|edit|edit.id==id && edit.surface==surface)
                .map(|edit|edit.input.clone());
            if let Some(field) = active_edit {
                let keyboard_page = page.clone();
                let keyboard = field.clone();
                let save = page.clone();
                let cancel = page.clone();
                let focus = field.read(cx).focus.clone();
                let value = field.read(cx).buffer.text.clone();
                let save_label = tr("保存");
                let cancel_label = tr("取消");
                let fields = self.settings_management_flow((inner - design.card_gap).max(1.), [
                    (220., semantic::element(
                        field.clone(),node+5,1,Role::TextInput,tr("书签名称"),
                        Some(semantic::Route::InputEntity(field)),Some(focus),frame).value(value).into_any_element()),
                    (self.settings_management_button_width(save_label, Action::Primary, w, cx),
                        self.settings_management_button(node+6,save_label,Action::Primary,writable,move|s,cx|s.finish_bookmark_name(&save,true,cx),cx)),
                    (self.settings_management_button_width(cancel_label, Action::Secondary, w, cx),
                        self.settings_management_button(node+7,cancel_label,Action::Secondary,true,move|s,cx|s.finish_bookmark_name(&cancel,false,cx),cx)),
                ], cx);
                row = row.child(div().flex().items_center().child(mark).child(header))
                    .child(super::list_selection::control(fields.id(("managed-bookmark-edit",node))
                    .capture_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx| {
                        if !keyboard.read(cx).focus.is_focused(w) || keyboard.read(cx).buffer.marked.is_some()
                            || e.keystroke.modifiers.modified() || e.is_held { return; }
                        match e.keystroke.key.as_str() {
                            "enter"=>s.finish_bookmark_name(&keyboard_page,true,cx),
                            "escape"=>s.finish_bookmark_name(&keyboard_page,false,cx),
                            _=>return,
                        }
                        cx.stop_propagation();
                    }))));
            } else {
                let focus=self.semantic_focus(node,cx);
                let can_open=bookmark.unavailable.is_none();
                header=header.track_focus(&focus).tab_stop(can_open)
                    .when(can_open,|row|row.cursor_pointer().on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{
                        if !e.is_keyboard(){s.open_reference(surface,id,cx);}
                    })).on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{
                        if matches!(e.keystroke.key.as_str(),"enter"|"space") {
                            s.open_reference(surface,id,cx);
                            cx.stop_propagation();
                        }
                    })));
                let contents = div().w_full().min_w_0().flex().items_center().gap(px(3.))
                    .child(mark).child(semantic::element(header,node,1,Role::Button,caption.to_owned(),
                        can_open.then(||semantic::Route::Button{key:"managed-bookmark-open",run:std::rc::Rc::new(move|s,cx|s.open_reference(surface,id,cx))}),
                        Some(focus),frame).disabled(!can_open));
                row = row.child(contents);
            }
            let context = page.clone();
            let ancestors = folders.location(id).map_or_else(Vec::new, |folder| folders.ancestry(folder));
            let row = row.id(("managed-bookmark-sort", node))
                .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, window, cx| {
                    host.bookmark_management_menu(MenuTarget::Bookmark(id, group), context.clone(), e.position, window, cx);
                    cx.stop_propagation();
                }));
            let target = BookmarkDropRow { key, index, ancestors };
            results = results.child(list.row(key, self.managed_bookmark_drop_target(
                row, &page, target, writable, results_scroll, pointer, cx)));
        }
        if count == 0 {
            let label = if !query.is_empty() { tr("没有匹配的书签") }
                else if group == Group::All { tr("暂无书签") } else { tr("空书签文件夹") };
            let drop_hover = theme.hover;
            let empty = div().id("managed-bookmarks-empty").py(px(design.card_gap))
                .child(self.settings_note(label, cx))
                .when(writable && query.is_empty() && group != Group::All, |row| {
                    row.drag_over::<BookmarkDrag>(move |style, _, _, _| style.bg(rgb(drop_hover)))
                        .on_drop(cx.listener(move |host, drag: &BookmarkDrag, _, cx| {
                            host.drop_bookmark_into(drag, group, cx);
                            cx.stop_propagation();
                        }))
                });
            results = results.child(empty);
        }
        let heading = match group { Group::All => tr("全部书签"), Group::Bar => tr("书签栏"),
            Group::Folder(id)=>folders.names.get(&id).map_or(tr("书签文件夹"),String::as_str) };
        let heading = self.settings_management_header(inner, self.settings_management_title(heading, cx), selection_tools, cx);
        let results = self.settings_collection_card("managed-bookmarks", heading, cx)
            .child(list.viewport(results, results_scroll, &theme));
        list.bind_shortcuts(editing, cx);
        div().w(px(width)).max_w_full().min_w_0().min_h_0().flex_1().flex().flex_col().gap(px(design.card_gap))
            .child(toolbar.flex_none())
            .child(self.settings_collection_panes(rail_width, groups, results, cx)).into_any_element()
    }
}
