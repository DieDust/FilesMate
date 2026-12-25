//! FEATURE26: read-only native properties, separate from advanced Windows Properties.
//! Metadata and size I/O never run on the UI thread. Identity/epoch own every reply.
use crate::*;
use fm_application::context_menu::{Context as MenuContext,Disabled};
use fm_application::preview_folder_size::{self as sizes,Job,Key};
use fm_application::folder_sizes::{Measurement,Status};
use std::sync::{mpsc::{self,Receiver,TryRecvError},atomic::{AtomicUsize,Ordering}};
#[path="host_properties_request_gate.rs"]
pub(crate) mod request_gate;
pub(crate) use request_gate::RequestGate;
#[path="properties_folder_size_link.rs"]mod size_link;
static WORKERS:AtomicUsize=AtomicUsize::new(0);
struct Worker;
impl Drop for Worker{fn drop(&mut self){WORKERS.fetch_sub(1,Ordering::AcqRel);}}
#[derive(Clone)]
pub(crate) struct Capture{context:MenuContext,claim:crate::host_collection::bridge::DropClaim}
pub(crate) struct PendingCapture{source:Capture,generation:u64}
pub(crate) struct SystemCapture{capture:Capture,generation:u64,expected:Vec<LocatedFile>,command:SystemCommand}
struct Loaded{entries:Vec<Entry>,size:Option<Job>,size_error:Option<String>}
pub struct State{
 generation:u64,context:Option<MenuContext>,claim:Option<crate::host_collection::bridge::DropClaim>,reference:Option<crate::main_menu::reference_context::Capture>,focus_pending:bool,files:Vec<LocatedFile>,cancel:Cancel,
 reply:Option<Receiver<Result<Loaded,String>>>,metadata_deadline:Instant,entries:Vec<Entry>,size:Option<Job>,
 shared:Option<size_link::Shared>,size_label:String,error:Option<String>,
}
impl Drop for State{fn drop(&mut self){self.cancel.cancel();if let Some(job)=&self.size{job.cancel();}}}
fn size_text(value: &Measurement, terminal: bool, language: fm_settings::localization::Language) -> String {
    use fm_settings::localization::{format_at, text};
    if !terminal {
        return format_at(language, "正在统计：已发现 {} 字节 · {} 个文件（非最终结果）",
            &[("0", value.bytes.to_string()), ("1", value.files.to_string())]);
    }
    let links = || {
        if value.skipped_links == 0 { return String::new(); }
        format_at(language, " · {} 个链接未跟随", &[("0", value.skipped_links.to_string())])
    };
    match &value.status {
        Status::Complete => format_at(language, "{} 字节 · {} 个文件 · {} 个目录（含根目录）{}",
            &[("0", value.bytes.to_string()), ("1", value.files.to_string()),
              ("2", value.directories.to_string()), ("3", links())]),
        Status::Partial => {
            let reasons = value.problems.iter().take(3).map(ToString::to_string).collect::<Vec<_>>().join("\n");
            let mut summary = if value.bytes > 0 || value.files > 0 {
                format_at(language, "部分结果：{} 字节 · {} 个问题，未统计完整",
                    &[("0", value.bytes.to_string()), ("1", value.issues.to_string())])
            } else {
                format_at(language, "大小未知 · {} 个问题，未统计完整", &[("0", value.issues.to_string())])
            };
            summary.push_str(&links());
            if reasons.is_empty() { summary } else { format!("{summary}\n{reasons}") }
        }
        Status::Cancelled => text(language, "统计已取消，大小未知").into(),
        Status::Failed(error) => format_at(language, "统计失败，大小未知：{error}", &[("error", error.to_string())]),
    }
}
// Use the allocated header cell, not the intrinsic width of an ellipsizing text node.
fn properties_name_line(title:String,t:&ThemeSnapshot)->AnyElement{
 let theme=t.clone();
 canvas(move|bounds,w,_|{
  let shape=|value:SharedString|{
   let mut font=ui_style::font(&theme);font.weight=FontWeight::SEMIBOLD;
   let run=TextRun{len:value.len(),font,color:rgb(theme.text).into(),background_color:None,underline:None,strikethrough:None};
   w.text_system().shape_line(value,px(theme.font_size),&[run],None)
  };
  let line=shape(title.clone().into());
  if line.width<=bounds.size.width{return line;}
  let ellipsis=shape("…".into());
  if ellipsis.width>bounds.size.width{return shape("".into());}
  let room=bounds.size.width-ellipsis.width;let mut end=line.closest_index_for_x(room).min(line.text.len());
  while end>0&&(!line.text.is_char_boundary(end)||line.x_for_index(end)>room){end-=1;}
  shape(format!("{}…",&line.text[..end]).into())
 },|bounds,line,w,cx|{let _=line.paint(bounds.origin,bounds.size.height,w,cx);}).size_full().into_any_element()
}
// A single rounded surface, with a stable key column and no nested panels.
fn properties_rows(t:&ThemeSnapshot,rows:Vec<(String,String)>,width:f32)->Div {
 let stacked=width<340.;
 div().w_full().min_w_0().flex_none().flex().flex_col()
  .children(rows.into_iter().map(|(label,value)|{
   div().w_full().min_w_0().flex().py(px(4.)).gap(px(if stacked{2.}else{10.})).when(stacked,|d|d.flex_col())
    .child(div().when(!stacked,|d|d.w(px(74.))).flex_none().text_color(rgb(t.muted)).child(label))
    .child(div().min_w_0().when(!stacked,|d|d.flex_1()).font_weight(FontWeight::MEDIUM).child(value))
  }))
}
#[path="properties_plain_size.rs"]mod plain_size;
fn files_total(entries:&[Entry])->String{
 let directories=entries.iter().filter(|entry|entry.is_dir).count();
 let links=entries.iter().filter(|entry|!entry.is_dir&&entry.is_link).count();
 let bytes=entries.iter().filter(|entry|!entry.is_dir&&!entry.is_link)
  .try_fold(0u64,|total,entry|total.checked_add(entry.size));
 match bytes{
  Some(bytes)=>plain_size::plain_size(bytes,directories,links),
  None=>fm_settings::localization::tr("所选文件合计溢出，大小未知").into(),
 }
}
fn capture_is_current(claim_valid:bool,pending:bool,same_context:bool)->bool{claim_valid&&!pending&&same_context}
// Display lifetime only: a sibling revision does not revoke this read-only snapshot.
// Dispatch deliberately continues to use properties_capture_valid's strict binding.
fn snapshot_binding_matches(old:fm_application::context_menu::Binding,now:fm_application::context_menu::Binding)->bool {
 old.owner==now.owner && old.ticket==now.ticket && now.revision>=old.revision
  && old.query_generation==now.query_generation && old.selection_epoch==now.selection_epoch
}
fn snapshot_target_matches(files:&[LocatedFile],selected:usize,primary:Option<&LocatedFile>,unavailable:bool)->bool {
 files.len()==1 && selected==1 && !unavailable && primary==files.first()
}
impl Browser{
 fn properties_snapshot_current(&self,state:&State,cx:&Context<Self>)->bool {
  let (Some(context),Some(claim))=(state.context,state.claim.as_ref())else{return false};
  if !claim.valid() || self.selection_intent_pending() || state.files.len()!=1 || context.selected!=1{return false;}
  let tab=&self.tabs[self.active];
  let Some(view)=tab.view.as_ref()else{return false};
  if tab.unavailable || tab.sleeping || tab.relocating || !tab.session.accepts(view.ticket) || view.selected!=1{return false;}
  let now=fm_application::context_menu::Binding{owner:cx.entity_id().as_u64(),ticket:view.ticket,revision:view.revision,
   query_generation:view.query_generation,selection_epoch:view.selection_revision,menu_generation:context.binding.menu_generation};
  snapshot_binding_matches(context.binding,now)
   && snapshot_target_matches(&state.files,view.selected,view.primary.as_ref().map(|(_,entry)|&entry.file),
    tab.cache.values().any(|row|row.entry.file==state.files[0]&&!row.available))
 }
 fn properties_capture_valid(&self,capture:&Capture,cx:&Context<Self>)->bool{
  capture_is_current(capture.claim.valid(),self.selection_intent_pending(),self.context_menu_binding_matches(capture.context,cx))
 }
 pub(crate) fn request_properties(&mut self,one:Option<RowId>,cx:&mut Context<Self>){
  if self.selection_intent_pending()||!self.directory_projection_current(){
   self.operation_error(fm_settings::localization::tr("选择尚未确认，请稍后打开属性").into(),cx);return;
  }
  let tab=&self.tabs[self.active];
  if !matches!(tab.kind,TabKind::Directory|TabKind::Search){return}
  let Some(view)=&tab.view else{return};
  if view.selected==0||view.selected>64{return}
  // Existing normal callers pass None. An explicit row is admitted only when
  // it is already the sole actor-selected row, never silently retargeted.
  if one.is_some_and(|row|view.selected!=1||view.primary.as_ref().is_none_or(|(id,_)|*id!=row)){
   self.operation_error(fm_settings::localization::tr("属性目标与当前选择不一致").into(),cx);return;
  }
  let context=MenuContext{
   binding:fm_application::context_menu::Binding{owner:cx.entity_id().as_u64(),ticket:view.ticket,revision:view.revision,
    query_generation:view.query_generation,selection_epoch:view.selection_revision,menu_generation:next()},
   selected:view.selected,selected_directories:usize::from(view.selected==1&&view.primary.as_ref().is_some_and(|(_,entry)|entry.is_dir)),
   selected_unavailable:false,selection_pending:false,destination_ready:view.root_file.is_some(),clipboard_available:false,mutation_blocked:false,
  };
  self.pending_operations.retain(|_,action| !matches!(action,CapturedAction::Properties(_)));
  let Some(generation)=self.properties_requests.issue()else{
   self.operation_error(fm_settings::localization::tr("属性请求编号已耗尽，请重新打开窗口").into(),cx);return;
  };
  let capture=PendingCapture{source:Capture{context,claim:self.directory_source_claim()},generation};
  self.properties=None;self.menu=false;
  self.capture_action(CapturedAction::Properties(capture),cx);
  // capture_action can refuse a full queue or failed send synchronously.
  if !self.pending_operations.values().any(|action|matches!(action,CapturedAction::Properties(pending) if pending.generation==generation)){
   self.properties_requests.finish(generation);
  }
  cx.notify();
 }
 pub(crate) fn captured_properties(&mut self,capture:PendingCapture,files:Vec<LocatedFile>,cx:&mut Context<Self>){
  if !self.properties_requests.finish(capture.generation)||!self.properties_capture_valid(&capture.source,cx){return}
  if let Err(error)=self.open_properties(capture.source.context,files,cx){self.operation_error(fm_settings::localization::format("无法打开属性：{error:?}", &[("error:?", format!("{error:?}"))]),cx);}
 }
 pub(crate) fn failed_properties(&mut self,capture:PendingCapture,error:String,cx:&mut Context<Self>){
  if self.properties_requests.finish(capture.generation)&&self.properties_capture_valid(&capture.source,cx){self.operation_error(error,cx);}
 }
 pub(crate) fn close_properties(&mut self,cx:&mut Context<Self>){
  let pending=self.properties_requests.revoke();
  self.pending_operations.retain(|_,action| !matches!(action,CapturedAction::Properties(_)|CapturedAction::PropertiesSystem(_)));
  if self.properties.take().is_some()||pending{self.properties_focus_return=true;cx.notify();}
 }
 pub(crate) fn captured_properties_system(&mut self,capture:SystemCapture,files:Vec<LocatedFile>,cx:&mut Context<Self>){
  if !self.properties_capture_valid(&capture.capture,cx)
   || self.properties.as_ref().is_none_or(|state|state.generation!=capture.generation)
   || files!=capture.expected{return}
  let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),origin:CommandOrigin::Menu,
   session:capture.capture.context.binding.ticket.session,command:capture.command,files};
  // Explicit Advanced/CopyPath only. Bypasses the ordinary Properties router,
  // but not the actor's fresh capture or the platform's identity validation.
  self.operations.update(cx,|hub,cx|hub.system_with_search_usage(request,self.native_handle,None,cx));
 }
 pub(crate) fn open_properties(&mut self,current:MenuContext,files:Vec<LocatedFile>,cx:&mut Context<Self>)->Result<(),Disabled>{
  if self.selection_intent_pending()||!self.directory_source_claim().valid()||!self.context_menu_binding_matches(current,cx)||files.is_empty()||files.len()!=current.selected||files.len()>64{return Err(Disabled::StaleContext)}
  // A single filesystem target has genuine Shell pages. Do not show the read-only
  // summary first, and never silently retry a failed handoff via a second sheet.
  if let [file]=files.as_slice(){
   let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),session:current.binding.ticket.session,
    origin:if self.accessibility_dispatch{CommandOrigin::Accessibility}else{CommandOrigin::Menu},command:SystemCommand::Properties,files:vec![file.clone()]};
   // Windows computes its sheet. Do not start a second directory walk here.
   // Existing row measurements keep their ordinary owner/lifetime; "统计此文件夹大小"
   // remains the explicit way to populate FilesMate's row and status.
   let owner=self.native_handle;self.operations.update(cx,|hub,cx|hub.system(request,owner,cx));
   return Ok(());
  }
  self.open_properties_for_owner(Some(current),None,files,cx)
 }
 pub(crate) fn open_reference_properties(&mut self,capture:crate::main_menu::reference_context::Capture,cx:&mut Context<Self>)->Result<(),Disabled>{
  if !self.reference_capture_matches(&capture,cx){return Err(Disabled::StaleContext)}
  self.properties_requests.revoke();
  let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),session:capture.session,origin:CommandOrigin::Menu,
   command:SystemCommand::Properties,files:vec![capture.file.clone()]};
  let owner=self.native_handle;self.operations.update(cx,|hub,cx|hub.system(request,owner,cx));Ok(())
 }
 pub(crate) fn reference_properties_generation_is_current(&self,generation:u64)->bool{
  self.properties.as_ref().is_some_and(|state|state.generation==generation&&state.reference.is_some())
 }
 fn open_properties_for_owner(&mut self,current:Option<MenuContext>,reference:Option<crate::main_menu::reference_context::Capture>,files:Vec<LocatedFile>,cx:&mut Context<Self>)->Result<(),Disabled>{
  // Exactly one authority; references never fabricate a selection MenuContext.
  // Their size ticket is only a local job correlation token, never actor admission.
  let (size_ticket,size_revision)=match (current,reference.as_ref()){
   (Some(context),None)=>(context.binding.ticket,context.binding.revision),
   (None,Some(reference))=>(Ticket{session:reference.session,lane:Lane::Directory,generation:reference.generation},reference.generation),
   _=>return Err(Disabled::StaleContext),
  };
  let shared=self.property_size_share(current,&files);let share_job=shared.is_some();
  let claim=current.map(|_|self.directory_source_claim());
  self.properties=None;
  let generation=next();let cancel=Cancel::default();let (tx,rx)=mpsc::sync_channel(1);
  let captured=files.clone();let worker_cancel=cancel.clone();
  if WORKERS.fetch_update(Ordering::AcqRel,Ordering::Acquire,|count|(count<2).then_some(count+1)).is_err(){return Err(Disabled::HostRejected)}
  let worker=Worker;
  let spawned=std::thread::Builder::new().name("fm-properties-metadata".into()).spawn(move||{
   let _worker=worker;
   let result=(||{
    let mut entries=Vec::new();
    for file in &captured{
     if worker_cancel.is_cancelled(){return Err(fm_settings::localization::tr("属性读取已取消").into())}
     entries.push(fm_platform_windows::resolve(file,&worker_cancel).map_err(|error|error.to_string())?);
    }
    if worker_cancel.is_cancelled(){return Err(fm_settings::localization::tr("属性读取已取消").into())}
    let mut loaded=Loaded{entries,size:None,size_error:None};
    if !share_job&&loaded.entries.len()==1&&loaded.entries[0].is_dir&&!loaded.entries[0].is_link{
     let key=Key{file:captured[0].clone(),ticket:size_ticket,revision:size_revision};
     match Job::start(generation,key,sizes::protected_paths(&captured[0])){
      Ok(job)=>loaded.size=Some(job),Err(error)=>loaded.size_error=Some(fm_settings::localization::format("统计未启动：{error}", &[("error", error.to_string())])),
     }
    }
    Ok(loaded)
   })();
   let _=tx.send(result); // Dropped receiver drops any size Job, which cancels it.
  });
  if spawned.is_err(){return Err(Disabled::HostRejected)}
  self.properties=Some(State{generation,shared,context:current,claim,reference,focus_pending:true,files,cancel,reply:Some(rx),entries:vec![],size:None,
   metadata_deadline:Instant::now()+Duration::from_secs(5),
   size_label:fm_settings::localization::tr("正在读取属性…").into(),error:None});
  cx.spawn(async move|host,cx|{loop{
   Timer::after(Duration::from_millis(100)).await;
   let keep=host.update(cx,|s,cx|{
    if s.properties.as_ref().is_none_or(|state|state.generation!=generation){return false}
    s.poll_properties(cx);
    let keep=s.properties.as_ref().is_some_and(|state|state.generation==generation&&(state.reply.is_some()||state.size.is_some()||state.shared.as_ref().is_some_and(|s|!s.terminal)));
    cx.notify();keep
   }).unwrap_or(false);
   if !keep{break}
  }}).detach();cx.notify();Ok(())
 }
 fn poll_properties(&mut self,cx:&mut Context<Self>){
  let Some(state)=self.properties.as_ref()else{return};
  let valid=match (&state.reference,state.context,state.claim.as_ref()){
   (Some(reference),None,None)=>self.reference_capture_matches(reference,cx),
   (None,Some(context),Some(claim))=>capture_is_current(claim.valid(),self.selection_intent_pending(),self.context_menu_binding_matches(context,cx)) || self.properties_snapshot_current(state,cx),
   _=>false,
  };
  if !valid{self.properties=None;self.properties_focus_return=true;return}
  let state=self.properties.as_mut().unwrap();
  if let Some(reply)=&state.reply{
   match reply.try_recv(){
    Ok(Ok(loaded))=>{
     state.reply=None;state.entries=loaded.entries;state.size=loaded.size;
     state.size_label=loaded.size_error.unwrap_or_else(||if state.size.is_some(){fm_settings::localization::tr("正在统计文件夹大小…").into()}
      else if state.entries.len()==1&&state.entries[0].is_link{fm_settings::localization::tr("链接对象：不跟随目标统计").into()}
      else{files_total(&state.entries)});
    },
    Ok(Err(error))=>{state.reply=None;state.error=Some(fm_settings::localization::format("无法读取属性：{error}", &[("error", error.to_string())]));state.size_label=fm_settings::localization::tr("未知").into();},
    Err(TryRecvError::Disconnected)=>{state.reply=None;state.error=Some(fm_settings::localization::tr("属性工作线程已停止，请关闭后重试").into());state.size_label=fm_settings::localization::tr("未知").into();},
    Err(TryRecvError::Empty) if Instant::now() >= state.metadata_deadline => {
     // Only initial identity/metadata reads have this budget. A folder-size
     // job with progress may legitimately take much longer.
     state.cancel.cancel();
     state.reply = None;
     state.error = Some(fm_settings::localization::tr("目标响应超时，请重试").into());
     state.size_label = fm_settings::localization::tr("未知").into();
    }
    Err(TryRecvError::Empty)=>{},
   }
  }
  if let Some(job)=&mut state.size{
   match job.poll(){
    Ok(Some(update))=>{state.size_label=size_text(&update.measurement, update.terminal, fm_settings::localization::current());if update.terminal{state.size=None;}},
    Err(error)=>{state.size_label=fm_settings::localization::format("统计失败，大小未知：{error}", &[("error", error.to_string())]);state.size=None;},
    Ok(None)=>{},
   }
  }
  self.poll_shared_size(cx);
 }
 fn properties_action(&self,id:u64,label:&str,enabled:bool,action:impl Fn(&mut Self,&mut Context<Self>)+'static,cx:&mut Context<Self>)->AnyElement{
  let t=self.theme.read(cx).clone();let metrics=chrome_ui::metrics(&t);
  let focus=self.semantic_focus(id,cx);let click_focus=focus.clone();let key_focus=focus.clone();
  let run:semantic::Command=std::rc::Rc::new(move|s,cx|{if enabled{action(s,cx)}});
  let click=run.clone();let key=run.clone();
  let face=ui_style::button::Face::new(&t,ui_style::button::Tone::Neutral,enabled);
  let button=face.feedback(div().id(("properties-action",id)).flex_shrink_0().min_w_0()
   .h(px(metrics.control_height.max(t.font_size*1.5+6.))).px(px(chrome_ui::popup_row_padding(&t)))
   .flex().items_center().justify_center().rounded(px(metrics.control_radius)).border_1()
   .border_color(rgb(ui_style::blend(face.border,t.panel,0.75)))
   .bg(ui_style::surface(&t,if enabled{t.raised}else{face.fill}))
   .font_weight(FontWeight::MEDIUM).text_color(rgb(face.ink))
   .track_focus(&focus).tab_stop(enabled).child(label.to_owned()))
   .when(enabled,|d|d
    .on_click(cx.listener(move|s,e:&ClickEvent,w,cx|{if !e.is_keyboard(){w.focus(&click_focus);click(s,cx);}cx.stop_propagation();}))
    .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){
     if !e.is_held{key(s,cx);}cx.stop_propagation();}})));
  semantic::element(button,id,1,fm_platform_windows::accessibility::Role::Button,label,
   Some(semantic::Route::Button{key:"properties-action",run}),Some(focus),
   self.accessibility_frame.as_ref().expect("frame before properties card")).author_id(format!("fm-{id}")).disabled(!enabled).into_any_element()
 }
 fn properties_system_action(&mut self,command:SystemCommand,cx:&mut Context<Self>){
  if !matches!(command,SystemCommand::Properties|SystemCommand::CopyPath){return}
  let Some(state)=self.properties.as_ref()else{return};
  if let Some(reference)=state.reference.clone(){
   let generation=state.generation;
   self.invoke_reference_property_system(reference,generation,command,cx);return;
  }
  let (Some(context),Some(claim))=(state.context,state.claim.clone())else{return};
  let capture=Capture{context,claim};
  if !self.properties_capture_valid(&capture,cx){self.close_properties(cx);return}
  let action=SystemCapture{capture,generation:state.generation,expected:state.files.clone(),command};
  self.capture_action(CapturedAction::PropertiesSystem(action),cx);
 }
 pub(crate) fn render_properties(&mut self,window:&mut Window,cx:&mut Context<Self>)->Option<AnyElement>{
  self.poll_properties(cx);
  if self.properties_focus_return{window.focus(&self.focus);self.properties_focus_return=false;}
  if self.properties.as_ref().is_some_and(|state|state.focus_pending){
   let focus=self.semantic_focus(71800,cx);window.focus(&focus);
   self.properties.as_mut().unwrap().focus_pending=false;
  }
  // If the focused Cancel Size button disappears (cancel or terminal reply),
  // move focus to the stable Close button, not the covered directory list.
  if self.properties.as_ref().is_some_and(|state|state.size.is_none()&&state.shared.as_ref().is_none_or(|s|s.terminal)){
   let removed=self.semantic_focus(71801,cx);
   if removed.is_focused(window){let stable=self.semantic_focus(71800,cx);window.focus(&stable);}
  }
  let state=self.properties.as_ref()?;
  let generation=state.generation;let size_busy=state.size.is_some()||state.shared.as_ref().is_some_and(|s|!s.terminal);
  // A retained snapshot is not a fresh command capability.
  let action_current=match (state.context,state.claim.as_ref()) {
   (Some(context),Some(claim))=>capture_is_current(claim.valid(),self.selection_intent_pending(),self.context_menu_binding_matches(context,cx)),
   _=>state.reference.as_ref().is_some_and(|reference|self.reference_capture_matches(reference,cx)),
  };
  let ready=state.reply.is_none()&&state.error.is_none()&&action_current;
  let title=if state.files.len()==1{state.files[0].path.file_name().unwrap_or(state.files[0].path.as_os_str()).to_string_lossy().into_owned()}
   else{fm_settings::localization::format("{} 个所选项目", &[("0", (state.files.len()).to_string())])};
  let t=self.theme.read(cx).clone();let pad=chrome_ui::popup_padding(&t);let rowpad=chrome_ui::popup_row_padding(&t);
  let width=(f32::from(window.viewport_size().width)-32.).clamp(1.,500.);let height=(f32::from(window.viewport_size().height)-32.).max(1.);
  let mut basic=Vec::new();let mut dates=Vec::new();
  if state.files.len()==1 {
   let path=&state.files[0].path;
   basic.push((fm_settings::localization::tr("位置").to_owned(),path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or(path).to_string_lossy().into_owned()));
   if let Some(entry)=state.entries.first(){
    let kind=if entry.is_link{fm_settings::localization::tr("链接").into()}else if entry.is_dir{fm_settings::localization::tr("文件夹").into()}else{entry.file.path.extension().map(|v|fm_settings::localization::format("{} 文件", &[("0", (v.to_string_lossy().to_uppercase()).to_string())])).unwrap_or_else(||fm_settings::localization::tr("文件").into())};
    basic.push((fm_settings::localization::tr("类型").into(),kind));
    dates.push((fm_settings::localization::tr("修改时间").into(),if entry.modified_ms==0{fm_settings::localization::tr("未知").into()}else{columns::format_local_timestamp(entry.modified_ms)}));
    dates.push((fm_settings::localization::tr("创建时间").into(),entry.details.created_ms.map(columns::format_local_timestamp).unwrap_or_else(||fm_settings::localization::tr("不可用").into())));
   }
  }else{basic.push((fm_settings::localization::tr("所选项目").into(),state.files.iter().map(|file|file.path.to_string_lossy()).collect::<Vec<_>>().join("\n")));}
  let single=state.files.len()==1;
  let is_folder=state.entries.first().is_some_and(|e|e.is_dir);
  let caution=size_busy||state.error.is_some()||state.entries.iter().any(|e|e.is_link||e.is_dir);
  basic.push((if single{fm_settings::localization::tr("大小")}else{fm_settings::localization::tr("文件合计")}.into(),state.size_label.clone()));
  let mut body=div().id("properties-body").w_full().min_w_0().min_h_0().overflow_y_scroll().flex().flex_col()
   .px(px(rowpad)).py(px(4.)).child(properties_rows(&t,basic,width));
  if !dates.is_empty(){body=body.child(div().flex_none().my(px(5.)).border_t_1().border_color(rgba((t.border<<8)|0x80))).child(properties_rows(&t,dates,width));}
  if let Some(error)=&state.error {body=body.child(properties_rows(&t,vec![(fm_settings::localization::tr("读取状态").into(),error.clone())],width));}
  if caution {body=body.child(div().w_full().min_w_0().mt(px(4.)).text_size(px(t.details_font_size)).text_color(rgb(t.muted))
   .child(fm_settings::localization::tr("显示逻辑大小；不跟随链接或受保护的目录。")));}
  let mut focus_ids=vec![71800];if size_busy{focus_ids.push(71801);}if ready{focus_ids.push(71802);if single{focus_ids.push(71803);}}
  let focus_ring=focus_ids.into_iter().map(|id|self.semantic_focus(id,cx)).collect::<Vec<_>>();
  let full_name=if single {state.files[0].path.to_string_lossy().into_owned()}else{title.clone()};
  let name_theme=t.clone();
  let divider=ui_style::blend(t.border,t.panel,0.56);
  let footer_bg=ui_style::blend(t.sidebar,t.panel,0.42);
  let card_r=ui_style::Metrics::new(&t).card_radius.max(10.);
  let card=div().id("properties-card").w(px(width)).max_h(px(height)).min_h_0().overflow_hidden()
   .rounded(px(card_r)).bg(ui_style::role_surface(&t,ui_style::SurfaceRole::Floating))
   .font(ui_style::font(&t)).text_size(px(t.font_size)).text_color(rgb(t.text)).border_1().border_color(rgb(ui_style::blend(t.border,t.panel,0.72)))
   .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Modal)).flex().flex_col()
   .on_key_down(cx.listener(move|_,event:&KeyDownEvent,window,cx|{
    if event.keystroke.key=="tab"{
     let current=focus_ring.iter().position(|focus|focus.is_focused(window)).unwrap_or(0);
     let next=if event.keystroke.modifiers.shift{(current+focus_ring.len()-1)%focus_ring.len()}else{(current+1)%focus_ring.len()};
     window.focus(&focus_ring[next]);cx.stop_propagation();
    }
   }))
   .child(div().w_full().min_w_0().flex_none().flex().items_center().gap(px(10.)).px(px(pad)).pt(px(pad)).pb(px(10.)).border_b_1().border_color(rgb(divider))
    .child(div().size(px(36.)).flex_none().rounded(px(crate::ui_style::Metrics::new(&t).control_radius.max(8.)))
     .border_1().border_color(rgb(ui_style::blend(t.accent,t.panel,0.18)))
     .bg(ui_style::surface(&t,ui_style::blend(t.accent,t.panel,0.11))).flex().items_center().justify_center()
     .child(if single{ui_icons::bundled_file_icon(&title,is_folder,24.).into_any_element()}else{ui_style::glyph(crate::ui_catalog::Glyph::Document,22.,t.accent).into_any_element()}))
    .child(div().min_w_0().flex_1().flex().flex_col()
     .child(div().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(if single{fm_settings::localization::tr("快速信息")}else{fm_settings::localization::tr("多项选择摘要")}))
     .child(div().id("properties-display-name").w_full().min_w_0().h(px((t.font_size*1.55).ceil())).overflow_hidden().child(properties_name_line(title,&t))
      .tooltip(move|_,cx|cx.new(|_|crate::ui_style::Hint{text:full_name.clone(),theme:name_theme.clone()}).into())))
    .child(self.properties_action(71800,fm_settings::localization::tr("关闭"),true,move|s,cx|{if s.properties.as_ref().is_some_and(|v|v.generation==generation){s.close_properties(cx);}},cx)))
   .child(div().w_full().min_w_0().min_h_0().flex_1().px(px(pad)).py(px(8.)).child(body))
   .child(div().flex_shrink_0().w_full().flex().flex_wrap().items_center().justify_end().gap(px(8.)).px(px(pad)).py(px(10.)).rounded_b(px((card_r-1.).max(0.))).bg(ui_style::surface(&t,footer_bg)).border_t_1().border_color(rgb(divider))
    .when(size_busy,|d|d.child(self.properties_action(71801,fm_settings::localization::tr("取消大小统计"),true,move|s,cx|{
     if let Some(state)=s.properties.as_mut().filter(|v|v.generation==generation){state.size=None;state.shared=None;state.size_label=fm_settings::localization::tr("已停止本次属性统计，大小未知").into();cx.notify();}
    },cx)))
    .when(single && !is_folder,|d|d.child(self.properties_action(71804,fm_settings::localization::tr("计算校验值"),ready,move|s,cx|{
     if let Some(path)=s.properties.as_ref().filter(|v|v.generation==generation).and_then(|v|v.files.first()).map(|f|f.path.clone()) {
      let theme=s.theme.clone();
      cx.defer(move|cx|crate::file_hash::open_dialog(path,theme,cx));
     }
    },cx)))
    .child(self.properties_action(71802,fm_settings::localization::tr("复制路径"),ready,move|s,cx|{
     if s.properties.as_ref().is_some_and(|v|v.generation==generation){s.properties_system_action(SystemCommand::CopyPath,cx);}
    },cx))
    .when(single,|d|d.child(self.properties_action(71803,fm_settings::localization::tr("Windows 属性"),ready,move|s,cx|{
     if s.properties.as_ref().is_some_and(|v|v.generation==generation){s.properties_system_action(SystemCommand::Properties,cx);}
    },cx))));
  // Block native caption and tab-strip hit testing behind the modal, not just bubbled GPUI clicks.
  Some(div().absolute().inset_0().occlude().p(px(16.)).flex().items_center().justify_center().bg(rgba(0x00000045))
   .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
   .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation()).child(ui_style::appear(("properties-card",generation),card,&t)).into_any_element())
 }
}
#[cfg(test)]mod tests{
 use super::*;
 fn measurement(status:Status)->Measurement{Measurement{directory:LocatedFile{id:FileId{volume:1,object:1},path:PathBuf::from(r"C:\owned")},bytes:0,files:0,directories:1,skipped_links:0,issues:0,problems:vec![],status}}
 #[test]fn pending_intent_revokes_even_before_authoritative_ack(){
  assert!(capture_is_current(true,false,true));
  assert!(!capture_is_current(true,true,true));
  assert!(!capture_is_current(false,false,true));
  assert!(!capture_is_current(true,false,false));
 }
 #[test]fn incomplete_sizes_are_not_complete_zero(){
  assert!(size_text(&measurement(Status::Complete),false,fm_settings::localization::Language::ZhCn).contains("非最终"));
  assert!(size_text(&measurement(Status::Partial),true,fm_settings::localization::Language::ZhCn).contains("未统计完整"));
  assert!(size_text(&measurement(Status::Cancelled),true,fm_settings::localization::Language::ZhCn).contains("未知"));
  assert!(size_text(&measurement(Status::Complete),true,fm_settings::localization::Language::ZhCn).contains("0 字节"));
 }
}

#[cfg(test)]mod snapshot_lifetime_tests {
 use super::*;
 #[::core::prelude::v1::test]
 fn sibling_revision_preserves_snapshot_not_navigation_or_selection() {
  let old=fm_application::context_menu::Binding{owner:1,ticket:Ticket{session:2,lane:Lane::Directory,generation:3},revision:4,query_generation:5,selection_epoch:6,menu_generation:7};
  let mut now=old;now.revision+=99;assert!(snapshot_binding_matches(old,now));
  now=old;now.revision-=1;assert!(!snapshot_binding_matches(old,now));
  now=old;now.ticket.generation+=1;assert!(!snapshot_binding_matches(old,now));
  now=old;now.ticket.session+=1;assert!(!snapshot_binding_matches(old,now));
  now=old;now.selection_epoch+=1;assert!(!snapshot_binding_matches(old,now));
  now=old;now.query_generation+=1;assert!(!snapshot_binding_matches(old,now));
  now=old;now.owner+=1;assert!(!snapshot_binding_matches(old,now));
 }
}

#[cfg(test)]mod snapshot_target_tests {
 use super::*;
 #[::core::prelude::v1::test]
 fn snapshot_closes_on_removal_replacement_rename_or_selection_change() {
  let file=LocatedFile{id:FileId{volume:1,object:2},path:PathBuf::from("C:/owned/target")};let files=vec![file.clone()];
  assert!(snapshot_target_matches(&files,1,Some(&file),false));
  assert!(!snapshot_target_matches(&files,0,None,false));
  assert!(!snapshot_target_matches(&files,1,Some(&file),true));
  let mut other=file.clone();other.id.object+=1;assert!(!snapshot_target_matches(&files,1,Some(&other),false));
  other=file.clone();other.path=PathBuf::from("C:/owned/renamed");assert!(!snapshot_target_matches(&files,1,Some(&other),false));
  assert!(!snapshot_target_matches(&files,2,Some(&file),false));
 }
}

#[cfg(test)]mod partial_detail_tests{
 use super::*;
 #[::core::prelude::v1::test]fn partial_reason_preserves_native_code_and_path(){
 let path=PathBuf::from(r"C:\owned\blocked");let problem=fm_application::folder_sizes::Failure::native(fm_application::folder_sizes::Stage::Enumerate,Some(&path),std::io::Error::from_raw_os_error(5));
 let value=Measurement{directory:LocatedFile{id:FileId{volume:1,object:1},path:PathBuf::from(r"C:\owned")},bytes:17,files:1,directories:1,skipped_links:0,issues:1,problems:vec![problem],status:Status::Partial};
 let text=size_text(&value,true,fm_settings::localization::Language::ZhCn);assert!(text.contains("17"));assert!(text.contains("未统计完整"));assert!(text.contains(r"C:\owned\blocked"));assert!(text.contains('5'));
 }
}
