impl Browser {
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
                self.index_management.notice=UiText::message(if inspecting {"正在读取索引状态…"}else{"正在更新索引范围…"});
            }
            Err(error)=>{self.index_management.notice=error.into();cx.notify();}
            _=>{}
        }
        self.index_management.last=Instant::now();if !background {cx.notify();}
    }
    pub(super) fn poll_index_management(&mut self, cx: &mut Context<Self>) {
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
                    if !background && !exclusion { self.index_management.notice = UiText::message("索引范围已更新；源文件未作修改"); }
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
            self.index_management.notice =
                UiText::message("索引管理超时，操作结果尚未确认；读取状态核对后再决定下一步").into();
            dirty = true;
        }
        let visible=self.index_recovery_view(cx).is_some();
        let entered=visible && !self.index_management.was_visible;
        if visible && self.show_history { self.close_operation_details(None,cx); }
        self.index_management.was_visible=visible;
        let view=self.index_recovery_view(cx);
        let startup=self.directories.client.index_startup();
        let has_snapshot=self.index_management.status.is_some();
        if let Some(owner)=self.index_management.flow.take_cold_reconciliation(startup,view,has_snapshot) {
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
}
