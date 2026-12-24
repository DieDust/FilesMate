//! Transient insertion slots use GPUI's active-drag style lifecycle, not a saved
//! hover index. Leaving/cancelling removes the style; drop uses this same anchor.
use crate::*;
#[path="reference_drag_feedback.rs"] mod feedback;
use fm_settings::bookmarks::Surface;
use crate::navigation_drop::{ReferenceDropPreview, ReferenceDropTarget, reference_incoming_preview, reference_target_open};
use crate::settings_tab::bookmarks::BookmarkKey;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::{Arc, OnceLock}};

pub(crate) const BOOKMARK_SLOT_WIDTH: f32 = 7.;
pub(crate) const BOOKMARK_FOLDER_EDGE: f32 = 0.25;

pub(crate) type ReferenceKinds = Rc<RefCell<HashMap<(FileId, PathBuf), ReferenceKind>>>;

#[derive(Clone)]
pub(crate) enum ReferenceKind {
    Ready(Option<bool>),
    Pending {
        result: Arc<OnceLock<Option<bool>>>,
        complete: async_channel::Receiver<()>,
    },
}

impl ReferenceKind {
    pub(crate) fn value(&self) -> Option<bool> {
        match self {
            Self::Ready(value) => *value,
            Self::Pending { result, .. } => result.get().copied().flatten(),
        }
    }

    pub(crate) async fn wait(self) -> Option<bool> {
        if let Self::Pending { complete, .. } = &self {
            let _ = complete.recv().await;
        }
        self.value()
    }
}

impl Browser {
    pub(crate) fn reference_drop_slot(&self, surface: Surface, before: Option<u64>, cx: &mut Context<Self>) -> AnyElement {
        self.reference_drop_zone(surface, before, None, cx)
    }
    pub(crate) fn reference_drop_item(&self, surface: Surface, before: Option<u64>, item:AnyElement, cx: &mut Context<Self>) -> AnyElement {
        self.reference_drop_zone(surface, before, Some(item), cx)
    }

    pub(crate) fn bookmark_insert_edges(&self, key: BookmarkKey, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let portion = match key {
            BookmarkKey::Bookmark(_) => 0.5,
            BookmarkKey::Folder(_) => BOOKMARK_FOLDER_EDGE,
        };
        div().relative().flex_none().child(content)
            .children([false, true].map(|after| {
                let area = div().absolute().top_0().bottom_0().w(relative(portion))
                    .when(after, |d| d.right_0())
                    .when(!after, |d| d.left_0());
                self.bookmark_insert_target(area, Some((key, after)), after, cx)
            }))
            .into_any_element()
    }

    pub(crate) fn bookmark_insert_target(&self, area: Div, anchor: Option<(BookmarkKey, bool)>,
        right_edge: bool, cx: &mut Context<Self>) -> Div {
        use crate::host_collection::drag::DropDestination;
        let target = ReferenceDropTarget::Bar(anchor);
        let prefs = self.preferences.clone();
        let owner = cx.weak_entity();
        let accent = self.theme.read(cx).accent;
        area.border_color(transparent_black())
            .when(right_edge, |d| d.border_r_2())
            .when(!right_edge, |d| d.border_l_2())
            .can_drop(move |value, _, cx| {
                let Some(owner) = owner.upgrade() else { return false; };
                let host = owner.read(cx);
                let state = prefs.read(cx);
                if !state.sidebar_writable() || host.session_closing.is_some() || host.collection_busy(cx)
                    || host.pending_operations.len() >= 4 {
                    return false;
                }
                if let Some(drag) = value.downcast_ref::<FileDrag>() {
                    return drag.claim.valid() && match &drag.source {
                        FileDragSource::Collection(reference) => reference.preview_references(&prefs, Surface::Bar, cx)
                            != ReferenceDropPreview::Rejected,
                        FileDragSource::Space(_) | FileDragSource::Directory { .. } => (1..=DIRECTORY_OPERATION_LIMIT).contains(&drag.count),
                    };
                }
                value.downcast_ref::<ExternalPaths>().is_some_and(|paths| {
                    paths.move_transfer().is_none() && (1..=DIRECTORY_OPERATION_LIMIT).contains(&paths.paths().len())
                })
            })
            .drag_over::<FileDrag>(move |style, _, _, _| style.border_color(rgb(accent)))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(rgb(accent)))
            .on_drop(cx.listener(move |host, files: &FileDrag, _, cx| {
                host.receive_internal_drop(files, DropDestination::References(target), Modifiers::default(), cx);
            }))
            .on_drop(cx.listener(move |host, paths: &ExternalPaths, _, cx| {
                host.receive_external_drop(paths, DropDestination::References(target), Modifiers::default(), cx);
            }))
    }

    fn reference_drop_preview(
        &self, surface: Surface, before: Option<u64>, directory_item: bool,
        value: &dyn std::any::Any, cx: &App,
    ) -> ReferenceDropPreview {
        let state = self.preferences.read(cx);
        if directory_item && (value.is::<FileDrag>() || value.is::<ExternalPaths>()) {
            return if before.and_then(|id| self.reference_drop_directory(surface, id, cx)).is_some()
                && self.session_closing.is_none() && !self.collection_busy(cx) {
                ReferenceDropPreview::Ready
            } else { ReferenceDropPreview::Rejected };
        }
        if let Some(d) = value.downcast_ref::<navigation::PinDrag>() {
            return if state.sidebar_writable() && self.session_closing.is_none()
                && fm_settings::bookmarks::reorder_allowed(surface, d.surface, &d.original,
                    state.prefs.navigation.references(surface), d.id, before)
            { ReferenceDropPreview::Ready } else { ReferenceDropPreview::Rejected };
        }
        if surface == Surface::Bar || !reference_target_open(&state.prefs,surface,before,state.sidebar_writable(),
            self.session_closing.is_some() || self.collection_busy(cx) || self.pending_operations.len()>=4) {
            return ReferenceDropPreview::Rejected;
        }
        if let Some(d)=value.downcast_ref::<FileDrag>() {
            return match &d.source {
                FileDragSource::Collection(reference)=>reference.preview_references(&self.preferences,surface,cx),
                FileDragSource::Space(_)|FileDragSource::Directory{..}=>reference_incoming_preview(&state.prefs,surface,before,d.count,None),
            };
        }
        if let Some(d)=value.downcast_ref::<ExternalPaths>() {
            if d.move_transfer().is_some() {return ReferenceDropPreview::Rejected;}
            return reference_incoming_preview(&state.prefs,surface,before,d.paths().len(),None);
        }
        ReferenceDropPreview::Rejected
    }

    /// Placed above the grid only during compatible drags. The gap and its
    /// two neighbouring edges are a single hitbox with a single drop route.
    pub(crate) fn pin_grid_insert_overlay(
        &self, remaining: &[u64], columns: usize, cx: &mut Context<Self>,
    ) -> Option<Div> {
        let value = cx.active_drag_value()?;
        let reordering = value.is::<navigation::PinDrag>();
        if !reordering && !value.is::<FileDrag>() && !value.is::<ExternalPaths>() {
            return None;
        }
        let t = self.theme.read(cx);
        let color = if reordering { t.accent } else { t.muted };
        let half_gap = crate::sidebar::presentation::PIN_GRID_GAP * 0.5;
        let mut overlay = div().absolute().top_0().bottom_0().left(px(-half_gap)).right(px(-half_gap));
        let surface = Surface::Sidebar;
        for slot in crate::navigation_drop::pin_grid_slots(remaining, columns, reordering) {
            let before = slot.before;
            let owner = cx.weak_entity();
            let marker = div().absolute().left(relative(slot.line)).ml(px(-1.25))
                .top(px(crate::navigation_drop::PIN_ROW_GAP + 2.)).bottom(px(2.))
                .w(px(2.5)).rounded(px(1.25)).bg(rgb(color));
            // A declined insertion must never fall through to the folder
            // behind it and accidentally initiate a filesystem transfer.
            let zone = div().absolute().top_0().bottom_0()
                .left(relative(slot.left)).right(relative(slot.right))
                .block_mouse_except_scroll().opacity(0.)
                .can_drop(move |value, _, cx| owner.upgrade().is_some_and(|host| {
                    host.read(cx).reference_drop_preview(surface, before, false, value, cx)
                        != ReferenceDropPreview::Rejected
                }))
                .drag_over::<navigation::PinDrag>(|s, _, _, _| s.opacity(1.))
                .drag_over::<FileDrag>(|s, _, _, _| s.opacity(1.))
                .drag_over::<ExternalPaths>(|s, _, _, _| s.opacity(1.))
                .on_drop(cx.listener(move |host, drag: &navigation::PinDrag, _, cx| {
                    cx.stop_propagation();
                    host.functionality.insertion.borrow_mut().commit(1);
                    host.drop_reference_pin(surface, drag, before, cx);
                }))
                .on_drop(cx.listener(move |host, files: &FileDrag, _, cx| {
                    cx.stop_propagation();
                    host.functionality.insertion.borrow_mut().commit(1);
                    host.drop_reference_internal(surface, files, before, cx);
                }))
                .on_drop(cx.listener(move |host, paths: &ExternalPaths, _, cx| {
                    cx.stop_propagation();
                    host.functionality.insertion.borrow_mut().commit(1);
                    host.drop_reference_external(surface, paths, before, cx);
                }))
                .child(marker);
            overlay = overlay.child(zone);
        }
        Some(overlay)
    }

    fn reference_drop_zone(&self, surface: Surface, before: Option<u64>, item: Option<AnyElement>,
        cx: &mut Context<Self>) -> AnyElement {
        let t=self.theme.read(cx).clone();
        let horizontal = surface == Surface::Bar;
        let grid = surface == Surface::Sidebar && self.preferences.read(cx).prefs.workspace.pinned_grid;
        let directory_item = !horizontal && item.is_some() && before.is_some();
        let owner = cx.weak_entity();
        let valid = move |value: &dyn std::any::Any, cx: &App| {
            owner.upgrade().map_or(ReferenceDropPreview::Rejected, |host| {
                host.read(cx).reference_drop_preview(surface, before, directory_item, value, cx)
            })
        };
        let valid:std::rc::Rc<dyn Fn(&dyn std::any::Any,&App)->ReferenceDropPreview>=std::rc::Rc::new(valid);
        let can=valid.clone();let pin=valid.clone();let file=valid.clone();let external=valid.clone();
        let pending=valid.clone();
        let allowed_order=valid.clone();
        let insertion_line = !directory_item;
        let moving_state=self.functionality.insertion.clone();
        let folder_preferences = self.preferences.clone();
        let motion_owner=cx.weak_entity();
        let source_window=cx.entity_id();
        let motion_theme=t.clone();
        let accent=t.accent;let muted=t.muted;let slot=item.is_none();
        let group:SharedString=format!("reference-{surface:?}-{}-{slot}", before.unwrap_or(0)).into();
        let code=if horizontal{0}else{1};let zone=crate::insertion_policy::Zone{surface:code,id:before.unwrap_or(0),slot};
        // Fixed hitboxes: the paint marker below is the insertion preview.
        // Expanding flow space under the pointer repeatedly changed the hit target
        // and retargeted both reference surfaces while dragging.
        let measured=self.functionality.insertion.clone();
        // A vertical row offset would move a tile into another row. Keep the
        // grid stationary and indicate the insertion point on the target.
        let (offset, moving) = if grid { (0., false) } else {
            self.functionality.insertion.borrow_mut().reorder_offset(code,
                before.unwrap_or(0), Instant::now(), t.reduce_motion || t.animation_ms == 0)
        };
        if moving { cx.notify(); }
        let lifted = before.is_some_and(|id| self.functionality.insertion.borrow().source_lifted(code, id));
        let painted=div().relative()
            .when(horizontal, |row| row.left(px(offset)))
            .when(!horizontal, |row| row.top(px(offset)))
            .when(lifted && horizontal, |row| row.opacity(0.))
            .child(item.unwrap_or_else(||div().into_any_element()));
        let content=div().relative().when(horizontal,|d|d.flex_none()).when(!horizontal,|d|d.w_full()).child(painted)
            .when(!slot,move|d|d.child(canvas(move|bounds,_,_|{if let Some(id)=before{#[cfg(all(test,windows,feature="internal-diagnostics",feature="experimental-compact-index"))] crate::reference_motion_gpui_tests::measure(code,id,bounds);measured.borrow_mut().measure_reference(code,id,f32::from(if horizontal{bounds.size.width}else{bounds.size.height}));}},|_,_,_,_|{}).absolute().top_0().left_0().size_full()));
        // GPUI drag_over is a PAINT refinement, not a layout pass. Paint a real
        // fixed insertion projection; do not pretend width/padding reflows rows.
        // An empty hover refinement gives this child its own Normal hitbox.
        // GPUI gates group-drag PAINT styles on that hitbox; no input is consumed.
        // A clipped, text-free paint layer: one insertion line, no question/
        // direction glyphs and no wide panel covering the bookmark label.
        let metrics = crate::chrome_ui::metrics(&t);
        let target_radius = if horizontal { metrics.control_radius } else { metrics.row_radius };
        let marker=feedback::marker(horizontal || (grid && directory_item),metrics.control_height);
        let line=move|color|div().absolute().rounded(px(1.)).bg(rgb(color))
            .when(marker.vertical,|d|d.left_0().top(px(marker.inset)).bottom(px(marker.inset)).w(px(marker.thickness)))
            .when(!marker.vertical,|d|d.top_0().left(px(marker.inset)).right(px(marker.inset)).h(px(marker.thickness)));
        let projection=div().absolute().left_0().top_0().size_full().overflow_hidden().opacity(0.).hover(|s|s)
            .can_drop(move|value,_,cx|valid(value,cx)==ReferenceDropPreview::Ready)
            .group_drag_over::<navigation::PinDrag>(group.clone(),|s|s.opacity(1.))
            .when(insertion_line, |layer| layer.group_drag_over::<FileDrag>(group.clone(),|s|s.opacity(1.))
                .group_drag_over::<ExternalPaths>(group.clone(),|s|s.opacity(1.))).child(line(accent));
        // Pending uses a neutral line, not the verified reorder accent. Drop-side
        // identity inspection remains authoritative; this layer grants nothing.
        let pending_projection=div().absolute().left_0().top_0().size_full().overflow_hidden().opacity(0.).hover(|s|s)
            .can_drop(move|value,_,cx|pending(value,cx)==ReferenceDropPreview::Pending)
            .group_drag_over::<navigation::PinDrag>(group.clone(),|s|s.opacity(1.))
            .group_drag_over::<FileDrag>(group.clone(),|s|s.opacity(1.))
            .group_drag_over::<ExternalPaths>(group.clone(),|s|s.opacity(1.)).child(line(muted));
        div().id((match (horizontal,slot){
            (true,true)=>"bar-insert",
            (true,false)=>"bar-target",
            (false,true)=>"side-insert",
            (false,false)=>"side-target",
        },before.unwrap_or(0)))
            .relative().group(group).flex_none().flex().when(!horizontal,|d|d.flex_col()).rounded(px(target_radius)).text_color(transparent_black())
            .when(horizontal&&!slot&&before.is_none(),|d|d.flex_1().min_w_0())
            .when(horizontal&&slot,|d|d.w(px(BOOKMARK_SLOT_WIDTH)).h(px(crate::chrome_ui::metrics(&t).control_height)))
            .when(!horizontal&&slot,|d|d.w_full().h(px(crate::navigation_drop::PIN_ROW_GAP)))
            .when(!horizontal&&!slot,|d|d.w_full())
            .when(!slot,|d|d.text_color(rgb(t.text)))
            .can_drop(move|value,_,cx|can(value,cx)!=ReferenceDropPreview::Rejected)
            .drag_over::<navigation::PinDrag>(move|s,d,_,cx|preview_style(s,pin(d,cx),accent,muted))
            .drag_over::<FileDrag>(move|s,d,_,cx|preview_style(s,file(d,cx),accent,muted))
            .drag_over::<ExternalPaths>(move|s,d,_,cx|preview_style(s,external(d,cx),accent,muted))
            .on_drag_move::<navigation::PinDrag>(move |event, window, cx| {
                if grid { return; }
                let drag = event.drag(cx);
                let local = drag.source == source_window && drag.surface == surface;
                let admitted = local && event.bounds.contains(&event.event.position)
                    && allowed_order(drag,cx) == ReferenceDropPreview::Ready;
                let mut order = if !admitted {
                    Vec::new()
                } else if let Some(folders) = horizontal_folders(surface, &folder_preferences.read(cx).prefs) {
                    folders.items(None, &drag.original).iter().filter_map(|item| match item.key() {
                        BookmarkKey::Bookmark(id) => Some(id),
                        BookmarkKey::Folder(_) => None,
                    }).collect::<Vec<_>>()
                } else {
                    drag.original.iter().map(|pin| pin.id).collect::<Vec<_>>()
                };
                if admitted && horizontal && !order.contains(&drag.id) { order.push(drag.id); }
                let pitch = if horizontal {
                    moving_state.borrow().reference_extent(code, drag.id)
                        .unwrap_or_else(|| chrome_ui::bookmark_chip_width(&drag.label, &motion_theme, window))
                        + BOOKMARK_SLOT_WIDTH + 2. * chrome_ui::ChromeRoles::BOOKMARK_GAP
                } else { crate::navigation_drop::pin_row_pitch(&motion_theme) };
                let changed = moving_state.borrow_mut().hover_order(zone, drag.id, &order,
                    crate::insertion_policy::Edge::Before, pitch, admitted, Instant::now());
                if changed { let _ = motion_owner.update(cx, |_, cx| cx.notify()); }
            })
            .on_drop(cx.listener(move |s,d:&navigation::PinDrag,_,cx| {
                cx.stop_propagation();
                let lifted = s.functionality.insertion.borrow().source_lifted(code,d.id);
                s.functionality.insertion.borrow_mut().commit(code);
                s.drop_reference_pin(surface,d,before,cx);
                if lifted { s.functionality.pin_drop_motion = None; }
            }))
            .when(!horizontal, |d| d.on_drop(cx.listener(move |s, drag: &FileDrag, window, cx| {
                cx.stop_propagation();
                s.functionality.insertion.borrow_mut().commit(code);
                if directory_item {
                    if let Some(target) = before.and_then(|id| s.reference_drop_directory(surface, id, cx)) {
                        s.drop_files_checked(drag, target.path, Some(target.id), window.modifiers(), CommandOrigin::Sidebar, cx);
                    }
                } else { s.drop_reference_internal(surface, drag, before, cx); }
            }))
            .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                s.functionality.insertion.borrow_mut().commit(code);
                if directory_item {
                    if let Some(target) = before.and_then(|id| s.reference_drop_directory(surface, id, cx)) {
                        s.drop_directory_external(paths, target.path, Some(target.id), CommandOrigin::Sidebar, None, cx);
                    }
                } else { s.drop_reference_external(surface, paths, before, cx); }
            })))
            .child(content).when(cx.has_active_drag(),|d|d.child(projection).child(pending_projection)).into_any_element()
    }
    pub(crate) fn reference_drop_directory(&self, surface: Surface, id: u64, cx: &App) -> Option<LocatedFile> {
        let state = self.preferences.read(cx);
        let pin = state.prefs.navigation.references(surface).iter().find(|pin| pin.id == id)?;
        let file = pin.location()?;
        let known = self.cached_reference_kind(file);
        (pin.unavailable.is_none() && known != Some(false)).then(|| file.clone())
    }

    pub(crate) fn cached_reference_kind(&self, file: &LocatedFile) -> Option<bool> {
        self.functionality.reference_kinds.borrow().get(&(file.id, file.path.clone()))
            .and_then(ReferenceKind::value)
            .or_else(|| self.tabs.iter().any(|tab| tab.kind == TabKind::Directory
                && !tab.unavailable && !tab.relocating && tab.directory_projection_current()
                && tab.root_file.as_ref() == Some(file)).then_some(true))
    }

    /// Metadata is queried off the UI thread and compared to the saved identity.
    /// Unknown/offline objects show a neutral type, never a Pin in place of type.
    pub(crate) fn reference_directory_kind(&self, pin:&fm_settings::Pin, cx:&mut Context<Self>)->Option<bool> {
        let file = pin.location()?;
        self.cached_reference_kind(file)
            .or_else(|| self.probe_reference_kind(file, false, cx).value())
    }

    pub(crate) fn probe_reference_kind(&self, file: &LocatedFile, retry: bool, cx: &mut Context<Self>) -> ReferenceKind {
        let key = (file.id, file.path.clone());
        let mut kinds = self.functionality.reference_kinds.borrow_mut();
        if let Some(kind) = kinds.get(&key)
            && (!retry || !matches!(kind, ReferenceKind::Ready(None)))
        {
            return kind.clone();
        }
        if kinds.len() >= fm_settings::PIN_LIMIT + fm_settings::BOOKMARK_LIMIT {
            let navigation = &self.preferences.read(cx).prefs.navigation;
            kinds.retain(|(id, path), _| navigation.references(Surface::Sidebar).iter()
                .chain(navigation.references(Surface::Bar))
                .filter_map(fm_settings::Pin::location)
                .any(|file| file.id == *id && file.path == *path));
        }
        let (signal, complete) = async_channel::bounded(1);
        let result = Arc::new(OnceLock::new());
        let probe = ReferenceKind::Pending { result: result.clone(), complete };
        kinds.insert(key.clone(), probe.clone());
        drop(kinds);

        let expected = file.clone();
        let measured = result.clone();
        cx.background_executor().spawn(async move {
            let kind = fm_platform_windows::inspect(&expected.path).ok()
                .filter(|entry| entry.file == expected && !entry.is_link)
                .map(|entry| entry.is_dir);
            let _ = measured.set(kind);
            signal.close();
        }).detach();
        let completed = probe.clone();
        cx.spawn(async move |owner, cx| {
            let kind = completed.wait().await;
            let _ = owner.update(cx, |s, cx| {
                let mut kinds = s.functionality.reference_kinds.borrow_mut();
                if !matches!(kinds.get(&key), Some(ReferenceKind::Pending { result: current, .. })
                    if Arc::ptr_eq(current, &result)) {
                    return;
                }
                kinds.insert(key, ReferenceKind::Ready(kind));
                drop(kinds);
                if let Some(menu) = s.current_chrome_menu() {
                    menu.update(cx, |menu, cx| {
                        if menu.row_icon.is_some() { cx.notify(); }
                    });
                }
                cx.notify();
            });
        }).detach();
        probe
    }

    pub(crate) fn bookmark_menu_icons(&self, cx: &mut Context<Self>) -> crate::chrome_ui::menu::RowIcon {
        let mut files = std::collections::BTreeMap::new();
        let references = self.preferences.read(cx).prefs.navigation.references(Surface::Bar).to_vec();
        for pin in references {
            if let Some(file) = pin.location() {
                self.reference_directory_kind(&pin, cx);
                files.insert((1u64 << 44) + 70_000_000 + pin.id * 4, (file.id, file.path.clone()));
            }
        }
        let kinds = self.functionality.reference_kinds.clone();
        let shell = crate::ui_icons::locations::enabled(self.theme.read(cx));
        std::rc::Rc::new(move |id, size| {
            let key = files.get(&id)?;
            let kind = kinds.borrow().get(key).and_then(ReferenceKind::value)?;
            if shell && kind && let Some(folder) = crate::known_folder_labels::known_folder(&key.1) {
                return Some(crate::ui_icons::locations::folder(folder, size).into_any_element());
            }
            let name = key.1.file_name().unwrap_or(key.1.as_os_str()).to_string_lossy();
            Some(crate::ui_icons::file_icon(&name, kind, size).into_any_element())
        })
    }

    pub(crate) fn reference_icon(&self, pin: &fm_settings::Pin, cx: &mut Context<Self>) -> AnyElement {
        self.reference_icon_sized(pin, crate::chrome_ui::ChromeRoles::SIDEBAR_ICON, cx)
    }
    pub(crate) fn reference_icon_sized(&self, pin: &fm_settings::Pin, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let directory = self.reference_directory_kind(pin, cx);
        let t = self.theme.read(cx);
        if crate::ui_icons::locations::enabled(t) && directory != Some(false)
            && let Some(file) = pin.location()
        {
            if let Some(folder) = pin.default_folder.or_else(|| crate::known_folder_labels::known_folder(&file.path)) {
                return crate::ui_icons::locations::folder(folder, size).into_any_element();
            }
            if let Some(letter) = crate::chrome_ui::drive_identity::root_letter(&file.path) {
                return crate::ui_icons::locations::drive(Some(letter), false, size, t.text).into_any_element();
            }
        }
        if let Some((file, directory)) = pin.location().zip(directory) {
            let name = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy();
            crate::ui_icons::file_icon(&name, directory, size).into_any_element()
        } else if pin.website().is_some() {
            ui_style::glyph(ui_catalog::Glyph::Globe, size, t.muted).into_any_element()
        } else {
            crate::chrome_ui::Icon::Bookmark.render(t, size, t.muted).into_any_element()
        }
    }
}
fn preview_style(style:StyleRefinement,preview:ReferenceDropPreview,accent:u32,muted:u32)->StyleRefinement {
    match preview {
        ReferenceDropPreview::Ready=>style.bg(rgba((accent<<8)|12)),
        ReferenceDropPreview::Pending=>style.bg(rgba((muted<<8)|8)),
        ReferenceDropPreview::Rejected=>style,
    }
}

fn horizontal_folders(surface: Surface, prefs: &fm_settings::Preferences) -> Option<crate::settings_tab::bookmarks::Folders> {
    (surface == Surface::Bar).then(|| crate::settings_tab::bookmarks::Folders::read(prefs))
}
