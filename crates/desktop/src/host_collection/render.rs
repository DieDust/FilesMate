//! Compact reference card based on FilesMate-二级菜单样板-03.
//! Presentation only: collection revisions, selection and file commands retain their existing owners.
use super::*;
use fm_settings::localization as loc;
#[path="card_geometry.rs"]mod card_geometry;
pub(super) fn row_height(theme:&ThemeSnapshot)->f32 {let m=ui_style::Metrics::new(theme);m.control_height.max(theme.row_height).max(50. * (theme.font_size / 13.).max(1.))}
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
        let side = card_geometry::ACTION_HEIGHT * (theme.font_size / 13.).clamp(1., 4.);
        let label = loc::tr(label);
        let body = chrome_ui::action(id, label, icon.into(), show_label, enabled, false, theme)
            .h(px(side)).line_height(px(side)).text_size(px(theme.font_size * 0.9))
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
        let scale=(theme.font_size/13.).clamp(1., 4.);
        // This card is mounted on the shared content chrome, after the sidebar.
        let chrome_width=workspace_host::pane_chrome_width(self,w);
        let content_width=(chrome_width-self.main_sidebar_width(chrome_width,chrome_ui::Density::for_width(chrome_width),cx)
            -workspace_host::inspector_footprint(self,w,cx)).max(0.);
        let chrome_height=chrome_ui::metrics(&theme).title_height+chrome_ui::navigation_height(&theme)
            + (if self.bookmark_strip_visible(cx) {chrome_ui::bookmarks_height(&theme)} else {0.})
            +chrome_ui::metrics(&theme).toolbar_height+32.;
        let geometry=card_geometry::Geometry::new(content_width,(f32::from(w.viewport_size().height)-chrome_height).max(0.),scale,metrics.gap,row_height,count);
        let footer_key = geometry.footer_action.then_some(match (count, selected_count) {
            (0, _) => "collection-add",
            (_, 0) => "collection-clear",
            _ => "collection-remove",
        });
        self.collection_menu_pending(w, cx, footer_key);
        let show_sizes = geometry.width >= 240. * scale;
        let header=div().flex_none().h(px(geometry.header)).px(px(12.*scale)).flex().items_center().gap(px(metrics.gap))
            .border_b_1().border_color(rgb(theme.border))
            .when(geometry.width >= 148. * scale, |d| {
                d.child(chrome_ui::Icon::Collection.render(&theme, 18. * scale, theme.accent))
            })
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(loc::tr("收纳")))
            .child(self.collection_more(0,epoch,revision,frame,cx))
            .child(self.collection_action("collection-close","关闭收纳",ui_catalog::Glyph::Close,
                |s,cx|s.set_collection_popup(false, cx),false,frame,cx));
        let preferences = self.preferences.read(cx);
        let unsaved = preferences.saved < preferences.revision;
        let notice = preferences.notice.clone();
        let saving = unsaved && notice == loc::tr("Collection references are saving");
        let status = if saving {
            notice.clone()
        } else if self.collection.pending.is_some() {
            loc::tr("操作进行中").into()
        } else if selected_count > 0 {
            loc::format("{count} 项 · 已选 {selected_count} 项",
                &[("count", count.to_string()), ("selected_count", selected_count.to_string())])
        } else {
            loc::format("{count} 项", &[("count", count.to_string())])
        };
        let footer=div().flex_none().h(px(geometry.footer)).px(px(12.*scale)).flex().items_center().gap(px(metrics.gap))
            .border_t_1().border_color(rgb(theme.border)).text_size(px(theme.font_size*0.9)).text_color(rgb(theme.muted))
            .child(div().id("collection-footer-status").flex_1().min_w_0().truncate().child(status.clone())
                .when(saving, |d| {
                    let theme = theme.clone();
                    d.tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: status.clone(), theme: theme.clone() }).into())
                }))
            .when_some(footer_key, |d, key| {
                let selected = self.collection.controller.selection().selected.clone();
                let (label, glyph) = match key {
                    "collection-add" => ("加入所选", ui_catalog::Glyph::Add),
                    "collection-clear" => ("清空收纳", ui_catalog::Glyph::Close),
                    _ => ("移除所选引用", ui_catalog::Glyph::Close),
                };
                d.child(self.collection_action(key, label, glyph, move |s, cx| {
                    if !s.collection_current(epoch, revision, cx)
                        || s.collection.controller.selection().selected != selected {
                        return;
                    }
                    s.collection_dismiss_menu();
                    if key == "collection-add" {
                        s.collect_selected(cx);
                    } else {
                        let command = if key == "collection-clear" {
                            Command::Clear
                        } else {
                            Command::Remove(selected.iter().copied().collect())
                        };
                        s.collection.focus_pending = true;
                        s.apply_collection_reference_command(revision, command, cx);
                        cx.notify();
                    }
                }, geometry.width >= 340. * scale, frame, cx))
            });
        let focus=self.collection.focus.clone();
        let list_frame=frame.clone();
        let list=uniform_list("collection-list",count,cx.processor(move|s,range:std::ops::Range<usize>,_w,cx|{
            let drag_plan = s.collection_drag_plan();
            let state=&s.collection;let revision=state.controller.persisted().revision;let epoch=state.epoch;
            let rows=range.filter_map(|index|state.controller.persisted().items.get(index)
                .map(|item|(index,item.clone(),state.controller.selection().selected.contains(&item.id),state.visual.get(&item.id).filter(|v|v.file==item.file).cloned()))).collect::<Vec<_>>();
            rows.into_iter().map(|(index,item,selected,visual)|{
                let id=item.id;let name=item.name();let label=if item.unavailable.is_some(){fm_settings::localization::format("{name}（失效）", &[("name", format!("{}", name))])}else{name};
                let drag = item.unavailable.is_none().then(|| s.collection_row_drag(&drag_plan, id, &item.file)).flatten();
                let t=s.theme.read(cx).clone();
                let directory=visual.as_ref().is_some_and(|v|v.directory);
                let size=visual.as_ref().and_then(|v|v.size).map(columns::format_size).unwrap_or_else(||"—".into());
                let size_label=size.clone();let more=s.collection_more(id,epoch,revision,&list_frame,cx);
                let row=div().id(("collection-reference",id)).h(px(row_height)).w_full().min_w_0()
                    .px(px(8.*(t.font_size/13.).max(1.)))
                    .flex().items_center().gap(px(t.gap)).overflow_hidden()
                    .rounded(px(views::presentation::file_row_radius(&t, row_height)))
                    .border_1().border_color(if selected {ui_style::role_surface(&t,ui_style::SurfaceRole::FileHoverBorder)} else {transparent_black()})
                    .bg(if selected {ui_style::role_surface(&t,ui_style::SurfaceRole::FileSelected)}
                        else if index % 2 == 1 {ui_style::role_surface(&t,ui_style::SurfaceRole::FileStripe)} else {transparent_black()})
                    .hover(|d|d.bg(views::presentation::file_row_hover(&t, selected)))
                    .child(ui_icons::file_icon(&item.name(),directory,22.*(t.font_size/13.).max(1.)))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(rgb(if item.unavailable.is_some(){t.muted}else{t.text})).child(label.clone()))
                        .child(div().truncate().text_size(px(t.font_size*0.82)).text_color(rgb(t.muted)).child(item.file.path.to_string_lossy().into_owned())))
                    .when(show_sizes, |d| d.child(div().flex_none().min_w(px(48.))
                        .text_right().text_size(px(t.font_size*0.85)).text_color(rgb(t.muted)).child(size)))
                    .child(more)
                    .on_mouse_down(MouseButton::Left,cx.listener(move|s,_:&MouseDownEvent,w,cx|{
                        // Match directory rows: release commits selection; dragging a selected
                        // reference must keep the full multi-selection and anchor intact.
                        w.focus(&s.collection.focus);cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{
                        if s.collection_current(epoch,revision,cx){s.collection_click(revision,id,e.modifiers(),cx);}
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
                semantic::element(row,semantic::ROW_NODE_BASE+(1u64<<41)+id,57001,
                    fm_platform_windows::accessibility::Role::ListBoxOption,
                    format!("{label} - {} · {size_label}",item.file.path.display()),
                    Some(semantic::Route::CollectionRow{epoch,revision,id}),None,&list_frame)
                    .selected(selected).into_any_element()
            }).collect::<Vec<AnyElement>>()
        })).track_scroll(self.collection.scroll.clone()).size_full();
        let list=semantic::element(list,57001,1,fm_platform_windows::accessibility::Role::ListBox,
            "Collection references",Some(semantic::Route::CollectionList{epoch,revision}),Some(focus.clone()),frame);
        let weak=cx.entity().downgrade();
        let list=div().id("collection-viewport").relative().w_full().flex_none().h(px(geometry.list_height)).px(px(12.*scale))
            // Preserve a narrow blank start area for the existing marquee gesture.
            .pl(px(metrics.gap)).child(list)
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
            div().h(px(geometry.list_height)).flex_none().flex().flex_col().items_center().justify_center()
                .px(px(12. * scale)).gap(px(4. * scale)).text_center().overflow_hidden()
                .when(geometry.list_height >= 54. * scale, |d| {
                    d.child(chrome_ui::Icon::Collection.render(&theme, 24. * scale, theme.muted))
                })
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(rgb(theme.text)).child(loc::tr("收纳为空")))
                .when(geometry.list_height >= 72. * scale && geometry.width >= 180. * scale, |d| {
                    d.child(div().text_size(px(theme.font_size * 0.85)).text_color(rgb(theme.muted))
                        .child(loc::tr("将文件或文件夹拖到这里")))
                }).into_any_element()
        }else{list.into_any_element()};
        let card=div().id("collection-panel").w(px(geometry.width)).max_h(px(geometry.max_height)).min_w_0().overflow_hidden().flex().flex_col()
            .border_1().border_color(rgb(theme.border)).rounded(px(metrics.card_radius))
            .shadow(ui_style::elevation::shadows(&theme, ui_style::elevation::Elevation::Floating)).occlude()
            .bg(ui_style::floating_material(&theme)).track_focus(&focus).key_context("Collection")
            .child(header).child(list).child(footer)
            .on_mouse_down(MouseButton::Left,cx.listener(|s,_,_,cx|s.clear_collection_selection(cx)))
            .on_mouse_down_out(cx.listener(|s,e:&MouseDownEvent,_,cx|{
                if e.button==MouseButton::Left && s.collection.open &&
                    !s.current_chrome_menu().is_some_and(|menu| Some(menu.entity_id())==s.collection.menu_popup) {
                    s.clear_collection_selection(cx);
                }
            }))
            .on_drop(cx.listener(|s,files:&FileDrag,_,cx|{s.collection_drop_internal(files,cx);cx.stop_propagation();}))
            .on_drop(cx.listener(|s,paths:&ExternalPaths,_,cx|{s.collection_drop_external(paths,cx);cx.stop_propagation();}))
            .when(unsaved && !saving && !notice.is_empty(),|d|d.child(div().text_color(rgb(theme.danger)).child(notice)))
            .on_action(cx.listener(|s,_:&CopyFiles,_,cx|{s.collection_start(OperationKind::Copy,true,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CutFiles,_,cx|{s.collection_start(OperationKind::Move,true,CommandOrigin::Keyboard,cx);cx.stop_propagation();}))
            .on_action(cx.listener(|_,_:&PasteFiles,_,cx|cx.stop_propagation()))
            .on_action(cx.listener(|s,_:&RecycleFiles,_,cx|{
                let revision=s.collection.controller.persisted().revision;s.remove_collection_references(revision,cx);cx.stop_propagation();
            }))
            .on_action(cx.listener(|_,_:&RenameFile,_,cx|cx.stop_propagation()))
            .on_action(cx.listener(|s,_:&OpenSelected,_,cx|{s.operation_error("This collection action is not available yet".into(),cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&OpenWithSelected,_,cx|{s.operation_error("This collection action is not available yet".into(),cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&RevealSelected,_,cx|{s.operation_error("This collection action is not available yet".into(),cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&PropertiesSelected,_,cx|{s.operation_error("This collection action is not available yet".into(),cx);cx.stop_propagation();}))
            .on_action(cx.listener(|s,_:&CopyPathSelected,_,cx|{s.operation_error("This collection action is not available yet".into(),cx);cx.stop_propagation();}))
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
