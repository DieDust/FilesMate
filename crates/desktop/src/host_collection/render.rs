//! Collection tray. Its entry action stays in place as the selection changes.
//! Presentation only: collection revisions, selection and file commands retain their existing owners.
use super::*;
use fm_settings::localization as loc;
#[path="card_geometry.rs"]mod card_geometry;
// File names and metadata are independently configurable. Reserve both lines
// in the same geometry used by painting, scrolling and marquee hit testing.
fn control_scale(t: &ThemeSnapshot) -> f32 { (t.font_size / 13.).clamp(1., 4.) }
pub(super) fn action_side(t: &ThemeSnapshot) -> f32 { card_geometry::ACTION_HEIGHT * control_scale(t) }
pub(super) fn row_height(t: &ThemeSnapshot) -> f32 {
    let scale = control_scale(t);
    let lines = (t.font_size * 1.5).ceil() + (t.details_font_size * 1.5).ceil();
    (58. * scale).max(lines + 16. * scale).max(t.row_height)
}
impl Browser {
    fn collection_action(
        &self, id: &'static str, label: &'static str, icon: ui_catalog::Glyph,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        show_label: bool, frame: &semantic::Frame, cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = self.chrome_action_enabled(id, cx);
        let node = button_ids::node(id);
        let focus = self.semantic_focus(node, cx);
        let click_focus = focus.clone();
        let key_focus = focus.clone();
        let run: semantic::Command = std::rc::Rc::new(move |s, cx| {
            if s.collection.open && s.chrome_action_enabled(id, cx) {
                action(s, cx);
            }
        });
        let click = run.clone();
        let key = run.clone();
        let theme = self.theme.read(cx);
        let side = action_side(theme);
        let label = loc::tr(label);
        let body = chrome_ui::action_with_emphasis(id, label, icon.into(), show_label, enabled, false, id == "collection-add", theme)
            .h(px(side)).line_height(px(side)).font(ui_style::font(theme)).text_size(px(theme.font_size))
            .when(show_label, |d| d.px(px(theme.gap)).gap(px(theme.gap * 0.625)))
            .when(!show_label, |d| d.w(px(side)).min_w(px(side)).px(px(0.)))
            .track_focus(&focus).tab_stop(enabled)
            // A control press must not bubble to the panel's blank-area deselection.
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                if !e.is_keyboard() && enabled && s.chrome_action_enabled(id, cx) {
                    click_focus.focus(w); click(s, cx);
                }
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if enabled && key_focus.is_focused(w)
                    && matches!(e.keystroke.key.as_str(), "enter" | "space")
                    && s.chrome_action_enabled(id, cx) {
                    if !e.is_held { key(s, cx); } cx.stop_propagation();
                }
            }));
        semantic::element(body, node, 1, fm_platform_windows::accessibility::Role::Button,
            label, enabled.then_some(semantic::Route::Button { key: id, run }), Some(focus), frame)
            .disabled(!enabled).into_any_element()
    }

    pub(crate) fn collection_current(&mut self,epoch:u64,revision:u64,cx:&App)->bool {
        self.sync_collection(cx);
        self.collection.epoch==epoch && self.collection.controller.persisted().revision==revision
    }
    pub(crate) fn render_collection_panel(&mut self,w:&mut Window,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        if !self.collection.open {
            if std::mem::take(&mut self.collection.focus_pending) && self.collection.focus.contains_focused(w, cx) {
                w.focus(&self.semantic_focus(button_ids::node("collection"), cx));
            }
            return div().into_any_element();
        }
        if self.operations.read(cx).conflict.is_some(){return div().into_any_element();}
        self.collection_visuals(cx);
        if self.collection.focus_pending {w.focus(&self.collection.focus);self.collection.focus_pending=false;}
        let theme=self.theme.read(cx).clone();let metrics=ui_style::Metrics::new(&theme);
        let revision=self.collection.controller.persisted().revision;let epoch=self.collection.epoch;
        let count=self.collection.controller.persisted().items.len();
        let row_height=views::geometry::physical_row_height(row_height(&theme),w.scale_factor());
        let selected_count=self.collection.controller.selection().selected.len();
        let scale=control_scale(&theme);
        // This card is mounted on the shared content chrome, after the sidebar.
        let chrome_width=workspace_host::pane_chrome_width(self,w);
        let content_width=(chrome_width-self.main_sidebar_width(chrome_width,chrome_ui::Density::for_width(chrome_width),cx)
            -workspace_host::inspector_footprint(self,w,cx)).max(0.);
        let chrome_height=chrome_ui::metrics(&theme).title_height+chrome_ui::navigation_height(&theme)
            + (if self.bookmark_strip_visible(cx) {chrome_ui::bookmarks_height(&theme)} else {0.})
            +chrome_ui::metrics(&theme).toolbar_height+32.;
        let geometry=card_geometry::Geometry::new(content_width,(f32::from(w.viewport_size().height)-chrome_height).max(0.),scale,metrics.gap,row_height,count,theme.details_font_size);
        use ui_catalog::Glyph;
        use crate::ui_elided_label::{label as elide, Elide};
        let width = geometry.width / scale;
        let side = card_geometry::ACTION_HEIGHT * scale;
        let gap = metrics.gap.min(8. * scale);
        let add = width >= 174.;
        self.collection_menu_pending(w, cx, add);
        let show_sizes = width >= 306.;
        let accent_bg = Hsla::from(rgb(theme.accent)).opacity(0.11);
        let button_width = |key| {
            let size = theme.font_size;
            let label = crate::ui_elided_label::tab_title_width(loc::tr(key), size, ui_style::font(&theme), rgb(theme.text).into(), w);
            label.ceil() + chrome_ui::ChromeRoles::TOOLBAR_ICON_SLOT + 2.625 * theme.gap
        };
        let title = loc::tr("收纳");
        let mut title_font = ui_style::font(&theme);
        title_font.weight = FontWeight::SEMIBOLD;
        let title_width = crate::ui_elided_label::tab_title_width(title, theme.font_size, title_font, rgb(theme.text).into(), w).ceil();
        let badge = count > 0 && width >= 238.;
        let icon = width >= 270.;
        let fixed = 24.*scale + 2.*side + gap*4. + 2.
            + if icon { side + gap } else { 0. }
            + if badge { 14.*scale + count.to_string().len() as f32 * theme.details_font_size + gap } else { 0. };
        let add_text = geometry.width >= fixed + title_width + button_width("加入所选");
        let mut header = div().flex_none().h(px(geometry.header)).px(px(12.*scale)).flex().items_center().gap(px(gap))
            .when(icon, |d| d.child(div().flex_none().size(px(side))
                .rounded(px(metrics.control_radius)).bg(accent_bg).flex().items_center().justify_center()
                .child(chrome_ui::Icon::Collection.render(&theme, 18.*scale, theme.accent))))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD)
                .text_size(px(theme.font_size)).line_height(px(side)).child(title))
            .when(badge, |d| d.child(div().flex_none().px(px(7.*scale))
                .rounded(px(12.*scale)).bg(accent_bg).text_color(rgb(theme.accent))
                .font_weight(FontWeight::SEMIBOLD).text_size(px(theme.details_font_size))
                .line_height(px((21.*scale).max((theme.details_font_size*1.4).ceil()))).child(count.to_string())))
            .child(div().flex_1().min_w_0());
        if add {
            header = header.child(self.collection_action("collection-add","加入所选",Glyph::Add,move |s,cx| {
                if s.collection_current(epoch,revision,cx) {
                    s.collection_dismiss_menu();
                    s.collect_selected(cx);
                }
            },add_text,frame,cx));
        }
        let header = header.child(self.collection_more(0,epoch,revision,frame,cx))
            .child(self.collection_action("collection-close","关闭收纳",Glyph::Close,
                |s,cx|s.set_collection_popup(false, cx),false,frame,cx));
        let preferences = self.preferences.read(cx);
        let receipt = collection_save_status(
            preferences.last_collection_revision, preferences.saved, preferences.last_save_failure.as_ref(),
        );
        let saving = receipt.is_some();
        let failed = matches!(receipt, Some(Err(_)));
        let status = if let Some(Err(error)) = receipt {
            loc::format("尚未保存：{e}", &[("e", error.to_owned())])
        } else if self.collection.pending.is_some() {
            loc::tr("操作进行中").into()
        } else if saving {
            loc::tr("Collection references are saving").into()
        } else if selected_count > 0 {
            loc::format("history.card.selection_count", &[("count", selected_count.to_string())])
        } else if count == 0 {
            loc::tr("只保存位置，原文件留在原处").into()
        } else {
            loc::tr("移出收纳不会删除原文件").into()
        };
        let status_color = if failed { theme.danger } else { theme.muted };
        let status_line = div().flex_1().min_w_0().overflow_hidden().text_color(rgb(status_color))
            .child(elide(status.clone(),theme.details_font_size,Elide::Tail).with_clipped_tooltip(Some(&theme)));
        let mut footer = div().flex_none().h(px(geometry.footer)).px(px(12.*scale)).flex()
            .items_center().gap(px(gap)).child(status_line);
        if geometry.footer_action {
            if selected_count == 0 {
                footer = footer.child(self.collection_action("collection-select-all","全选",Glyph::Check, move |s,cx| {
                    if s.collection_current(epoch,revision,cx) {
                        s.collection_dismiss_menu();
                        s.collection.focus_pending = true;
                        s.collection_key(Key::SelectAll,Modifiers::default(),cx);
                    }
                },geometry.width >= 152.*scale + button_width("全选"),frame,cx));
            } else {
                let selected = std::rc::Rc::new(self.collection.controller.selection().selected.clone());
                let transfers = width >= 253. && self.collection_target().is_some();
                if transfers {
                    for (id, label, icon, kind) in [
                        ("collection-copy", "复制到当前目录", Glyph::Copy, OperationKind::Copy),
                        ("collection-move", "移动到当前目录", Glyph::Move, OperationKind::Move),
                    ] {
                        let selected = selected.clone();
                        footer = footer.child(self.collection_action(id, label, icon, move |s,cx| {
                            if s.collection_current(epoch, revision, cx) && s.collection.controller.selection().selected == *selected {
                                s.collection_dismiss_menu();
                                s.collection_start(kind,false,CommandOrigin::Toolbar,cx);
                            }
                        }, false, frame, cx));
                    }
                }
                let reserved = 142.*scale + if transfers { 2.*(side+gap) } else { 0. };
                footer = footer.child(self.collection_action("collection-remove","移出收纳",Glyph::Close,move |s,cx| {
                    if s.collection_current(epoch,revision,cx) && s.collection.controller.selection().selected == *selected {
                        s.collection_dismiss_menu();
                        s.collection.focus_pending = true;
                        s.remove_collection_references(revision,cx);
                    }
                },geometry.width >= reserved + button_width("移出收纳"),frame,cx));
            }
        }
        let focus=self.collection.focus.clone();
        let list_frame=frame.clone();
        let list=uniform_list("collection-list",count,cx.processor(move|s,range:std::ops::Range<usize>,_w,cx|{
            let drag_plan = s.collection_drag_plan();
            let state=&s.collection;let revision=state.controller.persisted().revision;let epoch=state.epoch;
            let rows=range.filter_map(|index|state.controller.persisted().items.get(index)
                .map(|item|(index,item.clone(),state.controller.selection().selected.contains(&item.id),
                    state.visual.get(&item.id).filter(|v|v.file==item.file).map(|v|(v.directory,v.size))))).collect::<Vec<_>>();
            let t=s.theme.read(cx).clone();
            rows.into_iter().map(|(index,item,selected,visual)|{
                let id=item.id;
                let name=item.name();
                let label=if item.unavailable.is_some(){loc::format("{name}（失效）", &[("name",name.clone())])}else{name.clone()};
                let drag = item.unavailable.is_none().then(|| s.collection_row_drag(&drag_plan, id, &item.file)).flatten();
                let (directory, bytes) = visual.unwrap_or_default();
                let size = bytes.map(columns::format_size).unwrap_or_else(||"—".into());
                let more = s.collection_more(id,epoch,revision,&list_frame,cx);
                let parent = item.file.path.parent().unwrap_or(&item.file.path).to_string_lossy().into_owned();
                let radius = views::presentation::file_row_radius(&t,row_height);
                let fill = if selected {ui_style::role_surface(&t,ui_style::SurfaceRole::FileSelected)}
                    else {Hsla::from(rgb(t.muted)).opacity(0.055)};
                let row = div().id(("collection-reference",id)).w_full().min_w_0().h(px(row_height-4.*scale))
                    .px(px(9.*scale)).flex().items_center().gap(px(gap)).overflow_hidden()
                    .rounded(px(radius)).border_1()
                    .border_color(if selected {Hsla::from(rgb(t.accent)).opacity(0.45)} else {transparent_black()})
                    .bg(fill).hover(|d|d.bg(views::presentation::file_row_hover(&t,selected)))
                    .when(width >= 164., |d| d.child(div().flex_none().size(px(32.*scale))
                        .flex().items_center().justify_center().rounded(px(metrics.control_radius))
                        .bg(if selected {accent_bg} else {Hsla::from(rgb(t.muted)).opacity(0.085)})
                        .child(ui_icons::file_icon(&name,directory,22.*scale))))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.*scale))
                        .child(div().w_full().min_w_0().overflow_hidden().font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if item.unavailable.is_some(){t.danger}else{t.text}))
                            .child(elide(label.clone(),t.font_size,Elide::Middle).with_clipped_tooltip(Some(&t))))
                        .child(div().w_full().min_w_0().overflow_hidden().text_color(rgb(t.muted))
                            .child(elide(parent,t.details_font_size,Elide::Middle).with_clipped_tooltip(Some(&t)))))
                    .when(show_sizes && bytes.is_some(), |d| d.child(div().flex_none()
                        .text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(size.clone())))
                    .child(more)
                    .on_mouse_down(MouseButton::Left,cx.listener(move|s,_:&MouseDownEvent,w,cx|{
                        // Match directory rows: release commits selection; dragging a selected
                        // reference must keep the full multi-selection and anchor intact.
                        w.focus(&s.collection.focus);cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{
                        if s.collection_current(epoch,revision,cx) {
                            let mods = e.modifiers();
                            s.collection_click(revision,id,mods,cx);
                            if e.click_count()==2 && mods==Modifiers::default()
                                && s.collection.controller.selection().selected.contains(&id) {
                                s.collection_system(SystemCommand::Open,CommandOrigin::List,cx);
                            }
                        }
                        cx.stop_propagation();
                    }))
                    .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
                        if s.collection_current(epoch,revision,cx) {
                            w.focus(&s.collection.focus);
                            s.collection_context_menu(id,epoch,revision,e.position,cx);
                        }
                        cx.stop_propagation();
                    }))
                    .when_some(drag,|row,drag|{
                        let drag_owner = cx.weak_entity();
                        row.on_drag(drag,move |d:&FileDrag,offset,w,cx|{
                            if let Some(owner) = drag_owner.upgrade() {
                                owner.read(cx).bind_native_drag_press(d, owner.entity_id().as_u64());
                            }
                            let ghost = crate::drag_visuals::file_drag_view(d,offset,w,cx);
                            crate::external_drag::watch_drag_boundary(d.clone(), drag_owner.clone(), w, cx);
                            ghost
                        })
                    });
                let row = div().w_full().h(px(row_height)).py(px(2.*scale)).child(row);
                semantic::element(row,semantic::ROW_NODE_BASE+(1u64<<41)+id,57001,
                    fm_platform_windows::accessibility::Role::ListBoxOption,
                    format!("{label} - {} · {size}",item.file.path.display()),
                    Some(semantic::Route::CollectionRow{epoch,revision,id}),None,&list_frame)
                    .list_item(index).selected(selected).into_any_element()
            }).collect::<Vec<AnyElement>>()
        })).track_scroll(self.collection.scroll.clone()).size_full();
        let list=semantic::element(list,57001,1,fm_platform_windows::accessibility::Role::ListBox,
            loc::tr("收纳列表"),Some(semantic::Route::CollectionList{epoch,revision}),Some(focus.clone()),frame).list_size(count);
        let weak=cx.entity().downgrade();
        let list=div().id("collection-viewport").relative().w_full().flex_none().h(px(geometry.list_height)).px(px(12.*scale))
            // Match the header inset and keep the blank edge for marquee.
            .child(list)
            .child(canvas(move|bounds,_,cx|{
                let weak=weak.clone();cx.defer(move|cx|{let _=weak.update(cx,|s,_|s.collection.bounds=Some(bounds));});
            },|_,_,_,_|{}).absolute().top_0().left_0().size_full())
            .child(self.collection_scrollbar(epoch,revision,&theme,frame,cx))
            .on_mouse_down(MouseButton::Left,cx.listener(|s,e:&MouseDownEvent,w,cx|{
                s.sync_collection(cx);let Some(bounds)=s.collection.bounds else{return;};
                let order=s.collection.order();let revision=s.collection.controller.persisted().revision;
                match s.collection.controller.begin_marquee(revision,&order,fm_application::collection::Modifiers {
                    control:e.modifiers.control,shift:e.modifiers.shift }) {
                    Ok(gesture)=>{
                        let _=s.collection.controller.update_marquee(&gesture,&[]);
                        let offset=s.collection.scroll.0.borrow().base_handle.offset();
                        s.collection.gesture=Some((gesture,point(e.position.x-bounds.left(),e.position.y-bounds.top()-offset.y)));
                    }
                    Err(error)=>s.operation_error(error,cx),
                }
                w.focus(&s.collection.focus);cx.notify();cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move|s,e:&MouseMoveEvent,_,cx|{
                if e.pressed_button!=Some(MouseButton::Left) || s.collection.gesture.is_none() {return;}
                let order=s.collection.order();let Some(bounds)=s.collection.bounds else{return;};
                let offset=s.collection.scroll.0.borrow().base_handle.offset();
                let current=point(e.position.x-bounds.left(),e.position.y-bounds.top()-offset.y);
                if let Some((gesture,start))=&s.collection.gesture {
                    let first=(f32::from(start.y.min(current.y)).max(0.)/row_height).floor() as usize;
                    let end=(f32::from(start.y.max(current.y)).max(0.)/row_height).floor() as usize;
                    let hits=if start.x.max(current.x)<px(0.) || start.x.min(current.x)>bounds.size.width {
                        Vec::new()
                    }else{order.iter().enumerate().filter(|(index,_)|*index>=first && *index<=end).map(|(_,id)|*id).collect()};
                    if let Err(error)=s.collection.controller.update_marquee(gesture,&hits){s.operation_error(error,cx);}
                    cx.notify();cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Left,cx.listener(|s,_,_,cx|{
                if let Some((gesture,_))=s.collection.gesture.take(){s.collection.controller.end_marquee(&gesture);cx.stop_propagation();}
            }))
            .on_mouse_up_out(MouseButton::Left,cx.listener(|s,_,_,cx|{
                if let Some((gesture,_))=s.collection.gesture.take(){s.collection.controller.end_marquee(&gesture);cx.stop_propagation();}
            }));
        let list=if count==0{
            div().h(px(geometry.list_height)).flex_none().px(px(12.*scale)).pb(px(12.*scale))
                .child(div().size_full().flex().flex_col().items_center().justify_center()
                    .bg(Hsla::from(rgb(theme.accent)).opacity(0.05)).rounded(px(metrics.row_radius))
                    .px(px(10.*scale)).gap(px(5.*scale)).text_center().overflow_hidden()
                    .when(geometry.list_height >= 110.*scale + (theme.details_font_size - 12.*scale).max(0.) * 1.5 && width >= 252., |d| d.child(div().flex_none().size(px(38.*scale))
                        .flex().items_center().justify_center().rounded(px(19.*scale)).bg(accent_bg)
                        .child(ui_style::glyph(Glyph::Add,19.*scale,theme.accent))))
                    .when(geometry.list_height >= 72.*scale || !saving, |d| d.child(div()
                        .font_weight(FontWeight::SEMIBOLD).text_size(px(theme.font_size))
                        .line_height(px((theme.font_size*1.5).ceil())).child(loc::tr("将文件或文件夹拖到这里"))))
                    .when(geometry.list_height >= 65.*scale || saving, |d| d.child(div()
                        .w_full().text_color(rgb(status_color))
                        .child(elide(status,theme.details_font_size,Elide::Tail).align_center_ink().with_clipped_tooltip(Some(&theme))))))
                .into_any_element()
        }else{list.into_any_element()};
        let card=div().id("collection-panel").w(px(geometry.width)).max_h(px(geometry.max_height)).min_w_0().overflow_hidden().flex().flex_col()
            .border_1().border_color(rgb(theme.border)).rounded(px(metrics.card_radius))
            .shadow(ui_style::elevation::shadows(&theme, ui_style::elevation::Elevation::Floating)).occlude()
            .font(ui_style::font(&theme)).text_size(px(theme.font_size)).text_color(rgb(theme.text))
            .bg(ui_style::floating_material(&theme)).track_focus(&focus).key_context("Collection")
            .child(header).child(list).when(count>0, |d|d.child(footer))
            .on_mouse_down(MouseButton::Left,cx.listener(|s,_,_,cx|s.clear_collection_selection(cx)))
            .on_mouse_down_out(cx.listener(|s,e:&MouseDownEvent,_,cx|{
                if e.button==MouseButton::Left && s.collection.open &&
                    !s.current_chrome_menu().is_some_and(|menu| Some(menu.entity_id())==s.collection.menu_popup) {
                    s.clear_collection_selection(cx);
                }
            }))
            .on_drop(cx.listener(|s,files:&FileDrag,_,cx|{s.collection_drop_internal(files,cx);cx.stop_propagation();}))
            .on_drop(cx.listener(|s,paths:&ExternalPaths,_,cx|{s.collection_drop_external(paths,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CopyFiles,_,cx|{s.collection_start(OperationKind::Copy,true,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CutFiles,_,cx|{s.collection_start(OperationKind::Move,true,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|_,_:&PasteFiles,_,cx|cx.stop_propagation()))
            .on_action(cx.listener(|s,_:&RecycleFiles,_,cx|{
                let revision=s.collection.controller.persisted().revision;s.remove_collection_references(revision,cx);cx.stop_propagation();
            }))
            .on_action(cx.listener(|_,_:&RenameFile,_,cx|cx.stop_propagation()))
            .on_action(cx.listener(|s,_:&OpenSelected,_,cx|{s.collection_system(SystemCommand::Open, CommandOrigin::Keyboard, cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&OpenWithSelected,_,cx|{s.collection_system(SystemCommand::OpenWith, CommandOrigin::Keyboard, cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&RevealSelected,_,cx|{s.collection_system(SystemCommand::Reveal, CommandOrigin::Keyboard, cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&PropertiesSelected,_,cx|{s.collection_system(SystemCommand::Properties, CommandOrigin::Keyboard, cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CopyPathSelected,_,cx|{s.collection_system(SystemCommand::CopyPath, CommandOrigin::Keyboard, cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CancelTask,w,cx|{
                s.escape_collection(w, cx);
                cx.stop_propagation();
            }))
            .on_action(cx.listener(|s,_:&CopyTarget,_,cx|{s.collection_start(OperationKind::Copy,false,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&MoveTarget,_,cx|{s.collection_start(OperationKind::Move,false,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_key_down(cx.listener(|s,e:&KeyDownEvent,w,cx|{
                let key=e.keystroke.key.as_str();let modifiers=e.keystroke.modifiers;
                if key == "escape" {
                    if !e.is_held { s.escape_collection(w, cx); }
                    cx.stop_propagation();
                    return;
                }
                let command=match key {
                    "up"=>Some(Key::Up),"down"=>Some(Key::Down),"home"=>Some(Key::Home),"end"=>Some(Key::End),
                    "space"=>Some(Key::Space),"a" if modifiers.control=>Some(Key::SelectAll),
                    "i" if modifiers.control=>Some(Key::Invert),
                    _=>None,
                };
                if let Some(command)=command{s.collection_key(command,modifiers,cx);cx.stop_propagation();}
            }));
        // The existing host mounts this immediately below the command bar. Keep its flow
        // height at zero so the card does not push the directory content down.
        let card = ui_style::appear_menu(self.collection.entry.id("collection-popup"), card, &theme, false);
        div().relative().w_full().h(px(0.)).child(deferred(
            div().absolute().top_0().right(px(metrics.gap)).child(card)
        ).with_priority(80)).into_any_element()
    }

    fn escape_collection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.stop_active_drag(window) || self.cancel_collection_drop(cx) {
            cx.notify();
        } else if self.collection.controller.selection().selected.is_empty() {
            self.set_collection_popup(false, cx);
        } else {
            self.clear_collection_selection(cx);
        }
    }
}

// The shared writer coalesces snapshots. A later receipt covers earlier collection changes,
// but navigation and selection alone must never appear as a collection save.
fn collection_save_status(
    changed: Option<u64>, saved: u64, failure: Option<&(u64, String)>,
) -> Option<Result<(), &str>> {
    let revision = changed.filter(|&r| r > saved)?;
    Some(match failure {
        Some((failed, error)) if *failed >= revision => Err(error.as_str()),
        _ => Ok(()),
    })
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn collection_feedback_tracks_only_unacknowledged_reference_edits() {
    let error = (6, String::from("write error"));
    assert_eq!(collection_save_status(None, 3, Some(&error)), None);
    assert_eq!(collection_save_status(Some(4), 5, Some(&error)), None);
    assert_eq!(collection_save_status(Some(5), 4, Some(&error)), Some(Err("write error")));
    assert_eq!(collection_save_status(Some(7), 5, Some(&error)), Some(Ok(())));
    assert_eq!(collection_save_status(Some(7), 8, None), None);
}

#[cfg(test)]
#[test]
fn collection_reserves_both_configured_lines_and_control_height() {
    let mut theme = ThemeSnapshot::new(fm_contracts::Skin::Light, 1);
    for size in [10., 13., 17., 24.] {
        for details in [10., 12., 20.] {
            theme.font_size = size;
            theme.details_font_size = details;
            let scale = control_scale(&theme);
            let inner = row_height(&theme) - 4.*scale - 2.;
            assert!(inner >= (size*1.5).ceil() + (details*1.5).ceil() + 2.*scale);
            assert!(inner >= card_geometry::ACTION_HEIGHT * scale);
        }
    }
}
