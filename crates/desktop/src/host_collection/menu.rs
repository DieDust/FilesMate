//! Collection A row commands keep verified references and the shared Shell/OperationHub.
use super::*;
use std::{collections::BTreeMap,rc::Rc};
use crate::chrome_ui::{Icon,model::{Item,Model}};
#[derive(Clone)]pub(super) struct Visual{pub file:LocatedFile,pub directory:bool,pub size:Option<u64>}
pub(super) struct Request {
    row: u64,
    epoch: u64,
    revision: u64,
    position: Option<Point<Pixels>>,
}

impl Browser{
 pub(super) fn collection_visuals(&mut self,cx:&mut Context<Self>){
  let rev=self.collection.controller.persisted().revision;
  if self.collection.visual_revision==Some(rev)||self.collection.visual_pending.is_some(){return;}
  if self.collection.controller.persisted().items.is_empty() {
   self.collection.visual.clear();
   self.collection.visual_revision=Some(rev);
   return;
  }
  let epoch=self.collection.epoch;let job=next();let cancel=Cancel::default();
  self.collection.visual_pending=Some((job,cancel.clone()));let copy=self.collection.controller.persisted().clone();
  let task=cx.background_executor().spawn(async move{
   let mut rows=BTreeMap::new();
   for item in &copy.items{if cancel.is_cancelled(){break;}if item.unavailable.is_some(){continue;}
    if let Ok(e)=fm_platform_windows::resolve(&item.file,&cancel){rows.insert(item.id,Visual{file:item.file.clone(),directory:e.is_dir,size:(!e.is_dir).then_some(e.size)});}
   }(rows,cancel.is_cancelled())
  });
  cx.spawn(async move|owner,cx|{let(rows,cancelled)=task.await;let _=owner.update(cx,|s,cx|{
   if !s.collection.visual_pending.as_ref().is_some_and(|p|p.0==job){return;}s.collection.visual_pending=None;s.sync_collection(cx);
   if !cancelled&&s.collection.open&&s.collection.epoch==epoch&&s.collection.controller.persisted().revision==rev{
    s.collection.visual=rows;s.collection.visual_revision=Some(rev);
    record(serde_json::json!({"event":"collection_visual_ready","revision":rev,"items":s.collection.visual.len()}));
   }cx.notify();
  });}).detach();
 }
 pub(super) fn collection_dismiss_menu(&mut self){
  if self.current_chrome_menu().is_some_and(|m|Some(m.entity_id())==self.collection.menu_popup){self.close_chrome_menu();}
  self.collection.menu_popup=None;self.collection.menu_nonce=None;self.collection.menu_target=None;self.collection.menu_request=None;
 }
 pub(super) fn collection_request_menu(&mut self,id:u64,epoch:u64,revision:u64,cx:&mut Context<Self>){
  if !self.collection_current(epoch,revision,cx){return;}
  if self.collection.menu_target==Some(id)&&self.current_chrome_menu().is_some_and(|m|Some(m.entity_id())==self.collection.menu_popup){self.collection_dismiss_menu();self.collection.focus_pending=true;}
  else{self.collection_dismiss_menu();self.collection.menu_request=Some(Request{row:id,epoch,revision,position:None});}cx.notify();
 }
 pub(super) fn collection_context_menu(&mut self,id:u64,epoch:u64,revision:u64,position:Point<Pixels>,cx:&mut Context<Self>){
  if !self.collection.controller.selection().selected.contains(&id){
   self.collection_click(revision,id,Modifiers::default(),cx);
  }
  self.collection_dismiss_menu();
  self.collection.menu_request=Some(Request{row:id,epoch,revision,position:Some(position)});
  cx.notify();
 }
 pub(super) fn collection_menu_pending(&mut self,w:&mut Window,cx:&mut Context<Self>,has_add_button:bool){
  let Some(Request{row:id,epoch,revision,position})=self.collection.menu_request.take()else{return;};
  if !self.collection_current(epoch,revision,cx){return;}
  let bounds=position.is_none().then(||self.collection.menu_bounds.borrow().get(&id).copied()).flatten();
  let Some(anchor)=position.or_else(||bounds.map(|b|b.bottom_left()))else{return;};
  let nonce=next();self.collection.menu_nonce=Some(nonce);self.collection.menu_target=position.is_none().then_some(id);
  let mut commands:BTreeMap<u64,semantic::Command>=BTreeMap::new();let mut icons=BTreeMap::new();let mut items;
  if id==0{
   let selected=Rc::new(self.collection.controller.selection().selected.clone());
   items = Vec::new();
   use ui_catalog::Glyph;
   for (cmd, key, label, icon) in [
       (57201, "collection-add", "加入所选", Glyph::Add),
       (57202, "collection-copy", "复制到当前目录", Glyph::Copy),
       (57203, "collection-move", "移动到当前目录", Glyph::Move),
       (57204, "collection-refresh", "检查引用", Glyph::Refresh),
       (57205, "collection-clear", "清空收纳", Glyph::Close),
   ] {
       if has_add_button && key == "collection-add" {
           continue;
       }
       if cmd == 57204 {
           items.push(Item::separator());
       }
       items.push(Item::command(cmd, fm_settings::localization::tr(label))
           .enabled(self.chrome_action_enabled(key, cx)));
       icons.insert(cmd, icon.into());
       let selected = selected.clone();
       commands.insert(cmd, Rc::new(move |s, cx| {
           if s.collection.menu_nonce != Some(nonce)
               || !s.collection_current(epoch, revision, cx)
               || !s.chrome_action_enabled(key, cx)
           {
               return;
           }
           s.collection.menu_nonce = None;
           if matches!(cmd, 57202 | 57203) && s.collection.controller.selection().selected != *selected {
               return;
           }
           match cmd {
               57201 => s.collect_selected(cx),
               57202 => s.collection_start(OperationKind::Copy, false, CommandOrigin::Menu, cx),
               57203 => s.collection_start(OperationKind::Move, false, CommandOrigin::Menu, cx),
               57204 => {
                   s.collection.visual_revision = None;
                   s.refresh_collection(cx);
               }
               57205 => s.apply_collection_reference_command(revision, Command::Clear, cx),
               _ => {}
           }
       }));
   }
  }else{
   let Some(item)=self.collection.controller.persisted().items.iter().find(|i|i.id==id).cloned()else{return;};
   let binding=policy::RowBinding{nonce,epoch,revision,id,file:item.file.clone()};
   let selected=&self.collection.controller.selection().selected;
   let group=selected.contains(&id);
   let ids:Vec<u64>=if group{selected.iter().copied().collect()}else{vec![id]};
   let multiple=ids.len()>1;
   let available:Vec<_>=self.collection.controller.persisted().items.iter()
       .filter(|i|(if group {selected.contains(&i.id)} else {i.id==id}) && i.unavailable.is_none()).map(|i|i.file.clone()).collect();
   let transfer_enabled = self.preferences.read(cx).prefs.transfer.enabled;
   let is_single_file = !multiple && item.unavailable.is_none()
       && self.collection.visual.get(&id).filter(|v| v.file == item.file)
           .map_or_else(|| !item.file.path.is_dir(), |v| !v.directory);
   let is_single_zip = is_single_file && crate::archive_extract::is_zip(&item.file.path);
   items=Vec::new();
   if !multiple{
    items.push(Item::command(57108, fm_settings::localization::tr("打开")).enabled(item.unavailable.is_none()));
    items.push(Item::command(57104, fm_settings::localization::tr("预览")).enabled(item.unavailable.is_none()));
    items.push(Item::command(57101, fm_settings::localization::tr("在文件夹中定位")).enabled(item.unavailable.is_none()));
   }
   items.push(Item::command(57102, fm_settings::localization::tr("复制路径")).enabled(available.len()==ids.len()));
   if multiple {
    items.push(Item::command(57202, fm_settings::localization::tr("复制到当前目录")).enabled(self.chrome_action_enabled("collection-copy",cx)));
    items.push(Item::command(57203, fm_settings::localization::tr("移动到当前目录")).enabled(self.chrome_action_enabled("collection-move",cx)));
   }
   if transfer_enabled && !available.is_empty() {
    items.push(Item::command(57105, crate::transfer_ui::l10n("快速传送…", "快速傳送…", "Quick Transfer…", "クイック転送…"))
        .enabled(available.len()==ids.len()));
   }
   if is_single_zip {
    items.push(Item::command(57107, crate::transfer_ui::l10n("解压到同名文件夹", "解壓到同名資料夾", "Extract to Subfolder", "同名フォルダーへ展開")));
   }
   if is_single_file {
    items.push(Item::command(57106, crate::transfer_ui::l10n("计算校验值…", "計算校驗值…", "Verify Checksum…", "チェックサムを計算…")));
   }
   if !multiple {
    items.push(Item::command(57109, fm_settings::localization::tr("属性")).enabled(item.unavailable.is_none()));
   }
   items.push(Item::separator());
   items.push(Item::command(57103,if multiple{fm_settings::localization::tr("移除所选引用")}else{fm_settings::localization::tr("移除引用")})
       .enabled(self.collection.pending.is_none()));
   let available=Rc::new(available);
   let ids=Rc::new(ids);
   for cmd in [57101,57102,57103,57104,57105,57106,57107,57108,57109,57202,57203]{
    let binding=binding.clone();let ids=ids.clone();let files=available.clone();
    commands.insert(cmd,Rc::new(move|s,cx|{
     s.sync_collection(cx);
     let current=s.collection.controller.persisted().items.iter().find(|i|i.id==binding.id);
     if !binding.current(s.collection.menu_nonce,s.collection.epoch,s.collection.controller.persisted().revision,current.map(|i|(i.id,&i.file))){return;}
     if group && !s.collection.controller.selection().selected.iter().copied().eq(ids.iter().copied()){return;}
     s.collection.menu_nonce=None;
     record(serde_json::json!({"event":"collection_row_command","id":binding.id,"command":cmd,"revision":binding.revision}));
     match cmd {
      57103=>s.apply_collection_reference_command(binding.revision,Command::Remove((*ids).clone()),cx),
      57104 if files.len()==1=>{s.preview_popup_for_file(files[0].clone(), false, cx);},
      57105 if files.len()==ids.len()=>{
       let paths = files.iter().map(|f| f.path.clone()).collect();
       s.open_quick_send(paths, cx);
      },
      57106 if files.len()==1=>{
       let path = files[0].path.clone();
       let theme = s.theme.clone();
       cx.defer(move |cx| crate::file_hash::open_dialog(path, theme, cx));
      },
      57107 if files.len()==1=>{
       s.run_zip_extract(files[0].path.clone(), crate::archive_extract::ExtractMode::IntoSubfolder, cx);
      },
      57202|57203=>s.collection_start(if cmd==57202{OperationKind::Copy}else{OperationKind::Move},false,CommandOrigin::Menu,cx),
      _ if files.len()==ids.len()=>{
       let origin=if s.accessibility_dispatch{CommandOrigin::Accessibility}else{CommandOrigin::Menu};
       let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),origin,session:s.tabs[s.active].session.id,command:match cmd {
        57101 => SystemCommand::Reveal, 57108 => SystemCommand::Open, 57109 => SystemCommand::Properties,
        _ => SystemCommand::CopyPath,
       },files:(*files).clone()};
       s.submit_captured_system(request,cx);
      },
      _=>{},
     }
    }));
   }
   icons.insert(57202,ui_catalog::Glyph::Copy.into());icons.insert(57203,ui_catalog::Glyph::Move.into());
   icons.insert(57108,ui_catalog::Glyph::Open.into());icons.insert(57109,ui_catalog::Glyph::Info.into());
   icons.insert(57101,Icon::Shared(ui_catalog::Glyph::Locate));icons.insert(57102,ui_catalog::Glyph::CopyPath.into());icons.insert(57103,ui_catalog::Glyph::Close.into());
   icons.insert(57104,ui_catalog::Glyph::Preview.into());icons.insert(57105,ui_catalog::Glyph::QuickSend.into());
   icons.insert(57106,ui_catalog::Glyph::Checksum.into());icons.insert(57107,ui_catalog::Glyph::ExtractFolder.into());
  }
  self.open_chrome_menu(Model::plain(items),icons,commands,anchor,w,cx);
  let popup=self.current_chrome_menu();self.collection.menu_popup=popup.as_ref().map(|p|p.entity_id());
  if let Some(menu)=popup{menu.update(cx,|m,cx|{m.opener_bounds=bounds;cx.notify();});}
  record(serde_json::json!({"event":"collection_menu_opened","row":id,"nonce":nonce,"epoch":epoch,"revision":revision,"x":f32::from(anchor.x),"y":f32::from(anchor.y),"width":bounds.map(|b|f32::from(b.size.width)),"height":bounds.map(|b|f32::from(b.size.height))}));
 }
 pub(super) fn collection_more(&self,id:u64,epoch:u64,revision:u64,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement{
  let node=if id==0{57002}else{semantic::ROW_NODE_BASE+(1u64<<42)+id};let focus=self.semantic_focus(node,cx);let run:semantic::Command=Rc::new(move|s,cx|s.collection_request_menu(id,epoch,revision,cx));let click=run.clone();let key=run.clone();let bounds=self.collection.menu_bounds.clone();let popup=self.current_chrome_menu().filter(|p|Some(p.entity_id())==self.collection.menu_popup && self.collection.menu_target==Some(id));let theme=self.theme.read(cx);let side=super::render::action_side(theme);
  let body=chrome_ui::action("collection-more",fm_settings::localization::tr("更多"),if id==0{ui_catalog::Glyph::More.into()}else{Icon::CollectionMore},false,true,false,theme).relative().w(px(side)).h(px(side)).line_height(px(side)).min_w(px(side)).px(px(0.)).track_focus(&focus)
   .child(canvas(move|b,_,cx|{bounds.borrow_mut().insert(id,b);if let Some(popup)=popup{cx.defer(move|cx|popup.update(cx,|m,cx|{if m.opener_bounds!=Some(b)||m.anchor!=b.bottom_left(){m.opener_bounds=Some(b);m.anchor=b.bottom_left();cx.notify();}}));}},|_,_,_,_|{}).absolute().top_0().left_0().size_full())
   .on_mouse_down(MouseButton::Left,cx.listener(|_,_,_,cx|cx.stop_propagation()))
   .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){click(s,cx);}cx.stop_propagation();}))
   .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{if matches!(e.keystroke.key.as_str(),"enter"|"space")&&!e.is_held{key(s,cx);cx.stop_propagation();}}));
  semantic::element(body,node,if id==0{1}else{semantic::ROW_NODE_BASE+(1u64<<41)+id},fm_platform_windows::accessibility::Role::Button,if id==0{fm_settings::localization::tr("收纳更多操作").to_owned()}else{fm_settings::localization::format("收纳项目 {id} 更多操作", &[("id",id.to_string())])},Some(semantic::Route::Button{key:"collection-more",run}),Some(focus),frame).into_any_element()
 }
}
