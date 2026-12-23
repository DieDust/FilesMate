//! Main-window filter draft and identity-preserving handoff to the existing query owner.
use super::*;
#[path="main_filter_presets.rs"]
mod presets;
#[path="main_filter_latest.rs"]
mod latest;
use presets::{SIZE,DATE,clear_visible_filters,preset_label};
use fm_query::{conditions::{Conditions, SearchQuery}, suggestions::SavedSearch};

#[derive(Default)]
pub(crate) struct State {
    draft: Option<Draft>,
    transition: Option<Transition>,
    compact: BTreeMap<u64,PathBuf>,
    instant: Option<InstantFilter>,
}
impl State {
    pub(crate) fn phase(&self,session:u64)->Option<&'static str> {
        let state=self.instant.as_ref().filter(|s|s.owner==session)?;
        Some(match state.phase {
            InstantPhase::Idle=>"editing", InstantPhase::Readback{..}=>"readback",
            InstantPhase::Capturing{..}=>"capture", InstantPhase::Waiting{..}=>"results",
            InstantPhase::Restoring{..}=>"restore",
        })
    }
    pub(crate) fn detach_editor(&mut self) {
        self.instant = None;
        self.transition = None;
        self.draft = None;
    }
}
struct Draft { owner: u64, directory: PathBuf, saved: SavedSearch, adjustment:String }
struct Transition {
    request: u64, ticket: Ticket, revision: u64, options: ViewOptions,
    saved: SavedSearch, phase: TransitionPhase,
}
enum TransitionPhase {
    Capturing,
    Waiting { memory: ViewMemory, query_generation: u64 },
    Restoring,
}
struct InstantFilter {
    owner: u64,
    directory: PathBuf,
    latest: latest::Latest<SavedSearch>,
    memory: Option<ViewMemory>,
    phase: InstantPhase,
}
#[derive(Clone)]
enum InstantPhase {
    Idle,
    Readback {request:u64,ticket:Ticket},
    Capturing {request:u64,ticket:Ticket,revision:u64,options:ViewOptions},
    Waiting {request:u64,ticket:Ticket,epoch:u64,options:ViewOptions,query_generation:u64},
    Restoring {request:u64,ticket:Ticket,epoch:u64},
}
impl InstantPhase {
    fn request(&self)->Option<u64> {
        match self {
            Self::Idle=>None,
            Self::Readback{request,..}|Self::Capturing{request,..}|Self::Waiting{request,..}|Self::Restoring{request,..}=>Some(*request),
        }
    }
}
fn saved_from_view(tab: &Tab, keyword: String) -> SavedSearch {
    let options=&tab.options;
    let detail=options.search.as_ref();
    SavedSearch {
        query: SearchQuery {
            text: keyword,
            flags: fm_query::syntax::Flags { match_case:options.query_case, match_path:options.query_path,
                regex:options.query_regex, extended:options.query_extended },
            conditions: detail.map(|s|Conditions {folder:s.conditions.folder.clone(),extensions:s.conditions.extensions.clone(),
                size:s.conditions.size.clone(),modified:s.conditions.modified.clone()}).unwrap_or_default(),
        },
        category_id:detail.map(|s|s.category.id.clone()).unwrap_or_else(||"All".into()),
        sort:crate::directory_sort::folder_order(options),
        scope_id:match tab.search_scope {SearchScope::Directory=>"directory",SearchScope::Subtree=>"subtree",SearchScope::Global=>"global"}.into(),
        directory:tab.session.directory.to_string_lossy().into(),
    }
}

impl Browser {
    pub(crate) fn reset_folder_filter_for_clear(&mut self, cx: &mut Context<Self>) {
        let filter = &mut self.approved_chrome.filter;
        filter.detach_editor();
        filter.compact.remove(&self.tabs[self.active].session.id);
        self.search_panel.update(cx, |panel, cx| panel.end_folder_filter(cx));
    }
    pub(crate) fn main_filter_is_compact(&self)->bool {
        let tab=&self.tabs[self.active];
        self.approved_chrome.filter.compact.get(&tab.session.id)==Some(&tab.session.directory)
    }
    pub(crate) fn discard_main_filter_draft(&mut self){self.approved_chrome.filter.draft=None;}
    pub(crate) fn main_filter_scope_caption(&self)->&'static str {
        fm_settings::localization::tr(match self.filter_draft().map(|d|d.saved.scope_id.as_str()) {
            Some("global")=>"全局",Some("directory")=>"当前文件夹",_=>"当前文件夹及子文件夹"
        })
    }
    pub(crate) fn begin_main_filter(&mut self,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if tab.kind == TabKind::Recycle {
            if self.active_recycle_session(cx).is_some() {
                self.toggle_instant_folder_filter(self.recycle_filter_draft(), true, cx);
            }
            return;
        }
        if tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable {return;}
        let mut saved=saved_from_view(tab,self.query_input.read(cx).buffer.text.clone());
        saved.scope_id=match tab.search_scope {SearchScope::Subtree=>"subtree",_=>"directory"}.into();
        self.toggle_instant_folder_filter(saved,false,cx);
    }
    fn filter_draft(&self)->Option<&Draft> {
        let tab=&self.tabs[self.active];
        self.approved_chrome.filter.draft.as_ref().filter(|draft|draft.owner==tab.session.id && draft.directory==tab.session.directory)
    }
    fn edit_main_filter(&mut self, edit:impl FnOnce(&mut SavedSearch),cx:&mut Context<Self>) {
        if self.filter_draft().is_none(){return;}
        if let Some(draft)=&mut self.approved_chrome.filter.draft {edit(&mut draft.saved);draft.adjustment.clear();}
        self.refresh_main_menu("filter-menu",cx);
    }
    fn edit_main_filter_category(&mut self,id:&str,cx:&mut Context<Self>) {
        let Some(draft)=self.filter_draft() else{return;};let mut saved=draft.saved.clone();
        let result=(||{
            let categories=self.preferences.read(cx).prefs.search.category_values()?;
            let category=categories.iter().find(|category|category.id==id)
                .ok_or_else(||fm_settings::localization::tr("分类已删除，请重新选择").to_string())?;
            category.search_expression(saved.scope_id=="global")?;
            fm_query::filter_facets::choose_category(&mut saved,category).map_err(|error|error.to_string())
        })();
        let edit=match result{Ok(edit)=>edit,Err(error)=>{self.operation_error(fm_settings::localization::validation_error(&error),cx);return;}};
        if let Some(draft)=&mut self.approved_chrome.filter.draft {
            draft.saved=saved;
            draft.adjustment=if edit.removed_extensions.is_empty(){String::new()}else{
                fm_settings::localization::format("已移除不属于当前类别的扩展名：{extensions}",
                    &[("extensions",edit.removed_extensions.join(";"))])
            };
        }
        self.refresh_main_menu("filter-menu",cx);
    }
    fn edit_main_filter_extensions(&mut self,value:&str,toggle:bool,cx:&mut Context<Self>){
        let Some(draft)=self.filter_draft()else{return;};let mut saved=draft.saved.clone();
        let result=(||{
            let catalog=self.preferences.read(cx).prefs.search.category_values()?;
            if toggle{fm_query::filter_facets::toggle_extension(&mut saved,value,&catalog)}
            else{fm_query::filter_facets::edit_extensions(&mut saved,value,&catalog)}.map_err(|error|error.to_string())
        })();
        if let Err(error)=result{self.operation_error(fm_settings::localization::validation_error(&error),cx);return;}
        if let Some(draft)=&mut self.approved_chrome.filter.draft{draft.saved=saved;draft.adjustment.clear();}
        self.refresh_main_menu("filter-menu",cx);
    }
    pub(crate) fn main_filter_text(&mut self,owner:u64,value:&str,cx:&mut Context<Self>){
        if owner!=69206||self.approved_chrome.current_main!=Some("filter-menu"){return;}
        self.approved_chrome.continued_main=Some("filter-menu");
        self.edit_main_filter_extensions(value,false,cx);
    }
    pub(super) fn main_filter_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let Some(draft)=self.filter_draft() else{return vec![];};
        let saved=&draft.saved;
        let categories=self.preferences.read(cx).prefs.search.category_values().unwrap_or_default();
        let mut category_items=Vec::new();
        for (index,category) in categories.into_iter().filter(|c|c.visible && c.search_expression(saved.scope_id=="global").is_ok()).enumerate() {
            let id=category.id.clone();
            category_items.push(b.item(69300+index as u64,fm_settings::localization::category_name(&category).to_owned(),crate::settings_tab::filter_sort_page::category_icon(&id).into(),true,
                Some(saved.category_id==id),move|s,cx|s.edit_main_filter_category(&id,cx)).radio(69201));
        }
        let category=self.preferences.read(cx).prefs.search.category_values().unwrap_or_default().into_iter()
            .find(|c|c.id==saved.category_id).map(|c|fm_settings::localization::category_name(&c).to_owned()).unwrap_or_else(||saved.category_id.clone());
        let catalog=self.preferences.read(cx).prefs.search.category_values().unwrap_or_default();
        let extension_applicable=catalog.iter().find(|category|category.id==saved.category_id)
            .and_then(|category|fm_query::filter_facets::extension_domain(category).ok())
            .is_some_and(|domain|domain!=fm_query::filter_facets::ExtensionDomain::Inapplicable);
        let mut extensions=Vec::new();
        let candidates=(||{
            let management=fm_settings::filter_sort_settings::Management::read(&self.preferences.read(cx).prefs)?;
            let category=catalog.iter().find(|category|category.id==saved.category_id)
                .ok_or_else(||fm_settings::localization::tr("分类已删除，请重新选择").to_string())?;
            fm_query::filter_facets::extension_candidates(category,&management.extensions).map_err(|error|error.to_string())
        })();
        match candidates {
            Ok(candidates)=>{
                for (id, suffix, selected) in crate::chrome_ui::menu::extension_choices(
                    69400, candidates, &saved.query.conditions.extensions,
                ) {
                    extensions.push(b.item(id,format!(".{suffix}"),Icon::Tag,true,
                        Some(selected),move|browser,cx|browser.edit_main_filter_extensions(&suffix,true,cx)));
                }
                if extensions.is_empty(){
                    let unknown_legacy = fm_settings::filter_sort_settings::extension_intent(&self.preferences.read(cx).prefs)
                        == Ok(fm_settings::filter_sort_settings::ExtensionIntent::UnknownLegacy);
                    extensions.push(Item::heading(fm_settings::localization::tr(if unknown_legacy {
                        "旧版空列表意图未记录，可选择预设或保留为空"
                    } else { "没有适用的扩展名候选" })));
                    extensions.push(b.item(69471,fm_settings::localization::tr(if unknown_legacy {
                        "设置扩展名预设"
                    } else { "管理扩展名" }),Glyph::Settings.into(),true,None,|browser,cx| {
                        browser.open_filter_sort_settings(crate::settings_tab::filter_sort_binding::Section::Extensions,false,cx);
                    }));
                }
            }
            Err(error)=>extensions.push(Item::heading(fm_settings::localization::validation_error(&error))),
        }
        extensions.insert(0,b.item(69470,fm_settings::localization::tr("不限扩展名"),Glyph::Filter.into(),true,
            Some(saved.query.conditions.extensions.is_empty()),|browser,cx|browser.edit_main_filter_extensions("",false,cx)));
        let size_icons: [Glyph; SIZE.len()] = [Glyph::AllValues, Glyph::SizeTiny, Glyph::SizeMedium, Glyph::SizeLarge, Glyph::SizeHuge];
        let date_icons: [Glyph; DATE.len()] = [Glyph::AllValues, Glyph::Today, Glyph::Week, Glyph::Month];
        let sizes=SIZE.into_iter().map(|(label, value)| (fm_settings::localization::tr(label), value)).enumerate().map(|(i,(label,value))|b.item(69350+i as u64,label,size_icons[i].into(),true,
            Some(saved.query.conditions.size==value),move|s,cx|s.edit_main_filter(|q|q.query.conditions.size=value.into(),cx)).radio(69202)).collect();
        let dates=DATE.into_iter().map(|(label, value)| (fm_settings::localization::tr(label), value)).enumerate().map(|(i,(label,value))|b.item(69360+i as u64,label,date_icons[i].into(),true,
            Some(saved.query.conditions.modified==value),move|s,cx|s.edit_main_filter(|q|q.query.conditions.modified=value.into(),cx)).radio(69203)).collect();
        b.icons.insert(69201,crate::settings_tab::filter_sort_page::category_icon(&saved.category_id).into());b.icons.insert(69202,Icon::FolderSize);b.icons.insert(69203,Glyph::Calendar.into());
        b.icons.insert(69206,Icon::Tag);
        let mut rows=vec![Item::submenu(69201,category,category_items).selected(saved.category_id!="All")];
        if extension_applicable{rows.push(Item::submenu(69206,if saved.query.conditions.extensions.is_empty(){fm_settings::localization::tr("不限").into()}else{saved.query.conditions.extensions.clone()},extensions).selected(!saved.query.conditions.extensions.is_empty()));}
        rows.extend([Item::submenu(69203,preset_label(&DATE,&saved.query.conditions.modified),dates).selected(!saved.query.conditions.modified.is_empty()),
            Item::submenu(69202,preset_label(&SIZE,&saved.query.conditions.size),sizes).selected(!saved.query.conditions.size.is_empty()),
            b.item(69204,fm_settings::localization::tr("重置"),Glyph::Refresh.into(),true,None,|s,cx|s.edit_main_filter(clear_visible_filters,cx)),
            b.item(69205,fm_settings::localization::tr("应用筛选"),Glyph::Check.into(),self.approved_chrome.filter.transition.is_none(),None,|s,cx|s.apply_main_filter(cx))]);rows
    }
    pub(super) fn main_filter_layout(&self,_cx:&App)->RootLayout {
        let chips=self.filter_draft().filter(|draft|!draft.adjustment.is_empty()).map(|draft|vec![draft.adjustment.clone()]).unwrap_or_default();
        let mut fields=vec![(fm_settings::localization::tr("文件类别"),69201)];
        if self.filter_draft().is_some_and(|draft|self.preferences.read(_cx).prefs.search.category_values().unwrap_or_default().iter()
            .find(|category|category.id==draft.saved.category_id).and_then(|category|fm_query::filter_facets::extension_domain(category).ok())
            .is_some_and(|domain|domain!=fm_query::filter_facets::ExtensionDomain::Inapplicable)){fields.push((fm_settings::localization::tr("扩展名"),69206));}
        fields.extend([(fm_settings::localization::tr("修改日期"),69203),(fm_settings::localization::tr("文件大小"),69202)]);
        RootLayout::Filter {fields,chips,reset:69204,apply:69205}
    }
    fn apply_main_filter(&mut self,cx:&mut Context<Self>) {
        let Some(draft)=self.filter_draft() else{return;};
        let saved=draft.saved.clone();
        if self.approved_chrome.filter.transition.is_some(){return;}
        if let Err(e)=crate::host_search_page::PreparedQuery::new(&saved,&self.preferences.read(cx).prefs.search) {self.operation_error(fm_settings::localization::validation_error(&e),cx);return;}
        if self.is_primary&&saved.scope_id=="global" {
            // Apply filter edits to the Global draft only. Enter/Search owns page creation and query execution.
            self.search_panel.update(cx,|panel,cx|panel.restore(saved.clone(),cx));
            self.tabs[self.active].search_draft=Some(saved);
            self.close_chrome_menu();self.discard_main_filter_draft();cx.notify();return;
        }
        let tab=&self.tabs[self.active];
        let Some(view)=tab.view.as_ref().filter(|v|Some(v.ticket)==tab.directory_ticket && tab.session.accepts(v.ticket)) else{return;};
        let request=next(); let ticket=view.ticket; let revision=view.revision;
        let options=tab.options.clone();
        let fraction=(tab.fractional_offset/tab.geometry.band_height).clamp(0.,0.999999);
        match self.send_directory_command(DirectoryCommand::CaptureMemory {ticket,revision:Some(revision),request,
            fractional_ratio:fraction,reply:self.directories.reply.clone()},cx) {
            Ok(())=>{
                self.approved_chrome.filter.transition=Some(Transition {request,ticket,revision,options,saved,phase:TransitionPhase::Capturing});
                self.main_filter_timeout(request,10,cx);
            }
            Err(e)=>self.operation_error(fm_settings::localization::validation_error(&e),cx),
        }
    }
    fn main_filter_timeout(&self,request:u64,seconds:u64,cx:&mut Context<Self>) {
        cx.spawn(async move|host,cx| {
            Timer::after(Duration::from_secs(seconds)).await;
            let _=host.update(cx,|s,cx| {
                if s.approved_chrome.filter.transition.as_ref().is_some_and(|t|t.request==request) {
                    let t=s.approved_chrome.filter.transition.take().unwrap();
                    s.operation_error(match t.phase {
                        TransitionPhase::Capturing=>fm_settings::localization::tr("选择快照超时，筛选未应用"),
                        TransitionPhase::Waiting{..}=>fm_settings::localization::tr("筛选已提交，结果尚未就绪，未恢复旧选择"),
                        TransitionPhase::Restoring=>fm_settings::localization::tr("筛选已提交，但选择恢复尚未确认"),
                    }.into(),cx);
                }
            });
        }).detach();
    }
    pub(crate) fn main_filter_captured(&mut self,ticket:Ticket,request:u64,result:&Result<ViewMemory,String>,cx:&mut Context<Self>)->bool {
        if self.instant_main_filter_captured(ticket,request,result,cx) {return true;}
        if !self.approved_chrome.filter.transition.as_ref().is_some_and(|t|matches!(t.phase,TransitionPhase::Capturing) && t.ticket==ticket && t.request==request){return false;}
        let transition=self.approved_chrome.filter.transition.take().unwrap();
        let tab=&self.tabs[self.active];
        if tab.session.id!=ticket.session || tab.directory_ticket!=Some(ticket)
            || tab.options!=transition.options || tab.view.as_ref().is_none_or(|v|v.revision!=transition.revision) {
            self.operation_error(fm_settings::localization::tr("目录或选择已变化，筛选未应用；请重新打开筛选").into(),cx);return true;
        }
        let mut memory=match result {Ok(memory)=>memory.clone(),Err(e)=>{self.operation_error(e.clone(),cx);return true;}};
        if memory.options!=transition.options || memory.root.path!=tab.session.directory {
            self.operation_error(fm_settings::localization::tr("选择快照与当前目录不一致，筛选未应用").into(),cx);return true;
        }
        self.submit_structured_search(transition.saved.clone(),cx);
        let tab=&mut self.tabs[self.active];
        if tab.session.id!=ticket.session || matches!(tab.session.state,LoadState::Failed(_)) {return true;}
        let Some(ticket)=tab.directory_ticket else{return true;};
        memory.options=tab.options.clone();
        memory.query_scope=tab.options.query.as_ref().map(|_|match tab.search_scope {SearchScope::Directory=>0,SearchScope::Subtree=>1,SearchScope::Global=>2});
        if memory.query_scope.is_some(){memory.expanded.clear();memory.parents.clear();}
        if tab.options.query.is_some() {
            self.approved_chrome.filter.compact.insert(tab.session.id,tab.session.directory.clone());
        } else { self.approved_chrome.filter.compact.remove(&tab.session.id); }
        let request=next();
        self.approved_chrome.filter.transition=Some(Transition {request,ticket,revision:0,options:tab.options.clone(),
            saved:transition.saved,phase:TransitionPhase::Waiting{memory,query_generation:tab.query_generation}});
        self.main_filter_timeout(request,45,cx);
        true
    }
    // Index queries may publish several partial views. Restoring into the first one would
    // permanently discard selected identities that have not arrived yet.
    pub(crate) fn poll_main_filter_transition(&mut self,cx:&mut Context<Self>) {
        self.poll_instant_main_filter(cx);
        let Some(transition)=self.approved_chrome.filter.transition.as_ref() else{return;};
        let TransitionPhase::Waiting{memory,query_generation}=&transition.phase else{return;};
        let tab=self.tabs.iter().find(|t|t.directory_ticket==Some(transition.ticket));
        let valid=tab.is_some_and(|t|!t.sleeping && !t.unavailable && t.options==transition.options
            && t.session.directory==memory.root.path && t.query_generation==*query_generation);
        if !valid {
            self.approved_chrome.filter.transition=None;
            record(serde_json::json!({"event":"main_filter_restore_discarded","reason":"view_changed"}));
            return;
        }
        let Some(view)=tab.unwrap().view.as_ref().filter(|v|v.ticket==transition.ticket
            && v.query_generation==*query_generation) else{return;};
        if matches!(view.state,LoadState::Failed(_) | LoadState::Cancelled) {
            self.approved_chrome.filter.transition=None;
            self.operation_error(fm_settings::localization::tr("筛选结果未完成，未恢复旧选择").into(),cx);return;
        }
        // A deliberate selection in the new view takes priority over the old snapshot.
        if view.selected!=0 {
            self.approved_chrome.filter.transition=None;
            record(serde_json::json!({"event":"main_filter_restore_discarded","reason":"new_selection"}));
            return;
        }
        if !matches!(view.state,LoadState::Complete | LoadState::Empty){return;}
        let mut transition=self.approved_chrome.filter.transition.take().unwrap();
        let TransitionPhase::Waiting{memory,..}=transition.phase else{return;};
        let request=next();
        match self.send_directory_command(DirectoryCommand::RestoreMemory {ticket:transition.ticket,request,memory},cx) {
            Ok(())=>{
                transition.request=request;transition.phase=TransitionPhase::Restoring;
                self.approved_chrome.filter.transition=Some(transition);
                self.main_filter_timeout(request,10,cx);
            }
            Err(e)=>self.operation_error(fm_settings::localization::format("筛选已提交，选择未恢复：{e}", &[("e", format!("{}", e))]),cx),
        }
    }
    pub(crate) fn main_filter_restored(&mut self,ticket:Ticket,request:u64,result:&Result<MemoryRestoreSummary,String>)->bool {
        if self.instant_main_filter_restored(ticket,request,result) {return true;}
        if !self.approved_chrome.filter.transition.as_ref().is_some_and(|t|matches!(t.phase,TransitionPhase::Restoring) && t.ticket==ticket && t.request==request){return false;}
        self.approved_chrome.filter.transition=None;
        if let Some(tab)=self.tabs.iter_mut().find(|t|t.directory_ticket==Some(ticket)) {
            tab.memory_notice=match result {Ok(summary)=>summary.notice.clone(),Err(error)=>fm_settings::localization::format("筛选后的选择未恢复：{error}", &[("error", format!("{}", error))])};
        }
        record(serde_json::json!({"event":"main_filter_selection_restored","ticket":ticket,"request":request,"result":result}));
        true
    }
}

impl Browser {
    /// Revoke delivery as soon as an editor changes, including incomplete/invalid input.
    /// A stopped actor still admits CaptureMemory(revision=None), through its existing
    /// cancelled-panel readback path. That reply has a dedicated request/ticket route;
    /// ordinary old View/Page/Error replies immediately fail Session::accepts.
    pub(crate) fn invalidate_instant_main_filter(&mut self,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable {return;}
        let owner=tab.session.id;
        let directory=tab.session.directory.clone();
        let same=self.approved_chrome.filter.instant.as_ref()
            .is_some_and(|state|state.owner==owner && state.directory==directory);
        if !same {
            self.approved_chrome.filter.instant=Some(InstantFilter {
                owner,directory,latest:Default::default(),memory:None,phase:InstantPhase::Idle,
            });
        }
        let selected=self.tabs[self.active].view.as_ref().is_some_and(|view|
            view.selected!=0 && self.tabs[self.active].session.accepts(view.ticket));
        let state=self.approved_chrome.filter.instant.as_mut().unwrap();
        state.latest.invalidate();
        if !matches!(state.phase,InstantPhase::Capturing{..}) {
            // A deliberate selection in the new result supersedes the older snapshot.
            // Incomplete results without a selection retain that original snapshot.
            if selected {state.memory=None;}
            state.phase=InstantPhase::Idle;
        }
        // The old Apply transaction cannot subsequently restore its selection.
        self.approved_chrome.filter.transition=None;
        self.flush_memory_anchors(cx);
        let tab=&mut self.tabs[self.active];
        tab.cancel_instant_filter_delivery();
        // Do not capture on each IME edit. A complete, validated request
        // decides whether there is a selection or position worth carrying over.
        if record_enabled() {
            record(serde_json::json!({"event":"folder_filter_edited","session":owner,
                "previous_generation":tab.query_generation,"rows":tab.view.as_ref().map(|v|v.rows),
                "reason":"draft_changed","scope":format!("{:?}",tab.search_scope),"restore":tab.cancelled_filter_restoring,"readback":tab.cancelled_filter_live}));
        }
        cx.notify();
    }

    /// Called only with a complete validated editor snapshot. It never closes the editor.
    pub(crate) fn request_instant_main_filter(&mut self,saved:SavedSearch,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if !self.search_panel.read(cx).owns_folder_filter(tab.session.id) { return; }
        self.trace_search_request(self.active, &saved);
        if tab.kind == TabKind::Recycle {
            self.apply_recycle_filter(saved, cx);
            return;
        }
        if tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable {return;}
        if !matches!(saved.scope_id.as_str(),"directory"|"subtree")
            || PathBuf::from(&saved.directory)!=tab.session.directory {
            record(serde_json::json!({"event":"folder_filter_rejected","session":tab.session.id,"reason":"scope_changed"}));
            self.operation_error(fm_settings::localization::tr("文件夹筛选仅作用于当前栏，请重新打开筛选").into(),cx);
            return;
        }
        if let Err(error)=crate::host_search_page::PreparedQuery::new(&saved,&self.preferences.read(cx).prefs.search) {
            self.operation_error(fm_settings::localization::validation_error(&error),cx);return;
        }
        let restart=self.approved_chrome.filter.instant.as_ref().is_none_or(|state|
            state.owner!=tab.session.id || state.directory!=tab.session.directory
            || matches!(state.phase,InstantPhase::Waiting{..}|InstantPhase::Restoring{..}));
        if restart {self.invalidate_instant_main_filter(cx);}
        let Some(state)=self.approved_chrome.filter.instant.as_mut() else{return;};
        if !state.latest.queue(saved) {
            self.operation_error(fm_settings::localization::tr("筛选编辑代次已耗尽，请重新打开窗口").into(),cx);return;
        }
        self.resume_instant_main_filter(cx);
    }

    /// A pending selection can delay a valid query, never consume it. Re-check
    /// even after a readback failed or lost its binding (no permit in that case).
    pub(crate) fn resume_instant_main_filter(&mut self,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        let Some(state)=self.approved_chrome.filter.instant.as_mut().filter(|state|
            state.owner==tab.session.id && state.directory==tab.session.directory
                && state.latest.has_pending()
                && matches!(state.phase,InstantPhase::Idle|InstantPhase::Readback{..})) else{return;};
        if tab.cancelled_filter_live || tab.cancelled_filter_restoring {
            if let (InstantPhase::Idle,Some(ticket))=(&state.phase,tab.directory_ticket) {
                let request=next();
                state.phase=InstantPhase::Readback{request,ticket};
                self.instant_main_filter_timeout(request,2,cx);
            }
            return;
        }
        if let InstantPhase::Readback{ticket,..}=state.phase {
            if Some(ticket)!=tab.directory_ticket {self.approved_chrome.filter.instant=None;return;}
            state.phase=InstantPhase::Idle;
        }
        // A filter always projects a flat query and drops expanded branches.
        // Capturing then restoring an empty, top-aligned selection would ask the
        // actor to enumerate the root a second time just after the first scan.
        let flat = tab.options.query.is_some() || state.latest.pending().is_some_and(|saved|
            saved.query.has_conditions() || saved.category_id != "All" || !saved.query.text.trim().is_empty());
        let capture=state.memory.is_none() && tab.view.as_ref().is_some_and(|v|
            Some(v.ticket)==tab.directory_ticket && v.query_generation==tab.query_generation
            && needs_capture(flat, v.selected, tab.top, tab.fractional_offset,
                tab.memory_selection_queued.is_some()));
        if capture {self.capture_instant_main_filter(cx);}
        else {self.submit_instant_main_filter(cx);}
    }

    // Do not replay an expired selection. The same tab, path and source ticket
    // can still run their newest validated filter without that optional state.
    fn apply_without_selection(&mut self,ticket:Ticket,reason:&'static str,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        let Some(state)=self.approved_chrome.filter.instant.as_mut() else{return;};
        if tab.session.id!=state.owner || tab.session.directory!=state.directory
            || tab.directory_ticket!=Some(ticket) || !state.latest.has_pending() {
            self.approved_chrome.filter.instant=None;
            return;
        }
        state.memory=None;
        state.phase=InstantPhase::Idle;
        record(serde_json::json!({"event":"folder_filter_capture_failed","ticket":ticket,
            "reason":reason,"recovery":"submit_without_selection"}));
        self.submit_instant_main_filter(cx);
    }

    fn capture_instant_main_filter(&mut self,cx:&mut Context<Self>) {
        let tab=&self.tabs[self.active];
        if tab.cancelled_filter_restoring || tab.cancelled_filter_live {return;}
        let Some(state)=self.approved_chrome.filter.instant.as_ref() else{return;};
        if state.owner!=tab.session.id || state.directory!=tab.session.directory {return;}
        let Some(view)=tab.view.as_ref().filter(|view|Some(view.ticket)==tab.directory_ticket) else {
            self.submit_instant_main_filter(cx);
            return;
        };
        let request=next();let ticket=view.ticket;let revision=view.revision;
        let options=tab.options.clone();
        let fraction=(tab.fractional_offset/tab.geometry.band_height).clamp(0.,0.999999);
        // IPC cancellation can arrive after this control request. An index
        // query admits an exact visible revision while active or cancelled;
        // unversioned capture is reserved for acknowledged cancelled readback.
        // Keep the ordinary-directory cancelled capture path unchanged.
        let capture_revision=options.query.as_ref().map(|_|revision);
        match self.send_directory_command(DirectoryCommand::CaptureMemory {
            ticket,revision:capture_revision,request,fractional_ratio:fraction,reply:self.directories.reply.clone(),
        },cx) {
            Ok(())=>{
                self.approved_chrome.filter.instant.as_mut().unwrap().phase=
                    InstantPhase::Capturing{request,ticket,revision,options};
                self.instant_main_filter_timeout(request,2,cx);
            }
            Err(_)=>self.apply_without_selection(ticket,"capture_unavailable",cx),
        }
    }

    fn instant_main_filter_captured(&mut self,ticket:Ticket,request:u64,result:&Result<ViewMemory,String>,cx:&mut Context<Self>)->bool {
        let Some(InstantPhase::Capturing{request:expected,ticket:source,revision,options})=
            self.approved_chrome.filter.instant.as_ref().map(|state|state.phase.clone()) else{return false;};
        if ticket!=source || request!=expected {return false;}
        let tab=&self.tabs[self.active];
        let state=self.approved_chrome.filter.instant.as_ref().unwrap();
        if state.owner!=tab.session.id || state.directory!=tab.session.directory
            || tab.directory_ticket!=Some(ticket) || tab.options!=options {
            self.approved_chrome.filter.instant=None;
            record(serde_json::json!({"event":"instant_filter_capture_discarded","reason":"context_changed","ticket":ticket,"request":request}));
            return true;
        }
        let memory=match result {
            Ok(memory) if memory.options==options && memory.root.path==state.directory
                && tab.view.as_ref().is_some_and(|v|v.ticket==ticket && v.revision==revision) => memory.clone(),
            _=>{
                self.apply_without_selection(ticket,if result.is_err() {"capture_rejected"} else {"stale_selection"},cx);
                return true;
            }
        };
        let state=self.approved_chrome.filter.instant.as_mut().unwrap();
        state.memory=Some(memory);state.phase=InstantPhase::Idle;
        self.submit_instant_main_filter(cx);
        true
    }

    fn submit_instant_main_filter(&mut self,cx:&mut Context<Self>) {
        let Some(mut state)=self.approved_chrome.filter.instant.take() else{return;};
        if !matches!(state.phase,InstantPhase::Idle) {
            self.approved_chrome.filter.instant=Some(state);return;
        }
        let Some((epoch,mut saved))=state.latest.take() else {
            self.approved_chrome.filter.instant=Some(state);return;
        };
        let tab=&self.tabs[self.active];
        if tab.session.id!=state.owner || tab.session.directory!=state.directory
            || tab.kind!=TabKind::Directory || tab.sleeping || tab.unavailable {return;}
        saved.sort = crate::directory_sort::folder_order(&tab.options);
        // Every accepted edit must create a fresh delivery generation, including a
        // return to identical conditions after an invalid draft cancelled the query.
        self.tabs[self.active].directory_ticket=None;
        self.submit_structured_search(saved,cx);
        if self.tabs[self.active].session.id!=state.owner
            || self.tabs[self.active].session.directory!=state.directory
            || matches!(self.tabs[self.active].session.state,LoadState::Failed(_)) {return;}
        if self.tabs[self.active].directory_ticket.is_none() {
            // A neutral clear on an ordinary folder otherwise only sends Options to
            // the now-retired ticket. Reopen it through the existing owner instead.
            self.reload(self.active,cx);
        }
        let tab=&self.tabs[self.active];
        let Some(ticket)=tab.directory_ticket else{return;};
        if !tab.session.accepts(ticket) {return;}
        if tab.options.query.is_some() {
            self.approved_chrome.filter.compact.insert(tab.session.id,tab.session.directory.clone());
        } else {self.approved_chrome.filter.compact.remove(&tab.session.id);}
        if state.memory.is_some() {
            let request=next();
            state.phase=InstantPhase::Waiting{request,ticket,epoch,options:tab.options.clone(),query_generation:tab.query_generation};
            self.approved_chrome.filter.instant=Some(state);
            self.instant_main_filter_timeout(request,45,cx);
        }
        record(serde_json::json!({"event":"instant_filter_submitted","ticket":ticket,"epoch":epoch}));
    }

    fn poll_instant_main_filter(&mut self,cx:&mut Context<Self>) {
        let Some(InstantPhase::Waiting{ticket,epoch,options,query_generation,..})=
            self.approved_chrome.filter.instant.as_ref().map(|state|state.phase.clone()) else{return;};
        let state=self.approved_chrome.filter.instant.as_ref().unwrap();
        let tab=&self.tabs[self.active];
        if !state.latest.current(epoch) || tab.session.id!=state.owner
            || tab.session.directory!=state.directory || tab.sleeping || tab.unavailable
            || tab.directory_ticket!=Some(ticket) || !tab.session.accepts(ticket)
            || tab.options!=options || tab.query_generation!=query_generation {
            self.approved_chrome.filter.instant=None;
            record(serde_json::json!({"event":"instant_filter_restore_discarded","reason":"context_changed"}));return;
        }
        let Some(view)=tab.view.as_ref().filter(|view|view.ticket==ticket && view.query_generation==query_generation) else{return;};
        if matches!(view.state,LoadState::Failed(_)|LoadState::Cancelled) {
            self.approved_chrome.filter.instant=None;
            self.operation_error(fm_settings::localization::tr("筛选结果未完成，未恢复旧选择").into(),cx);return;
        }
        if view.selected!=0 {
            self.approved_chrome.filter.instant=None;
            record(serde_json::json!({"event":"instant_filter_restore_discarded","reason":"new_selection"}));return;
        }
        if !matches!(view.state,LoadState::Complete|LoadState::Empty) {return;}
        let Some(mut memory)=state.memory.clone() else{return;};
        memory.options=options;
        memory.query_scope=tab.options.query.as_ref().map(|_|match tab.search_scope {
            SearchScope::Directory=>0,SearchScope::Subtree=>1,SearchScope::Global=>2,
        });
        if memory.query_scope.is_some(){memory.expanded.clear();memory.parents.clear();}
        let request=next();
        match self.send_directory_command(DirectoryCommand::RestoreMemory{ticket,request,memory},cx) {
            Ok(())=>{
                self.approved_chrome.filter.instant.as_mut().unwrap().phase=InstantPhase::Restoring{request,ticket,epoch};
                self.instant_main_filter_timeout(request,10,cx);
            }
            Err(error)=>{
                self.approved_chrome.filter.instant=None;
                self.operation_error(fm_settings::localization::format("筛选已提交，选择未恢复：{e}",&[("e",error)]),cx);
            }
        }
    }

    fn instant_main_filter_restored(&mut self,ticket:Ticket,request:u64,result:&Result<MemoryRestoreSummary,String>)->bool {
        let Some(InstantPhase::Restoring{request:expected,ticket:source,epoch})=
            self.approved_chrome.filter.instant.as_ref().map(|state|state.phase.clone()) else{return false;};
        if ticket!=source || request!=expected {return false;}
        let state=self.approved_chrome.filter.instant.take().unwrap();
        if !state.latest.current(epoch) {return true;}
        if let Some(tab)=self.tabs.iter_mut().find(|tab|tab.session.id==state.owner
            && tab.session.directory==state.directory && tab.directory_ticket==Some(ticket)
            && tab.session.accepts(ticket)) {
            tab.memory_notice=match result {
                Ok(summary)=>summary.notice.clone(),
                Err(error)=>fm_settings::localization::format("筛选后的选择未恢复：{error}",&[("error",error.clone())]),
            };
        }
        record(serde_json::json!({"event":"instant_filter_selection_restored","ticket":ticket,"request":request,"epoch":epoch,"result":result}));
        true
    }

    fn instant_main_filter_timeout(&self,request:u64,seconds:u64,cx:&mut Context<Self>) {
        cx.spawn(async move|host,cx| {
            Timer::after(Duration::from_secs(seconds)).await;
            let _=host.update(cx,|host,cx| {
                if host.approved_chrome.filter.instant.as_ref().is_some_and(|state|state.phase.request()==Some(request)) {
                    if let Some(InstantPhase::Capturing{ticket,..}|InstantPhase::Readback{ticket,..})=
                        host.approved_chrome.filter.instant.as_ref().map(|s|&s.phase) {
                        host.apply_without_selection(*ticket,"capture_timeout",cx);
                        return;
                    }
                    let state=host.approved_chrome.filter.instant.take().unwrap();
                    if host.tabs[host.active].session.id==state.owner
                        && host.tabs[host.active].session.directory==state.directory {
                        host.operation_error(fm_settings::localization::tr(match state.phase {
                            InstantPhase::Waiting{..}=>"筛选已提交，结果尚未就绪，未恢复旧选择",
                            _=>"筛选已提交，但选择恢复尚未确认",
                        }).into(),cx);
                    }
                }
            });
        }).detach();
    }
}

fn needs_capture(flat:bool, selected:usize, top:usize, fractional_offset:f32, queued:bool)->bool {
    !flat || selected != 0 || top != 0 || fractional_offset != 0. || queued
}

#[cfg(test)]
mod instant_tests {
    #[test]
    fn no_selection_at_search_start_can_submit_even_after_cancellation() {
        assert!(!super::needs_capture(true,0,0,0.,false));
        assert!(super::needs_capture(true,1,0,0.,false));
        assert!(super::needs_capture(true,0,7,0.,false));
        assert!(super::needs_capture(true,0,0,1.5,false));
        assert!(super::needs_capture(true,0,0,0.,true));
        assert!(super::needs_capture(false,0,0,0.,false));
    }
}
