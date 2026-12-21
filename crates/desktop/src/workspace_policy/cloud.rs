//! Local cloud-directory commands use one bounded cache; rendering performs no I/O.
use crate::*;
use fm_application::cloud_locations::{Catalog, Owner, Published};
#[path="cloud_message.rs"]
mod cloud_message;

#[derive(Default)]
pub(crate) struct State {
    pub catalog: Catalog,
    pub message: String,
    pump: Option<Task<()>>,
    picker: Option<Task<()>>,
    save_revision: Option<u64>,
}
impl Browser {
    // Sample roots do not authorize personal cloud discovery or metadata reads.
    fn cloud_locations_enabled(&self,cx:&Context<Self>)->bool {
        self.is_primary && self.operations.read(cx).user_operations
    }
    pub(crate) fn cloud_locations_snapshot(&self) -> &Published {self.workspace_policy.cloud.catalog.published()}
    fn cloud_locations_owner(&self,cx:&Context<Self>)->Option<Owner> {
        self.tabs.get(self.active).filter(|_|self.cloud_locations_enabled(cx)).map(|tab|Owner {
            panel:cx.entity_id().as_u64(),session:tab.session.id,
            directory_generation:tab.directory_ticket.map(|ticket|ticket.generation).unwrap_or(0),
        })
    }
    pub(crate) fn sync_cloud_locations(&mut self,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) {return;}
        let folders=self.preferences.read(cx).prefs.sidebar.cloud_folders.clone();
        if self.workspace_policy.cloud.catalog.configure(folders) {self.pump_cloud_locations(cx);}
    }
    pub(crate) fn refresh_cloud_locations(&mut self,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) {return;}
        let folders=self.preferences.read(cx).prefs.sidebar.cloud_folders.clone();
        if !self.workspace_policy.cloud.catalog.configure(folders) {self.workspace_policy.cloud.catalog.refresh();}
        self.workspace_policy.cloud.message.clear();self.pump_cloud_locations(cx);
    }
    pub(crate) fn cancel_cloud_locations(&mut self,cx:&mut Context<Self>) {
        self.workspace_policy.cloud.catalog.cancel();self.pump_cloud_locations(cx);
    }
    pub(crate) fn cloud_location_picker_active(&self)->bool {
        self.workspace_policy.cloud.picker.is_some() || self.workspace_policy.cloud.catalog.busy()
    }
    pub(crate) fn pick_cloud_location(&mut self,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) || self.cloud_location_picker_active() {return;}
        if !self.preferences.read(cx).sidebar_writable() {
            self.cloud_location_error(fm_settings::localization::tr("当前配置为只读，未添加目录").into(),cx);return;
        }
        let session=self.tabs[self.active].session.id;let owner=self.native_handle;
        let response=crate::file_dialog::prompt_for_paths(PathPromptOptions {files:false,directories:true,multiple:false,
            prompt:Some(fm_settings::localization::tr("选择本地同步目录").into())}, cx);
        self.workspace_policy.cloud.picker=Some(cx.spawn(async move |host,cx| {
            let response=response.await;
            let _=host.update(cx,|host,cx| {
                host.workspace_policy.cloud.picker=None;
                if !host.cloud_locations_enabled(cx) || host.session_closing.is_some() || host.native_handle!=owner
                    || host.tabs.get(host.active).is_none_or(|tab|tab.session.id!=session) {return;}
                match response {
                    Ok(Ok(Some(paths))) if paths.len()==1 => {
                        host.workspace_policy.cloud.message=fm_settings::localization::tr("正在检查目录").into();
                        host.workspace_policy.cloud.catalog.inspect(paths[0].clone());
                        host.pump_cloud_locations(cx);
                    }
                    Ok(Ok(None))=>{},
                    _=>host.cloud_location_error(fm_settings::localization::tr("目录选择未完成，未修改云盘列表").into(),cx),
                }
                cx.notify();
            });
        }));
    }
    fn cloud_location_error(&mut self,error:String,cx:&mut Context<Self>) {
        record(serde_json::json!({"event":"cloud_location_error","error":error}));
        self.workspace_policy.cloud.message=cloud_message::display(&error);cx.notify();
    }
    fn save_cloud_location(&mut self,file:LocatedFile,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) {return;}
        if self.workspace_policy.cloud.catalog.contains(&file) {
            self.cloud_location_error(fm_settings::localization::tr("该本地同步目录已在云盘列表中").into(),cx);return;
        }
        let mut next=self.preferences.read(cx).prefs.sidebar.clone();
        let result=next.add(file.clone()).and_then(|id| {
            self.preferences.update(cx,|prefs,cx|prefs.replace_sidebar(next,cx))?;Ok(id)
        });
        match result {
            Ok(id)=>{
                self.workspace_policy.cloud.save_revision=Some(self.preferences.read(cx).revision);
                self.workspace_policy.cloud.message=fm_settings::localization::tr("已添加本地同步目录").into();
                record(serde_json::json!({"event":"cloud_location_added","id":id,"file":file}));
                self.sync_cloud_locations(cx);
            }
            Err(error)=>self.cloud_location_error(error,cx),
        }
    }
    pub(crate) fn remove_cloud_location(&mut self,id:u64,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) {return;}
        let mut next=self.preferences.read(cx).prefs.sidebar.clone();
        if !next.cloud_folders.iter().any(|item|item.id==id) {return;}
        next.cloud_folders.retain(|item|item.id!=id);
        match self.preferences.update(cx,|prefs,cx|prefs.replace_sidebar(next,cx)) {
            Ok(())=>{
                self.workspace_policy.cloud.save_revision=Some(self.preferences.read(cx).revision);
                self.workspace_policy.cloud.message=fm_settings::localization::tr("已移除目录引用，文件仍保留在原位置").into();
                record(serde_json::json!({"event":"cloud_location_removed","id":id}));
                self.sync_cloud_locations(cx);
            }
            Err(error)=>self.cloud_location_error(error,cx),
        }
        cx.notify();
    }
    pub(crate) fn open_cloud_location(&mut self,id:&str,revision:u64,cx:&mut Context<Self>) {
        let Some(owner)=self.cloud_locations_owner(cx) else{return;};
        match self.workspace_policy.cloud.catalog.open(id,revision,owner) {
            Ok(())=>{self.workspace_policy.cloud.message.clear();self.pump_cloud_locations(cx);}
            Err(error)=>self.cloud_location_error(error,cx),
        }
    }
    fn open_custom_cloud_location(&mut self,id:u64,revision:u64,cx:&mut Context<Self>) {
        let Some(owner)=self.cloud_locations_owner(cx) else{return;};
        match self.workspace_policy.cloud.catalog.open_custom(id,revision,owner) {
            Ok(())=>{self.workspace_policy.cloud.message.clear();self.pump_cloud_locations(cx);}
            Err(error)=>self.cloud_location_error(error,cx),
        }
    }
    fn pump_cloud_locations(&mut self,cx:&mut Context<Self>) {
        if !self.cloud_locations_enabled(cx) {return;}
        if self.workspace_policy.cloud.pump.is_some() {cx.notify();return;}
        self.workspace_policy.cloud.pump=Some(cx.spawn(async move |host,cx| {
            loop {
                let active=host.update(cx,|host,cx| {
                    if !host.cloud_locations_enabled(cx) {
                        host.workspace_policy.cloud.catalog.cancel();host.workspace_policy.cloud.pump=None;return false;
                    }
                    let owner=host.cloud_locations_owner(cx);
                    let previous=host.workspace_policy.cloud.catalog.published().revision;
                    let delivery=host.workspace_policy.cloud.catalog.poll(owner);
                    let published=host.workspace_policy.cloud.catalog.published();
                    if published.revision!=previous {
                        record(serde_json::json!({"event":"cloud_catalog_published","revision":published.revision,
                            "roots":published.roots.iter().map(|root|serde_json::json!({"id":root.id,"label":root.label,"file":root.directory})).collect::<Vec<_>>(),
                            "custom":published.custom.iter().map(|item|serde_json::json!({"folder":item.folder,"unavailable":item.unavailable})).collect::<Vec<_>>()}));
                    }
                    if let Some(error)=delivery.error {host.cloud_location_error(error,cx);}
                    if let Some(file)=delivery.inspected {host.save_cloud_location(file,cx);}
                    if let Some((captured,file))=delivery.navigation {
                        if owner==Some(captured) {
                            record(serde_json::json!({"event":"cloud_navigation_submit","panel":captured.panel,
                                "session":captured.session,"generation":captured.directory_generation,"file":file}));
                            // The cache verified this exact directory identity. The directory actor
                            // verifies it again on navigation; no Shell/global permission is expanded.
                            host.route_verified_directory(host.active,file,None,cx);
                        }
                    }
                    let busy=host.workspace_policy.cloud.catalog.busy();
                    if !busy {host.workspace_policy.cloud.pump=None;}
                    if delivery.changed {cx.notify();}
                    busy
                });
                if !matches!(active,Ok(true)) {return;}
                Timer::after(Duration::from_millis(60)).await;
            }
        }));cx.notify();
    }
    fn cloud_add_button(&self,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let focus=self.semantic_focus(62301,cx);let key_focus=focus.clone();
        let button=crate::chrome_ui::sidebar_heading_action("cloud-group-add",ui_catalog::Glyph::Add,
            fm_settings::localization::tr("添加或管理本地同步目录"),&t)
            .track_focus(&focus).tab_stop(true)
            .on_click(cx.listener(|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){s.queue_main_menu("cloud-tools-menu",cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{
                if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"|"down"){
                    if !e.is_held{s.queue_main_menu("cloud-tools-menu",cx);}cx.stop_propagation();
                }
            }));
        let weak=cx.entity().downgrade();
        let button=div().relative().child(button).child(canvas(move|bounds,_,cx|{
            let anchor=bounds.bottom_left();let weak=weak.clone();
            cx.defer(move|cx|{let _=weak.update(cx,|s,_|{s.approved_chrome.anchors.insert("cloud-tools-menu",anchor);});});
        },|_,_,_,_|{}).absolute().size_full());
        semantic::element(button,62301,1,fm_platform_windows::accessibility::Role::Button,fm_settings::localization::tr("添加或管理本地同步目录"),
            Some(semantic::Route::Button{key:"cloud-tools-menu",run:std::rc::Rc::new(|s,cx|s.queue_main_menu("cloud-tools-menu",cx))}),
            Some(focus),frame).into_any_element()
    }
    pub(crate) fn render_cloud_sidebar(&self,density:crate::chrome_ui::Density,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        use crate::chrome_ui as chrome;
        let t=self.theme.read(cx).clone();let compact=!density.sidebar_labels();
        let header=self.sidebar_group_heading(fm_settings::sidebar::Group::Cloud,fm_settings::localization::tr("云盘"),chrome::Icon::Cloud,
            Some(self.cloud_add_button(frame,cx)),density,frame,cx);
        let mut rows=Vec::new();
        if self.sidebar_collapsed(fm_settings::sidebar::Group::Cloud,cx) {
            return chrome::sidebar_group(header,rows,false,&t).into_any_element();
        }
        let published=self.cloud_locations_snapshot();let revision=published.revision;
        const PROVIDERS:[&str;14]=["cloud:OneDriveCommercial","cloud:OneDriveConsumer","cloud:OneDrive","cloud:GoogleDrive","cloud:GoogleDriveDesktop","cloud:MyDrive","cloud:Dropbox","cloud:iCloudDrive","cloud:iCloudDriveSpaced","cloud:WpsCloud","cloud:WpsYunPan","cloud:WpsYunDocs","cloud:WpsCloudDocuments","cloud:WpsYunDocuments"];
        for root in &published.roots {
            let Some(index)=PROVIDERS.iter().position(|id|*id==root.id) else {continue;};let id=root.id;
            let selected=self.tabs.get(self.active).is_some_and(|tab|fm_contracts::path_key(&tab.session.directory)==fm_contracts::path_key(&root.directory.path));
            rows.push(self.main_sidebar_link(62310+index as u64,&root.label,chrome::Icon::Cloud,selected,compact,Some(fm_settings::sidebar::Group::Cloud),
                Some(workspace_host::SidebarDestination::Cloud { revision, directory: root.directory.clone() }),
                std::rc::Rc::new(move|host,cx|host.open_cloud_location(id,revision,cx)),frame,cx));
        }
        for item in &published.custom {
            let id=item.folder.id;
            let label=if item.unavailable.is_some(){fm_settings::localization::format("{} · 不可用", &[("0", format!("{}", item.folder.label))])}else{item.folder.label.clone()};
            let selected=self.tabs.get(self.active).is_some_and(|tab|fm_contracts::path_key(&tab.session.directory)==fm_contracts::path_key(&item.folder.directory.path));
            rows.push(self.main_sidebar_link(semantic::ROW_NODE_BASE+(1<<43)+id,&label,chrome::Icon::Cloud,selected,compact,Some(fm_settings::sidebar::Group::Cloud),
                item.unavailable.is_none().then(|| workspace_host::SidebarDestination::Cloud {
                    revision, directory: item.folder.directory.clone(),
                }),
                std::rc::Rc::new(move|host,cx|host.open_custom_cloud_location(id,revision,cx)),frame,cx));
        }
        if !compact && rows.is_empty() {
            rows.push(div().px(px(12.)).text_size(px(chrome::ChromeRoles::SECONDARY)).text_color(rgb(t.muted))
                .child(if self.workspace_policy.cloud.catalog.busy(){fm_settings::localization::tr("正在查找本地同步目录")}else{fm_settings::localization::tr("未发现本地同步目录")}).into_any_element());
        }
        let state=&self.workspace_policy.cloud;let prefs=self.preferences.read(cx);
        let message=if state.save_revision.is_some_and(|revision|prefs.saved<revision){&prefs.notice}else{&state.message};
        if !compact && !message.is_empty() {
            rows.push(div().px(px(12.)).text_size(px(chrome::ChromeRoles::SECONDARY)).text_color(rgb(t.muted)).child(cloud_message::display(message)).into_any_element());
        }
        chrome::sidebar_group(header,rows,false,&t).into_any_element()
    }
}
