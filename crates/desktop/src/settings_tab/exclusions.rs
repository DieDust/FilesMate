//! Settings projection of application-owned exclusion drafts and asynchronous CAS saves.
use super::*;
use fm_application::{IndexExclusionEditor, IndexExclusionKind as Kind,
    IndexExclusionNameTarget as Target, IndexExclusionRule as Rule};
use fm_application::index_exclusions::{Phase, Resolution, ReplyOutcome};

pub(super) struct ExclusionUi {
    editor: IndexExclusionEditor,
    open: bool,
    input: Option<Entity<input::Input>>,
    observation: Option<Subscription>,
    kind: u8,
    volume: Option<u64>,
    editing: Option<u64>,
    notice: UiText,
}
impl Default for ExclusionUi {
    fn default()->Self {Self {editor:IndexExclusionEditor::new(),open:false,input:None,observation:None,
        kind:0,volume:None,editing:None,notice:UiText::default()}}
}
fn rule_text(rule:&Rule)->(u8,String) {
    match &rule.kind {
        Kind::Directory{path}=>(0,path.display().to_string()),
        Kind::NameGlob{pattern,target}=>(match target {Target::Files=>1,Target::Directories=>2,Target::Any=>3},pattern.clone()),
    }
}
fn rule_kind(kind:u8,text:&str)->Kind {
    if kind==0 {Kind::Directory{path:PathBuf::from(text.trim())}}
    else {Kind::NameGlob{pattern:text.trim().into(),target:match kind {1=>Target::Files,2=>Target::Directories,_=>Target::Any}}}
}
const LABELS:[&str;4]=["目录及子项","文件名","文件夹名","任意名称"];

impl Browser {
    fn exclusion_ready(&self)->bool {self.index_management.exclusions.editor.phase()==Phase::Ready}
    fn exclusion_reset_form(&mut self,cx:&mut Context<Self>) {
        let ui=&mut self.index_management.exclusions;ui.editing=None;
        if let Some(input)=&ui.input {input.update(cx,|input,cx|{input.buffer=TextBuffer::default();cx.notify();});}
    }
    fn exclusion_request(&mut self,save:bool,cx:&mut Context<Self>) {
        if !self.index_management.pending.is_empty() || !self.index_management.queue.is_empty() {self.index_management.exclusions.notice=UiText::message("请等待当前索引请求结束后再读写排除规则").into();cx.notify();return;}
        if self.index_management.exclusions.editor.pending_request().is_some(){return;}
        let id=next();let state=&mut self.index_management;
        if let Err(error)=state.flow.begin_external(id,save){state.exclusions.notice=error.into();cx.notify();return;}
        let result=if save {self.directories.client.save_exclusion_editor(&mut state.exclusions.editor,id,state.tx.clone())}
            else {self.directories.client.load_exclusion_editor(&mut state.exclusions.editor,id,state.tx.clone())};
        match result {
            Ok(())=>{state.exclusions.notice=if save {UiText::message("正在保存排除规则…")} else {UiText::message("正在读取排除规则…")}.into();}
            Err(e)=>{state.flow.finish(id,false);state.exclusions.notice=UiText::with("{action}：{e}", &[("action",if save {UiText::message("未提交保存")} else {UiText::message("读取请求未提交")}), ("e",e.to_string().into())]);},
        }
        state.last=Instant::now();cx.notify();
    }
    pub(super) fn exclusion_receive(&mut self,reply:&IndexReply)->bool {
        let ui=&mut self.index_management.exclusions;
        if ui.editor.pending_request()!=Some(reply.request){return false;}
        let outcome=ui.editor.receive(reply.clone());
        ui.notice=match outcome {
            ReplyOutcome::Loaded=>if ui.editor.is_dirty(){UiText::message("已读取最新规则，保留未保存草稿")}else{UiText::message("排除规则已读取")}.into(),
            ReplyOutcome::Saved=>UiText::message("排除规则已保存；索引正在按新规则更新").into(),
            ReplyOutcome::Conflict=>UiText::message("规则已被其他窗口修改。请读取最新规则，再选择采用远端或保留草稿").into(),
            ReplyOutcome::Failed=>UiText::format("排除规则请求失败：{}", &[("0", format!("{}", ui.editor.last_error().map(|e|e.to_string()).unwrap_or_default()))]),
            ReplyOutcome::Ignored=>return false,
        };
        if let Some(status)=ui.editor.status().cloned(){self.index_management.status=Some(status);}
        true
    }
    pub(super) fn exclusion_expire(&mut self,id:u64)->bool {
        let ui=&mut self.index_management.exclusions;
        if !ui.editor.expire(id){return false;}
        ui.notice=if ui.editor.phase()==Phase::Unconfirmed {UiText::message("保存结果尚未确认，请重新读取规则后再编辑或保存")}
            else {UiText::message("读取超时，草稿已保留，可重新读取")}.into();true
    }
    fn exclusion_cancel_wait(&mut self,cx:&mut Context<Self>) {
        let ui=&mut self.index_management.exclusions;
        if let Some(id)=ui.editor.pending_request() {
            ui.editor.cancel_pending();self.index_management.flow.finish(id,false);
            ui.notice=if ui.editor.phase()==Phase::Unconfirmed {UiText::message("已停止等待，保存可能已完成；请读取规则核对")}
                else {UiText::message("已停止等待读取结果，草稿已保留")}.into();
        }
        cx.notify();
    }
    fn exclusion_commit_form(&mut self,cx:&mut Context<Self>) {
        if !self.exclusion_ready(){return;}
        let ui=&mut self.index_management.exclusions;
        let Some(input)=&ui.input else{return;};
        if input.read(cx).buffer.marked.is_some(){return;}
        let text=input.read(cx).buffer.text.clone();
        let kind=rule_kind(ui.kind,&text);
        let result=if let Some(id)=ui.editing {ui.editor.update(id,ui.volume,kind)}
            else {ui.editor.add(ui.volume,kind).map(|_|())};
        match result {
            Ok(())=>{ui.notice=UiText::message("草稿已更新，点击保存后生效").into();self.exclusion_reset_form(cx);}
            Err(e)=>ui.notice=UiText::format("未更新草稿：{e}", &[("e", format!("{}", e))]),
        }
        cx.notify();
    }
    fn exclusion_edit_rule(&mut self,expected:Rule,cx:&mut Context<Self>) {
        if !self.exclusion_ready(){return;}
        let ui=&mut self.index_management.exclusions;
        if !ui.editor.draft().contains(&expected){return;}
        let (kind,text)=rule_text(&expected);ui.kind=kind;ui.volume=expected.volume;ui.editing=Some(expected.id);
        if let Some(input)=&ui.input {input.update(cx,|input,cx|{input.buffer=TextBuffer::default();
            input.buffer.text=text;let n=input.buffer.text.len();input.buffer.selection=n..n;input.buffer.anchor=n;cx.notify();});}
        // Reveal only the edit field and its actions, not the potentially long rule list.
        // The shared helper rejects stale requests after a manual scroll/category change.
        let page=&self.tabs[self.active];
        let presentation=page.workspace_settings.as_ref().map(|s|s.presentation.clone())
            .or_else(||page.legacy_settings_presentation.clone());
        if let Some(presentation)=presentation {
            let offset=self.settings_scroll(crate::settings_tab::category::Category::SearchIndex.index(),cx).offset();
            presentation.update(cx,|state,cx|{state.request_reveal(69416,true,offset);cx.notify();});
        }
        cx.notify();
    }
    fn exclusion_remove_rule(&mut self,expected:Rule,cx:&mut Context<Self>) {
        if !self.exclusion_ready(){return;}
        let ui=&mut self.index_management.exclusions;
        if !ui.editor.draft().contains(&expected){return;}
        match ui.editor.remove(expected.id) {
            Ok(())=>{ui.notice=UiText::message("已从草稿移除，保存后生效").into();if ui.editing==Some(expected.id){self.exclusion_reset_form(cx);}}
            Err(e)=>ui.notice=UiText::format("未移除规则：{e}", &[("e", format!("{}", e))]),
        }
        cx.notify();
    }
    fn exclusion_resolve(&mut self,choice:Resolution,cx:&mut Context<Self>) {
        let ui=&mut self.index_management.exclusions;
        match ui.editor.resolve(choice) {
            Ok(())=>{ui.notice=if choice==Resolution::UseRemote {UiText::message("已采用远端规则")}else{UiText::message("已保留本地整组草稿，点击保存后替换远端规则")}.into();
                if choice==Resolution::UseRemote {self.exclusion_reset_form(cx);}}
            Err(e)=>ui.notice=UiText::format("尚未解决版本冲突：{e}", &[("e", format!("{}", e))]),
        }
        cx.notify();
    }
    pub(super) fn render_index_exclusions(&mut self,width:f32,frame:&semantic::Frame,cx:&mut Context<Self>)->AnyElement {
        let open=self.index_management.exclusions.open;
        let count=self.index_management.exclusions.editor.draft().len();
        let heading=self.settings_button(53770,&fm_settings::localization::format("{} 排除项{}", &[("0", format!("{}", if open {"▾"}else{"▸"})), ("1", format!("{}", if self.index_management.exclusions.editor.base().is_some(){format!(" · {count}")}else{String::new()}))]),true,|s,cx|{
                s.index_management.exclusions.open=!s.index_management.exclusions.open;
                if s.index_management.exclusions.open && s.index_management.exclusions.editor.phase()==Phase::Unloaded {s.exclusion_request(false,cx);}
                cx.notify();
            },cx);
        if !open {return heading;}
        if self.index_management.exclusions.input.is_none() {
            let theme=self.theme.clone();
            let input=cx.new(|cx|{let mut input=input::Input::new("输入绝对目录路径或名称规则",theme,cx);input.role=input::InputRole::SettingsControl;input});
            let observation=cx.observe(&input,|_,_,cx|cx.notify());
            self.index_management.exclusions.input=Some(input);self.index_management.exclusions.observation=Some(observation);
        }
        let t=self.theme.read(cx).clone();let ui=&self.index_management.exclusions;
        let phase=ui.editor.phase();let ready=phase==Phase::Ready;let pending=ui.editor.pending_request().is_some();
        let dirty=ui.editor.is_dirty();let input=ui.input.clone().unwrap();
        let kind=ui.kind;let volume=ui.volume;let editing=ui.editing;
        let rules=ui.editor.draft().to_vec();let notice=fm_settings::localization::render(&ui.notice);
        let validation=ui.editor.validation().err().filter(|_|ui.editor.base().is_some()).map(|e|e.to_string());
        let remote=ui.editor.remote().is_some();let form_pending=!input.read(cx).buffer.text.is_empty() || editing.is_some();
        let selected_volume=self.index_management.selected.as_ref().map(|f|f.id.volume);
        let scope_label=volume.map(|v|self.index_management.status.as_ref().and_then(|s|s.roots.iter().find(|r|r.root.id.volume==v))
            .map(|r|fm_settings::localization::format("所在卷：{}", &[("0", format!("{}", r.root.path.display()))])).unwrap_or_else(||fm_settings::localization::tr("已保存的卷（当前未登记）").into()))
            .unwrap_or_else(||fm_settings::localization::tr("全部已登记位置").into());
        let kinds=div().w_full().flex().flex_wrap().gap(px(6.)).children(LABELS.into_iter().map(fm_settings::localization::tr).enumerate().map(|(i,label)|
            self.settings_available_choice(69410+i as u64,label,kind==i as u8,ready,move|s,cx|{
                if s.exclusion_ready(){s.index_management.exclusions.kind=i as u8;cx.notify();}
            },cx)));
        let scope=div().w_full().flex().flex_wrap().gap(px(6.))
            .child(self.settings_available_choice(69414,fm_settings::localization::tr("全部已登记位置"),volume.is_none(),ready,|s,cx|{
                if s.exclusion_ready(){s.index_management.exclusions.volume=None;cx.notify();}
            },cx))
            .child(self.settings_available_choice(69415,fm_settings::localization::tr("仅选中位置所在卷"),volume.is_some(),ready && selected_volume.is_some(),move|s,cx|{
                if s.exclusion_ready(){s.index_management.exclusions.volume=selected_volume;cx.notify();}
            },cx));
        input.update(cx,|input,_|input.set_placeholder(if kind==0 {fm_settings::localization::tr(r"例如 C:\Work\Cache")}else{fm_settings::localization::tr("例如 *.tmp 或 cache*")}));
        let field=semantic::element(input.clone(),69416,1,fm_platform_windows::accessibility::Role::TextInput,
            fm_settings::localization::tr("排除目录或名称规则"),ready.then(||semantic::Route::InputEntity(input.clone())),Some(input.read(cx).focus.clone()),frame)
            .value(input.read(cx).buffer.text.clone()).disabled(!ready);
        let form_actions=div().flex().flex_wrap().gap(px(8.))
            .child(self.settings_button(69417,if editing.is_some(){fm_settings::localization::tr("更新草稿")}else{fm_settings::localization::tr("加入草稿")},ready && !input.read(cx).buffer.text.trim().is_empty(),|s,cx|s.exclusion_commit_form(cx),cx))
            .child(self.settings_button(69418,fm_settings::localization::tr("取消编辑"),ready && form_pending,|s,cx|s.exclusion_reset_form(cx),cx));
        let form=div().w_full().min_w_0().flex().flex_col().gap(px(12.)).child(field).child(form_actions);
        let page=&self.tabs[self.active];
        let presentation=page.workspace_settings.as_ref().map(|s|s.presentation.clone())
            .or_else(||page.legacy_settings_presentation.clone());
        let form=if let Some(presentation)=presentation {
            self.settings_reveal_on_expand(69416,crate::settings_tab::category::Category::SearchIndex.index(),
                presentation,form,cx).into_any_element()
        } else {form.into_any_element()};
        let mut list=div().w_full().min_w_0().flex().flex_col().gap(px(8.));
        if rules.is_empty(){list=list.child(self.settings_note(fm_settings::localization::tr("暂无排除规则。排除仅影响索引，不会删除原文件。"),cx));}
        for (i,rule) in rules.into_iter().enumerate() {
            let (kind,text)=rule_text(&rule);let edit_rule=rule.clone();let remove_rule=rule.clone();
            let location=rule.volume.map(|v|self.index_management.status.as_ref().and_then(|s|s.roots.iter().find(|r|r.root.id.volume==v))
                .map(|r|fm_settings::localization::format("{} 所在卷", &[("0", format!("{}", r.root.path.display()))])).unwrap_or_else(||fm_settings::localization::tr("已保存的卷").into())).unwrap_or_else(||fm_settings::localization::tr("全部已登记位置").into());
            list=list.child(div().w_full().min_w_0().p(px(10.)).rounded(px(crate::ui_style::CornerRadii::new(&t).surface)).border_1().border_color(rgb(t.border))
                .flex().flex_col().gap(px(6.))
                .child(self.settings_note(&format!("{} · {location}",fm_settings::localization::tr(LABELS[kind as usize])),cx))
                .child(div().w_full().min_w_0().text_size(px(t.font_size)).child(text))
                .child(div().flex().gap(px(8.))
                    .child(self.settings_button(780000+i as u64*2,fm_settings::localization::tr("编辑"),ready,move|s,cx|s.exclusion_edit_rule(edit_rule.clone(),cx),cx))
                    .child(self.settings_button(780001+i as u64*2,fm_settings::localization::tr("移除"),ready,move|s,cx|s.exclusion_remove_rule(remove_rule.clone(),cx),cx))));
        }
        let commands=div().w_full().flex().flex_wrap().gap(px(8.))
            .child(self.settings_button(69420,fm_settings::localization::tr("重新读取"),!pending && self.index_management.pending.len()<4,|s,cx|s.exclusion_request(false,cx),cx))
            .child(self.settings_button(69421,fm_settings::localization::tr("保存规则"),ready && dirty && validation.is_none() && !form_pending,|s,cx|s.exclusion_request(true,cx),cx))
            .child(self.settings_button(69422,fm_settings::localization::tr("放弃草稿"),ready && dirty,|s,cx|{
                if let Err(e)=s.index_management.exclusions.editor.discard(){s.index_management.exclusions.notice=e.to_string().into();}
                else {s.index_management.exclusions.notice=UiText::message("已放弃未保存的草稿");s.exclusion_reset_form(cx);}cx.notify();
            },cx))
            .when(pending,|d|d.child(self.settings_button(69423,fm_settings::localization::tr("停止等待"),true,|s,cx|s.exclusion_cancel_wait(cx),cx)));
        let resolution=div().w_full().flex().flex_wrap().gap(px(8.))
            .child(self.settings_button(69424,fm_settings::localization::tr("采用远端规则"),remote && !pending,|s,cx|s.exclusion_resolve(Resolution::UseRemote,cx),cx))
            .child(self.settings_button(69425,fm_settings::localization::tr("保留本地整组草稿"),remote && !pending,|s,cx|s.exclusion_resolve(Resolution::KeepDraft,cx),cx));
        let status=semantic::element(self.settings_note(&notice,cx),69499,1,fm_platform_windows::accessibility::Role::Label,
            fm_settings::localization::tr("排除规则状态"),None,None,frame).value(notice);
        div().w(px(width)).max_w_full().min_w_0().flex().flex_col().gap(px(12.))
            .child(heading).child(list).child(self.settings_divider(cx)).child(kinds).child(scope)
            .child(self.settings_note(&scope_label,cx)).child(form)
            .child(self.settings_note(fm_settings::localization::tr("名称规则支持 * 和 ?；目录规则包含其子项。加入草稿后点击保存。"),cx))
            .when_some(validation,|d,e|d.child(self.settings_note(&fm_settings::localization::format("规则尚未有效：{e}", &[("e", format!("{}", e))]),cx)))
            .child(commands).when(phase==Phase::Conflict,|d|d.child(resolution))
            .child(status).into_any_element()
    }
}
