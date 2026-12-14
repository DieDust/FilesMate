use crate::*;
fn live(s:&Browser,session:u64,id:u64)->bool{
 let tab=&s.tabs[s.active];let state=&tab.inspector_pdf.folder_size;let Some(key)=&state.key else{return false;};
 tab.session.id==session&&state.id==id&&super::shared_inspector::show(s)&&tab.preview_mode==preview_window::PaneMode::Preview
 &&!tab.sleeping&&!tab.unavailable&&tab.session.accepts(key.ticket)&&tab.panes.inspector_request.ticket()==Some(key.ticket)
 &&tab.primary.as_ref().is_some_and(|(_,f)|*f==key.file)&&super::inspector_pdf::owner_matches(tab,&s.selected_file)
}
pub(super)fn bind(tab:&mut Tab,ticket:Ticket,cx:&mut Context<Browser>){
 let Some(entry)=tab.panes.inspector_request.entry.as_ref().filter(|e|e.is_dir&&!e.is_link)else{tab.inspector_pdf.folder_size.clear();return;};
 let file=entry.file.clone();let state=&mut tab.inspector_pdf.folder_size;
 if !state.begin(file,ticket,ticket.generation){return;}let session=tab.session.id;let id=state.id;
 state.task=Some(cx.spawn(async move|owner,cx|loop{
  Timer::after(Duration::from_millis(80)).await;
  let keep=owner.update(cx,|s,cx|{if !live(s,session,id){if let Some(t)=s.tabs.iter_mut().find(|t|t.session.id==session){if t.inspector_pdf.folder_size.id==id{t.inspector_pdf.folder_size.clear();}}return false;}
   let state=&mut s.tabs[s.active].inspector_pdf.folder_size;let was_running=state.running;let changed=state.step();let running=state.running;if changed{if crate::folder_preview_policy::progress_changes_author(was_running,running){s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);}cx.notify();}running}).unwrap_or(false);if !keep{break;}
 }));cx.notify();
}
pub(crate)fn control(s:&mut Browser,session:u64,id:u64,restart:bool,cx:&mut Context<Browser>){if !live(s,session,id){return;}if restart{let ticket=s.tabs[s.active].inspector_pdf.folder_size.key.as_ref().unwrap().ticket;s.tabs[s.active].inspector_pdf.folder_size.clear();bind(&mut s.tabs[s.active],ticket,cx);}else{s.tabs[s.active].inspector_pdf.folder_size.cancel();}s.accessibility_epoch=s.accessibility_epoch.wrapping_add(1);cx.notify();}
pub(super)fn footer(s:&mut Browser,frame:&semantic::Frame,cx:&mut Context<Browser>)->Option<AnyElement>{
 let tab=&s.tabs[s.active];let state=&tab.inspector_pdf.folder_size;let session=tab.session.id;let id=state.id;if !live(s,session,id){return None;}
 let label=state.label();let accessible=state.accessible_label();let restart=!state.running;let cancelling=state.cancelling&&state.running;let t=s.theme.read(cx).clone();let focus=s.semantic_focus(360021,cx);let click_focus=focus.clone();let control_label=if restart{fm_settings::localization::tr("重新统计")}else{fm_settings::localization::tr("取消统计")};
 let face = ui_style::button::Face::new(&t, ui_style::button::Tone::Quiet, !cancelling);
 let body=preview_window::common_header::footer_bar(&t)
  .child(semantic::element(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label),360020,1,fm_platform_windows::accessibility::Role::Label,accessible,None,None,frame))
  .child(semantic::element(face.feedback(div().id("inspector-folder-size-control").flex_none().px(px(8.)).py(px(2.)).rounded_full().text_color(rgb(if cancelling { t.disabled } else { t.accent })).child(control_label).track_focus(&focus))
   .on_click(cx.listener(move|s,_:&ClickEvent,w,cx|{click_focus.focus(w);control(s,session,id,restart,cx);cx.stop_propagation();}))
   .on_key_down(cx.listener(move|s,e:&KeyDownEvent,_,cx|{if matches!(e.keystroke.key.as_str(),"enter"|"space")&&!e.is_held{control(s,session,id,restart,cx);cx.stop_propagation();}})),360021,1,fm_platform_windows::accessibility::Role::Button,control_label,Some(semantic::Route::FolderSizeControl{session,id,restart}),Some(focus),frame).disabled(cancelling));
 Some(body.into_any_element())
}
