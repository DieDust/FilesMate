//! Transient insertion slots use GPUI's active-drag style lifecycle, not a saved
//! hover index. Leaving/cancelling removes the style; drop uses this same anchor.
use crate::*;
#[path="reference_drag_feedback.rs"] mod feedback;
use fm_settings::bookmarks::Surface;
use crate::navigation_drop::{ReferenceDropPreview,reference_incoming_preview,reference_target_open};

pub(crate) const BOOKMARK_SLOT_WIDTH: f32 = 7.;

impl Browser {
    pub(crate) fn reference_drop_slot(&self, surface: Surface, before: Option<u64>, cx: &mut Context<Self>) -> AnyElement {
        self.reference_drop_zone(surface,before,None,cx)
    }
    pub(crate) fn reference_drop_item(&self, surface: Surface, before: Option<u64>, item:AnyElement, cx: &mut Context<Self>) -> AnyElement {
        self.reference_drop_zone(surface,before,Some(item),cx)
    }
    fn reference_drop_zone(&self, surface:Surface, before:Option<u64>, item:Option<AnyElement>, cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();
        let directory_item = item.is_some() && before.is_some();
        let prefs=self.preferences.clone();
        let owner=cx.entity().downgrade();
        let valid=move |value:&dyn std::any::Any,cx:&App| {
            let state=prefs.read(cx);
            let Some(browser)=owner.upgrade() else {return ReferenceDropPreview::Rejected;};
            let browser=browser.read(cx);
            if directory_item && (value.is::<FileDrag>() || value.is::<ExternalPaths>()) {
                return if before.and_then(|id| browser.reference_drop_directory(surface, id, cx)).is_some()
                    && browser.session_closing.is_none() && !browser.collection_busy(cx) {
                    ReferenceDropPreview::Ready
                } else { ReferenceDropPreview::Rejected };
            }
            if !reference_target_open(&state.prefs,surface,before,state.sidebar_writable(),
                browser.session_closing.is_some() || browser.collection_busy(cx) || browser.pending_operations.len()>=4) {
                return ReferenceDropPreview::Rejected;
            }
            if let Some(d)=value.downcast_ref::<navigation::PinDrag>() {
                return if fm_settings::bookmarks::reorder_allowed(surface,d.surface,&d.original,state.prefs.navigation.references(surface),d.id,before) {
                    ReferenceDropPreview::Ready
                } else {ReferenceDropPreview::Rejected};
            }
            if let Some(d)=value.downcast_ref::<FileDrag>() {
                return match &d.source {
                    FileDragSource::Collection(reference)=>reference.preview_references(&prefs,surface,cx),
                    FileDragSource::Directory{..}=>reference_incoming_preview(&state.prefs,surface,before,d.count,None),
                };
            }
            if let Some(d)=value.downcast_ref::<ExternalPaths>() {
                if d.move_transfer().is_some() {return ReferenceDropPreview::Rejected;}
                return reference_incoming_preview(&state.prefs,surface,before,d.paths().len(),None);
            }
            ReferenceDropPreview::Rejected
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
        let horizontal=surface==Surface::Bar;let accent=t.accent;let muted=t.muted;let slot=item.is_none();
        let group:SharedString=format!("reference-{:?}-{}-{}",surface,before.unwrap_or(0),slot).into();
        let code=if horizontal{0}else{1};let zone=crate::insertion_policy::Zone{surface:code,id:before.unwrap_or(0),slot};
        // Fixed hitboxes: the paint marker below is the insertion preview.
        // Expanding flow space under the pointer repeatedly changed the hit target
        // and retargeted both reference surfaces while dragging.
        let measured=self.functionality.insertion.clone();
        let (offset, moving) = self.functionality.insertion.borrow_mut().reorder_offset(code,
            before.unwrap_or(0), Instant::now(), t.reduce_motion || t.animation_ms == 0);
        if moving { cx.notify(); }
        let lifted = before.is_some_and(|id| self.functionality.insertion.borrow().source_lifted(code, id));
        let painted=div().relative()
            .when(horizontal, |row| row.left(px(offset)))
            .when(!horizontal, |row| row.top(px(offset)))
            .when(lifted && horizontal, |row| row.opacity(0.))
            .child(item.unwrap_or_else(||div().into_any_element()));
        let content=div().relative().when(horizontal,|d|d.flex_none()).when(!horizontal,|d|d.w_full()).child(painted)
            .when(!slot,move|d|d.child(canvas(move|bounds,_,_|{if let Some(id)=before{#[cfg(all(test,windows,feature="lertaro-qa"))] crate::reference_motion_gpui_tests::measure(code,id,bounds);measured.borrow_mut().measure_reference(code,id,f32::from(if horizontal{bounds.size.width}else{bounds.size.height}));}},|_,_,_,_|{}).absolute().top_0().left_0().size_full()));
        // GPUI drag_over is a PAINT refinement, not a layout pass. Paint a real
        // fixed insertion projection; do not pretend width/padding reflows rows.
        // An empty hover refinement gives this child its own Normal hitbox.
        // GPUI gates group-drag PAINT styles on that hitbox; no input is consumed.
        // A clipped, text-free paint layer: one insertion line, no question/
        // direction glyphs and no wide panel covering the bookmark label.
        let metrics = crate::chrome_ui::metrics(&t);
        let target_radius = if horizontal { metrics.control_radius } else { metrics.row_radius };
        let marker=feedback::marker(horizontal,metrics.control_height);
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
        div().id((match (horizontal,slot){(true,true)=>"bar-insert",(true,false)=>"bar-target",(false,true)=>"side-insert",(false,false)=>"side-target"},before.unwrap_or(0)))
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
                let drag = event.drag(cx);
                let local = drag.source == source_window && drag.surface == surface;
                let admitted = local && event.bounds.contains(&event.event.position)
                    && allowed_order(drag,cx) == ReferenceDropPreview::Ready;
                let folders = horizontal_folders(surface, &folder_preferences.read(cx).prefs);
                let mut order = drag.original.iter().filter(|pin|
                    folders.as_ref().is_none_or(|folders| folders.location(pin.id).is_none()))
                    .map(|pin| pin.id).collect::<Vec<_>>();
                if horizontal && !order.contains(&drag.id) { order.push(drag.id); }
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
            .on_drop(cx.listener(move |s, drag: &FileDrag, window, cx| {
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
            }))
            .child(content).when(cx.has_active_drag(),|d|d.child(projection).child(pending_projection)).into_any_element()
    }
    pub(crate) fn reference_drop_directory(&self, surface: Surface, id: u64, cx: &App) -> Option<LocatedFile> {
        let state = self.preferences.read(cx);
        let pin = state.prefs.navigation.references(surface).iter().find(|pin| pin.id == id)?;
        let file = &pin.directory;
        let known = self.functionality.reference_kinds.borrow().get(&(file.id, file.path.clone())).copied().flatten();
        (pin.unavailable.is_none() && known != Some(false)).then(|| file.clone())
    }

    /// Metadata is queried off the UI thread and compared to the saved identity.
    /// Unknown/offline objects show a neutral type, never a Pin in place of type.
    pub(crate) fn reference_directory_kind(&self, pin:&fm_settings::Pin, cx:&mut Context<Self>)->Option<bool> {
        let key=(pin.directory.id,pin.directory.path.clone());
        if !self.functionality.reference_kinds.borrow().contains_key(&key) {
            let mut kinds = self.functionality.reference_kinds.borrow_mut();
            if kinds.len() >= 2 * fm_settings::PIN_LIMIT {
                let navigation = &self.preferences.read(cx).prefs.navigation;
                kinds.retain(|(id, path), _| navigation.references(Surface::Sidebar).iter()
                    .chain(navigation.references(Surface::Bar))
                    .any(|p| p.directory.id == *id && p.directory.path == *path));
            }
            kinds.insert(key.clone(), None);
            drop(kinds);
            let expected=pin.directory.clone();
            let task=cx.background_executor().spawn(async move {
                fm_platform_windows::inspect(&expected.path).ok()
                    .filter(|entry| entry.file == expected && !entry.is_link)
                    .map(|entry| entry.is_dir)
            });
            let completed = key.clone();
            cx.spawn(async move|owner,cx| {
                let kind=task.await;
                let _=owner.update(cx,|s,cx|{
                    let navigation=&s.preferences.read(cx).prefs.navigation;
                    if navigation.references(Surface::Sidebar).iter().chain(navigation.references(Surface::Bar)).any(|p|p.directory.id==completed.0 && p.directory.path==completed.1) {
                        s.functionality.reference_kinds.borrow_mut().insert(completed, kind);
                        if let Some(menu) = s.current_chrome_menu() {
                            menu.update(cx, |menu, cx| {
                                if menu.row_icon.is_some() { cx.notify(); }
                            });
                        }
                        cx.notify();
                    }
                });
            }).detach();
        }
        self.functionality.reference_kinds.borrow().get(&key).copied().flatten()
    }

    pub(crate) fn bookmark_menu_icons(&self, cx: &mut Context<Self>) -> crate::chrome_ui::menu::RowIcon {
        let mut files = std::collections::BTreeMap::new();
        let references = self.preferences.read(cx).prefs.navigation.references(Surface::Bar).to_vec();
        for pin in references {
            self.reference_directory_kind(&pin, cx);
            files.insert((1u64 << 44) + 70_000_000 + pin.id * 4, (pin.directory.id, pin.directory.path));
        }
        let kinds = self.functionality.reference_kinds.clone();
        std::rc::Rc::new(move |id, size| {
            let key = files.get(&id)?;
            let kind = kinds.borrow().get(key).copied().flatten()?;
            let name = key.1.file_name().unwrap_or(key.1.as_os_str()).to_string_lossy();
            Some(crate::ui_icons::file_icon(&name, kind, size).into_any_element())
        })
    }

    pub(crate) fn reference_icon(&self, pin: &fm_settings::Pin, cx: &mut Context<Self>) -> AnyElement {
        let directory = self.reference_directory_kind(pin, cx);
        let t = self.theme.read(cx);
        match directory {
            Some(directory)=>crate::ui_icons::file_icon(&pin.directory.path.file_name().unwrap_or(pin.directory.path.as_os_str()).to_string_lossy(),directory,
                crate::chrome_ui::ChromeRoles::SIDEBAR_ICON).into_any_element(),
            None=>crate::chrome_ui::Icon::Bookmark.render(t,crate::chrome_ui::ChromeRoles::SIDEBAR_ICON,t.muted).into_any_element(),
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
