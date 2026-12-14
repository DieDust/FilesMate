use super::*;
use fm_settings::search_preferences::GlobalSearchMode as Mode;
use crate::body_content::{Hit, Session as ContentSession, Update};
use std::{collections::HashSet, sync::atomic::Ordering, time::Instant};

#[derive(Default)]
pub(crate) struct QuickContent {
    pub mode: Mode,
    root: Option<PathBuf>,
    session: Option<ContentSession>,
    generation: u64,
    ticket: u64,
    pub(super) pending_picker: bool,
    term: String,
    rows: Vec<Hit>,
    notice: String,
    global_cancel: Option<Cancel>,
    requested: Option<crate::body_content::indexed::Query>,
    authority: Option<u64>,
    folder_pending: bool,
    completed: bool,
    names_trace: Option<(u64, Instant)>,
}
impl Drop for QuickContent {
    fn drop(&mut self) {
        if let Some(cancel)=self.global_cancel.take(){cancel.cancel();}
    }
}
impl QuickContent {
    pub(crate) fn edit(&mut self) {
        self.ticket=self.ticket.wrapping_add(1);
        if let Some(cancel)=self.global_cancel.take(){cancel.cancel();}
        self.completed=false;
        self.folder_pending=false;
        self.requested = None;
        self.names_trace = None;
        self.rows.clear(); self.term.clear(); self.notice.clear();
    }
    pub(super) fn revoke(&mut self) {
        self.edit();
        self.generation=self.generation.wrapping_add(1);
        self.pending_picker=false; self.session.take(); self.root=None;
    }
    pub(crate) fn submit(&mut self,term:&str) {
        self.edit();self.term=term.trim().to_owned();
        if self.mode==Mode::Files || self.term.is_empty(){return;}
        if let Some(session)=&self.session {
            self.folder_pending = session.query(self.ticket, self.term.clone());
            self.notice=if self.folder_pending {fm_settings::localization::tr("正在查询正文…")}else{fm_settings::localization::tr("正文会话已结束")}.into();
        }
    }
    fn drain(&mut self)->bool {
        let Some(session)=&self.session else{return false};
        let mut changed=false;
        while let Ok(update)=session.rx.try_recv() {
            match update {
                Update::Changed=>{self.rows.clear();self.completed=false;self.folder_pending=false;self.notice=fm_settings::localization::tr("目录已变更").into();}
                Update::Ready(..)=>continue,
                Update::Rows(ticket,rows) if ticket==self.ticket=>{
                    let epoch=session.epoch.load(Ordering::Acquire);
                    self.rows=rows.into_iter().filter(|r|r.epoch==epoch&&!r.snippet_matches.is_empty()).collect();
                    self.completed=true;
                    self.folder_pending=false;
                    self.notice.clear();
                }
                Update::Rows(..)=>continue,
                Update::Error(error)=>{self.rows.clear();self.completed=false;self.folder_pending=false;self.notice=error;}
            }
            changed=true;
        }
        changed
    }
    fn valid(&self,hit:&Hit,term:&str)->bool {
        if self.mode==Mode::Files || self.term.is_empty() || self.term!=term.trim(){return false;}
        match self.root.as_deref() {
            Some(root)=>hit.file.path.parent()==Some(root)
                && self.session.as_ref().is_some_and(|v|v.epoch.load(Ordering::Acquire)==hit.epoch),
            None=>hit.epoch==self.ticket,
        }
    }
    pub(crate) fn start_names_trace(&mut self, generation: u64, started: Instant) {
        self.names_trace = Some((generation, started));
    }

    pub(crate) fn names_applied(&mut self, generation: u64, rows: usize) {
        if let Some((requested, started)) = self.names_trace
            && requested == generation && rows > 0
        {
            self.names_trace = None;
            search_ui::body_progress::record_first_batch("quick", "names", generation, started, rows);
        }
    }
}
impl Browser {
    pub(crate) fn submit_quick_content(&mut self, saved: &fm_query::suggestions::SavedSearch,
        cx: &mut Context<Self>) {
        let c = &mut self.quick_folder.content;
        if c.mode == Mode::Files {
            c.edit();
            return;
        }
        if c.root.is_some() {
            if c.term != saved.query.text.trim() || !(c.completed || c.folder_pending) {
                c.submit(&saved.query.text);
                cx.notify();
            }
            return;
        }
        let flags=saved.query.flags;
        if saved.query.has_conditions() || saved.category_id!="All" || flags.match_case
            || flags.match_path || flags.regex || flags.extended {
            c.edit();
            c.notice=fm_settings::localization::tr("全局正文支持词语或短语。请先清除额外的文件筛选条件。").into();
            cx.notify();
            return;
        }
        let term=match crate::body_content::literal(saved.query.text.trim()) {
            Ok(term)=>term,
            Err(message)=>{c.edit();c.notice=message;cx.notify();return;}
        };
        let preferences=&self.preferences.read(cx).prefs;
        let mut query=crate::body_content::indexed::Query {
            term, ticket:0, scope:self.quick_folder.active.clone(),
            hidden:preferences.search.hidden.iter().copied().collect(),
            show_hidden:preferences.view.show_hidden,
        };
        let authority = crate::body_content::indexed::source_epoch();
        if c.authority == authority && c.requested.as_ref().is_some_and(|prior| prior.same_request(&query))
            && (c.completed || c.global_cancel.is_some())
        {
            return;
        }
        c.submit(&saved.query.text);
        if query.term.is_empty() {
            crate::body_content::indexed::preload(&query);
            cx.notify();
            return;
        }
        c.requested = Some(query.clone());
        c.authority = authority;
        let ticket=c.ticket;
        query.ticket = ticket;
        let cancel=Cancel::default();
        c.global_cancel=Some(cancel.clone());
        c.notice=fm_settings::localization::tr("正在查询正文索引…").into();
        let started = Instant::now();
        let updates = search_ui::body_progress::start(query, cancel.clone(), cx.background_executor());
        cx.spawn(async move|host,cx|{
            let mut first = true;
            while let Ok(update) = updates.recv().await {
                if cancel.is_cancelled() { return; }
                let keep = host.update(cx, |host, cx| {
                    let c = &mut host.quick_folder.content;
                    if c.ticket != ticket || c.root.is_some() || c.global_cancel.is_none() { return false; }
                    match update {
                        search_ui::body_progress::Update::Rows(rows) => {
                            let count = rows.len();
                            c.rows.extend(rows);
                            if std::mem::take(&mut first) {
                                search_ui::body_progress::record_first_batch("quick", "body", ticket, started, count);
                            }
                        }
                        search_ui::body_progress::Update::Progress(status) => c.notice = status,
                        search_ui::body_progress::Update::Finished(result) => {
                            c.global_cancel.take();
                            c.completed = result.is_ok();
                            c.notice = result.unwrap_or_else(|error| error);
                        }
                    }
                    cx.notify();
                    c.global_cancel.is_some()
                }).unwrap_or(false);
                if !keep { return; }
            }
        }).detach();
        cx.notify();
    }
    pub(crate) fn set_quick_content_mode(&mut self,mode:Mode,cx:&mut Context<Self>){
        if self.is_primary || !self.quick_presentation.interactive() || self.search_panel.read(cx).composing(cx){return;}
        if self.quick_folder.content.mode == mode { return; }
        self.preferences.update(cx, |prefs, cx| prefs.change(|p| p.search.global_mode = mode, cx));
        if self.preferences.read(cx).prefs.search.global_mode != mode { return; }
        let content = &mut self.quick_folder.content;
        content.mode = mode;
        if mode == Mode::Files {
            content.edit();
        }
        self.cancel_search_only(cx);
        self.search_panel.update(cx, |panel, cx| panel.submit_mode_change(cx));
        cx.notify();
    }
    pub(crate) fn pick_quick_content_root(&mut self,cx:&mut Context<Self>){
        if self.is_primary || !self.quick_presentation.interactive() || self.quick_folder.content.mode==Mode::Files
            || self.quick_folder.content.pending_picker || self.search_panel.read(cx).composing(cx){return;}
        let c=&mut self.quick_folder.content;
        c.pending_picker=true;let generation=c.generation;
        let pick=crate::file_dialog::prompt_for_paths(PathPromptOptions{files:false,directories:true,multiple:false,
            prompt:Some(fm_settings::localization::tr("选择正文检索目录（仅本层）").into())}, cx);
        cx.spawn(async move|host,cx|{
            let selected=pick.await;
            let _=host.update(cx,|host,cx|{
                if host.quick_folder.content.generation!=generation || !host.quick_folder.content.pending_picker{return;}
                host.quick_folder.content.pending_picker=false;
                if let Ok(Ok(Some(paths)))=selected {
                    if paths.len()==1 {host.accept_quick_content_root(paths[0].clone(),cx);}
                }
                cx.notify();
            });
        }).detach();
    }
    pub(crate) fn accept_quick_content_root(&mut self,root:PathBuf,cx:&mut Context<Self>){
        if self.is_primary || !self.quick_presentation.interactive() || self.quick_folder.content.mode==Mode::Files {return;}
        let c=&mut self.quick_folder.content;
        c.revoke();c.session=Some(ContentSession::start(root.clone()));c.root=Some(root);
        let generation=c.generation;
        let term=self.query_input.read(cx).buffer.text.clone();
        c.submit(&term);
        cx.spawn(async move|host,cx|{
            loop {
                Timer::after(Duration::from_millis(40)).await;
                if !matches!(host.update(cx,|h,cx|{
                    let c=&mut h.quick_folder.content;
                    if c.generation!=generation || c.session.is_none(){return false;}
                    if c.drain(){cx.notify();}true
                }),Ok(true)){break;}
            }
        }).detach();
        cx.notify();
    }
    pub(crate) fn clear_quick_content_root(&mut self,cx:&mut Context<Self>){
        if self.is_primary{return;}
        self.quick_folder.content.revoke();
        self.search_panel.update(cx,|p,cx|p.submit(cx));cx.notify();
    }
    fn quick_content_action(&self,hit:&Hit,command:SystemCommand)->semantic::Command {
        let c=&self.quick_folder.content;
        let stamp=(c.generation,c.ticket);let indexed=c.root.is_none();let hit=hit.clone();
        std::rc::Rc::new(move|host,cx|{
            let c=&host.quick_folder.content;
            if host.is_primary || !host.quick_presentation.interactive() || (c.generation,c.ticket)!=stamp
                || !c.valid(&hit,&host.query_input.read(cx).buffer.text)
                || !c.rows.iter().any(|row|row.file==hit.file){return;}
            let p=&host.preferences.read(cx).prefs;
            if p.search.hidden.contains(&hit.file.id){return;}
            let still_current=if indexed {crate::body_content::indexed::current(&hit.entry,p.view.show_hidden)}
                else {crate::body_content::current(&hit.file)};
            if !still_current {return;}
            let request=fm_contracts::SystemRequest{schema:fm_contracts::SYSTEM_COMMAND_SCHEMA,id:crate::next(),
                origin:CommandOrigin::List,session:host.tabs[host.active].session.id,
                command:command.clone(),files:vec![hit.file.clone()]};
            host.submit_captured_system(request,cx);
        })
    }
    pub(super) fn quick_content_projection(&self,names:&mut [search_ui::QuickRow],cx:&App)->search_ui::quick_modes::Projection {
        let c=&self.quick_folder.content;
        let term=&self.query_input.read(cx).buffer.text;
        let completed=c.completed && !c.term.is_empty() && c.term==term.trim();
        let mut out=search_ui::quick_modes::Projection{mode:c.mode,root:c.root.clone(),notice:c.notice.clone(),
            line_limit:self.preferences.read(cx).prefs.search.body_line_limit(),completed,..Default::default()};
        if c.mode == Mode::Files || self.quick_presentation.hidden() { return out; }
        let preferences=&self.preferences.read(cx).prefs;
        let mut unique=HashSet::new();
        let mut by_id=std::collections::HashMap::new();
        for hit in &c.rows {
            if c.valid(hit,term) && !preferences.search.hidden.contains(&hit.file.id)
                && (preferences.view.show_hidden || hit.entry.details.attributes.is_none_or(|a|a&2==0))
                && unique.insert(hit.file.id) {by_id.insert(hit.file.id,hit);}
        }
        out.body_matches = by_id.len();
        if c.mode==Mode::Both {
            for row in names {
                if row.open.is_some(){if let Some(hit)=by_id.remove(&row.file.id){row.excerpt=Some(hit.clone());}}
            }
        }
        for hit in &c.rows {
            if by_id.remove(&hit.file.id).is_none(){continue;}
            let narrow = (!hit.entry.is_link && hit.file.path.parent().is_some()
                && fm_application::index_parent_scope_available()).then(|| {
                let file = hit.file.clone();
                std::rc::Rc::new(move |levels_up, host: &mut Browser, cx: &mut Context<Browser>|
                    host.quick_folder_capture_content(file.clone(), levels_up, cx)) as search_ui::QuickFolder
            });
            out.additional.push(search_ui::quick_modes::Extra{hit:hit.clone(),
                open:self.quick_content_action(hit,SystemCommand::Open),
                reveal:self.quick_content_action(hit,SystemCommand::Reveal),
                copy:self.quick_content_action(hit,SystemCommand::CopyPath),
                 open_with:self.quick_content_action(hit,SystemCommand::OpenWith),
                 properties:self.quick_content_action(hit,SystemCommand::Properties),
                 narrow});
        }
        if c.root.is_none() && self.quick_folder.active.is_none() {
            let ranking = crate::host_search_page::result_ranking(&preferences.search, true, true);
            if ranking.priority_count() != 0 {
                out.additional.sort_by_cached_key(|row| fm_index::type_rank(&row.hit.entry.name, false, &ranking));
            }
        }
        out
    }
}
