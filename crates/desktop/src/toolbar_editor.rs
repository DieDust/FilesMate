//! Horizontal editor for the existing toolbar commands and persisted presentation.
use super::*;
use fm_platform_windows::accessibility::Role;
use fm_settings::{Toolbar, localization::tr};

use fm_settings::toolbar_layout::{EDIT_GROUPS, ITEM_KEYS, edit_group};

#[derive(Clone)]
struct ToolDrag { owner: EntityId, key: &'static str, label: String, theme: Entity<ThemeSnapshot> }
const TRAY: usize = EDIT_GROUPS.len();

#[derive(Clone, Copy, PartialEq)]
struct Placement { group: usize, before: Option<&'static str> }

#[derive(Default)]
pub(crate) struct EditorBounds {
    zones: [Option<Bounds<Pixels>>; TRAY + 1],
    chips: std::collections::BTreeMap<&'static str, Bounds<Pixels>>,
}

pub(crate) struct EditorDrag {
    key: &'static str,
    position: Option<Point<Pixels>>,
    placement: Option<Placement>,
}

fn move_tool(toolbar: &mut Toolbar, mut item: Item, key: &'static str, placement: Placement, primary: bool) {
    if placement.before == Some(key) { return; }
    if placement.group == TRAY {
        if !toolbar.is_stored(key, primary) {
            item.visible = false;
            toolbar.set_item(item).expect("known toolbar item");
        }
        toolbar.move_stored(key, placement.before, primary);
    } else {
        toolbar.hidden.retain(|action| action.key(false) != key);
        toolbar.stored_order.retain(|saved| saved != key);
        item.visible = true;
        item.group = (edit_group(key) != Some(placement.group)).then_some(placement.group as u8);
        toolbar.set_item(item).expect("known toolbar item");
        toolbar.move_item(key, placement.before);
    }
}
impl Render for ToolDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.read(cx);
        div().min_h(px(ui_style::Typography::CONTROL_HEIGHT)).px(px(8.)).py(px(3.))
            .flex().items_center().rounded(px(ui_style::CornerRadii::new(t).control))
            .border_1().border_color(rgb(t.accent)).bg(ui_style::surface(t,t.panel))
            .text_size(px(ui_style::Typography::BODY)).text_color(rgb(t.text)).child(self.label.clone())
    }
}

impl Browser {
    fn toolbar_stored(&self, key: &str, cx: &App) -> bool {
        self.preview_toolbar(cx).is_stored(key, self.is_primary)
    }

    fn draft_tool_placement(&self, cx: &App) -> Toolbar {
        let mut toolbar = self.preview_toolbar(cx);
        if let Some(drag) = self.functionality.toolbar_drag.as_ref().filter(|_| cx.has_active_drag()) {
            if let Some(placement) = drag.placement {
                move_tool(&mut toolbar, self.effective_toolbar_item(drag.key, cx), drag.key, placement, self.is_primary);
            }
        }
        toolbar
    }

    fn measure_tool_drop(&self, key: &'static str, position: Point<Pixels>, cx: &App) -> Option<Placement> {
        let bounds = self.functionality.toolbar_editor_bounds.borrow();
        let group = bounds.zones.iter().position(|zone| zone.is_some_and(|zone| zone.contains(&position)))?;
        if bounds.chips.get(key).is_some_and(|rect| rect.contains(&position)) {
            let existing = self.functionality.toolbar_drag.as_ref().and_then(|drag| drag.placement);
            return existing.filter(|old| old.group == group).or(Some(Placement { group, before: Some(key) }));
        }
        let draft = self.draft_tool_placement(cx);
        let before = self.tool_group_keys(&draft, group).into_iter().filter(|candidate| *candidate != key).find(|candidate| {
            bounds.chips.get(candidate).is_some_and(|rect| {
                let middle = rect.left() + rect.size.width / 2.;
                position.y < rect.top() || (position.y <= rect.bottom() && position.x < middle)
            })
        });
        Some(Placement { group, before })
    }

    fn tool_group_keys(&self, toolbar: &Toolbar, group: usize) -> Vec<&'static str> {
        if group == TRAY { return toolbar.stored_keys(self.is_primary); }
        toolbar.edit_keys(group).into_iter().filter(|key| !toolbar.is_stored(key, self.is_primary)).collect()
    }

    fn toolbar_restore(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let item = self.effective_toolbar_item(key,cx);
        self.edit_toolbar_config(|toolbar| {
            toolbar.hidden.retain(|a|a.key(false)!=key);
            toolbar.set_item(Item {visible:true,..item}).expect("known toolbar item");
        },cx);
        self.functionality.toolbar_selected=Some(key);
        cx.notify();
    }
    fn toolbar_drop(&mut self, key: &'static str, target: Option<&'static str>, group: usize, cx: &mut Context<Self>) {
        if edit_group(key).is_none() || group >= EDIT_GROUPS.len() || target == Some(key) { return; }
        self.apply_tool_placement(key, Placement { group, before: target }, cx);
    }

    fn apply_tool_placement(&mut self, key: &'static str, placement: Placement, cx: &mut Context<Self>) {
        let item = self.effective_toolbar_item(key, cx);
        let primary = self.is_primary;
        self.edit_toolbar_config(|toolbar| move_tool(toolbar, item, key, placement, primary), cx);
        self.functionality.toolbar_selected = Some(key);
        self.functionality.toolbar_options_anchor = None;
        record(serde_json::json!({"event":"toolbar_item_reordered","key":key,"before":placement.before,"group":placement.group}));
    }
    fn toolbar_step(&mut self, key: &'static str, forward: bool, cx: &mut Context<Self>) {
        let toolbar=self.preview_toolbar(cx);
        let Some(group)=toolbar.group_for(key) else {return;};
        let mut keys=toolbar.edit_keys(group);
        keys.retain(|candidate|!self.toolbar_stored(candidate,cx));
        let Some(at)=keys.iter().position(|candidate|*candidate==key) else {return;};
        let target=if forward {
            if at+1>=keys.len(){return;} keys.get(at+2).copied()
        } else { if at==0{return;} Some(keys[at-1]) };
        self.toolbar_drop(key,target,group,cx);
    }
    fn toolbar_editor_chip(&self,key:&'static str,selected:bool,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let d=self.settings_design(cx);
        let spec=ui_catalog::from_action_key(key).unwrap().spec();
        let item=self.effective_toolbar_item(key,cx);
        let default = chrome_ui::toolbar_plan::toolbar_label(key, chrome_ui::toolbar_plan::operation_label(key, spec.label, self.preferences.read(cx).prefs.operations.permanent_delete), &t, false);
        let label = item.accessible_text(default).to_owned();
        let visual_label=if item.label.as_deref()==Some(""){fm_settings::localization::tr("仅图标")}else{item.display_text(default)}.to_owned();
        if let Some((editing,input))=&self.functionality.label_edit {
            if editing==key {
                let frame=self.accessibility_frame.as_ref().expect("settings frame");
                let field=semantic::element(input.clone(),56510,1,Role::TextInput,fm_settings::localization::tr("工具显示文字"),
                    Some(semantic::Route::InputEntity(input.clone())),Some(input.read(cx).focus.clone()),frame)
                    .value(input.read(cx).buffer.text.clone());
                return div().id("toolbar-inline-rename").w(px(d.field*22.)).max_w_full().min_w_0().flex_none()
                    .p(px(8.)).rounded(px(ui_style::CornerRadii::new(&t).surface)).border_1().border_color(rgb(t.accent))
                    .child(field)
                    .into_any_element();
            }
        }
        let id=56400+ITEM_KEYS.iter().position(|candidate|*candidate==key).unwrap() as u64;
        let body=ui_style::choice_card(&t,ui_style::ChoiceCardState{selected,enabled:true})
            .min_h(px(d.control_height)).max_w_full().min_w_0().px(px(d.card_gap)).py(px(3.))
            .flex().items_center().gap(px(d.card_gap / 2.)).text_size(px(d.field)).line_height(relative(1.35))
            .when(key == crate::alphabet_rail::TOOLBAR_KEY, |body| body.child(div().text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).child("A–Z")))
            .children(spec.icon.filter(|_| key != crate::alphabet_rail::TOOLBAR_KEY).map(|icon|match key {
                "new-file-window"=>chrome_ui::Icon::NewWindow,
                "split-workspace"=>chrome_ui::Icon::SplitVertical,
                "folder-size-menu"=>chrome_ui::Icon::FolderSize,
                "collection"=>chrome_ui::Icon::Collection,
                "preview-pane"=>chrome_ui::Icon::RightPane,
                _=>icon.into(),
            }.render(&t,16.,t.text)))
            .child(div().min_w_0().truncate().child(visual_label));
        let focus=self.semantic_focus(id,cx);let click_focus=focus.clone();let key_focus=focus.clone();
        let measured = std::rc::Rc::new(std::cell::Cell::new(None));
        let bounds = measured.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|{
            s.functionality.toolbar_selected = Some(key);
            s.functionality.toolbar_options_anchor = measured.get();
            s.functionality.label_edit = None;
            cx.notify();
        });
        let click=run.clone();let keyboard=run.clone();
        let control=body.id(("toolbar-editor-action",id)).relative().track_focus(&focus).tab_stop(true).cursor_pointer()
            .child(canvas(move |b, _, _| bounds.set(Some(point(b.left(), b.bottom() + px(4.)))), |_, _, _, _| {})
                .absolute().inset_0().size_full())
            .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{
                if !e.is_keyboard(){w.focus(&click_focus);if e.click_count()==2{s.edit_toolbar_label(key,cx);}else{click(s,cx);}}
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if !e.is_held && key_focus.is_focused(w) {
                    if e.keystroke.key=="f2" {s.edit_toolbar_label(key,cx);cx.stop_propagation();}
                    else if e.keystroke.modifiers.alt && matches!(e.keystroke.key.as_str(), "left" | "right") {
                        s.toolbar_step(key, e.keystroke.key == "right", cx);
                        cx.stop_propagation();
                    }
                    else if matches!(e.keystroke.key.as_str(),"enter"|"space"){keyboard(s,cx);cx.stop_propagation();}
                }
            }))
            .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
                s.functionality.toolbar_selected=Some(key);
                let mut actions=std::collections::BTreeMap::<u64,semantic::Command>::new();
                actions.insert(56520,std::rc::Rc::new(move|s,cx|s.edit_toolbar_label(key,cx)));
                actions.insert(56521,std::rc::Rc::new(move|s,cx|{
                    s.change_toolbar_item(key,|item|item.restore_label(),cx);s.functionality.label_edit=None;
                }));
                s.functionality.toolbar_options_anchor = None;
                actions.insert(56522, std::rc::Rc::new(move |s, cx|
                    s.change_toolbar_item(key, |item| item.set_icon_visible(!item.icon_visible()), cx)));
                actions.insert(56523, std::rc::Rc::new(move |s, cx|
                    s.change_toolbar_item(key, |item| item.set_text_visible(!item.text_visible()), cx)));
                let item = s.effective_toolbar_item(key, cx);
                use ui_catalog::Glyph;
                let icons = std::collections::BTreeMap::from([
                    (56522, Glyph::View.into()),
                    (56523, Glyph::Label.into()),
                    (56520, Glyph::Rename.into()),
                    (56521, Glyph::Undo.into()),
                ]);
                s.open_chrome_menu(chrome_ui::model::Model::plain(vec![
                    chrome_ui::model::Item::command(56522, tr(if item.icon_visible() { "隐藏图标" } else { "显示图标" })),
                    chrome_ui::model::Item::command(56523, tr(if item.text_visible() { "隐藏名称" } else { "显示名称" })),
                    chrome_ui::model::Item::command(56520,fm_settings::localization::tr("重命名")).shortcut("F2"),
                    chrome_ui::model::Item::command(56521,fm_settings::localization::tr("恢复默认名称")),
                ]),icons,actions,e.position,w,cx);cx.stop_propagation();
            }));
        let chip=semantic::element(control,id,1,Role::RadioButton,&label,
            Some(semantic::Route::Button{key:"settings-control",run}),Some(focus),
            self.accessibility_frame.as_ref().expect("settings frame")).checked(selected);
        let measures = self.functionality.toolbar_editor_bounds.clone();
        let dragging = cx.has_active_drag() && self.functionality.toolbar_drag.as_ref().is_some_and(|drag| {
            drag.key == key && drag.placement.is_some()
        });
        let mut wrapper = div().id(("toolbar-editor-chip", id)).relative().flex_none().max_w_full()
            .when(dragging, |div| div.opacity(0.45)).child(chip);
        if edit_group(key).is_some() {
            let owner = cx.weak_entity();
            wrapper = wrapper.cursor_pointer()
                .child(canvas(move |bounds, _, _| { measures.borrow_mut().chips.insert(key, bounds); }, |_, _, _, _| {})
                    .absolute().inset_0().size_full())
                .on_drag(ToolDrag { owner: cx.entity_id(), key, label, theme: self.theme.clone() }, move |drag: &ToolDrag, _, _, cx| {
                    let _ = owner.update(cx, |host, cx| {
                        host.functionality.toolbar_options_anchor = None;
                        host.functionality.toolbar_drag = Some(EditorDrag { key, position: None, placement: None });
                        cx.notify();
                    });
                    cx.new(|_| drag.clone())
                });
        }
        wrapper.into_any_element()
    }

    fn render_toolbar_item_options(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.functionality.toolbar_selected?;
        let anchor = self.functionality.toolbar_options_anchor?;
        let t = self.theme.read(cx).clone();
        let item = self.effective_toolbar_item(selected,cx);
        let shown = !self.toolbar_stored(selected,cx);
        let spec = ui_catalog::from_action_key(selected)?.spec();
        let default = chrome_ui::toolbar_plan::toolbar_label(selected, chrome_ui::toolbar_plan::operation_label(selected, spec.label, self.preferences.read(cx).prefs.operations.permanent_delete), &t, false);
        let name = item.accessible_text(default).to_owned();
        let visible = self.settings_toggle(56500, tr("显示工具"), shown, move |host, cx| {
            if shown { host.change_toolbar_item(selected, |item| item.visible = false, cx); }
            else { host.toolbar_restore(selected, cx); }
        }, cx);
        let icon = self.settings_toggle(56503, tr("显示图标"), item.icon_visible(), move |host, cx| {
            host.change_toolbar_item(selected, |item| item.set_icon_visible(!item.icon_visible()), cx);
        }, cx);
        let text = self.settings_toggle(56501, tr("显示名称"), item.text_visible(), move |host, cx| {
            host.change_toolbar_item(selected, |item| item.set_text_visible(!item.text_visible()), cx);
        }, cx);
        let glyph = if selected == crate::alphabet_rail::TOOLBAR_KEY {
            div().flex_none().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(t.accent)).child("A–Z")
        } else {
            ui_style::glyph(spec.icon.unwrap_or(ui_catalog::Glyph::More), 16., t.accent)
        };
        let heading = div().min_w_0().flex().items_center().gap(px(7.)).pb(px(5.))
            .border_b_1().border_color(rgb(t.border))
            .child(glyph)
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
            .child(self.management_action(56502, tr("重命名"), ui_catalog::Glyph::Rename, true, move |host,cx| {
                host.functionality.toolbar_options_anchor = None;
                host.edit_toolbar_label(selected, cx);
            }, cx));
        let mut body = crate::notification_card::popover(&t, "toolbar-item-options", 196.)
            .p(px(9.)).gap(px(3.)).child(heading);
        for (label, toggle) in [("显示工具", visible), ("显示图标", icon), ("显示名称", text)] {
            body = body.child(div().w_full().min_w_0().min_h(px(26.)).flex_none()
                .flex().items_center().gap(px(8.))
                .child(div().flex_1().min_w_0().whitespace_nowrap().truncate()
                    .text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(tr(label)))
                .child(div().flex_none().child(toggle)));
        }
        let body = body
            .on_mouse_down_out(cx.listener(|host, _, _, cx| {
                host.functionality.toolbar_options_anchor = None;
                cx.notify();
            }));
        Some(deferred(anchored().position_mode(AnchoredPositionMode::Window).position(anchor)
            .snap_to_window_with_margin(px(10.)).child(ui_style::appear_menu("toolbar-preferences", body, &t, false)))
            .with_priority(89).into_any_element())
    }
    pub(super) fn render_inline_toolbar_editor(&self,width:f32,window:&Window,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();
        div().id("toolbar-inline-editor").w(px(width.max(0.))).max_w(px(width.max(0.))).min_w_0()
            .h(px((f32::from(window.viewport_size().height)-240.).clamp(100.,360.))).flex_none().flex().flex_col().gap(px(t.gap)).p(px(t.gap))
            .bg(ui_style::surface(&t,t.panel)).border_b_1().border_color(rgb(t.border))
            .on_key_down(cx.listener(|s,e:&KeyDownEvent,_,cx|{if e.keystroke.key=="escape"{s.close_toolbar_editor(cx);cx.stop_propagation();}}))
            .child(div().flex_none().flex().justify_end().gap(px(t.gap))
                .child(self.management_action(56530, fm_settings::localization::tr("关闭工具栏编辑"), ui_catalog::Glyph::Close, true,
                    |host, cx| host.close_toolbar_editor(cx), cx)))
            .child(div().id("toolbar-inline-editor-scroll").flex_1().min_h_0().overflow_y_scroll()
                .child(self.render_toolbar_customization((width-t.gap*2.).max(0.),window,cx)))
            .into_any_element()
    }
    pub(crate) fn render_toolbar_customization(&self,width:f32,window:&Window,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let d=self.settings_design(cx);
        let toolbar = self.draft_tool_placement(cx);
        let accent = t.accent;
        let inner = d.panel(width).content;
        let selected = self.functionality.toolbar_selected;
        let preview = self.render_toolbar_live_preview(toolbar.clone(), inner, window, cx);
        let titles = [tr("文件操作"), tr("视图操作"), tr("隐藏")];
        let label_width = titles.iter().map(|title| self.settings_text_width(title, d.field,
            FontWeight::SEMIBOLD, window, cx)).fold(0., f32::max);
        let inline = inner >= label_width + d.card_gap + d.control_height * 8.;
        let zone_width = if inline { inner - label_width - d.card_gap } else { inner };
        let inset = d.card_gap / 2.;
        let owner = cx.weak_entity();
        let mut layout = div().id("toolbar-editor-live-layout").w(px(inner)).max_w_full().min_w_0()
            .flex().flex_col().gap(px(d.card_gap / 2.))
            .on_drag_move::<ToolDrag>(move |event, _, cx| {
                let drag = event.drag(cx);
                let position = event.event.position;
                if !event.bounds.contains(&position) { return; }
                let (id, key) = (drag.owner, drag.key);
                let _ = owner.update(cx, |host, cx| {
                    if id != cx.entity_id() { return; }
                    let Some(session) = host.functionality.toolbar_drag.as_ref().filter(|session| session.key == key) else { return; };
                    if session.position.is_some_and(|old| {
                        f32::from(old.x - position.x).abs().max(f32::from(old.y - position.y).abs()) < 4.
                    }) { return; }
                    let placement = host.measure_tool_drop(key, position, cx);
                    let session = host.functionality.toolbar_drag.as_mut().unwrap();
                    session.position = Some(position);
                    if session.placement != placement {
                        session.placement = placement;
                        cx.notify();
                    }
                });
            })
            .on_drop(cx.listener(|host, drag: &ToolDrag, window, cx| {
                if drag.owner != cx.entity_id() { return; }
                let placement = host.measure_tool_drop(drag.key, window.mouse_position(), cx);
                host.functionality.toolbar_drag = None;
                if let Some(placement) = placement {
                    host.apply_tool_placement(drag.key, placement, cx);
                }
                cx.notify();
                cx.stop_propagation();
            }));
        for (group, title) in titles.into_iter().enumerate() {
            let keys = self.tool_group_keys(&toolbar, group);
            let empty = keys.is_empty();
            let chips = keys.into_iter().map(|key| self.toolbar_editor_chip(key, Some(key) == selected, cx)).collect::<Vec<_>>();
            let measures = self.functionality.toolbar_editor_bounds.clone();
            let row = div().id(("toolbar-editor-zone", group)).relative().w(px(zone_width)).max_w_full()
                .min_w_0().min_h(px(d.control_height + inset * 2. + 2.)).flex_none()
                .p(px(inset)).rounded(px(ui_style::CornerRadii::new(&t).control))
                .border_1().border_color(rgb(ui_style::blend(t.border, t.panel, 0.68)))
                .bg(ui_style::surface(&t, t.canvas)).flex().flex_wrap().items_center().gap(px(inset))
                .when(empty, |body| body.child(self.settings_note(tr(if group == TRAY {
                    "将工具拖到这里隐藏"
                } else {
                    "将命令拖到这里"
                }), cx)))
                .children(chips).drag_over::<ToolDrag>(move |row, _, _, _| row.border_color(rgb(accent)))
                .child(canvas(move |bounds, _, _| measures.borrow_mut().zones[group] = Some(bounds), |_, _, _, _| {})
                    .absolute().inset_0().size_full());
            layout = layout.child(div().w_full().min_w_0().flex_none().flex().items_start()
                .gap(px(if inline { d.card_gap } else { inset }))
                .when(!inline, |group| group.flex_col())
                .child(self.settings_subtitle(title, cx).flex_none()
                    .when(inline, |caption| caption.w(px(label_width))
                        .min_h(px(d.control_height + inset * 2. + 2.)).flex().items_center()))
                .child(row));
        }
        let layout = div().w_full().min_w_0().flex().flex_col().gap(px(d.card_gap / 2.))
            .child(preview).child(self.settings_divider(cx)).child(layout);
        let fixed=div().w(px(inner)).max_w_full().min_w_0().flex().flex_wrap().gap(px(inset)).children(ITEM_KEYS.into_iter().filter(|key|edit_group(key).is_none())
            .map(|key|self.toolbar_editor_chip(key,Some(key)==selected,cx)));
        let bookmarks=self.settings_toggle(56100,fm_settings::localization::tr("显示书签栏"),self.preview_bookmark_bar(cx),|s,cx|{
            s.preferences.update(cx, |state, cx| state.change(|prefs| {
                prefs.bookmark_bar_visible = !prefs.bookmark_bar_visible;
            }, cx));
        },cx);
        let fixed=div().w_full().min_w_0().flex().flex_col().gap(px(inset)).child(fixed)
            .child(self.settings_divider(cx))
            .child(self.settings_inline_row_sized(fm_settings::localization::tr("显示书签栏"),"",inner,d.toggle_width,bookmarks,cx));
        self.settings_stack(cx)
            .child(self.settings_card("toolbar-editor-layout",fm_settings::localization::tr("工具栏布局"),width,layout,cx))
            .child(self.settings_card("toolbar-editor-fixed",fm_settings::localization::tr("导航栏与其他固定入口"),width,fixed,cx))
            .child(div().w_full().min_w_0().flex_none().flex().justify_end()
                .child(self.settings_button(56505,fm_settings::localization::tr("恢复默认工具栏"),self.preferences.read(cx).sidebar_writable(),|s,cx|{
                    s.edit_toolbar_config(|toolbar|*toolbar=Default::default(),cx);
                    if s.preview_toolbar(cx) == Default::default() {
                        s.operations.update(cx, |hub,cx| {
                            hub.delete_feedback.settings_result(fm_settings::localization::tr("已恢复默认工具栏").into(), String::new(), false);
                            cx.notify();
                        });
                    }
                    s.functionality.label_edit=None;s.functionality.toolbar_selected=None;s.functionality.toolbar_options_anchor=None;cx.notify();
                },cx)))
            .children(self.render_toolbar_item_options(cx))
            .into_any_element()
    }
}

fn toolbar_preview_face(key: &'static str, item: &Item, theme: &ThemeSnapshot, permanent: bool) -> AnyElement {
    if key == crate::alphabet_rail::TOOLBAR_KEY {
        return crate::alphabet_rail::toolbar_face(item, theme, false, true).into_any_element();
    }
    let spec = ui_catalog::from_action_key(key).unwrap().spec();
    let label = chrome_ui::toolbar_plan::toolbar_label(key, chrome_ui::toolbar_plan::operation_label(key, spec.label, permanent), theme, true);
    chrome_ui::toolbar_action_face(key, item.accessible_text(label).to_owned(),
        spec.icon.unwrap_or(ui_catalog::Glyph::More), item.icon_visible(), item.text_visible(),
        true, false, false, true, theme).into_any_element()
}

impl Browser {
    fn render_toolbar_live_preview(&self, toolbar: Toolbar, width: f32, window: &Window,
        cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme.read(cx).clone();
        let permanent = self.preferences.read(cx).prefs.operations.permanent_delete;
        let (keys, plan, more, toolbar) = chrome_ui::toolbar_plan::measured_plan(toolbar, width, &theme, window, self.is_primary, true, false, permanent);
        let mut left = Vec::new();
        let mut right = Vec::new();
        for key in plan.primary.iter().filter_map(|key| keys.iter().copied().find(|candidate| candidate == key)) {
            let face = toolbar_preview_face(key, &toolbar.item(key), &theme, permanent);
            if toolbar.group_for(key) == Some(1) { right.push(face); } else { left.push(face); }
        }
        div().id("live-toolbar-preview").w_full().min_w_0().flex_none().flex().flex_col().gap(px(6.))
            .child(self.settings_subtitle(tr("实时预览"), cx))
            .child(div().w_full().min_w_0().overflow_hidden()
                .rounded(px(ui_style::CornerRadii::new(&theme).surface))
                .border_1().border_color(rgb(theme.border))
                .child(chrome_ui::toolbar_with_overflow(left, right,
                    more.then(|| toolbar_preview_face("menu", &toolbar.item("menu"), &theme, permanent)), &theme)))
            .into_any_element()
    }
}
