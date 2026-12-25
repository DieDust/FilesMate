//! References use their own identity capture, never the directory actor selection.
use super::*;
use fm_settings::bookmarks::{Surface,Command};
#[path="reference_context_policy.rs"]
mod policy;
use policy::{Action,Availability};
use std::sync::atomic::{AtomicUsize,Ordering};
const DEADLINE:Duration=Duration::from_secs(3);
static PROBES:AtomicUsize=AtomicUsize::new(0);
struct Permit;
impl Permit {fn acquire()->Option<Self>{PROBES.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<2).then_some(n+1)).ok().map(|_|Self)}}
impl Drop for Permit{fn drop(&mut self){PROBES.fetch_sub(1,Ordering::AcqRel);}}
#[derive(Clone)]
pub(crate) struct Capture {surface:Surface,pub(crate) pin:fm_settings::Pin,pub(crate) file:LocatedFile,pub(crate) session:u64,pub(crate) generation:u64,preferences_revision:u64,screen:Option<(i32,i32)>}
fn probe(file:&LocatedFile)->Availability {
    match fm_platform_windows::inspect(&file.path) {
        Ok(entry)=>policy::identity(entry.file.id==file.id,entry.is_dir),
        Err(error)=>policy::failure(error.kind(),error.raw_os_error(),error.to_string()),
    }
}
fn reason(state:&Availability)->Option<String>{Some(match state{
    Availability::Ready{..}=>return None,
    Availability::Checking=>fm_settings::localization::tr("正在核验此引用的目标…").into(),
    Availability::Missing=>fm_settings::localization::tr("目标已不存在；可复制保存路径或移除引用").into(),
    Availability::Denied=>fm_settings::localization::tr("没有权限访问目标；这不表示文件已被删除").into(),
    Availability::Replaced=>fm_settings::localization::tr("此路径的文件身份已变化；未对替代文件执行操作").into(),
    Availability::Failed(message)=>fm_settings::localization::format("目标暂时无法核验：{message}", &[("message", message.to_string())]),
})}
impl Browser {
    fn capture_reference(&mut self, surface: Surface, id: u64, screen: Option<(i32, i32)>, cx: &App) -> Option<Capture> {
        let preferences = self.preferences.read(cx);
        let pin = preferences.prefs.navigation.references(surface).iter().find(|pin| pin.id == id)?.clone();
        let file = pin.location()?.clone();
        self.functionality.reference_menu_generation = next();
        Some(Capture { surface, pin, file, session: self.tabs[self.active].session.id,
            generation: self.functionality.reference_menu_generation, preferences_revision: preferences.revision, screen })
    }

    pub(crate) fn show_reference_menu(&mut self, surface: Surface, id: u64, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        let key = match surface {
            Surface::Sidebar => { self.selected_pin = Some(id); "pin-tools-menu" }
            Surface::Bar => { self.functionality.bookmark_context = Some(id); "bookmark-item-menu" }
        };
        self.approved_chrome.anchors.insert(key, anchor);
        self.refresh_main_menu(key, cx);
    }

    pub(crate) fn handle_reference_menu_key(&mut self, surface: Surface, id: u64, node: u64,
        event: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        let modifiers = event.keystroke.modifiers;
        if !crate::navigation_shortcuts::context_menu_key(&event.keystroke.key, modifiers.shift,
            modifiers.control || modifiers.alt || modifiers.platform) { return false; }
        if !event.is_held {
            if let Some(anchor) = self.accessibility_frame.as_ref().and_then(|frame| semantic::menu_anchor(frame, node, window)) {
                self.show_reference_menu(surface, id, anchor, cx);
            }
        }
        cx.stop_propagation();
        true
    }

    pub(crate) fn click_reference(&mut self, surface: Surface, id: u64, modifiers: Modifiers, cx: &mut Context<Self>) {
        if self.is_primary && modifiers.control && !(modifiers.shift || modifiers.alt || modifiers.platform) {
            self.open_reference_in_tab(surface, id, cx);
        } else {
            self.open_reference(surface, id, cx);
        }
    }

    pub(crate) fn open_reference_in_tab(&mut self, surface: Surface, id: u64, cx: &mut Context<Self>) {
        if self.is_primary { self.run_reference_action(surface, id, Action::OpenInTab, cx); }
    }

    pub(crate) fn show_reference_properties(&mut self, surface: Surface, id: u64, cx: &mut Context<Self>) {
        self.run_reference_action(surface, id, Action::Properties, cx);
    }

    fn run_reference_action(&mut self, surface: Surface, id: u64, action: Action, cx: &mut Context<Self>) {
        if self.session_closing.is_some() || self.operation_decision_open(cx) || cx.has_active_drag() { return; }
        if let Some(capture) = self.capture_reference(surface, id, None, cx) {
            self.invoke_reference_context(capture, action, cx);
        } else if action == Action::OpenInTab && self.preferences.read(cx).prefs.navigation.references(surface)
            .iter().any(|pin| pin.id == id && pin.website().is_some()) {
            self.open_reference(surface, id, cx);
        }
    }

    pub(crate) fn reference_capture_matches(&self,capture:&Capture,cx:&App)->bool {
        let member=self.preferences.read(cx).prefs.navigation.references(capture.surface).iter()
            .any(|pin|pin==&capture.pin);
        policy::capture_valid(capture.session,self.tabs[self.active].session.id,
            capture.generation,self.functionality.reference_menu_generation,member)
    }
    pub(crate) fn restore_reference_menu(&mut self, capture: Capture, cx: &mut Context<Self>) {
        if !self.reference_capture_matches(&capture, cx) { return; }
        let key = match capture.surface {
            Surface::Sidebar if self.selected_pin == Some(capture.pin.id) => "pin-tools-menu",
            Surface::Bar if self.functionality.bookmark_context == Some(capture.pin.id) => "bookmark-item-menu",
            _ => return,
        };
        self.refresh_main_menu(key, cx);
    }
    pub(super) fn consume_reference_context(&mut self,key:&'static str,w:&mut Window,cx:&mut Context<Self>)->bool {
        let (surface,id)=match key {
            "pin-tools-menu"=>(Surface::Sidebar,self.selected_pin),
            "bookmark-item-menu"=>(Surface::Bar,self.functionality.bookmark_context),
            _=>return false,
        };
        let anchor=self.approved_chrome.anchors.get(key).copied().unwrap_or(point(px(100.),px(100.)));
        if let Some(id) = id
            && self.preferences.read(cx).prefs.navigation.references(surface)
                .iter().any(|pin| pin.id == id && pin.website().is_some())
        {
            self.open_website_bookmark_menu(id, anchor, w, cx);
            return true;
        }
        let screen = crate::host_context_menu::physical_point(self.native_handle, anchor, w.scale_factor());
        let Some(capture) = id.and_then(|id| self.capture_reference(surface, id, screen, cx)) else { return true; };
        let (model,icons,commands)=self.reference_context_model(&capture,&Availability::Checking,cx);
        self.open_chrome_menu(model,icons,commands,anchor,w,cx);
        self.approved_chrome.current_main=Some(key);
        let popup=self.current_chrome_menu().expect("reference menu just opened");
        let popup_id=popup.entity_id();
        let Some(permit)=Permit::acquire() else {
            let (model,icons,commands)=self.reference_context_model(&capture,&Availability::Failed(fm_settings::localization::tr("目标核验繁忙，请稍后重试").into()),cx);
            self.replace_chrome_menu_data(&popup,model,icons,commands,cx);return true;
        };
        let file=capture.file.clone();let started=Instant::now();
        let task=cx.background_executor().spawn(async move{let _permit=permit;probe(&file)});
        let timeout_capture=capture.clone();let timeout_popup=popup.clone();let timer=cx.background_executor().timer(DEADLINE);
        cx.spawn(async move|owner,cx|{
            timer.await;
            let _=owner.update(cx,|s,cx|{
                if !s.reference_capture_matches(&timeout_capture,cx)||!s.current_chrome_menu().is_some_and(|p|p.entity_id()==popup_id){return;}
                // Only replace the loading model, not a result already displayed.
                if !timeout_popup.read(cx).model.items.iter().any(|item|fm_settings::localization::is_text("正在核验此引用的目标…",&item.label)){return;}
                let (model,icons,commands)=s.reference_context_model(&timeout_capture,&Availability::Failed(fm_settings::localization::tr("目标响应超时，请重试").into()),cx);
                s.replace_chrome_menu_data(&timeout_popup,model,icons,commands,cx);
            });
        }).detach();
        cx.spawn(async move|owner,cx|{
            let state=task.await;
            let _=owner.update(cx,|s,cx|{
                if started.elapsed()>=DEADLINE || !s.reference_capture_matches(&capture,cx)
                    || !s.current_chrome_menu().is_some_and(|p|p.entity_id()==popup_id){return;}
                let (model,icons,commands)=s.reference_context_model(&capture,&state,cx);
                s.replace_chrome_menu_data(&popup,model,icons,commands,cx);
            });
        }).detach();true
    }
    fn open_website_bookmark_menu(&mut self, id: u64, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut menu = crate::chrome_context::Menu::default();
        let writable = self.preferences.read(cx).sidebar_writable();
        let tr = fm_settings::localization::tr;
        menu.add(78905, tr("打开"), Glyph::Globe.into(), true,
            move |host, cx| host.open_reference(Surface::Bar, id, cx));
        menu.add(78906, tr("复制网址"), Glyph::Link.into(), true, move |host, cx| {
            if let Some(url) = host.preferences.read(cx).prefs.navigation.references(Surface::Bar).iter()
                .find(|pin| pin.id == id).and_then(fm_settings::Pin::website).map(str::to_owned) {
                cx.write_to_clipboard(ClipboardItem::new_string(url));
            }
        });
        menu.add(78921, tr("编辑书签…"), Glyph::Rename.into(), writable,
            move |host, cx| host.open_bookmark_editor(Some(id), cx));
        menu.add(78910, tr("移除书签"), Glyph::Close.into(), writable, move |host, cx| {
            host.apply_reference(Surface::Bar, Command::Remove(id), cx);
        });
        menu.open(self, anchor, window, cx);
    }

    fn reference_context_model(&self,capture:&Capture,state:&Availability,cx:&App)
        ->(Model,BTreeMap<u64,Icon>,BTreeMap<u64,semantic::Command>) {
        let mut b=Commands{owner:capture.session,icons:BTreeMap::new(),actions:BTreeMap::new()};
        let mut item=|id,label:&str,glyph:Glyph,action:Action|{
            let c=capture.clone();
            let enabled=policy::allowed(action,state) && (action!=Action::Remove||self.preferences.read(cx).sidebar_writable());
            let disabled=if enabled{None}else{reason(state).or_else(||Some(fm_settings::localization::tr("此目标不适用该操作").into()))};
            b.item(id,label,glyph.into(),enabled,None,move|s,cx|s.invoke_reference_context(c.clone(),action,cx)).disabled_reason(disabled)
        };
        let cut=item(78900,"剪切",Glyph::Cut,Action::Cut);
        let recycle=item(78903,"移入回收站",Glyph::Recycle,Action::Recycle);
        let rename_file=item(78904,"重命名",Glyph::Rename,Action::Rename);
        let copy=item(78901,"复制",Glyph::Copy,Action::Copy);
        let open=item(78905,"打开",Glyph::Open,Action::Open);
        let open_tab = item(78920, fm_settings::localization::tr("reference.open_in_tab"), Glyph::Add, Action::OpenInTab);
        let copy_path=item(78906,if matches!(state,Availability::Ready{..}){fm_settings::localization::tr("复制路径")}else{fm_settings::localization::tr("复制保存路径")},Glyph::Link,Action::CopyPath);
        let lock=item(78907,"谁在占用",Glyph::Info,Action::LockOwners);
        let terminal=item(78908,"在此处打开终端",Glyph::Open,Action::Terminal);
        let open_with=item(78909,"打开方式",Glyph::OpenWith,Action::OpenWith);
        let properties=item(78911,"属性",Glyph::Info,Action::Properties);
        let full_menu=item(78912,"显示完整 Windows 菜单",Glyph::More,Action::WindowsMenu);
        let remove=item(78910,if capture.surface==Surface::Bar{fm_settings::localization::tr("从书签栏移除")}else{fm_settings::localization::tr("取消固定")},Glyph::Close,Action::Remove);
        b.icons.insert(78908,Icon::Terminal);
        let not_adapted=fm_settings::localization::tr("此引用操作尚未接入安全协调器，请在所在文件夹内操作");
        let disabled=|id,label|Item::command(id,label).enabled(false).disabled_reason(Some(not_adapted.into()));
        let edit_or_rename = if capture.surface == Surface::Bar {
            let id = capture.pin.id;
            b.item(78904, fm_settings::localization::tr("编辑书签"), Glyph::Rename.into(),
                self.preferences.read(cx).sidebar_writable(), None,
                move |host, cx| host.open_bookmark_editor(Some(id), cx))
        } else {
            rename_file
        };
        let quick=[cut,copy,disabled(78902,"粘贴"),recycle,edit_or_rename];
        for (id,glyph) in [(78902,Glyph::Paste),(78903,Glyph::Recycle),(78904,Glyph::Rename),(78911,Glyph::Info),(78912,Glyph::More)]{b.icons.insert(id,glyph.into());}
        let mut primary=vec![open];
        if self.is_primary && matches!(state, Availability::Ready { directory: true }) { primary.push(open_tab); }
        if matches!(state,Availability::Ready{directory:false}){primary.push(open_with);}
        primary.push(Item::separator());primary.push(copy_path);
        if matches!(state,Availability::Ready{directory:true}){primary.push(terminal);}
        primary.push(lock);
        primary.push(Item::separator());
        if capture.surface == Surface::Bar
            && crate::settings_tab::bookmarks::Folders::read(&self.preferences.read(cx).prefs)
                .location(capture.pin.id).is_some() {
            let id = capture.pin.id;
            primary.push(b.item(78919, fm_settings::localization::tr("移回书签栏"), Glyph::Up.into(),
                self.preferences.read(cx).sidebar_writable(), None, move |host, cx| {
                    host.place_bookmark(id, None, cx);
                }));
        }
        if capture.surface == Surface::Bar {
            let id = capture.pin.id;
            primary.push(b.item(78921, fm_settings::localization::tr("编辑书签…"), Glyph::Rename.into(),
                self.preferences.read(cx).sidebar_writable(), None, move |host, cx| {
                    host.open_bookmark_editor(Some(id), cx);
                }));
        }
        primary.push(remove);
        if capture.surface == Surface::Sidebar {
            let mut groups = crate::chrome_context::Menu::default();
            groups.sidebar_groups(self, Some(fm_settings::sidebar::Group::Pins), cx);
            groups.append_to(&mut primary, &mut b.icons, &mut b.actions);
        }
        if let Some(message)=reason(state){primary.push(Item::heading(message));}
        let model=Model::context(quick,primary,None,Vec::new(),Some(full_menu),properties);
        (model,b.icons,b.actions)
    }
    fn invoke_reference_context(&mut self,capture:Capture,action:Action,cx:&mut Context<Self>){
        self.invoke_reference_context_guarded(capture,action,None,cx);
    }
    pub(crate) fn invoke_reference_property_system(&mut self,capture:Capture,generation:u64,command:SystemCommand,cx:&mut Context<Self>){
        let action=match command{SystemCommand::CopyPath=>Action::CopyPath,SystemCommand::Properties=>Action::AdvancedProperties,_=>return};
        self.invoke_reference_context_guarded(capture,action,Some(generation),cx);
    }
    fn invoke_reference_context_guarded(&mut self,capture:Capture,action:Action,property_generation:Option<u64>,cx:&mut Context<Self>){
        if property_generation.is_some_and(|generation|!self.reference_properties_generation_is_current(generation)){return;}
        if !self.reference_capture_matches(&capture,cx){self.operation_error(fm_settings::localization::tr("引用已变化，请重新打开菜单").into(),cx);return;}
        match action {
            Action::Remove=>{self.apply_reference(capture.surface,Command::Remove(capture.pin.id),cx);return;},
            Action::CopyPath=>{cx.write_to_clipboard(ClipboardItem::new_string(capture.file.path.to_string_lossy().into_owned()));return;},
            _=>{},
        }
        if action == Action::WindowsMenu {
            if let Some(screen)=capture.screen {self.open_reference_shell(capture, screen, cx);}
            else {self.operation_error(fm_settings::localization::tr("系统菜单坐标不可用，请重新打开菜单。").into(), cx);}
            return;
        }
        if matches!(action,Action::Rename|Action::Recycle){self.prepare_reference_mutation(capture,action,cx);return;}
        let Some(permit)=Permit::acquire()else{self.operation_error(fm_settings::localization::tr("目标核验繁忙，请稍后重试").into(),cx);return;};
        let file=capture.file.clone();let started=Instant::now();
        let task=cx.background_executor().spawn(async move{
            let _permit=permit;
            // Retain a no-delete metadata handle through dispatch, so the verified
            // target cannot be replaced between this probe and clipboard publish.
            match fm_platform_windows::directory_lease(&file.path) {
                Ok(lease)=>(probe(&file),Some(lease)),
                Err(error)=>(policy::failure(error.kind(),error.raw_os_error(),error.to_string()),None),
            }
        });
        cx.spawn(async move|owner,cx|{
            let (state,lease)=task.await;
            let _=owner.update(cx,|s,cx|{
                let _lease=lease;
                if property_generation.is_some_and(|generation|!s.reference_properties_generation_is_current(generation)){return;}
                if !s.reference_capture_matches(&capture,cx){return;}
                if started.elapsed()>=DEADLINE{s.operation_error(fm_settings::localization::tr("目标核验超时，操作未执行").into(),cx);return;}
                if !policy::allowed(action,&state){s.operation_error(reason(&state).unwrap_or_else(||fm_settings::localization::tr("此目标不适用该操作").into()),cx);return;}
                record(serde_json::json!({"event":"reference_context_dispatch","generation":capture.generation,"preferences_revision":capture.preferences_revision,"action":format!("{action:?}"),"reference_id":capture.pin.id}));
                let file=capture.file.clone();
                match action {
                    Action::Copy|Action::Cut=>s.write_captured_clipboard(vec![file],action==Action::Cut,cx),
                    Action::LockOwners=>s.open_lock_owners(vec![file],cx),
                    Action::Properties=>{if let Err(error)=s.open_reference_properties(capture.clone(),cx){s.operation_error(fm_settings::localization::format("无法打开属性：{error:?}", &[("error:?", format!("{error:?}"))]),cx);}},
                    Action::OpenInTab => s.open_verified_clicked_tab(capture.session, file, s.clicked_new_tab_destination(cx), cx),
                    Action::Open|Action::OpenWith|Action::Terminal|Action::AdvancedProperties=>{
                        let command=match action{Action::Open=>SystemCommand::Open,Action::OpenWith=>SystemCommand::OpenWith,Action::AdvancedProperties=>SystemCommand::Properties,_=>SystemCommand::Terminal};
                        let request=SystemRequest{schema:SYSTEM_COMMAND_SCHEMA,id:next(),origin:CommandOrigin::Menu,session:capture.session,command,files:vec![file]};
                        s.operations.update(cx,|hub,cx|hub.system(request,s.native_handle,cx));
                    },
                    _=>{},
                }
            });
        }).detach();
    }
    fn prepare_reference_mutation(&mut self,capture:Capture,action:Action,cx:&mut Context<Self>){
        if self.naming.is_some(){self.operation_error(fm_settings::localization::tr("请先完成当前重命名").into(),cx);return;}
        let Some(permit)=Permit::acquire()else{self.operation_error(fm_settings::localization::tr("目标核验繁忙，请稍后重试").into(),cx);return;};
        let file=capture.file.clone();let operation=next();let started=Instant::now();
        let task=cx.background_executor().spawn(async move{
            let _permit=permit;
            let _lease=fm_platform_windows::directory_lease(&file.path).map_err(|error|
                reason(&policy::failure(error.kind(),error.raw_os_error(),error.to_string())).unwrap())?;
            let state=probe(&file);
            if !policy::allowed(action,&state){return Err(reason(&state).unwrap_or_else(||fm_settings::localization::tr("目标不可操作").into()));}
            let parent=file.path.parent().ok_or(fm_settings::localization::tr("磁盘根目录不能重命名或移入回收站"))?;
            let captured=Runtime::capture(operation,CommandOrigin::Menu,OperationKind::Copy,vec![file.clone()],parent)?;
            let command=if action==Action::Recycle{FileCommand::Recycle}else{FileCommand::Rename{name:String::new()}};
            Ok::<_,String>(FileRequest{schema:OPERATION_SCHEMA,captured,command})
        });
        cx.spawn(async move|owner,cx|{
            let result=task.await;
            let _=owner.update(cx,|s,cx|{
                if !s.reference_capture_matches(&capture,cx){return;}
                if started.elapsed()>=DEADLINE{s.operation_error(fm_settings::localization::tr("目标核验超时，操作未执行").into(),cx);return;}
                match result{
                    Ok(request) if action==Action::Rename=>{
                        s.functionality.reference_rename=Some((request.captured.id,capture.clone()));
                        s.begin_reference_rename(request,capture,cx);
                    },
                    Ok(request)=>s.operations.update(cx,|hub,cx|hub.request(request,cx)),
                    Err(error)=>s.operation_error(error,cx),
                }
            });
        }).detach();
    }

}
