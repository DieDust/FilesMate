use super::*;
impl PreviewWindow{
 pub(super)fn begin_folder_size(&mut self,ticket:Ticket,cx:&mut Context<Self>){
  if !self.catalog.as_ref().is_some_and(|c|!c.archive)||!self.available{return;}
  if !self.folder_size.begin(self.file.clone(),ticket,self.load_generation){return;}let id=self.folder_size.id;
  self.folder_size.task=Some(cx.spawn(async move|owner,cx|loop{
   Timer::after(Duration::from_millis(80)).await;
   let keep=owner.update(cx,|s,cx|{if s.folder_size.id!=id||!s.available||!s.folder_size.key.as_ref().is_some_and(|k|k.file==s.file&&s.session.accepts(k.ticket)){return false;}let was_running=s.folder_size.running;let changed=s.folder_size.step();if changed{if crate::folder_preview_policy::progress_changes_author(was_running,s.folder_size.running){s.epoch=s.epoch.wrapping_add(1);}cx.notify();}s.folder_size.running}).unwrap_or(false);if !keep{break;}
  }));cx.notify();
 }
 pub(super)fn folder_footer(&self,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->Option<AnyElement>{
  if self.mode!=PaneMode::Preview||!self.available||!self.catalog.as_ref().is_some_and(|c|!c.archive)||self.folder_size.key.is_none(){return None;}
  let label=self.folder_size.label();let accessible=self.folder_size.accessible_label();
  let body=div().w_full().min_w_0().flex_shrink_0().flex().items_center().gap(px(t.gap)).px(px(t.gap*1.25)).py(px(t.gap*0.5)).border_t_1().border_color(rgb(t.border)).font(crate::ui_style::font(t)).text_size(px(t.details_font_size)).text_color(rgb(t.muted))
   .child(semantic::element(div().flex_1().min_w_0().child(label),360010,1,fm_platform_windows::accessibility::Role::Label,accessible,None,None,frame))
   .when(self.folder_size.running,|d|d.child(self.button(360011,"取消统计",29,frame,cx).disabled(self.folder_size.cancelling)));
  Some(body.into_any_element())
 }
}
