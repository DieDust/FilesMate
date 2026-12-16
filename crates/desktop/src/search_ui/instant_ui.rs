//! Shared, live filter editors. The existing compact A menu remains the root surface.
use super::*;
use fm_settings::localization::tr;

impl SearchPanel {
    pub(super) fn finish_presentation_edit(&mut self,before:&str,unchanged:bool,cx:&mut Context<Self>) {
        let after=self.edit_signature(cx);let marked=self.composing(cx);let pending=self.debounce.is_some();
        if unchanged && self.gate.retarget_presentation(before,&after,marked,pending) {cx.notify();}
        else {self.stage_or_submit(cx);}
    }
    pub(crate) fn end_folder_filter(&mut self, cx: &mut Context<Self>) {
        self.filter_only = false;
        self.recycle_filter = false;
        self.local_scope_owner = None;
        self.filter_checkpoint = None;
        self.set_active(false, cx);
        self.debounce = None;
        self.gate.invalidate();
    }

    pub(crate) fn sync_folder_order(&mut self, sort: fm_query::ordering::SearchSort) {
        self.draft.sort = sort;
        if let Some(accepted) = &mut self.committed { accepted.sort = sort; }
        if let Some(checkpoint) = &mut self.filter_checkpoint { checkpoint.sort = sort; }
    }

    pub(crate) fn draft_extensions(&self,cx:&App)->String {
        self.extensions.read(cx).buffer.text.clone()
    }
    pub(crate) fn is_folder_filter(&self)->bool {self.filter_only}
    pub(crate) fn folder_popup_open(&self)->bool {self.filter_only && self.popup.is_some()}
    pub(crate) fn preserves_folder_editor(&self,session:u64,directory:&std::path::Path)->bool {
        self.owns_folder_filter(session)
            && std::path::Path::new(&self.draft.directory)==directory
    }
    pub(crate) fn owns_folder_filter(&self, session: u64) -> bool {
        self.filter_only && self.local_scope_owner.as_ref().is_some_and(|(_, owner)| *owner == session)
    }
    pub(crate) fn configure_folder_filter(&mut self,owner:WeakEntity<crate::Browser>,session:u64,recycle:bool,cx:&mut Context<Self>) {
        self.filter_only=true;self.surface=Surface::Local;
        self.recycle_filter = recycle;
        self.local_scope_owner=Some((owner,session));self.set_active(true,cx);
    }
    pub(super) fn filter_date_label(&self) -> &'static str {
        if self.filter_only && self.recycle_filter { tr("删除时间") } else { tr("修改日期") }
    }
    pub(crate) fn toggle_folder_filter(&mut self,saved:SavedSearch,cx:&mut Context<Self>) {
        if self.folder_popup_open() {self.cancel_popup(false,cx);return;}
        // Reopen the same editor without replacing incomplete input by an accepted projection.
        if self.draft.directory!=saved.directory || self.draft.scope_id=="global" {
            self.restore_draft(saved,true,cx);
        }
        self.open_popup(Flyout::Matching,cx);
    }
    pub(crate) fn mount_folder_filter(panel:&Entity<Self>,frame:&crate::semantic::Frame,bounds:Option<Bounds<Pixels>>,cx:&mut App)->AnyElement {
        panel.update(cx,|s,_| {
            s.frame=Some(frame.clone());
            if let Some(bounds)=bounds {s.popup_host_anchor=Some((Flyout::Matching,bounds));}
        });
        crate::semantic::element(div().absolute().size_full().child(panel.clone()),54100,1,
            fm_platform_windows::accessibility::Role::Group,tr("筛选"),None,None,frame).into_any_element()
    }
    pub(crate) fn page_header_query(panel:&Entity<Self>,frame:&crate::semantic::Frame,w:&mut Window,cx:&mut App)->AnyElement {
        panel.update(cx,|s,cx| {
            s.frame=Some(frame.clone());s.surface=Surface::Page;s.filter_only=false;
            s.query.update(cx,|input,_| {input.role=crate::input::InputRole::ChromeField;input.chrome=true;});
            let m=s.metrics(w,cx);let query=s.query_row(m,w,cx);
            crate::semantic::element(query,layout::CONTROLS_SEMANTIC_ROOT,1,
                fm_platform_windows::accessibility::Role::Group,tr("搜索"),None,None,frame).into_any_element()
        })
    }
    pub(super) fn render_filter_only(&mut self,m:Metrics,w:&mut Window,cx:&mut Context<Self>)->Stateful<Div> {
        let mut root=div().id("folder-filter-live-anchor").relative().size_full()
            .font(ui_style::font(self.theme.read(cx))).on_key_down(cx.listener(Self::key));
        if let Some(popup)=self.popup {
            if self.uses_command_popup(popup) {
                return root.child(self.render_command_popup(popup,w,cx));
            }
            root=root.child(self.filter_editor_overlay(popup,m,w,cx));
        }
        root
    }
    pub(super) fn filter_editor_overlay(&mut self,popup:Flyout,m:Metrics,w:&mut Window,cx:&mut Context<Self>)->AnyElement {
        let t=self.theme.read(cx).clone();let width=m.popup_width(Flyout::Matching);
        let bounds=self.popup_host_anchor.map(|(_,bounds)|bounds);
        let x=bounds.map_or(8.,|b|f32::from(b.center().x)-width/2.)
            .clamp(8.,(f32::from(w.viewport_size().width)-width-8.).max(8.));
        let y=bounds.map_or(80.,|b|f32::from(b.bottom())+4.).min((f32::from(w.viewport_size().height)-120.).max(8.));
        let height=(f32::from(w.viewport_size().height)-y-8.).min(620.).max(80.);
        let epoch=self.popup_epoch;let body=self.popup_body(popup,m,w,cx);
        let border = ui_style::blend(t.border, t.panel, 0.72);
        let panel=div().id("instant-filter-editor").w(px(width)).max_h(px(height))
            .p(px(crate::chrome_ui::popup_padding(&t))).rounded(px(ui_style::Metrics::new(&t).card_radius.max(12.)))
            .border_1().border_color(rgb(border)).bg(ui_style::floating_material(&t))
            .shadow(ui_style::elevation::shadows(&t, ui_style::elevation::Elevation::Floating))
            .text_size(px(t.details_font_size)).text_color(rgb(t.text)).occlude()
            .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move|_,_,_,cx| {
                let owner=cx.entity().downgrade();cx.defer(move|cx|{let _=owner.update(cx,|s,cx|{
                    if s.popup_epoch==epoch {s.cancel_popup(false,cx);}
                });});
            }))
            .child(div().id("search-flyout-scroll").max_h(px((height-20.).max(60.)))
                .min_h_0().overflow_y_scroll().track_scroll(&self.popup_scroll).child(body));
        let panel = ui_style::appear_menu(self.popup_animation.id("instant-filter-entry"), panel, &t, true);
        deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(x),px(y))).child(panel))
            .with_priority(100).into_any_element()
    }
    pub(super) fn current_size_editor(&self,cx:&App)->SizeEditor {
        let mut editor=self.size_editor.clone();
        editor.set_minimum(self.size_min.read(cx).buffer.text.clone(),editor.minimum().unit);
        editor.set_maximum(self.size_max.read(cx).buffer.text.clone(),editor.maximum().unit);
        editor
    }
    pub(super) fn current_date_editor(&self,cx:&App)->DateEditor {
        let mut editor=self.date_editor.clone();
        editor.set_start(self.date_start.read(cx).buffer.text.clone());
        editor.set_end(self.date_end.read(cx).buffer.text.clone());editor
    }
    pub(super) fn size_value(&self,cx:&App)->Result<String,String> {
        self.current_size_editor(cx).value().map(|v|v.value).map_err(|e|e.message)
    }
    pub(super) fn date_value(&self,cx:&App)->Result<String,String> {
        self.current_date_editor(cx).value().map(|v|v.value).map_err(|e|e.message)
    }
    pub(super) fn candidate(&self,cx:&App)->Result<SavedSearch,String> {
        self.size_value(cx)?;self.date_value(cx)?;Ok(self.snapshot(cx))
    }
    pub(super) fn edit_signature(&self,cx:&App)->String {
        format!("{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",self.snapshot(cx),
            self.size_min.read(cx).buffer.text,self.size_max.read(cx).buffer.text,
            self.date_start.read(cx).buffer.text,self.date_end.read(cx).buffer.text,
            (self.size_editor.minimum().unit,self.size_editor.maximum().unit,self.date_editor.mode()))
    }
    pub(super) fn sync_size_fields(&mut self,value:&str,cx:&mut Context<Self>) {
        self.size_editor=SizeEditor::from_expression(value);
        Self::set_text(&self.size_min,self.size_editor.minimum().text.as_str(),cx);
        Self::set_text(&self.size_max,self.size_editor.maximum().text.as_str(),cx);
    }
    pub(super) fn install_facets(&mut self,saved:SavedSearch,cx:&mut Context<Self>) {
        self.draft.category_id=saved.category_id;
        self.draft.query.flags=saved.query.flags;
        Self::set_text(&self.extensions,&saved.query.conditions.extensions,cx);
    }
    pub(super) fn clear_editor_group(&mut self,group:Flyout,cx:&mut Context<Self>) {
        match group {
            Flyout::Type|Flyout::Categories=>{self.draft.category_id="All".into();Self::set_text(&self.extensions,"",cx);}
            Flyout::Size=>{Self::set_text(&self.size,"",cx);self.sync_size_fields("",cx);}
            Flyout::Date=>{Self::set_text(&self.modified,"",cx);self.sync_date_fields("",cx);}
            Flyout::Scope=>Self::set_text(&self.folder,"",cx),
            Flyout::Matching=>self.draft.query.flags=Default::default(),
            _=>{},
        }
    }
    pub(super) fn instant_size_fields(&mut self,m:Metrics,w:&mut Window,cx:&mut Context<Self>)->Div {
        let mut row=div().min_w_0().flex().gap(px(m.gap));
        if self.surface == Surface::Quick && m.narrow {
            row = row.flex_col();
        }
        for endpoint in 0..2 {
            let (key,label,input,unit)=if endpoint==0 {("field-size-min",tr("最小（≥）"),self.size_min.clone(),self.size_editor.minimum().unit)}
                else {("field-size-max",tr("最大（≤）"),self.size_max.clone(),self.size_editor.maximum().unit)};
            let field=self.field(key,label,input,w,cx);
            let mut units=div().w_full().min_w_0().flex().gap(px(2.));
            for (index,value) in SizeUnit::ALL.into_iter().enumerate(){
                let key=format!("size-{}-unit-{index}",if endpoint==0{"min"}else{"max"});
                let button=self.button(&key,value.label(),Action::SizeUnit(endpoint,value),unit==value,Kind::Choice,false,self.popup,m,w,cx);
                units=units.child(div().flex_1().min_w_0().child(button));
            }
            row=row.child(div().flex_1().min_w_0().flex().flex_col().gap(px(m.gap/2.)).child(field).child(units));
        }
        row
    }
    pub(super) fn instant_date_fields(&mut self,m:Metrics,w:&mut Window,cx:&mut Context<Self>)->Div {
        let mode=self.date_editor.mode();
        let single=self.button("filter-date-single",tr("单日"),Action::DateMode(DateMode::Single),mode==DateMode::Single,Kind::Choice,false,self.popup,m,w,cx);
        let range=self.button("filter-date-range",tr("区间"),Action::DateMode(DateMode::Range),mode==DateMode::Range,Kind::Choice,false,self.popup,m,w,cx);
        let mut fields=div().flex().min_w_0().gap(px(m.gap))
            .child(self.field("field-date-start",if mode==DateMode::Single{tr("日期")}else{tr("开始日期")},self.date_start.clone(),w,cx));
        if mode==DateMode::Range {fields=fields.child(self.field("field-date-end",tr("结束日期"),self.date_end.clone(),w,cx));}
        let row=div().flex().flex_col().gap(px(m.gap/2.))
            .child(div().flex().gap(px(2.)).child(single).child(range)).child(fields);
        if mode==DateMode::Range {
            row.child(div().text_color(rgb(self.theme.read(cx).muted)).child(tr("区间留空一端表示不限制该日期端。")))
        }else{row}
    }
    pub(super) fn instant_advanced_body(&mut self,m:Metrics,w:&mut Window,cx:&mut Context<Self>)->Div {
        let t=self.theme.read(cx).clone();
        let back=self.button("quick-filter-back",tr("返回筛选"),Action::QuickFilterBack,false,Kind::Quiet,false,self.popup,m,w,cx);
        let done=(self.surface != Surface::Quick).then(|| self.button("quick-filter-done",tr("完成"),
            Action::QuickFilterDone,false,Kind::Quiet,false,self.popup,m,w,cx));
        let quick = self.surface == Surface::Quick;
        let mut body=div().min_w_0().flex().flex_col().gap(px(m.gap))
            .child(div().flex().flex_wrap().items_center().gap(px(m.gap/2.)).child(back)
                .when(!quick, |row| row.child(div().flex_1().min_w(px(100.)).whitespace_normal().text_color(rgb(t.muted)).child(tr("修改后自动生效"))))
                .children(done));
        if self.calendar.is_some() {
            return body.child(self.popup_body(Flyout::Date,m,w,cx));
        }
        if self.surface!=Surface::Quick && !(self.filter_only && self.recycle_filter) {
            let mut scope=div().flex().flex_wrap().gap(px(m.gap/2.));
            for id in ["global","directory","subtree"] {
                if self.filter_only && id=="global" {continue;}
                scope=scope.child(self.button(&format!("search-scope-{id}"),layout::scope_label(id),Action::Scope(id),self.draft.scope_id==id,
                    Kind::Choice,id!="global"&&self.draft.directory.is_empty(),self.popup,m,w,cx));
            }
            body=body.child(div().text_color(rgb(t.muted)).child(tr("范围"))).child(scope);
        }
        body=body.child(div().font_weight(FontWeight::SEMIBOLD).child(tr("文件大小")))
            .child(self.instant_size_fields(m,w,cx))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(self.filter_date_label()))
            .child(self.instant_date_fields(m,w,cx))
            .child(self.field("field-extensions",tr("扩展名（分号分隔）"),self.extensions.clone(),w,cx));
        let mut flags=div().flex().flex_wrap().gap(px(m.gap/2.));
        for (id,label,value) in [("case",tr("区分大小写"),self.draft.query.flags.match_case),("path",tr("匹配完整路径"),self.draft.query.flags.match_path),
            ("regex",tr("正则表达式"),self.draft.query.flags.regex),("extended",tr("增强语法"),self.draft.query.flags.extended)] {
            flags=flags.child(self.button(&format!("search-flag-{id}"),label,Action::Flag(id),value,Kind::Choice,false,self.popup,m,w,cx));
        }
        if !(self.filter_only && self.recycle_filter) { body=body.child(flags); }
        if !self.filter_message().is_empty() {body=body.child(self.instant_notice(cx));}
        for notice in [self.current_size_editor(cx).value().ok().and_then(|v|v.notice),self.current_date_editor(cx).value().ok().and_then(|v|v.notice)].into_iter().flatten(){
            body=body.child(div().text_color(rgb(t.muted)).child(notice));
        }
        body.child(self.button("search-reset",tr("清除筛选"),Action::Reset,false,Kind::Quiet,false,self.popup,m,w,cx))
    }
    pub(super) fn instant_notice(&self,cx:&App)->AnyElement {
        let text=self.filter_message();let t=self.theme.read(cx);
        let body=div().text_color(rgb(if self.notice.is_empty(){t.muted}else{t.danger})).child(text.clone());
        if let Some(frame)=&self.frame {
            crate::semantic::element(body,55230,54100,fm_platform_windows::accessibility::Role::Label,text,None,None,frame).into_any_element()
        }else{body.into_any_element()}
    }
}
