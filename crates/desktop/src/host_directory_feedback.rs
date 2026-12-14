//! Current-scope read diagnostics in Settings; independent of file history.
use crate::*;
#[path="host_directory_feedback/model.rs"]mod model;
#[path="host_directory_feedback/rail.rs"]mod rail;
#[path="host_directory_feedback/disclosure.rs"]mod disclosure;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Binding{ticket:Ticket,revision:u64,query_generation:u64}
impl Binding{
    fn current(host:&Browser)->Option<Self>{let tab=host.tabs.get(host.active).filter(|t|t.kind==TabKind::Directory)
            .or_else(||host.settings_return_session.and_then(|session|host.tabs.iter().find(|t|t.session.id==session&&t.kind==TabKind::Directory)))
            .filter(|t|t.directory_projection_current())?;let v=tab.view.as_ref()?;Some(Self{ticket:v.ticket,revision:v.revision,query_generation:v.query_generation})}
    fn token(self,request:u64)->model::Token{model::Token{ticket:self.ticket,revision:self.revision,query_generation:self.query_generation,request}}
}
/// Both directions are weak. A retained/closed pane cannot keep a window alive.
#[derive(Clone)]
struct Forward {
    owner: WeakEntity<Browser>,
    host_session: u64,
    cycle: u64,
    binding: Option<Binding>,
    request: u64,
}
#[derive(Default)]pub(crate) struct State{
    cycle:u64,host_session:u64,popup_owner:Option<EntityId>,
    source:Option<WeakEntity<Browser>>,forward:Option<Forward>,
    open:bool,binding:Option<Binding>,request:u64,report:Option<Result<DirectoryDiagnostics,String>>,
    selection:model::Selection,
    scroll:ScrollHandle,scroll_focus:Option<FocusHandle>,scroll_grab:std::rc::Rc<std::cell::Cell<Option<f32>>>,
}
impl State{
    fn collapse(&mut self) {
        self.open = false;
        self.request = next();
        self.report = None;
        self.selection.clear();
        self.scroll_grab.set(None);
    }

    pub(crate) fn receive(&mut self,ticket:Ticket,revision:u64,query_generation:u64,request:u64,report:Result<DirectoryDiagnostics,String>){
        if model::accepts(self.open,self.binding.map(|b|b.token(self.request)),model::Token{ticket,revision,query_generation,request}){
            self.selection.clear();self.report=Some(report);
        }
    }
}
impl Browser{
    fn directory_diagnostics_visible(&self,cx:&App)->bool {
        self.tabs.get(self.active).is_some_and(|tab| tab.kind == TabKind::Settings)
            && self.settings_category(cx) == settings_tab::category::Category::Diagnostics.index()
    }
    fn history_diagnostic_binding(&self,cx:&App)->Option<Binding>{
        if self.directory_feedback.host_session!=self.tabs.get(self.active)?.session.id{return None;}
        match &self.directory_feedback.source {
            Some(source)=>source.upgrade().and_then(|source|{
                let source=source.read(cx);let owner=self.directory_feedback.popup_owner?;
                if !workspace_host::diagnostic_source_visible(source,owner,self.directory_feedback.host_session){return None;}
                Binding::current(source)
            }),
            None=>Binding::current(self),
        }
    }
    pub(crate) fn history_diagnostic_context(&self)->Option<(Ticket,u64,u64)>{
        Binding::current(self).map(|binding|(binding.ticket,binding.revision,binding.query_generation))
    }
    fn history_diagnostic_source(&mut self,cx:&mut Context<Self>){
        let state=&self.directory_feedback;
        let Some(source)=state.source.clone()else{return;};
        let forward=Forward{owner:cx.entity().downgrade(),host_session:state.host_session,cycle:state.cycle,binding:state.binding,request:state.request};
        // The source owns the original DirectoryClient and receives its own reply.
        // Publishing/invalidation is deferred so peer -> outer never nests borrows.
        let _=source.update(cx,move|source,_|{
            if workspace_host::diagnostic_source_visible(source,forward.owner.entity_id(),forward.host_session){
                source.directory_feedback.forward=Some(forward);
            }else if source.directory_feedback.forward.as_ref().is_some_and(|current|
                current.owner.entity_id()==forward.owner.entity_id()){
                source.directory_feedback.forward=None;
            }
        });
    }
    pub(crate) fn begin_history_diagnostics(&mut self,source:Option<WeakEntity<Browser>>,cx:&mut Context<Self>){
        let source=source.filter(|source|source.entity_id()!=cx.entity_id());
        let host_session=self.tabs.get(self.active).map_or(0,|tab|tab.session.id);
        let forward=self.directory_feedback.forward.take();
        self.directory_feedback=State{cycle:next(),host_session,popup_owner:Some(cx.entity_id()),source,forward,
            scroll_focus:Some(cx.focus_handle()),..Default::default()};
        self.directory_feedback.binding=self.history_diagnostic_binding(cx);
        self.history_diagnostic_source(cx);
    }
    fn reset_history_diagnostic_scope(&mut self,cx:&mut Context<Self>){
        if self.directory_feedback.host_session==0||self.tabs.get(self.active).map(|tab|tab.session.id)!=Some(self.directory_feedback.host_session){
            let forward=self.directory_feedback.forward.take();
            self.directory_feedback=State{cycle:next(),forward,..Default::default()};
            self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);cx.notify();return;
        }
        let source=self.directory_feedback.source.clone();
        let was_open=self.directory_feedback.open;
        self.begin_history_diagnostics(source,cx);
        if was_open {
            self.directory_feedback.open=true;
            self.directory_feedback.request=next();
             self.directory_feedback.report=Some(Err(fm_settings::localization::tr("文件夹已切换，请刷新检查结果。").into()));
            self.history_diagnostic_source(cx);
        }
        self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);cx.notify();
    }
    pub(crate) fn close_history_diagnostics(&mut self){
        let forward=self.directory_feedback.forward.take();
        self.directory_feedback=State{forward,..Default::default()};
    }
    fn sync_history_diagnostics(&mut self,cx:&mut Context<Self>){
        if let Some(forward)=self.directory_feedback.forward.clone(){
            if !workspace_host::diagnostic_source_visible(self,forward.owner.entity_id(),forward.host_session)
                ||Binding::current(self)!=forward.binding{
                self.directory_feedback.forward=None;
                cx.defer(move|cx|{let _=forward.owner.update(cx,|owner,cx|{
                    if owner.directory_diagnostics_visible(cx)&&owner.directory_feedback.cycle==forward.cycle{
                        owner.reset_history_diagnostic_scope(cx);
                    }
                });});
            }
        }
        if !self.directory_diagnostics_visible(cx) {
            let owns_settings = self.tabs.get(self.active).is_some_and(|tab| {
                tab.kind == TabKind::Settings && tab.session.id == self.directory_feedback.host_session
            });
            if !owns_settings && self.directory_feedback.cycle != 0 {
                self.close_history_diagnostics();
            } else if self.directory_feedback.open {
                self.directory_feedback.collapse();
                self.history_diagnostic_source(cx);
            }
            return;
        }
        if self.directory_feedback.cycle==0{self.begin_history_diagnostics(None,cx);return;}
        if self.directory_feedback.host_session==0{return;}
        if self.directory_feedback.host_session!=self.tabs.get(self.active).map_or(0,|t|t.session.id){
            // A different outer tab never inherits a retained peer's diagnostics.
            let forward=self.directory_feedback.forward.take();
            self.directory_feedback=State{cycle:next(),forward,..Default::default()};
            self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);return;
        }
        if self.directory_feedback.binding!=self.history_diagnostic_binding(cx){
            self.reset_history_diagnostic_scope(cx);
        }
    }
    fn diagnostic_current(&self,request:u64,cx:&App)->bool{
        self.directory_diagnostics_visible(cx)&&self.directory_feedback.open&&self.directory_feedback.request==request
            &&self.directory_feedback.binding.is_some()
            &&self.directory_feedback.binding==self.history_diagnostic_binding(cx)
    }
    fn toggle_history_diagnostics(&mut self,cycle:u64,cx:&mut Context<Self>){
        if !self.directory_diagnostics_visible(cx)||cycle!=self.directory_feedback.cycle||self.directory_feedback.host_session==0
            ||self.tabs.get(self.active).map(|tab|tab.session.id)!=Some(self.directory_feedback.host_session){return;}
        if self.directory_feedback.binding!=self.history_diagnostic_binding(cx){
            self.reset_history_diagnostic_scope(cx);
        }
        let binding=self.history_diagnostic_binding(cx);
        match disclosure::toggle(self.directory_feedback.open,binding.is_some()){
            disclosure::Toggle::Close=>{
                self.directory_feedback.collapse();
                self.history_diagnostic_source(cx);
            }
            disclosure::Toggle::Open{request:true}=>{
                self.directory_feedback.open=true;
                if let Some(binding)=binding{self.request_directory_feedback(binding,cx);}
            }
            disclosure::Toggle::Open{request:false}=>{
                let state=&mut self.directory_feedback;state.open=true;state.request=next();
                 state.report=Some(Err("请先打开要检查的文件夹，再回到这一页。".into()));
            }
        }
        self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);cx.notify();
    }
    fn request_directory_feedback(&mut self,binding:Binding,cx:&mut Context<Self>){
        let request=next();let state=&mut self.directory_feedback;
        state.binding=Some(binding);state.request=request;state.report=None;state.selection.clear();
        state.scroll.set_offset(point(px(0.),px(0.)));state.scroll_grab.set(None);
        let source=state.source.clone();let popup_owner=state.popup_owner;let host_session=state.host_session;
        self.history_diagnostic_source(cx);
        let command=DirectoryCommand::Diagnostics{ticket:binding.ticket,revision:binding.revision,query_generation:binding.query_generation,request};
        let result=match source{
            Some(source)=>source.update(cx,move|source,cx|{
                if !popup_owner.is_some_and(|owner|workspace_host::diagnostic_source_visible(source,owner,host_session))
                    ||Binding::current(source)!=Some(binding){return Err(fm_settings::localization::tr("读取诊断所属窗格已隐藏或转移，请重新打开设置中的目录诊断").into());}
                source.send_directory_command(command,cx)
            }).map_err(|_|fm_settings::localization::tr("读取诊断所属窗格已关闭").to_owned()).and_then(|result|result),
            None=>self.send_directory_command(command,cx),
        };
        if let Err(reason)=result{self.directory_feedback.report=Some(Err(reason));}cx.notify();
    }
    pub(crate) fn receive_directory_feedback(&mut self,ticket:Ticket,revision:u64,query_generation:u64,request:u64,report:Result<DirectoryDiagnostics,String>,cx:&mut Context<Self>){
        let incoming=Binding{ticket,revision,query_generation};
        if let Some(forward)=self.directory_feedback.forward.clone().filter(|forward|forward.binding==Some(incoming)&&forward.request==request){
            if !workspace_host::diagnostic_source_visible(self,forward.owner.entity_id(),forward.host_session)
                ||Binding::current(self)!=Some(incoming){return;}
            cx.defer(move|cx|{let _=forward.owner.update(cx,|owner,cx|{
                if owner.directory_feedback.cycle==forward.cycle&&owner.diagnostic_current(request,cx){
                    owner.directory_feedback.receive(ticket,revision,query_generation,request,report);
                    owner.accessibility_epoch=owner.accessibility_epoch.wrapping_add(1);cx.notify();
                }
            });});
            return;
        }
        if self.diagnostic_current(request,cx){self.directory_feedback.receive(ticket,revision,query_generation,request,report);}
    }
    fn diagnostic_toggle(&mut self,request:u64,key:model::Key,cx:&mut Context<Self>){
        if !self.diagnostic_current(request,cx){return;}let state=&mut self.directory_feedback;
        if let Some(Ok(report))=&state.report{state.selection.toggle(report,key);cx.notify();}
    }
    fn diagnostic_copy(&mut self,request:u64,cx:&mut Context<Self>){
        if !self.diagnostic_current(request,cx){return;}
        let text=match self.directory_feedback.report.as_ref(){Some(Ok(report))=>model::copy_text(report),Some(Err(reason))=>fm_settings::localization::format("读取详情\n{reason}", &[("reason", reason.to_string())]),None=>return};
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    pub(crate) fn set_diagnostic_scroll(&self,request:u64,value:f64,cx:&mut Context<Self>){
        if !self.diagnostic_current(request,cx)||!value.is_finite(){return;}
        let scroll=&self.directory_feedback.scroll;let max=f32::from(scroll.max_offset().height).max(0.);
        scroll.set_offset(point(scroll.offset().x,px(-(value as f32).clamp(0.,max))));cx.notify();
    }
    fn retry_history_diagnostics(&mut self,request:u64,cx:&mut Context<Self>){
        if !self.directory_diagnostics_visible(cx)||!self.directory_feedback.open||self.directory_feedback.request!=request{return;}
        let Some(binding)=self.directory_feedback.binding else{return;};
        let source=self.directory_feedback.source.clone();let popup_owner=self.directory_feedback.popup_owner;
        let host_session=self.directory_feedback.host_session;let request=next();
        self.directory_feedback.request=request;self.directory_feedback.selection.clear();
        self.directory_feedback.scroll_grab.set(None);
        // Re-query the exact loaded scope. This is deliberately a read-only
        // diagnostic retry, not reload(Settings) or an arbitrary recent tab.
        let scope=|b:Binding|fm_application::directory_diagnostics_route::Scope{ticket:b.ticket,revision:b.revision,query_generation:b.query_generation};
        let result=match source {
            Some(source)=>source.update(cx,|source,cx|{
                let visible=popup_owner.is_some_and(|owner|workspace_host::diagnostic_source_visible(source,owner,host_session));
                fm_application::directory_diagnostics_route::retry(scope(binding),Binding::current(source).map(scope),visible,request,|command|source.send_directory_command(command,cx))
            }).map_err(|_|fm_settings::localization::tr("原目录所属窗口已关闭，请重新打开目录诊断").to_owned()).and_then(|r|r),
            None=>fm_application::directory_diagnostics_route::retry(scope(binding),Binding::current(self).map(scope),
                self.tabs.get(self.active).is_some_and(|t|t.session.id==host_session),request,|command|self.send_directory_command(command,cx)),
        };
        self.directory_feedback.report=result.err().map(Err);
        self.history_diagnostic_source(cx);
        self.accessibility_epoch=self.accessibility_epoch.wrapping_add(1);cx.notify();
    }
    fn diagnostic_label(&self,id:u64,text:String,body:impl IntoElement,frame:&semantic::Frame)->AnyElement{semantic::element(body,id,69611,fm_platform_windows::accessibility::Role::Label,text,None,None,frame).into_any_element()}
    fn diagnostic_disclosure(&self,index:usize,problem:&DirectoryProblem,expanded:bool,request:u64,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement{
        let key=model::key(problem);let mouse=key.clone();let keyboard=key.clone();let key_copy=key.clone();let node=69_621_000+index as u64;let focus=self.semantic_focus(node,cx);let key_focus=focus.clone();
        let run:semantic::Command=std::rc::Rc::new(move|s,cx|s.diagnostic_toggle(request,key_copy.clone(),cx));
        let body=div().id(("diagnostic-disclosure",index)).size(px(26.)).flex_none().flex().items_center().justify_center().rounded(px(crate::ui_style::Metrics::new(t).control_radius)).cursor_pointer().track_focus(&focus).tab_stop(true).hover(|d|d.bg(ui_style::surface(t,t.hover)))
            .child(ui_style::glyph(if expanded{ui_catalog::Glyph::ChevronDown}else{ui_catalog::Glyph::ChevronRight},12.,t.muted))
            .on_click(cx.listener(move|s,e:&ClickEvent,_,cx|{if !e.is_keyboard(){s.diagnostic_toggle(request,mouse.clone(),cx);}cx.stop_propagation();}))
            .on_key_down(cx.listener(move|s,e:&KeyDownEvent,w,cx|{if key_focus.is_focused(w)&&matches!(e.keystroke.key.as_str(),"enter"|"space"){if !e.is_held{s.diagnostic_toggle(request,keyboard.clone(),cx);}cx.stop_propagation();}}));
        semantic::element(body,node,69611,fm_platform_windows::accessibility::Role::Button,fm_settings::localization::format("{}读取问题：{}", &[("0", (if expanded{fm_settings::localization::tr("收起")}else{fm_settings::localization::tr("展开")}).to_string()), ("1", (problem.path.display()).to_string())]),Some(semantic::Route::Button{key:"diagnostic-disclosure",run}),Some(focus),frame).expanded(expanded).into_any_element()
    }
    fn diagnostic_problem(&self,index:usize,p:&DirectoryProblem,request:u64,t:&ThemeSnapshot,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement{
        let path=p.path.display().to_string();let expanded=self.directory_feedback.selection.key.as_ref()==Some(&model::key(p));let status=model::label(p);let dark=((t.canvas>>16)&255)*299+((t.canvas>>8)&255)*587+(t.canvas&255)*114<128000;let accent=if dark{t.accent}else{0x3d739f};
        let hint=path.clone();let tt=t.clone();let mut row=div().id(("diagnostic-problem",index)).w_full().min_w_0().flex_none().rounded(px(ui_style::Metrics::new(t).card_radius)).border_1().border_color(if expanded{rgba((accent<<8)|0x70)}else{rgba((t.border<<8)|0x60)})
            .bg(if expanded{rgba((accent<<8)|0x0a)}else{rgba(0)}).flex().flex_col()
            .child(div().w_full().min_w_0().p(px(8.)).flex().items_center().gap(px(7.))
                .child(ui_style::glyph(ui_catalog::Glyph::Folder,18.,accent))
                .child(div().id(("diagnostic-path",index)).flex_1().min_w_0().truncate().child(path.clone()).tooltip(move|_,cx|cx.new(|_|ui_style::Hint{text:hint.clone(),theme:tt.clone()}).into()))
                .child(div().flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(status))
                .child(self.diagnostic_disclosure(index,p,expanded,request,t,frame,cx)));
        if expanded{
            let mut detail=div().w_full().min_w_0().px(px(10.)).pt(px(7.)).pb(px(8.)).border_t_1().border_color(rgba((t.border<<8)|0x65)).flex().flex_col().gap(px(7.));
            for(n,(label,value))in [(fm_settings::localization::tr("原因"),model::cause(p).to_owned()),(fm_settings::localization::tr("技术详情"),model::technical_text(p))].into_iter().enumerate(){
                detail=detail.child(div().w_full().min_w_0().flex().items_start().gap(px(8.))
                    .child(div().w(px(52.)).flex_none().text_size(px(t.details_font_size)).text_color(rgb(t.muted)).child(label))
                    .child(self.diagnostic_label(69_622_000+index as u64*2+n as u64,format!("{label}：{value}"),div().flex_1().min_w_0().whitespace_normal().text_size(px(t.details_font_size)).child(value),frame)));
            }row=row.child(detail);
        }
        semantic::element(row,69_620_000+index as u64,69611,fm_platform_windows::accessibility::Role::Group,format!("{path} · {status}"),None,None,frame).into_any_element()
    }
    /// Retained render hook only validates lifetime; there is no separate card.
    pub(crate) fn render_directory_feedback(&mut self,_window:&mut Window,cx:&mut Context<Self>)->Option<AnyElement>{
        self.sync_history_diagnostics(cx);None
    }
    pub(crate) fn render_history_diagnostics(&self,frame:&semantic::Frame,width:f32,cx:&mut Context<Self>)->AnyElement{
        use fm_settings::localization::tr;
        let theme=self.theme.read(cx).clone();let t=&theme;let state=&self.directory_feedback;
        let cycle=state.cycle;let valid=state.binding.is_some()&&state.binding==self.history_diagnostic_binding(cx);
        let expanded=state.open;let request=state.request;
        let design = self.settings_design(cx);
        let toggle = self.settings_button(69610, tr(if expanded { "收起结果" } else { "检查文件夹" }), true,
            move |host, cx| host.toggle_history_diagnostics(cycle, cx), cx);
        let header = self.settings_content_row(tr("文件夹打不开或少了文件"), "",
            width, (144. * design.text_scale).min(width), toggle, cx);
        let mut section=div().id("history-read-diagnostics").w_full().min_w_0().flex_none()
            .flex().flex_col().gap(px(t.gap)).child(header);
        if !valid{
            if expanded{
                return section.child(self.settings_note(tr("请先打开要检查的文件夹，再回到这一页。"), cx)).into_any_element();
            }
            return section.into_any_element();
        }
        if !expanded{return section.into_any_element();}
        let report = state.report.as_ref();
        let mut contents = div().id("directory-read-diagnostics").w_full().min_w_0().flex_none()
            .rounded(px(ui_style::CornerRadii::new(t).row)).p(px(design.card_padding))
            .bg(ui_style::role_surface(t, ui_style::SurfaceRole::ControlHover))
            .flex().flex_col().gap(px(design.card_gap / 2.));
        match report {
            None => contents = contents.child(self.settings_note(tr("正在读取检查结果…"), cx)),
            Some(Err(reason)) => contents = contents.child(self.settings_note(reason, cx)),
            Some(Ok(report)) => {
                let path = report.scope.display().to_string();
                let path_hint = path.clone();
                let path_theme = theme.clone();
                let path_body = div().id("history-diagnostic-scope-path").min_w_0().truncate()
                    .text_color(rgb(t.muted)).child(path.clone())
                    .tooltip(move |_, cx| cx.new(|_| ui_style::Hint { text: path_hint.clone(), theme: path_theme.clone() }).into());
                contents = contents
                    .child(self.diagnostic_label(69621, path, path_body, frame))
                    .child(self.settings_subtitle(tr(model::headline(report)), cx));
                if report.enumeration_failures > 0 || report.metadata.failed > 0 {
                    contents = contents.child(self.settings_note(&fm_settings::localization::format("{} 处内容读取失败 · {} 项文件信息缺失", &[("0", (report.enumeration_failures).to_string()), ("1", (report.metadata.failed).to_string())]), cx));
                }
                if !report.problems.is_empty() {
                    let mut list = div().id("directory-diagnostics-body").w_full().min_w_0().pr(px(13.))
                        .max_h(px(210.)).overflow_y_scroll().track_scroll(&state.scroll).flex().flex_col().gap(px(5.));
                    for (index, problem) in report.problems.iter().take(64).enumerate() {
                        list = list.child(self.diagnostic_problem(index, problem, request, t, frame, cx));
                    }
                    contents = contents.child(div().relative().w_full().min_w_0().flex_none()
                        .child(list).child(rail::render(self, request, frame, t, cx)));
                }
                if report.truncated || report.problems.len() > 64 {
                    contents = contents.child(self.settings_note(tr("最多显示 64 条问题。"), cx));
                }
            }
        }
        if report.is_some() {
            contents = contents.child(div().w_full().flex().flex_wrap().justify_end().gap(px(7.))
                .child(self.settings_button(69619, tr("复制检查结果"), true, move |host, cx| host.diagnostic_copy(request, cx), cx))
                .child(self.settings_button(69613, tr("刷新结果"), true, move |host, cx| host.retry_history_diagnostics(request, cx), cx)));
        }
        section=section.child(semantic::element(contents,69611,1,fm_platform_windows::accessibility::Role::Group,tr("文件夹检查结果"),None,None,frame));
        section.into_any_element()
    }
}
