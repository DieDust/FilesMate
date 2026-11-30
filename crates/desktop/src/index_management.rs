use super::*;
#[cfg(all(windows,feature="lertaro-runtime"))]
#[path="lertaro_settings.rs"] mod lertaro_settings;
#[path = "index_management_policy.rs"]
mod policy;
use policy::ReadPhase;
#[cfg(all(windows, any(feature="lertaro-runtime", feature="native-search-default")))]
#[path="index_observer_epoch.rs"] mod observer_epoch;
#[path = "settings_tab/index_cards.rs"]
mod settings_cards;
#[path = "settings_tab/exclusions.rs"]
mod exclusions;
use fm_application::{IndexAction, IndexReply, IndexStatus};
use std::{collections::{HashMap, HashSet}, sync::mpsc};
pub(super) struct State {
    tx: mpsc::SyncSender<IndexReply>,
    exclusions: exclusions::ExclusionUi,
    rx: mpsc::Receiver<IndexReply>,
    flow: fm_application::index_management_flow::Controller,
    status: Option<IndexStatus>,

    #[cfg(all(windows, any(feature="lertaro-runtime", feature="native-search-default")))]
    seen_index_revision: u64,
    was_visible: bool,
    drives: Vec<PathBuf>,
    drive_draft: HashSet<PathBuf>,
    root_nodes: HashMap<FileId,u64>,
    root_scroll: ScrollHandle,
    selected: Option<LocatedFile>,
    notice: UiText,
    last: Instant,
    pid: u32,
    opening: bool,

    picker: Option<Task<()>>,
}
impl std::ops::Deref for State {
    type Target=fm_application::index_management_flow::Controller;
    fn deref(&self)->&Self::Target {&self.flow}
}
impl std::ops::DerefMut for State {fn deref_mut(&mut self)->&mut Self::Target {&mut self.flow}}
impl State {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        Self {
            tx,
            exclusions: exclusions::ExclusionUi::default(),
            rx,
            flow: Default::default(),
            status: None,
            #[cfg(all(windows, any(feature="lertaro-runtime", feature="native-search-default")))]
            seen_index_revision: 0,
            was_visible: false,
            drives: fm_platform_windows::shell_commands::features::home::local_fixed_drives().unwrap_or_default(),
            drive_draft: HashSet::new(),
            root_nodes: HashMap::new(),
            root_scroll: ScrollHandle::new(),
            selected: None,
            notice: UiText::message("读取状态后可管理登记根").into(),
            last: Instant::now(),
            pid: 0,
            opening: false,

            picker: None,
        }
    }
}
impl Browser {
    pub(super) fn index_command_state(&self, key: &str, _: &App) -> ui_catalog::CommandState {
        let state = &self.index_management;
        let current_directory = self
            .settings_return_session
            .and_then(|session| self.tabs.iter().find(|tab| tab.session.id == session))
            .or_else(|| self.tabs.iter().find(|tab| tab.kind == TabKind::Directory))
            .and_then(|tab| tab.root_file.as_ref());
        let status = state.status.as_ref();
        let index = status.and_then(|status| {
            state
                .selected
                .as_ref()
                .and_then(|file| status.roots.iter().position(|root| root.root == *file))
        });
        let selected = index.and_then(|index| status.and_then(|status| status.roots.get(index)));
        let full = state.pending.keys().any(|id| !state.quiet.contains(id)) || !state.queue.is_empty();
        let reason = match key {
            "index-reset" if policy::reset_unavailable(self.directories.client.uses_product_index(),state.pid).is_some() => policy::reset_unavailable(self.directories.client.uses_product_index(),state.pid).map(fm_settings::localization::tr),
            "index-budget" if self.directories.client.uses_product_index() => Some("新索引按实际数据自动管理空间，无旧版固定容量上限".into()),
            _ if policy::recovery_blocks_command(self.directories.client.uses_product_index(),status.is_some_and(|s|s.startup_recovery.is_some()),key) => Some(fm_settings::localization::tr("请先完成索引容量确认与升级")),
            "index-budget" if !state.flow.can_write() || full || state.picker.is_some() => Some(fm_settings::localization::tr("请先读取状态并等待当前索引操作完成")),
            "index-budget" if status.is_none_or(|s|s.storage.is_none()&&s.startup_recovery.is_none()) => Some(fm_settings::localization::tr("磁盘用量尚不可用，请读取状态后重试")),
            "index-pick" | "index-disks" | "index-change" | "index-resume" | "index-register" | "index-rebuild" | "index-remove" | "index-cancel"
                if !state.flow.can_write() => Some(fm_settings::localization::tr("请先读取状态 / 重试，核对上次请求结果")),
            "index-disks" | "index-change" if state.picker.is_some() || full => Some("请等待当前索引操作完成".into()),
            "index-change" | "index-resume" if selected.is_none() => Some("请先选择索引位置".into()),
            "index-resume" if !selected.is_some_and(|root| root.paused) => Some("此位置未暂停".into()),
            "index-pick" if state.picker.is_some() => Some(fm_settings::localization::tr("请完成当前文件夹选择")),
            "index-pick" if full => Some(fm_settings::localization::tr("请等待当前索引请求结束")),
            "index-pick" if status.is_some_and(|s| s.roots.len() >= 64) => Some(fm_settings::localization::tr("登记位置已达到上限")),
            "index-previous" if index.is_none_or(|index| index == 0) => {
                Some(fm_settings::localization::tr("已经是第一个登记位置"))
            }
            "index-next"
                if index.is_none_or(|index| {
                    status.is_none_or(|status| index + 1 >= status.roots.len())
                }) =>
            {
                Some(fm_settings::localization::tr("已经是最后一个登记位置"))
            }
            "index-register" if current_directory.is_none() => Some(fm_settings::localization::tr("请先打开一个可用目录")),
            "index-rebuild" | "index-remove" | "index-cancel" if selected.is_none() => {
                Some(fm_settings::localization::tr("请先读取状态并选择登记位置"))
            }
            "index-cancel"
                if selected.is_none_or(|root| root.paused || !root.work_pending) =>
            {
                Some(fm_settings::localization::tr("当前没有正在构建的索引"))
            }
            "index-rebuild"
                if selected.is_some_and(|root| root.work_pending) =>
            {
                Some(fm_settings::localization::tr("该索引正在构建"))
            }
            "index-reset"
                if !state.pending.is_empty()
                    || status.is_some_and(|status| {
                        status
                            .roots
                            .iter()
                            .any(|root| matches!(root.state, LoadState::Loading))
                    }) =>
            {
                Some(fm_settings::localization::tr("请等待当前索引请求结束"))
            }
            "index-reset" if state.pid == 0 => Some(fm_settings::localization::tr("尚未确认可用的索引后台；请读取状态核对")),
            "index-refresh" | "index-register" | "index-rebuild" | "index-remove"
            | "index-cancel" | "index-resume"
                if full =>
            {
                Some(fm_settings::localization::tr("请等待当前索引请求结束"))
            }
            "index-register"
                if status.is_some_and(|status| {
                    status.roots.len() >= 64
                        && current_directory
                            .is_some_and(|file| !status.roots.iter().any(|root| root.root == *file))
                }) =>
            {
                Some(fm_settings::localization::tr("登记位置已达到上限"))
            }
            _ => None,
        };
        match reason {
            Some(reason) => ui_catalog::CommandState::disabled(reason),
            None => ui_catalog::CommandState::enabled(true),
        }
    }

    fn submit_index(&mut self, action: IndexAction, cx: &mut Context<Self>) {
        if matches!(action,IndexAction::Inspect) {self.submit_index_request(action,false,cx);return;}
        match self.index_management.flow.enqueue(vec![action]) {
            Ok(n)=>{self.index_management.notice=UiText::message(if n==0 {"此请求已登记或正在等待，未重复提交"}else{"已加入等待队列，读取结束后继续"});self.dispatch_index_queue(cx);}
            Err(error)=>self.index_management.notice=error.into(),
        }
        cx.notify();
    }
    fn dispatch_index_queue(&mut self,cx:&mut Context<Self>) {
        let id=next();let client=&self.directories.client;let tx=self.index_management.tx.clone();
        match self.index_management.flow.drain(id,|id,action|{
            record(serde_json::json!({"event":"index_management_requested","request":id,"action":action,"background":false}));
            client.manage_index(id,action,tx)
        }) {
            Ok(true)=>{self.index_management.notice=UiText::message("正在更新索引范围…");self.index_management.last=Instant::now();cx.notify();}
            Err(error)=>{self.index_management.notice=error.into();cx.notify();}
            _=>{}
        }
    }
    fn submit_index_request(&mut self, action: IndexAction, background: bool, cx: &mut Context<Self>) {
        self.submit_bound_index_request(action,background,None,cx);
    }
    fn index_recovery_view(&self,cx:&App)->Option<u64> {
        self.tabs.get(self.active).filter(|tab|self.session_closing.is_none()&&tab.kind==TabKind::Settings&&self.settings_category(cx)==2).map(|tab|tab.session.id)
    }
    fn submit_bound_index_request(&mut self, action: IndexAction, background: bool, owner:Option<fm_application::IndexStartupKey>, cx: &mut Context<Self>) {
        let inspecting=matches!(action,IndexAction::Inspect);let id=next();
        let view=self.index_recovery_view(cx);
        let client=&self.directories.client;let tx=self.index_management.tx.clone();
        // Capture before Controller records pending, so Hello never extends its budget.
        let request_deadline=Instant::now()+Duration::from_secs(10);
        if owner.is_none()&&inspecting {self.index_management.flow.plan_cold_read(id,request_deadline,client.index_startup(),view,self.index_management.status.is_some());}
        if owner.is_none()&&inspecting&&client.uses_product_index(){self.index_management.flow.plan_product_initial_read(id,client.index_opening(),view,self.index_management.status.is_some());}
        let send=|id,action|{
            record(serde_json::json!({"event":"index_management_requested","request":id,"action":action,"background":background}));
            if let Some(owner)=owner {client.reconcile_index_before(id,tx,request_deadline,owner)}
            else if matches!(&action,IndexAction::Inspect) {client.inspect_index_before(id,tx,request_deadline)}
            else {client.manage_index(id,action,tx)}
        };
        let result=if owner.is_some(){self.index_management.flow.send_reconciliation(id,send)}else{self.index_management.flow.send(id,action,background,send)};
        match result {
            Ok(()) if !background=>{
                if inspecting&&policy::show_loading(self.index_management.status.is_some(),false){self.index_management.read_phase=ReadPhase::Reading;}
                self.index_management.notice=UiText::message(if inspecting&&client.uses_product_index()&&client.index_opening(){"正在初始化新索引，完成后将自动读取状态；未重复提交磁盘登记。"}else if inspecting {"正在读取索引状态…"}else{"正在更新索引范围…"});
            }
            Err(error)=>{self.index_management.notice=error.into();cx.notify();}
            _=>{}
        }
        self.index_management.last=Instant::now();if !background {cx.notify();}
    }
    pub(super) fn poll_index_management(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(windows, feature = "native-search-default"))]
        if crate::native_search_runtime::enabled() {
            let visible = self.active_settings_presentation().is_some_and(|page| {
                let setup = page.read(cx).quick_setup;
                use crate::settings_tab::quick_setup::Step;
                matches!(setup, Some(Step::Index | Step::System | Step::Menu))
                    || setup.is_none() && self.settings_category(cx) == 2
            });
            let revised = crate::search_process_index::changed();
            if observer_epoch::INDEX.observe(revised, visible, &mut self.index_management.seen_index_revision) {
                cx.notify();
            }
            return;
        }
        #[cfg(all(windows,feature="lertaro-runtime"))] if crate::lertaro_startup::enabled(){
            let unavailable=!fm_application::lertaro_query::source_ready();if self.index_management.opening!=unavailable{self.index_management.opening=unavailable;cx.notify();}crate::lertaro_retired_preview::retain_page(if self.tabs[self.active].kind==TabKind::Settings&&self.settings_category(cx)==2{Some(self.tabs[self.active].session.id)}else{None});let revised=crate::lertaro_retired_preview::changed()|crate::lertaro_live_ui::take_changed()|crate::lertaro_live_setup::changed();
            let visible=(self.tabs[self.active].kind==TabKind::Settings && self.settings_category(cx)==2)
                || (self.is_primary && crate::updates::receipt_open(cx));
            if observer_epoch::INDEX.observe(revised,visible,&mut self.index_management.seen_index_revision){cx.notify();}return;}
        let pid = self.directories.client.index_pid();
        if pid != self.index_management.pid {
            self.index_management.pid = pid;
            record(serde_json::json!({"event":"index_worker","pid":pid,"schema":self.index_management.status.as_ref().map(|status|status.schema)}));
        }
        let mut dirty = false;
        let opening=self.directories.client.index_opening();
        if opening!=self.index_management.opening {
            self.index_management.opening=opening;
            if !self.index_management.pending.is_empty()&&self.index_management.read_phase!=ReadPhase::Failed {
                self.index_management.notice=UiText::message(if opening {"正在打开索引数据库，等待读取结果…"}else{"正在读取索引状态…"});
                dirty=true;
            }
        }
        while let Ok(reply) = self.index_management.rx.try_recv() {
            let Some(background)=self.index_management.flow.receive(&reply)else{continue;};
            record(serde_json::json!({"event":"index_management_terminal","reply":reply}));
            let exclusion = self.exclusion_receive(&reply);
            match reply.result {
                Ok(status) => {
                    let recovery_notice=status.startup_recovery.clone();
                    let selected = self
                        .index_management
                        .selected
                        .as_ref()
                        .and_then(|f| status.roots.iter().find(|r| r.root.id == f.id))
                        .or_else(|| status.roots.first())
                        .map(|r| r.root.clone());
                    let changed = self.index_management.selected != selected || self.index_management.status.as_ref() != Some(&status);
                    if changed {
                        self.index_management.root_nodes.retain(|id,_|status.roots.iter().any(|r|r.root.id==*id));
                        self.index_management.selected = selected; self.index_management.status = Some(status);
                    }
                    dirty |= changed || !background;
                    self.index_management.read_phase = ReadPhase::Ready;
                    if let Some(message)=recovery_notice { self.index_management.notice=message.into(); }
                    else if !background && !exclusion { self.index_management.notice = UiText::message("索引状态已更新；源文件未作修改"); }
                }
                Err(e) => { self.index_management.read_phase = ReadPhase::Failed; self.index_management.notice = e.into(); self.index_management.queue.clear(); dirty=true; },
            }
        }
        let expired = self
            .index_management
            .pending
            .iter()
            .filter(|(_, started)| started.elapsed() > Duration::from_secs(10))
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in expired {
            self.index_management.flow.expire(id);
            if self.exclusion_expire(id) {dirty=true;continue;}
            self.index_management.read_phase = ReadPhase::Failed;
            self.index_management.notice = if self.directories.client.uses_product_index()&&self.directories.client.index_opening(){
                UiText::message("新索引仍在初始化，本次状态读取已超时；初始化结束后将在当前页面重新读取，不会重复添加磁盘。")
            }else{
UiText::message("索引管理超时，操作结果尚未确认；读取状态核对后再决定下一步").into()
            };
            dirty = true;
        }
        let visible=self.index_recovery_view(cx).is_some();
        let entered=visible && !self.index_management.was_visible;
        if visible && self.show_history { self.close_operation_details(None,cx); }
        self.index_management.was_visible=visible;
        let view=self.index_recovery_view(cx);
        let startup=self.directories.client.index_startup();
        let has_snapshot=self.index_management.status.is_some();
        if self.directories.client.uses_product_index()&&self.index_management.flow.take_product_initial_retry(self.directories.client.index_opening(),view,has_snapshot){
            self.submit_index_request(IndexAction::Inspect,false,cx);
        } else if let Some(owner)=self.index_management.flow.take_cold_reconciliation(startup,view,has_snapshot) {
            self.submit_bound_index_request(IndexAction::Inspect,false,Some(owner),cx);
        } else if self.index_management.pending.is_empty() && self.index_management.read_phase!=ReadPhase::Failed {
            if !self.index_management.queue.is_empty() { self.dispatch_index_queue(cx); }
            else if visible && (entered || policy::should_refresh(self.index_management.read_phase,false,
                self.index_management.last.elapsed()>Duration::from_secs(2),
                self.index_management.status.as_ref().is_some_and(|s|s.work_pending()))) {
                self.submit_index_request(IndexAction::Inspect,self.index_management.status.is_some(),cx);
            }
        }
        if dirty {
            cx.notify();
        }
    }
    fn index_select(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.index_management.flow.cancel_cold_reconciliation();
        if let Some(status) = &self.index_management.status {
            if !status.roots.is_empty() {
                let i = self
                    .index_management
                    .selected
                    .as_ref()
                    .and_then(|f| status.roots.iter().position(|r| r.root == *f))
                    .unwrap_or(0);
                let i = i.saturating_add_signed(delta).min(status.roots.len() - 1);
                self.index_management.selected = Some(status.roots[i].root.clone());
            }
        }
        cx.notify();
    }
    fn index_set_storage_budget(&mut self, expected:u64, budget_bytes:u64, cx:&mut Context<Self>) {
        if !self.index_command_state("index-budget",cx).enabled {return;}
        if self.index_management.status.as_ref().is_none_or(|s|s.automatic_capacity||s.budget_bytes!=expected) {
            self.index_management.notice=UiText::message("主库上限已变化，请读取状态后重试");cx.notify();return;
        }
        self.submit_index(IndexAction::SetStorageBudget{expected_budget_bytes:expected,budget_bytes},cx);
    }
    fn index_use_automatic_capacity(&mut self, expected:u64, cx:&mut Context<Self>) {
        if !self.index_command_state("index-budget",cx).enabled { return; }
        if self.index_management.status.as_ref().is_none_or(|s|s.budget_bytes!=expected) {
            self.index_management.notice=UiText::message("容量设置已变化，请读取状态后重试");cx.notify();return;
        }
        self.submit_index(IndexAction::UseAutomaticCapacity{expected_budget_bytes:expected},cx);
    }
    fn index_keep_quota_and_retry(&mut self, expected:u64, cx:&mut Context<Self>) {
        if !self.index_command_state("index-budget",cx).enabled {return;}
        if self.index_management.status.as_ref().is_none_or(|s|s.budget_bytes!=expected||s.startup_recovery.is_none()||s.configured_budget_bytes.is_none()) {return;}
        self.submit_index(IndexAction::KeepQuotaAndRetry{expected_budget_bytes:expected},cx);
    }
    fn index_target(&mut self, kind: u8, cx: &mut Context<Self>) {
        let key = match kind { 0 => "index-rebuild", 1 => "index-remove", 3 => "index-resume", _ => "index-cancel" };
        if !self.index_command_state(key, cx).enabled { return; }
        if let Some(file) = self.index_management.selected.clone() {
            let action = match kind {
                0 | 3 => IndexAction::Rebuild(file),
                1 => IndexAction::Remove(file),
                _ => IndexAction::CancelBuild(file),
            };
            self.submit_index(action, cx)
        } else {
            self.index_management.notice = UiText::message("先读取状态并选择登记根").into();
            cx.notify();
        }
    }
    fn index_register_current(&mut self, cx: &mut Context<Self>) {
        let file = self
            .settings_return_session
            .and_then(|session| self.tabs.iter().find(|t| t.session.id == session))
            .or_else(|| self.tabs.iter().find(|t| t.kind == TabKind::Directory))
            .and_then(|t| t.root_file.clone());
        if let Some(file) = file {
            self.index_register_file(file, cx)
        } else {
            self.index_management.notice = UiText::message("浏览目录身份尚未就绪").into();
            cx.notify();
        }
    }
    fn index_register_file(&mut self, file: LocatedFile, cx: &mut Context<Self>) {
        if let Some(existing) = self.index_management.status.as_ref().and_then(|status|
            status.roots.iter().find(|root| root.root.id == file.id)).map(|root| root.root.clone()) {
            self.index_management.selected = Some(existing);
            self.index_management.notice = UiText::message("此文件夹已添加。已选中现有范围；需要重新扫描时请选择开始构建 / 重试。");
            cx.notify();
            return;
        }
        self.index_management.selected = Some(file.clone());
        self.submit_index(IndexAction::Register(file), cx);
    }
    fn index_change_selected(&mut self, cx: &mut Context<Self>) {
        if !self.index_command_state("index-change",cx).enabled { return; }
        self.index_pick_directory_mode(self.index_management.selected.clone(),cx);
    }
    fn index_pick_directory(&mut self, cx: &mut Context<Self>) { self.index_pick_directory_mode(None,cx); }
    fn index_pick_directory_mode(&mut self, replacing: Option<LocatedFile>, cx: &mut Context<Self>) {
        if !self.index_command_state(if replacing.is_some(){"index-change"}else{"index-pick"}, cx).enabled { return; }
        let Ok(picker_token)=self.index_management.flow.begin_picker()else{return;};
        let session = self.tabs[self.active].session.id;
        let executor = cx.background_executor().clone();
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: false,
            prompt: Some(fm_settings::localization::tr("选择要加入搜索索引的文件夹").into()),
        });
        self.index_management.picker = Some(cx.spawn(async move |host, cx| {
            let result: Result<Option<LocatedFile>, String> = match response.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let path = paths[0].clone();
                    executor.spawn(async move {
                        fm_platform_windows::locate(&path).map(Some).map_err(|e| format!("无法访问所选文件夹：{e}"))
                    }).await
                }
                Ok(Ok(None)) => Ok(None),
                Ok(Err(e)) => Err(format!("文件夹选择失败：{e}")),
                Err(e) => Err(format!("文件夹选择未完成：{e}")),
                _ => Err("请选择一个文件夹".into()),
            };
            let _ = host.update(cx, |host, cx| {
                host.index_management.picker = None;
                if !policy::accept_picker(host.session_closing.is_some(),
                    host.tabs.get(host.active).is_some_and(|tab| tab.kind == TabKind::Settings && tab.session.id == session),
                    host.index_recovery_view(cx) == Some(session)) { let _=host.index_management.flow.finish_picker(picker_token,vec![]);cx.notify(); return; }
                match result {
                    Ok(Some(file)) => {
                        let action=if let Some(old)=replacing {
                            if !host.index_management.status.as_ref().is_some_and(|s|s.roots.iter().any(|r|r.root==old)) {
                                let _=host.index_management.flow.finish_picker(picker_token,vec![]);
                                host.index_management.notice=UiText::message("原索引位置已改变，未替换；请刷新后重试");cx.notify();return;
                            }
                            IndexAction::Replace{old,new:file}
                        }else{IndexAction::Register(file)};
                        match host.index_management.flow.finish_picker(picker_token,vec![action]) {
                            Ok(_)=>{host.index_management.notice=UiText::message("已确认位置，等待当前读取完成后提交");host.dispatch_index_queue(cx);}
                            Err(error)=>host.index_management.notice=error.into(),
                        }
                    },
                    Ok(None) => {let _=host.index_management.flow.finish_picker(picker_token,vec![]);host.index_management.notice = UiText::message("已取消选择，未添加索引范围。");},
                    Err(e) => {
                        let _=host.index_management.flow.finish_picker(picker_token,vec![]);
                        host.index_management.notice = e.into();
                    },
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn index_add_selected_disks(&mut self, cx: &mut Context<Self>) {
        if !self.index_command_state("index-disks",cx).enabled || self.index_management.drive_draft.is_empty() {return;}
        let Ok(picker_token)=self.index_management.flow.begin_picker()else{return;};
        let paths=self.index_management.drives.iter().filter(|p|self.index_management.drive_draft.contains(*p)).cloned().collect::<Vec<_>>();
        let session=self.tabs[self.active].session.id;
        let executor=cx.background_executor().clone();
        self.index_management.picker=Some(cx.spawn(async move |host,cx| {
            let result=executor.spawn(async move { paths.into_iter().map(|p|fm_platform_windows::shell_commands::features::home::capture_directory(&p)).collect::<Result<Vec<_>,_>>() }).await;
            let _=host.update(cx,|host,cx|{
                host.index_management.picker=None;
                if !policy::accept_picker(host.session_closing.is_some(),host.tabs.get(host.active).is_some_and(|t|t.kind==TabKind::Settings&&t.session.id==session),host.index_recovery_view(cx)==Some(session)){let _=host.index_management.flow.finish_picker(picker_token,vec![]);return;}
                match result {
                    Ok(files)=>{
                        let actions=files.into_iter().filter(|file|!host.index_management.status.as_ref().is_some_and(|s|s.roots.iter().any(|r|r.root==*file))).map(IndexAction::Register).collect();
                        match host.index_management.flow.finish_picker(picker_token,actions) {
                            Ok(_)=>{host.index_management.drive_draft.clear();host.index_management.notice=UiText::message("已确认磁盘，等待当前读取完成后提交");host.dispatch_index_queue(cx);}
                            Err(error)=>host.index_management.notice=error.into(),
                        }
                    }
                    Err(error)=>{let _=host.index_management.flow.finish_picker(picker_token,vec![]);host.index_management.notice=error.into();},
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    pub(super) fn render_index_management(
        &mut self,
        frame: &semantic::Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = if let Some(status) = &self.index_management.status {
            let capacity = if status.automatic_capacity { fm_settings::localization::tr("自动按可用空间增长").to_string() } else { fm_settings::localization::format("自定义上限 {limit} MiB", &[("limit", format!("{:.0}",status.capacity_limit_bytes().unwrap_or(0) as f64/1048576.))]) };
            let summary = fm_settings::localization::format("登记根 {roots} / 64 · 私有索引 {size} MiB · {capacity} · 后台 PID {pid}", &[("roots", status.roots.len().to_string()), ("size", format!("{:.2}",status.database_bytes as f64/1048576.)), ("capacity",capacity), ("pid",self.index_management.pid.to_string())]);
            let selected = self
                .index_management
                .selected
                .as_ref()
                .and_then(|f| status.roots.iter().find(|r| r.root == *f));
            if let Some(r) = selected {
                fm_settings::localization::format("{summary}\n{}\n{:?} · {} 条 · {} · {}{}", &[("summary", format!("{}", summary)), ("0", format!("{}", r.root.path.display())), ("1:?", format!("{:?}", r.state)), ("2", format!("{}", r.entries)), ("3", format!("{}", r.backend)), ("4", format!("{}", r.reason)), ("5", format!("{}", if r.cursor_committed {
                        fm_settings::localization::tr(" · 已提交恢复游标")
                    } else {
                        ""
                    }))])
            } else {
                fm_settings::localization::format("{summary}\n尚无登记根", &[("summary", format!("{}", summary))])
            }
        } else {
            fm_settings::localization::tr("索引状态尚未读取").into()
        };
        let t = self.theme.read(cx).clone();
        let notice = fm_settings::localization::render(&self.index_management.notice);
        div()
            .mt_3()
            .p_3()
            .bg(crate::ui_style::surface(&t, t.raised))
            .rounded(px(crate::ui_style::CornerRadii::new(&t).surface))
            .flex()
            .flex_col()
            .gap_2()
            .child(fm_settings::localization::tr("索引管理"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.button(
                        "index-refresh",
                        fm_settings::localization::tr("读取状态"),
                        |s, cx| s.submit_index(IndexAction::Inspect, cx),
                        cx,
                    ))
                    .child(self.button(
                        "index-register",
                        fm_settings::localization::tr("登记当前浏览目录"),
                        |s, cx| s.index_register_current(cx),
                        cx,
                    )),
            )
            .child(
                semantic::element(
                    div().child(text.clone()),
                    1450,
                    1,
                    fm_platform_windows::accessibility::Role::Label,
                    fm_settings::localization::tr("索引状态"),
                    None,
                    None,
                    frame,
                )
                .value(text),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.button(
                        "index-previous",
                        fm_settings::localization::tr("上一登记根"),
                        |s, cx| s.index_select(-1, cx),
                        cx,
                    ))
                    .child(self.button(
                        "index-next",
                        fm_settings::localization::tr("下一登记根"),
                        |s, cx| s.index_select(1, cx),
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(self.button(
                        "index-rebuild",
                        fm_settings::localization::tr("重建该索引"),
                        |s, cx| s.index_target(0, cx),
                        cx,
                    ))
                    .child(self.button(
                        "index-cancel",
                        fm_settings::localization::tr("取消该构建"),
                        |s, cx| s.index_target(2, cx),
                        cx,
                    ))
                    .child(self.button(
                        "index-remove",
                        fm_settings::localization::tr("移除索引登记"),
                        |s, cx| s.index_target(1, cx),
                        cx,
                    )),
            )
            .child(self.button(
                "index-reset",
                fm_settings::localization::tr("重置索引后台"),
                |s, cx| {
                    s.index_management.notice = match s.directories.client.reset_index_background()
                    {
                        Ok(()) => UiText::message("已请求重置只读后台；之后重新查询"),
                        Err(e) => e.into(),
                    };
                    cx.notify();
                },
                cx,
            ))
            .child(
                semantic::element(
                    div().text_color(rgb(t.muted)).child(notice.clone()),
                    1451,
                    1,
                    fm_platform_windows::accessibility::Role::Label,
                    fm_settings::localization::tr("索引管理结果"),
                    None,
                    None,
                    frame,
                )
                .value(notice),
            )
            .into_any_element()
    }
}

#[cfg(all(test, windows))]
impl State {
    pub(super) fn for_tab_gpui_fixture() -> Self {
        let (tx, rx) = mpsc::sync_channel(4);
        Self {
            tx,
            exclusions: exclusions::ExclusionUi::default(),
            rx,
            flow: Default::default(),
            status: None,
            #[cfg(all(windows,feature="lertaro-runtime"))]
            seen_index_revision: 0,
            was_visible: false,
            drives: Vec::new(),
            drive_draft: HashSet::new(),
            root_nodes: HashMap::new(),
            root_scroll: ScrollHandle::new(),
            selected: None,
            notice: UiText::message("读取状态后可管理登记根").into(),
            last: Instant::now(),
            pid: 0,
            opening: false,

            picker: None,
        }
    }
}
