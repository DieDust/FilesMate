//! A selected-parent menu preview. Editing never invokes file or native commands.
use crate::{Browser,semantic,ui_style,ui_catalog::Glyph,settings_tab::appearance::{MenuScrollArea, SettingsUi}};
use gpui::{prelude::*,*};
use fm_settings::context_menu::{COMPRESS_COPY,ContextMenuPreferences,SEARCH_COMMANDS,WINDOWS_EXTENSIONS,tree::{MenuTree,Kind,Node,Error,NATIVE_ESCAPE}};
use fm_contracts::{ThemeSnapshot,context_menu::MENU_COMMANDS};
use std::collections::{BTreeMap, BTreeSet};
#[path = "context_menu_editing.rs"]
pub(crate) mod editing;
use editing::{caption, Edit, Target};
#[path = "menu_library_icons.rs"]
pub(crate) mod library_icons;
#[path = "menu_library_sources.rs"]
pub(crate) mod library_sources;
use library_sources::Source;
use fm_settings::localization::{format as localized, tr};
#[derive(Clone)]struct Drag {owner:EntityId,node:u64,label:String,original:ContextMenuPreferences,theme:Entity<ThemeSnapshot>}
#[derive(Clone, PartialEq)]
pub(crate) struct MenuPlacement {
    node: u64,
    original: ContextMenuPreferences,
    parent: Option<u64>,
    before: Option<u64>,
    hidden: bool,
    position: Point<Pixels>,
}

fn project_move(prefs: &ContextMenuPreferences, node: u64, parent: Option<u64>, before: Option<u64>,
    hidden: bool) -> Result<Option<ContextMenuPreferences>, String> {
    let mut draft = prefs.clone();
    let catalog = prefs.command_catalog();
    let mut tree = prefs.effective_tree()?;
    let key = tree.nodes.iter().find(|item| item.id == node).and_then(|item| match &item.kind {
        Kind::Command(key) => Some(key.clone()),
        _ => None,
    });
    let saved = tree.clone();
    if hidden { tree.hide(node, &catalog) } else { tree.move_node(node, parent, before, &catalog) }
        .map_err(|error| menu_edit_error(error).to_owned())?;
    if saved == tree { return Ok(None); }
    draft.save_tree(tree)?;
    if let Some(key) = key {
        let mut keys = draft.quick_keys();
        keys.retain(|candidate| *candidate != key);
        draft.quick_commands = Some(keys);
    }
    Ok(Some(draft))
}

struct DragPreview { label: String, theme: Entity<ThemeSnapshot>, offset: Point<Pixels> }

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::navigation::reference_drag_chip(&self.label,self.theme.read(cx),Some(self.offset))
    }
}
fn drag_preview(value: &Drag, offset: Point<Pixels>, _: &mut Window, cx: &mut App) -> Entity<DragPreview> {
    cx.new(|_| DragPreview { label: value.label.clone(), theme: value.theme.clone(), offset })
}
fn label(n:&Node)->String{match &n.kind{
 Kind::Group(s)=>s.clone(),Kind::Separator=>tr("分隔线").into(),Kind::Command(key)=>{
  if let Some(s)=key.strip_prefix("shell:"){return s.replace('&',"");}
  match key.as_str(){"system-reveal"=>tr("在文件夹中定位").into(),"system-preview"=>tr("预览").into(),SEARCH_COMMANDS=>tr("commands.find_in_menu").into(),COMPRESS_COPY=>tr("compression.command").into(),WINDOWS_EXTENSIONS=>tr("context.compact.windows_extensions").into(),NATIVE_ESCAPE=>tr("显示完整 Windows 菜单").into(),_=>MENU_COMMANDS.iter().find(|s|s.key==key).map(|s|fm_settings::localization::tr(s.label).into()).unwrap_or_else(||key.clone())}
 }}}
fn menu_icon(cache: &library_icons::ArtworkCache, node: &Node, preferences: &fm_settings::Preferences, side: f32, ink: u32) -> AnyElement {
    if let Kind::Command(key) = &node.kind {
        if let Some(icon) = cache.render(preferences, key, side) {
            return icon;
        }
    }
    ui_style::glyph(glyph(node), side, ink).into_any_element()
}

fn glyph(node: &Node) -> Glyph {
    match &node.kind {
        Kind::Group(_) => Glyph::MoreActions,
        Kind::Separator => Glyph::More,
        Kind::Command(key) => match key.as_str() {
            WINDOWS_EXTENSIONS => Glyph::Extensions,
            NATIVE_ESCAPE => Glyph::More,
            SEARCH_COMMANDS => Glyph::Search,
            COMPRESS_COPY => Glyph::Compress,
            "system-preview" => Glyph::Preview,
            "system-reveal" => Glyph::Locate,
            _ => MENU_COMMANDS.iter().find(|spec| spec.key == key)
                .map(|spec| Glyph::file_action(spec.command))
                .unwrap_or(Glyph::ContextMenu),
        },
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn editor_matches_live_context_menu_artwork() {
    let icon = |key: &str| glyph(&Node {
        id: 1, parent: None, hidden: false, kind: Kind::Command(key.into()),
    });
    for spec in MENU_COMMANDS {
        assert_eq!(icon(spec.key), Glyph::file_action(spec.command), "{}", spec.key);
    }
    assert_eq!(icon("shell:Unknown"), Glyph::ContextMenu);
    assert_eq!(icon(COMPRESS_COPY), Glyph::Compress);
    assert_eq!(icon(WINDOWS_EXTENSIONS), Glyph::Extensions);
}
fn locked(n:&Node)->bool{matches!(&n.kind,Kind::Command(k)if k==NATIVE_ESCAPE)}
fn menu_edit_error(error:Error)->&'static str{tr(match error{
 Error::InvalidTarget=>"请选择另一位置放下",
 Error::Cycle|Error::CommandParent=>"不能把菜单移入自身或普通操作中",
 Error::TooDeep=>"最多支持三级菜单",
 Error::ProtectedEscape=>"完整 Windows 菜单入口需要保留",
 Error::EmptyLabel=>"请输入有效的分组名称",
 Error::TooManyNodes=>"菜单项目已达上限",
 _=>"菜单已变化，请重新选择后再试",
})}
// Neither ordinary upper rows nor the hidden panel act as an append target.
fn menu_drop_after_last(row:Option<(f32,f32)>,y:f32)->bool{
 row.is_some_and(|(top,height)|height>0.&&y>=top+height/2.&&y<top+height)
}

impl Browser {
 fn change_menu_quick(&mut self,ui:&Entity<SettingsUi>,key:String,before:Option<String>,remove:bool,cx:&mut Context<Self>){
  if !self.preferences.read(cx).sidebar_writable(){ui.update(cx,|u,cx|{u.menu_feedback=Some(tr("设置当前只读，未修改菜单").into());cx.notify();});return;}
  let mut p=self.preferences.read(cx).prefs.context_menu.clone();let mut keys=p.quick_keys();
  if remove {
   keys.retain(|k| k != &key);
  } else {
   let replace = before.as_ref().and_then(|target|keys.iter().position(|k| k == target));
   if fm_settings::context_menu::quick::leaf(&key) && !keys.contains(&key) && keys.len() == 5 && replace.is_some() {
    keys[replace.unwrap()] = key.clone();
   } else if !fm_settings::context_menu::quick::insert(&mut keys,key.clone(),before.as_deref()) {
    ui.update(cx,|u,cx|{u.menu_feedback=Some(tr("顶栏可放五个普通操作。拖到已占用的位置可替换该项。").into());cx.notify();});
    return;
   }
   let Ok(mut tree) = p.effective_tree() else { return; };
   let Some(node) = tree.nodes.iter().find(|n|matches!(&n.kind,Kind::Command(k)if k==&key)) else { return; };
   if (node.hidden || node.parent.is_some()) && tree.move_node(node.id,None,None,&p.command_catalog()).is_err() { return; }
   if p.save_tree(tree).is_err() { return; }
  }
  p.quick_commands=Some(keys);
  self.preferences.update(cx,|s,cx|s.change(|prefs|prefs.context_menu=p,cx));ui.update(cx,|u,cx|{u.menu_feedback=None;cx.notify();});cx.notify();
 }
 fn drop_menu_quick(&mut self,d:&Drag,before:Option<String>,ui:&Entity<SettingsUi>,cx:&mut Context<Self>){
  if d.owner!=cx.entity_id()||self.preferences.read(cx).prefs.context_menu!=d.original{return;}
  let Ok(t)=d.original.effective_tree()else{return;};let Some(n)=t.nodes.iter().find(|n|n.id==d.node)else{return;};
  if let Kind::Command(k)=&n.kind{self.change_menu_quick(ui,k.clone(),before,false,cx);}else{ui.update(cx,|u,cx|{u.menu_feedback=Some(tr("分组不能放入顶栏，请放到下方菜单列").into());cx.notify();});}
 }
 fn menu_editor_rail(&self,scroll:ScrollHandle,area:MenuScrollArea,ui:&Entity<SettingsUi>,cx:&mut Context<Self>)->AnyElement{
  use std::{cell::Cell,rc::Rc};
  let t=self.theme.read(cx).clone();let bounds=Rc::new(Cell::new(Bounds::<Pixels>::default()));let measured=bounds.clone();
  let grab=ui.update(cx,|u,_|u.menu_rail_grabs.entry(area).or_insert_with(||Rc::new(Cell::new(None))).clone());let draw_grab=grab.clone();let paint=scroll.clone();let pressed=scroll;let owner=cx.entity().downgrade();let drag_owner=owner.clone();
  let rail = match area {
   MenuScrollArea::Branch(parent) => ("menu-branch-rail", parent.unwrap_or(0)),
   MenuScrollArea::Library => ("menu-library-rail", 0),
   MenuScrollArea::Hidden => ("menu-hidden-rail", 0),
  };
  div().id(rail).absolute().right(px(1.)).top(px(3.)).bottom(px(3.)).w(px(8.))
   .child(canvas(move|b,_,_|measured.set(b),move|b,_,w,_|{
    let height=f32::from(b.size.height);let max=f32::from(paint.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);
    if max>0.{w.paint_quad(fill(Bounds::new(point(b.left()+px(3.),b.top()+px(g.thumb_top(-f32::from(paint.offset().y)))),size(px(4.),px(g.thumb))),rgba((t.muted<<8)|0x80)).corner_radii(px(2.)));}
    let drag=draw_grab.clone();let h=paint.clone();let owner=drag_owner.clone();
    w.on_mouse_event(move|e:&MouseMoveEvent,phase,_,cx|{if phase!=DispatchPhase::Capture{return;}let Some(offset)=drag.get()else{return;};if e.pressed_button!=Some(MouseButton::Left){drag.set(None);return;}
     let max=f32::from(h.max_offset().height).max(0.);let g=crate::scrollbar::Geometry::new(height,height+max);h.set_offset(point(h.offset().x,px(-g.scroll_at(f32::from(e.position.y-b.top())-offset))));let _=owner.update(cx,|_,cx|cx.notify());cx.stop_propagation();
    });let drag=draw_grab.clone();w.on_mouse_event(move|_:&MouseUpEvent,phase,_,_|{if phase==DispatchPhase::Capture{drag.set(None);}});
   }).size_full())
   .on_mouse_down(MouseButton::Left,move|e,_,cx|{let b=bounds.get();let height=f32::from(b.size.height);let max=f32::from(pressed.max_offset().height);if max <= 0. || height <= 0. { return; }let g=crate::scrollbar::Geometry::new(height,height+max);let y=f32::from(e.position.y-b.top());let top=g.thumb_top(-f32::from(pressed.offset().y));let offset=if y>=top&&y<=top+g.thumb{y-top}else{g.thumb/2.};grab.set(Some(offset));pressed.set_offset(point(pressed.offset().x,px(-g.scroll_at(y-offset))));let _=owner.update(cx,|_,cx|cx.notify());cx.stop_propagation();}).into_any_element()
 }

 fn change_menu_tree(&mut self,ui:&Entity<SettingsUi>,change:impl FnOnce(&mut MenuTree,&BTreeSet<String>)->Result<(),Error>,cx:&mut Context<Self>){
  if !self.preferences.read(cx).sidebar_writable(){ui.update(cx,|u,cx|{u.menu_feedback=Some(tr("设置当前只读，未修改菜单").into());cx.notify();});return;}
  let mut p=self.preferences.read(cx).prefs.context_menu.clone();let catalog=p.command_catalog();
  let result=p.effective_tree().and_then(|mut t|{
   let before = t.clone();
   change(&mut t,&catalog).map_err(|e|menu_edit_error(e).to_owned())?;
   if t == before { return Ok(()); }
   p.save_tree(t)
  });
  match result{Ok(())=>{self.preferences.update(cx,|s,cx|s.change(|prefs|prefs.context_menu=p,cx));ui.update(cx,|u,cx|{u.menu_feedback=None;cx.notify();});},Err(e)=>ui.update(cx,|u,cx|{u.menu_feedback=Some(e);cx.notify();})};cx.notify();
 }
 fn preview_menu_drop(&self, ui: Entity<SettingsUi>, parent: Option<u64>, before: Option<u64>, hidden: bool,
    cx: &mut Context<Self>) -> impl Fn(&DragMoveEvent<Drag>, &mut Window, &mut App) + 'static {
    let owner = cx.weak_entity();
    move |event, _, cx| {
        let position = event.event.position;
        if !event.bounds.contains(&position) { return; }
        let drag = event.drag(cx).clone();
        let _ = owner.update(cx, |host, cx| {
            if drag.owner != cx.entity_id() || host.preferences.read(cx).prefs.context_menu != drag.original
                || !host.preferences.read(cx).sidebar_writable() || before == Some(drag.node) || parent == Some(drag.node) { return; }
            let current = ui.read(cx).menu_drag_placement.as_ref();
            if current.is_some_and(|current| current.node == drag.node &&
                f32::from(current.position.x - position.x).abs().max(f32::from(current.position.y - position.y).abs()) < 3.) {
                return;
            }
            let value = MenuPlacement { node: drag.node, original: drag.original.clone(), parent, before, hidden, position };
            if project_move(&drag.original, drag.node, parent, before, hidden).is_err() { return; }
            ui.update(cx, |state, cx| { state.menu_drag_placement = Some(value); cx.notify(); });
            cx.notify();
        });
    }
 }

 fn drop_menu_node(&mut self,d:&Drag,parent:Option<u64>,before:Option<u64>,hide:bool,ui:&Entity<SettingsUi>,cx:&mut Context<Self>){
    if d.owner!=cx.entity_id()||self.preferences.read(cx).prefs.context_menu!=d.original{
        ui.update(cx,|u,cx|{u.menu_feedback=Some(tr("菜单已变化，请重新拖动").into());cx.notify();});return;
    }
    let placement = ui.update(cx, |state, cx| { cx.notify(); state.menu_drag_placement.take() });
    let (parent, before, hide) = placement.filter(|p| p.node == d.node && p.original == d.original && p.hidden == hide)
        .map_or((parent, before, hide), |p| (p.parent, p.before, p.hidden));
    if before == Some(d.node) || parent == Some(d.node) || !self.preferences.read(cx).sidebar_writable() { cx.notify(); return; }
    match project_move(&d.original, d.node, parent, before, hide) {
        Ok(Some(draft)) => {
            self.preferences.update(cx, |state, cx| state.change(|prefs| prefs.context_menu = draft, cx));
            ui.update(cx, |state, cx| { state.menu_feedback = None; cx.notify(); });
        }
        Ok(None) => {}
        Err(error) => ui.update(cx, |state, cx| { state.menu_feedback = Some(error); cx.notify(); }),
    }
    cx.notify();
 }

 pub(super) fn reset_context_menu_layout(&mut self, ui: &Entity<SettingsUi>, cx: &mut Context<Self>) {
    if !self.preferences.read(cx).sidebar_writable() { return; }
    self.preferences.update(cx, |state, cx| state.change(|prefs| {
        prefs.context_menu.tree = None;
        prefs.context_menu.layout.clear();
        prefs.context_menu.hidden_entries.clear();
        prefs.context_menu.quick_commands = None;
        prefs.extensions.remove(editing::LABELS);
    }, cx));
    ui.update(cx, |state, cx| {
        state.menu_popup = None;
        state.menu_path.clear();
        state.menu_selected = None;
        state.menu_drag_placement = None;
        state.menu_feedback = None;
        cx.notify();
    });
    self.operations.update(cx, |hub, cx| {
        hub.delete_feedback.settings_result("已恢复默认右键菜单".into(), String::new(), false);
        cx.notify();
    });
    cx.notify();
 }
 fn select_menu_node(&mut self,ui:&Entity<SettingsUi>,node:Node,depth:usize,cx:&mut Context<Self>){
  let group_name = node.kind.is_group().then(|| caption(&node, &self.preferences.read(cx).prefs));
  ui.update(cx,|u,cx|{u.menu_selected=Some(node.id);u.menu_path.truncate(depth);
   if let Some(name)=group_name {if !node.hidden {u.menu_path.push(node.id);} if u.menu_edit.is_none(){u.menu_label.update(cx,|i,cx|{i.buffer.text=name;i.buffer.marked=None;let n=i.buffer.text.len();i.buffer.selection=n..n;i.buffer.anchor=n;cx.notify();});}}
   cx.notify();});cx.notify();
 }
 fn drop_menu_into_new_group(&mut self, drag: &Drag, command: u64, ui: &Entity<SettingsUi>, cx: &mut Context<Self>) {
    if drag.owner != cx.entity_id() || drag.node == command || !self.preferences.read(cx).sidebar_writable() { return; }
    let mut all = self.preferences.read(cx).prefs.clone();
    if all.context_menu != drag.original { return; }
    let catalog = all.context_menu.command_catalog();
    let result = (|| {
        let mut tree = all.context_menu.effective_tree()?;
        let target = tree.nodes.iter().find(|node| node.id == command && !node.hidden && !locked(node)
            && matches!(node.kind, Kind::Command(_)) && !node.kind.is_group()).cloned().ok_or("菜单项目已变化")?;
        let name = caption(&target, &all);
        let quick_before = all.context_menu.quick_keys();
        let keys: Vec<_> = quick_before.into_iter().filter(|key| !tree.nodes.iter().any(|node|
            matches!(node.id, id if id == command || id == drag.node) && matches!(&node.kind, Kind::Command(k) if k == key))).collect();
        let edit = |error| menu_edit_error(error).to_owned();
        let group = tree.add(Kind::Group(name), target.parent, &catalog).map_err(edit)?;
        tree.move_node(group, target.parent, Some(target.id), &catalog).map_err(edit)?;
        tree.move_node(target.id, Some(group), None, &catalog).map_err(edit)?;
        tree.move_node(drag.node, Some(group), None, &catalog).map_err(edit)?;
        let path = editing::group_path(&tree, group);
        all.context_menu.save_tree(tree)?;
        all.context_menu.quick_commands = Some(keys);
        Ok::<_, String>((group, path))
    })();
    match result {
        Ok((group, path)) => {
            self.preferences.update(cx, |state, cx| state.change(|p| p.context_menu = all.context_menu, cx));
            ui.update(cx, |state, cx| {
                state.menu_path = path;
                state.menu_selected = Some(group);
                state.menu_feedback = None;
                cx.notify();
            });
        }
        Err(error) => ui.update(cx, |state, cx| { state.menu_feedback = Some(error); cx.notify(); }),
    }
    cx.notify();
 }
 fn menu_editor_row(&self,node:&Node,parent:Option<u64>,depth:usize,last:bool,prefs:&ContextMenuPreferences,ui:Entity<SettingsUi>,cx:&mut Context<Self>)->Stateful<Div>{
  let t=self.theme.read(cx).clone();let m=crate::chrome_ui::metrics(&t);let id=node.id;let group=node.kind.is_group();let separator=matches!(node.kind,Kind::Separator);let is_selected=ui.read(cx).menu_selected==Some(id);let caption=caption(node,&self.preferences.read(cx).prefs);
  let drag=Drag{owner:cx.entity_id(),node:id,label:caption.clone(),original:prefs.clone(),theme:self.theme.clone()};
  let select=node.clone();let select_ui=ui.clone();let drop_ui=ui.clone();let accent=t.accent;
  let last_bounds=std::rc::Rc::new(std::cell::Cell::new(None));
  let measured=last_bounds.clone();let hover_bounds=last_bounds.clone();let row_height=if separator{12.}else{m.menu_height};
  let row=div().id(("menu-tree-node",id)).h(px(row_height)).flex_shrink_0().w_full().min_w_0().px(px(crate::chrome_ui::popup_row_padding(&t))).flex().items_center().gap(px(m.gap)).rounded(px(m.row_radius)).text_size(px(crate::chrome_ui::MenuRoles::LABEL)).text_color(rgb(t.text))
   .bg(if is_selected{ui_style::role_surface(&t,ui_style::SurfaceRole::ControlHover)}else{transparent_black().into()})
   .hover(|d|d.bg(ui_style::role_surface(&t,ui_style::SurfaceRole::ControlHover)))
   .when(!separator,|d|d.child(menu_icon(&self.file_context_icons, node, &self.preferences.read(cx).prefs, m.command_icon_size, t.muted)).child(div().flex_1().min_w_0().child(crate::ui_elided_label::label(caption,crate::chrome_ui::MenuRoles::LABEL,crate::ui_elided_label::Elide::Tail))))
   .when(separator,|d|d.child(div().w_full().h(px(1.)).bg(rgb(t.border))))
   .when(group,|d|d.child(ui_style::glyph(Glyph::ChevronRight,m.command_icon_size*0.7,t.muted)))
   .when(!locked(node), |d| {
       let page = ui.clone();
       d.on_drag(drag, move |drag: &Drag, offset, window, cx| {
           page.update(cx, |state, _| state.menu_drag_placement = None);
           drag_preview(drag, offset, window, cx)
       })
   })
   .on_mouse_down(MouseButton::Right,cx.listener({
    let popup=ui.clone();
    move |host,event:&MouseDownEvent,_,cx| {
     host.menu_popup_target(&popup,Target::Row(id),event.position,cx);
     cx.stop_propagation();
    }
   }))
   .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{
    cx.stop_propagation();
    s.select_menu_node(&select_ui,select.clone(),depth,cx);
    if e.click_count() >= 2 && !separator && !group && s.preferences.read(cx).sidebar_writable() {
        s.begin_menu_edit(&select_ui,Edit::Name(id),w,cx);
    }
   }))
   .when(last,|d|d.relative().border_b_1().border_color(transparent_black())
    .child(canvas(move|b,_,_|measured.set(Some((f32::from(b.top()),row_height))),|_,_,_,_|{})
     .absolute().top_0().left_0().size_full()));
  // The lower half of the final item appends to this column, even when that
  // item is a submenu. Its upper half retains the existing target behavior.
  let motion = self.preview_menu_drop(ui.clone(), parent, Some(id), false, cx);
  let row=row.when(!locked(node), |row| row.on_drag_move::<Drag>(motion).drag_over::<Drag>(move|d,_,w,_|{
    if menu_drop_after_last(hover_bounds.get(),f32::from(w.mouse_position().y)){d.border_color(rgb(accent))}
    else{d.bg(rgba((accent<<8)|0x18))}
   })
   .on_drop(cx.listener(move|s,d:&Drag,w,cx|{
    cx.stop_propagation();
    let after=menu_drop_after_last(last_bounds.get(),f32::from(w.mouse_position().y));
    let target=if group&&!after{Some(id)}else{parent};
    let before=if group||after{None}else{Some(id)};
    s.drop_menu_node(d,target,before,false,&drop_ui,cx);
   })));
  row
 }
    pub(crate) fn render_context_menu_editor(
        &self, width: f32, ui: Entity<SettingsUi>, frame: &semantic::Frame, window: &Window, cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::chrome_ui::{self, menu::menu_geometry, MenuRoles};
        let t = self.theme.read(cx).clone();
        let m = chrome_ui::metrics(&t);
        let padding = chrome_ui::popup_padding(&t);
        let radius = ui_style::CornerRadii::new(&t);
        let all = self.preferences.read(cx).prefs.clone();
        let prefs = &all.context_menu;
        let placement = ui.read(cx).menu_drag_placement.as_ref().filter(|value| cx.has_active_drag() && value.original == *prefs);
        let moving_node = placement.map(|p| p.node);
        let draft = placement.and_then(|p| project_move(prefs, p.node, p.parent, p.before, p.hidden).ok().flatten());
        let projected = draft.as_ref().unwrap_or(prefs);
        let tree = match projected.effective_tree() {
            Ok(tree) => tree,
            Err(error) => return self.settings_note(&error, cx).into_any_element(),
        };
        let mut path = ui.read(cx).menu_path.clone();
        let columns = tree.branch_columns(&path);
        path.truncate(columns.len().saturating_sub(1));
        let quick: Vec<_> = projected.quick_keys().into_iter().filter_map(|key| {
            tree.nodes.iter().find(|node| !node.hidden && node.parent.is_none()
                && matches!(&node.kind, Kind::Command(command) if command == &key))
        }).collect();

        let mut preview = div().id("menu-tree-preview").flex().flex_wrap().items_start()
            .gap(px(10.)).w_full().min_w_0();
        for (depth, rows) in columns.into_iter().enumerate() {
            let parent = depth.checked_sub(1).and_then(|i| path.get(i).copied());
            let title = parent.and_then(|id| tree.nodes.iter().find(|n| n.id == id))
                .map(|node| caption(node, &all)).unwrap_or_else(|| tr("主菜单").into());
            let rows: Vec<_> = rows.into_iter().filter(|node| !quick.iter().any(|slot| slot.id == node.id)).collect();
            let row_width = rows.iter().filter(|node| !matches!(node.kind, Kind::Separator)).map(|node| {
                let label = self.settings_text_width(&caption(node, &all), MenuRoles::LABEL, FontWeight::NORMAL, window, cx);
                menu_geometry::padded_row_width(label, None, true, node.kind.is_group(),
                    m.gap, m.glyph_slot, m.command_icon_size * 0.7, chrome_ui::popup_row_padding(&t))
            }).fold(0., f32::max);
            let column_width = (menu_geometry::panel_width(row_width, depth == 0, depth == 0,
                false, m.gap, chrome_ui::action_min_width(&t)) + 2. * (padding - m.gap))
                .clamp(136. + 2. * padding, width.max(136. + 2. * padding)).min(width);
            let area = MenuScrollArea::Branch(parent);
            let scroll = ui.update(cx, |state, _| state.menu_scrolls.entry(area).or_default().clone());
            let append_ui = ui.clone();
            let mut rows_ui = div().id(("menu-tree-column", depth)).h(px(218.)).overflow_y_scroll()
                .track_scroll(&scroll).flex().flex_col()
                .on_drop(cx.listener(move |host, drag: &Drag, _, cx| {
                    cx.stop_propagation();
                    host.drop_menu_node(drag, parent, None, false, &append_ui, cx);
                }));
            let windows = rows.iter().copied().find(|node| locked(node));
            let rows: Vec<_> = rows.into_iter().filter(|node| !locked(node)).collect();
            if rows.is_empty() {
                rows_ui = rows_ui.child(div().p_2().text_color(rgb(t.muted)).child(tr("将命令拖到这里")));
            }
             let last = rows.last().map(|node| node.id);
             let writable = self.preferences.read(cx).sidebar_writable();
             let mut next_separator = false;
             for node in rows {
                let id = node.id;
                let target = ui.clone();
                 let insert = ui.clone();
                let accent = t.accent;
                 let can_insert = writable && next_separator && !matches!(node.kind, Kind::Separator);
                 next_separator = !matches!(node.kind, Kind::Separator);
                 rows_ui = rows_ui.child(div().id(("menu-tree-insert", id)).h(px(if can_insert { 5. } else { 2. })).flex_shrink_0()
                     .border_t_1().border_color(transparent_black())
                     .when(can_insert, |gap| gap.cursor_pointer()
                         .hover(|gap| gap.border_color(rgb(accent)).bg(rgba((accent << 8) | 0x1f)))
                         .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                             if !event.is_keyboard() {
                                 host.change_menu_tree(&insert, |tree, catalog| {
                                     let separator = tree.add(Kind::Separator, parent, catalog)?;
                                     tree.move_node(separator, parent, Some(id), catalog)
                                 }, cx);
                             }
                             cx.stop_propagation();
                         })))
                    .drag_over::<Drag>(move |style, _, _, _| style.bg(rgb(accent)))
                    .on_drag_move::<Drag>(self.preview_menu_drop(ui.clone(), parent, Some(id), false, cx))
                    .on_drop(cx.listener(move |host, drag: &Drag, _, cx| {
                        cx.stop_propagation();
                        host.drop_menu_node(drag, parent, Some(id), false, &target, cx);
                    })))
                    .child(self.menu_editor_row(node, parent, depth, last == Some(id), prefs, ui.clone(), cx)
                        .when(moving_node == Some(id), |row| row.opacity(0.45)));
            }
            let accent = t.accent;
            rows_ui = rows_ui.child(div().id(("menu-tree-tail", depth)).w_full().min_h(px(12.)).flex_1()
                .border_t_1().border_color(transparent_black())
                .on_drag_move::<Drag>(self.preview_menu_drop(ui.clone(), parent, None, false, cx))
                .drag_over::<Drag>(move |style, _, _, _| style.border_color(rgb(accent))));
            let right_click = ui.clone();
             let header = div().h(px(31.)).flex().items_center().min_w_0()
                 .child(self.settings_subtitle(&title, cx).truncate());
            let viewport = div().relative().min_w_0().overflow_hidden()
                .child(rows_ui).child(self.menu_editor_rail(scroll, area, &ui, cx));
            let surface = div().w_full().min_w_0().p(px(padding)).flex().flex_col().overflow_hidden()
                .rounded(px(radius.surface)).border_1().border_color(rgb(t.border))
                .bg(ui_style::surface(&t, t.raised))
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, cx.listener(move |host, e: &MouseDownEvent, _, cx| {
                    host.menu_popup_target(&right_click, Target::Column(parent), e.position, cx);
                    cx.stop_propagation();
                }))
                .when(depth == 0, |panel| panel.child(self.render_quick_menu_slots(&quick, &all, &ui, cx)))
                .child(viewport)
                .when_some(windows, |panel, node| panel.child(div().mt(px(m.gap * 0.5)).pt(px(m.gap * 0.5))
                    .border_t_1().border_color(rgb(t.border))
                    .child(self.menu_editor_row(node, None, depth, false, prefs, ui.clone(), cx))));
            preview = preview.child(div().w(px(column_width)).min_w_0().flex_none()
                .flex().flex_col().gap_1().child(header).child(surface));
        }
         if let Some(selected) = ui.read(cx).menu_selected.filter(|_| path.len() + 1 < fm_settings::context_menu::tree::MAX_DEPTH)
             .and_then(|id| tree.nodes.iter().find(|node| node.id == id && node.parent == path.last().copied()
                 && !node.hidden && !locked(node) && matches!(node.kind, Kind::Command(_))
                 && !node.kind.is_group())) {
             let target = ui.clone();
             let id = selected.id;
             let accent = t.accent;
             preview = preview.child(div().w(px(width.min(206.))).min_w_0().flex_none().flex().flex_col().gap_1()
                 .child(div().h(px(31.)).flex().items_center().min_w_0()
                     .child(self.settings_subtitle(&caption(selected, &all), cx).truncate()))
                 .child(div().id(("menu-wrap-drop", id)).h(px(110.)).p_3().rounded(px(radius.surface))
                     .border_1().border_color(rgb(t.border)).bg(ui_style::surface(&t, t.raised))
                     .flex().flex_col().items_center().justify_center().gap_2()
                     .child(ui_style::glyph(Glyph::Folder, 20., t.accent))
                     .child(self.settings_note(tr("拖入操作建立二级菜单"), cx))
                     .drag_over::<Drag>(move |style, drag, _, _| if drag.node == id { style } else {
                         style.border_color(rgb(accent)).bg(rgba((accent << 8) | 0x12))
                     })
                     .on_drop(cx.listener(move |host, drag: &Drag, _, cx| {
                         host.drop_menu_into_new_group(drag, id, &target, cx);
                         cx.stop_propagation();
                     }))));
         }

        let area = MenuScrollArea::Hidden;
        let hidden_scroll = ui.update(cx, |state, _| state.menu_scrolls.entry(area).or_default().clone());
        let hide_ui = ui.clone();
        let hidden_nodes = tree.hidden_roots();
        let count = hidden_nodes.len();
        let hover = ui_style::role_surface(&t, ui_style::SurfaceRole::ControlHover);
        let mut hidden_list = div().id("menu-tree-hidden-list").max_h(px(105.)).overflow_y_scroll()
            .track_scroll(&hidden_scroll).flex().flex_col();
        for node in hidden_nodes {
            hidden_list = hidden_list.child(self.menu_editor_row(node, None, 0, false, prefs, ui.clone(), cx));
        }
        let hidden = div().id("menu-tree-hidden").p_1()
            .rounded(px(radius.control)).border_1().border_color(rgb(t.border))
            .flex().flex_col().drag_over::<Drag>(move |style, _, _, _| style.bg(hover))
            .on_drop(cx.listener(move |host, drag: &Drag, _, cx| {
                cx.stop_propagation();
                host.drop_menu_node(drag, None, None, true, &hide_ui, cx);
            })).child(div().px_1().flex().items_center().gap_2()
                .child(ui_style::glyph(Glyph::More, 14., t.muted))
                .child(self.settings_note(&localized("已隐藏 · {count}", &[("count", count.to_string())]), cx)))
            .when(count > 0, |panel| panel.child(div().relative().overflow_hidden().child(hidden_list)
                .child(self.menu_editor_rail(hidden_scroll, area, &ui, cx))));

        let area = MenuScrollArea::Library;
        let library_scroll = ui.update(cx, |state, _| state.menu_scrolls.entry(area).or_default().clone());
        let library = self.render_menu_library(&tree, &all, path.last().copied(), width, library_scroll, &ui, frame, cx);
        let feedback = ui.read(cx).menu_feedback.clone();
        let edit = self.render_menu_name(&ui, cx);
        let reset_page = ui.clone();
        let restore = self.settings_button(75086, fm_settings::localization::tr("恢复默认右键菜单"),
            self.preferences.read(cx).sidebar_writable(),
            move |host, cx| host.reset_context_menu_layout(&reset_page, cx), cx);
        let actions = self.render_editor_actions(&tree, ui, cx);
        div().w_full().min_w_0().flex_none().flex().flex_col().gap_2()
            .child(edit).child(preview).child(hidden).child(library)
            .child(div().flex().child(restore))
            .when_some(feedback, |body, msg| body.child(self.settings_note(&msg, cx)))
            .children(actions).into_any_element()
    }

    fn render_menu_library(
        &self, tree: &MenuTree, preferences: &fm_settings::Preferences, parent: Option<u64>,
        width: f32, scroll: ScrollHandle, ui: &Entity<SettingsUi>, frame: &semantic::Frame, cx: &mut Context<Self>,
    ) -> AnyElement {
        use fm_platform_windows::accessibility::Role;
        use fm_settings::localization::tr;
        let theme = self.theme.read(cx).clone();
        let radius = ui_style::CornerRadii::new(&theme);
        let design = self.settings_design(cx);
        let input = ui.read(cx).menu_filter.clone();
        let text = input.read(cx).buffer.text.clone();
        let query = text.trim().to_lowercase();
        let search = semantic::element(input.clone(), 75095, 1, Role::TextInput, tr("搜索操作或软件"),
            Some(semantic::Route::InputEntity(input.clone())), Some(input.read(cx).focus.clone()), frame).value(text);
        let area = MenuScrollArea::Library;
        let mut groups = BTreeMap::<Source, Vec<(&Node, String)>>::new();
        for node in tree.nodes.iter().filter(|node| !locked(node)) {
            let Kind::Command(key) = &node.kind else { continue; };
            let registered = key.strip_prefix("shell:").and_then(|label| library_sources::recorded(preferences, label));
            let source = Source::of(key, registered);
            let title = caption(node, preferences);
            if library_sources::matches(&query, &title, &label(node), key, source.title()) {
                groups.entry(source).or_default().push((node, title));
            }
        }

        let gap = 4.;
        let usable = (width - 18.).max(1.);
        let across = (usable / (155. * design.text_scale)).floor().clamp(1., 4.);
        let command_width = (usable - (across - 1.) * gap) / across;
        let mut sections = div().w_full().min_w_0().pr(px(10.)).flex().flex_col().gap(px(7.));
        let empty = groups.is_empty();
        for (source, rows) in groups {
            let mut commands = div().w_full().min_w_0().flex().flex_wrap().gap(px(gap));
            for (node, title) in rows {
                let id = node.id;
                let drag = Drag { owner: cx.entity_id(), node: id, label: title.clone(),
                    original: preferences.context_menu.clone(), theme: self.theme.clone() };
                let add = ui.clone();
                let popup = ui.clone();
                let drag_ui = ui.clone();
                let hint = title.clone();
                let hint_theme = theme.clone();
                commands = commands.child(div().id(("menu-library-command", id))
                    .w(px(command_width)).h(px(29. * design.text_scale)).px_2()
                    .flex_none().min_w_0().flex().items_center().gap_2().rounded(px(radius.row)).cursor_pointer()
                    .hover(|style| style.bg(ui_style::role_surface(&theme, ui_style::SurfaceRole::ControlHover)))
                    .child(menu_icon(&self.file_context_icons, node, preferences, 15. * design.text_scale, theme.muted))
                    .child(div().min_w_0().truncate().child(title))
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: hint.clone(), theme: hint_theme.clone() }).into())
                    .on_drag(drag, move |drag: &Drag, offset, window, cx| {
                        drag_ui.update(cx, |state, _| state.menu_drag_placement = None);
                        drag_preview(drag, offset, window, cx)
                    })
                    .on_mouse_down(MouseButton::Right, cx.listener(move |host, event: &MouseDownEvent, _, cx| {
                        host.menu_popup_target(&popup, Target::Row(id), event.position, cx);
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(move |host, event: &ClickEvent, _, cx| {
                        if event.click_count() >= 2 {
                            host.change_menu_tree(&add, |tree, catalog| tree.move_node(id, parent, None, catalog), cx);
                        }
                    })));
            }
            sections = sections.child(div().w_full().min_w_0().flex().flex_col().gap(px(gap))
                .child(self.settings_note(source.title(), cx).px_2().font_weight(FontWeight::SEMIBOLD))
                .child(commands));
        }
        let cards = div().id("menu-command-list").w_full().min_w_0().max_h(px(172. * design.text_scale))
            .track_scroll(&scroll).overflow_y_scroll().child(sections);
        div().id("menu-command-catalog").w_full().min_w_0().flex().flex_col().gap_1()
            .child(div().w_full().flex().flex_wrap().justify_between().items_center().gap(px(design.card_gap / 2.))
                .child(self.settings_subtitle(tr("功能库"), cx))
                .child(div().w(px(width.min(268. * design.text_scale))).max_w_full().min_w_0()
                    .px_2().rounded(px(radius.control)).border_1().border_color(rgb(theme.border))
                    .bg(ui_style::surface(&theme, theme.panel)).flex().items_center()
                    .child(ui_style::glyph(Glyph::Search, 15. * design.text_scale, theme.muted))
                    .child(div().flex_1().min_w_0().child(search))))
            .child(div().p_1().rounded(px(radius.surface)).border_1().border_color(rgb(theme.border))
                .bg(ui_style::surface(&theme, theme.raised)).overflow_hidden()
                .when(empty, |panel| panel.child(self.settings_note(tr("没有匹配的操作"), cx).p_2()))
                .when(!empty, |panel| panel.on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .child(div().relative().min_w_0().overflow_hidden().child(cards)
                        .child(self.menu_editor_rail(scroll, area, ui, cx)))))
            .into_any_element()
    }

    fn render_quick_menu_slots(&self, nodes: &[&Node], prefs: &fm_settings::Preferences,
        ui: &Entity<SettingsUi>, cx: &mut Context<Self>) -> AnyElement {
        const COUNT: usize = fm_settings::context_menu::quick::DEFAULT.len();
        let t = self.theme.read(cx).clone();
        let m = crate::chrome_ui::metrics(&t);
        let mut row = div().id("menu-quick-slots").w_full().min_w_0().flex().justify_between().items_center()
            .flex_shrink_0().gap(px(m.gap * 0.25)).pb(px(m.gap * 0.75)).mb(px(m.gap * 0.75))
            .border_b_1().border_color(rgb(t.border));
        for index in 0..COUNT {
            let Some(node) = nodes.get(index).copied() else {
                let ui = ui.clone();
                row = row.child(div().id(("menu-empty-slot", index)).flex_1().min_w_0().h(px(m.control_height))
                    .rounded(px(ui_style::CornerRadii::new(&t).control)).border_1().border_color(rgb(t.border))
                    .flex().items_center().justify_center().child(ui_style::glyph(Glyph::Add, 12., t.disabled))
                    .on_drop(cx.listener(move |s, d:&Drag, _, cx| {
                        cx.stop_propagation(); s.drop_menu_quick(d,None,&ui,cx);
                    })));
                continue;
            };
            let Kind::Command(key) = &node.kind else { continue; };
            let id = node.id;
            let title = caption(node, prefs);
            let drag = Drag {owner:cx.entity_id(),node:id,label:title.clone(),original:prefs.context_menu.clone(),theme:self.theme.clone()};
            let target = key.clone();
            let drop_ui = ui.clone();
            let popup = ui.clone();
            let button = crate::chrome_ui::action_with_pending_tooltip(("menu-quick-slot", index),
                title, glyph(node).into(), false, true, false, false, false, true, &t)
                .h(px(m.control_height));
            row = row.child(button
                .on_drag(drag, {
                    let page = ui.clone();
                    move |drag: &Drag, offset, window, cx| {
                        page.update(cx, |state, _| state.menu_drag_placement = None);
                        drag_preview(drag, offset, window, cx)
                    }
                })
                .on_mouse_down(MouseButton::Right,cx.listener(move |host,event:&MouseDownEvent,_,cx| {
                    host.menu_popup_target(&popup,Target::Slot(id),event.position,cx);
                    cx.stop_propagation();
                }))
                .on_drop(cx.listener(move |host, d: &Drag, _, cx| {
                    cx.stop_propagation(); host.drop_menu_quick(d,Some(target.clone()),&drop_ui,cx);
                })));
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod menu_tail_tests {
 use super::menu_drop_after_last;
 #[test]fn only_lower_half_of_last_visual_row_is_append(){
  assert!(!menu_drop_after_last(None,220.));
  assert!(!menu_drop_after_last(Some((200.,40.)),219.99));
  assert!(menu_drop_after_last(Some((200.,40.)),220.));
  assert!(menu_drop_after_last(Some((200.,40.)),239.99));
  assert!(!menu_drop_after_last(Some((200.,40.)),240.));
  assert!(!menu_drop_after_last(Some((200.,0.)),200.));
  assert!(menu_drop_after_last(Some((-22.5,31.)),0.)); // scrolled, fractional DPI
 }
}
