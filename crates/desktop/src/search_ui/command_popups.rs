//! Search owns the draft/actions; directory and search share the same popup view.
use super::*;
use crate::chrome_ui::{Icon,menu::{MenuView,MenuEvent},model::{Item,Model,RootLayout}};
use crate::ui_catalog::Glyph;
use std::collections::BTreeMap;

#[derive(Clone)]enum Command{Action(Action),Advanced(Flyout),Manage(crate::main_menu::filter_settings::Section)}
pub(super) struct State{
    epoch:u64,kind:Flyout,pub menu:Entity<MenuView>,
    commands:Rc<RefCell<BTreeMap<u64,Command>>>,signature:String,
}
fn command(id:u64,label:impl Into<String>,action:Action,selected:Option<bool>,commands:&mut BTreeMap<u64,Command>)->Item{
    commands.insert(id,Command::Action(action));let item=Item::command(id,label);
    if let Some(selected)=selected{item.selected(selected)}else{item}
}
impl SearchPanel {
    pub(super) fn uses_command_popup(&self,popup:Flyout)->bool{
        matches!(popup,Flyout::Scope|Flyout::Sort|Flyout::Matching)
            && !(self.surface==Surface::Quick&&popup==Flyout::Scope)
            && !(popup==Flyout::Matching&&self.quick_filter_advanced)
    }
    pub(super) fn render_command_popup(&mut self,kind:Flyout,w:&mut Window,cx:&mut Context<Self>)->AnyElement{
        let tr=fm_settings::localization::tr;let saved=self.snapshot(cx);
        let mut commands=BTreeMap::new();let mut icons=BTreeMap::new();let mut titles=BTreeMap::new();
        let (items,layout)=match kind{
            Flyout::Scope=>{
                let mut rows=Vec::new();
                for (id, key, icon) in [
                    (54300, "directory", Icon::SearchFolder { filled: false }),
                    (54301, "subtree", Icon::SearchFolder { filled: true }),
                    (54302, "global", Icon::Drive),
                ] {
                    let enabled=key=="global"||!saved.directory.is_empty();
                    rows.push(command(id,layout::scope_label(key),Action::Scope(key),Some(saved.scope_id==key),&mut commands).radio(54300).enabled(enabled));
                    icons.insert(id, icon);
                }
                (rows,RootLayout::Commands)
            }
            Flyout::Sort=>{
                let mut rows=Vec::new();let mut methods=Vec::new();
                for column in Self::configured_sort_columns(cx) {
                    let id=layout::native_id(&format!("search-sort-{}",column.id()),None).unwrap();methods.push(id);
                    rows.push(command(id,tr(column.label()),Action::Sort(column),Some(saved.sort.column==column),&mut commands).radio(54500)
                        .enabled(crate::directory_sort::available(column.id()))
                        .disabled_reason(crate::directory_sort::unavailable(column.id()).map(|reason|tr(reason).to_string())));
                    icons.insert(id, Glyph::sort_id(column.id()).unwrap_or(Glyph::Sort).into());
                }
                let (up,down)=crate::chrome_ui::menu::direction_labels(saved.sort.column.id());
                for (id,label,descending) in [(54520,up,false),(54521,down,true)]{
                    icons.insert(id, (if descending { Glyph::SortDescending } else { Glyph::SortAscending }).into());
                    rows.push(command(id,tr(label),Action::Direction(descending),Some(saved.sort.descending==descending),&mut commands).radio(54520).enabled(crate::directory_sort::available(saved.sort.column.id()))
                        .disabled_reason(Some(tr(crate::directory_sort::unavailable(saved.sort.column.id()).unwrap_or(if descending{"降序"}else{"升序"})).into())));
                }
                (rows,RootLayout::Sort{methods,directions:[54520,54521],order:vec![]})
            }
            Flyout::Matching=>{
                let mut categories=Vec::new();
                for (index,category) in self.categories.iter().enumerate().filter(|(_,category)|category.visible){
                    if index>=32{break;}
                    let id=54450+index as u64;
                    categories.push(command(id,fm_settings::localization::category_name(category),Action::Category(category.id.clone()),
                        Some(saved.category_id==category.id),&mut commands).radio(54141).enabled(category.builtin!=Some(Builtin::Applications)||saved.scope_id=="global"));
                    icons.insert(id, crate::settings_tab::filter_sort_page::category_icon(&category.id).into());
                }

                let category=self.categories.iter().find(|c|c.id==saved.category_id)
                    .map(|c|fm_settings::localization::category_name(c).to_owned()).unwrap_or_else(||saved.category_id.clone());
                let extension_applicable=self.categories.iter().find(|category|category.id==saved.category_id)
                    .and_then(|category|filter_facets::extension_domain(category).ok())
                    .is_some_and(|domain|domain!=filter_facets::ExtensionDomain::Inapplicable);
                let mut extensions=Vec::new();
                match self.configured_extensions(&saved,cx){
                    Ok(candidates)=>{
                        for (id, suffix, selected) in crate::chrome_ui::menu::extension_choices(
                            54600, candidates, &saved.query.conditions.extensions,
                        ) {
                            icons.insert(id, Icon::Tag);
                            extensions.push(command(id, format!(".{suffix}"),
                                Action::Extension{value:suffix,toggle:true},Some(selected),&mut commands));
                        }
                        if extensions.is_empty(){extensions.push(Item::heading(tr("尚未添加扩展名候选，可在上方输入")));}
                    }
                    Err(error)=>extensions.push(Item::heading(error)),
                }
                icons.insert(54670, Glyph::Filter.into());
                extensions.push(command(54670,tr("不限扩展名"),Action::Extension{value:String::new(),toggle:false},
                    Some(saved.query.conditions.extensions.is_empty()),&mut commands));
                let mut sizes=Vec::new();
                for (i,(name,value)) in [(tr("任意大小"),""),("< 1 MiB","<1mb"),("1–100 MiB","1mb..100mb"),("> 100 MiB",">100mb"),("> 1 GiB",">1gb")].into_iter().enumerate(){
                    icons.insert(54330+i as u64, Glyph::size_preset(value).into());
                    sizes.push(command(54330+i as u64,name,Action::Size(value),Some(saved.query.conditions.size==value),&mut commands).radio(54142));
                }
                commands.insert(54201,Command::Advanced(Flyout::Size));sizes.push(Item::command(54201,tr("自定义大小")));
                let mut dates=Vec::new();
                for (i,(name,value)) in [("任意日期",""),("今天","today"),("昨天","yesterday"),("最近7天","7days"),("最近30天","30days"),("最近90天","90days")].into_iter().enumerate(){
                    icons.insert(54340+i as u64, Glyph::date_preset(value).into());
                    dates.push(command(54340+i as u64,tr(name),Action::Date(value),Some(saved.query.conditions.modified==value),&mut commands).radio(54143));
                }
                commands.insert(54204,Command::Advanced(Flyout::Date));dates.push(Item::command(54204,tr("开始日期")));
                icons.insert(54201, Glyph::Ruler.into());
                icons.insert(54204, Glyph::Calendar.into());
                icons.insert(54141, crate::settings_tab::filter_sort_page::category_icon(&saved.category_id).into());
                icons.insert(54144, Icon::Tag);
                icons.insert(54142, Icon::FolderSize);
                icons.insert(54143, Glyph::Calendar.into());
                let date_label = self.filter_date_label();
                titles.insert(54141,tr("文件类别").into());titles.insert(54144,tr("扩展名").into());titles.insert(54142,tr("文件大小").into());titles.insert(54143,date_label.into());
                let mut rows=vec![Item::submenu(54141,category,categories).selected(saved.category_id!="All")];
                let mut fields=vec![(tr("文件类别"),54141)];
                if extension_applicable{
                    rows.push(Item::submenu(54144,if saved.query.conditions.extensions.is_empty(){tr("不限").into()}else{layout::compact(&saved.query.conditions.extensions)},extensions).selected(!saved.query.conditions.extensions.is_empty()));
                    fields.push((tr("扩展名"),54144));
                }
                rows.extend([
                    Item::submenu(54143,if saved.query.conditions.modified.is_empty(){tr("任意日期").into()}else{layout::date_caption(&saved.query.conditions.modified)},dates).selected(!saved.query.conditions.modified.is_empty()),
                    Item::submenu(54142,if saved.query.conditions.size.is_empty(){tr("任意大小").into()}else{layout::compact(&saved.query.conditions.size)},sizes).selected(!saved.query.conditions.size.is_empty()),
                    command(54122,tr("清除筛选"),Action::Reset,None,&mut commands),command(54127,tr("高级条件"),Action::QuickFilterAdvanced,None,&mut commands)]);
                fields.extend([(date_label,54143),(tr("文件大小"),54142)]);
                (rows,RootLayout::Filter{fields,chips:vec![],reset:54122,apply:54127})
            }
            _=>unreachable!(),
        };
        let mut tools=BTreeMap::new();
        use crate::main_menu::filter_settings::Section;
        let targets:Vec<_>=match kind{Flyout::Matching=>vec![(54141,54700,Section::Categories),(54144,54701,Section::Extensions)],Flyout::Sort=>vec![(0,54702,Section::SortItems)],_=>vec![]};
        for (owner,id,section)in targets{
            commands.insert(id,Command::Manage(section));icons.insert(id,Glyph::Settings.into());
            let label=match section{Section::Categories=>"管理类别",Section::Extensions=>"管理扩展名",Section::SortItems=>"管理排序"};
            tools.insert(owner,Item::command(id,tr(label)));
        }
        let model=Model::plain(items);let signature=format!("{:?}{:?}",model,layout);
        let t=self.theme.read(cx).clone();
        let bounds=self.popup_host_anchor.filter(|(owner,_)|*owner==kind).map(|(_,bounds)|bounds)
            .or_else(||self.popup_anchors.borrow().get(kind.key()).copied());
        let anchor=bounds.map(|bounds|if matches!(kind,Flyout::Matching|Flyout::Sort){point(bounds.center().x,bounds.bottom())}else{bounds.bottom_left()})
            .unwrap_or(point(px(8.),px(80.)));
        let epoch=self.popup_epoch;
        if self.command_popup.as_ref().is_none_or(|state|state.epoch!=epoch||state.kind!=kind){
            let menu=cx.new(|cx|MenuView::new(t.clone(),model.clone(),anchor,cx));
            let commands=Rc::new(RefCell::new(commands.clone()));let captured=commands.clone();
            cx.subscribe(&menu,move|s,entity,event:&MenuEvent,cx|{
                if s.popup_epoch!=epoch||s.popup!=Some(kind)||!s.active{return;}
                match event{
                    MenuEvent::Dismissed=>s.cancel_popup(false,cx),
                    MenuEvent::TextSubmit{owner,value}=>{
                        if *owner!=54144{return;}
                        s.dispatch(Action::Extension{value:value.clone(),toggle:false},cx);
                        entity.update(cx,|menu,cx|{menu.open=true;cx.notify();});
                    }
                    MenuEvent::Invoke(id)=>{
                        let action=captured.borrow().get(id).cloned();
                        match action{
                            Some(Command::Manage(section))=>{
                                s.cancel_popup(false,cx);
                                let host=s.host.clone();
                                cx.defer(move|cx|{
                                    if let Some(host)=host.and_then(|host|host.upgrade()){
                                        host.update(cx,move|browser,cx|crate::main_menu::filter_settings::open(browser,section,cx));
                                    }else if let Some(handle)=crate::app_lifecycle::primary_window(cx){
                                        let _=handle.update(cx,move|browser,_,cx|crate::main_menu::filter_settings::open(browser,section,cx));
                                    }
                                });
                            }
                            Some(Command::Advanced(target))=>{
                                s.open_popup(target,cx);s.quick_filter_advanced=true;
                            }
                            Some(Command::Action(action))=>{
                                let keep=!matches!(action,Action::QuickFilterAdvanced);
                                s.dispatch(action,cx);
                                if keep&&s.popup==Some(kind){entity.update(cx,|menu,cx|{menu.open=true;cx.notify();});}
                            }
                            None=>{}
                        }
                    }
                }
            }).detach();
            self.pending_focus=None;*self.focus_scroll_request.borrow_mut()=None;
            w.focus(&menu.focus_handle(cx));
            self.command_popup=Some(State{epoch,kind,menu,commands,signature:String::new()});
        }
        let title=if kind==Flyout::Matching{tr("筛选条件")}else{kind.title()};
        let subtitle=match kind {
            Flyout::Matching=>Some(if !self.filter_message().is_empty(){self.filter_message().to_owned()}
                else if self.filter_only && self.recycle_filter { tr("回收站").to_owned() }
                else { layout::scope_label(&saved.scope_id).to_owned() }),
            Flyout::Sort=>Some(tr(saved.sort.column.label()).into()),_=>None,
        };
        let frame=self.frame.clone();let input_theme=self.theme.clone();
        let state=self.command_popup.as_mut().unwrap();*state.commands.borrow_mut()=commands;
        let changed=state.signature!=signature;state.signature=signature;
        let weak=state.menu.downgrade();
        let search_filter_cards = self.surface == Surface::Page && kind == Flyout::Matching;
        state.menu.update(cx,|menu,cx|{
            menu.search_filter_cards = search_filter_cards;
            menu.theme=t.clone();menu.anchor=anchor;menu.opener_bounds=bounds;menu.center_anchor=matches!(kind,Flyout::Matching|Flyout::Sort);
            menu.heading=Some((title.into(),subtitle));menu.submenu_titles=titles;menu.panel_tools=tools;
            if changed{menu.update_commands(model,icons,cx);let _=menu.set_root_layout(layout);}
            let mut specs=Vec::new();
            if kind==Flyout::Matching{
                for (owner,placeholder,empty,submit_text,hint)in [
                    (54141,"搜索类别","没有匹配的类别",false,None),
                    (54144,"搜索扩展名，如 png pdf","没有匹配的扩展名，可在高级条件直接填写",false,None),
                    (54143,"搜索日期","没有匹配的日期",false,None),(54142,"搜索大小","没有匹配的大小",false,None),
                ]{specs.push(crate::chrome_ui::menu::SecondaryPanel{owner,placeholder:tr(placeholder),empty:tr(empty),hint,submit_text,extension_badges:owner==54144});}
            }
            menu.configure_secondary(specs,input_theme,cx);
            if let Some(frame)=frame{
                menu.decorator=Some(Rc::new(move|row,item|{
                    let row=match item.id{54122=>row.border_1().border_color(rgb(t.border)),54127=>row.border_1().border_color(rgb(t.border)),_=>row};
                    let target=weak.clone();let id=item.id;
                    let mut node=crate::semantic::element(row,id,54100,fm_platform_windows::accessibility::Role::MenuItem,item.label,
                        Some(crate::semantic::Route::Button{key:"search-control",run:Rc::new(move|_,cx|{if let Some(menu)=target.upgrade(){menu.update(cx,|menu,cx|menu.activate_id(id,cx));}})}),Some(item.focus),&frame)
                        .disabled(!item.enabled).description(item.description);
                    if item.choice {node=node.checked(item.selected);}
                    node.into_any_element()
                }));
            }
        });
        deferred(anchored().position_mode(AnchoredPositionMode::Window).position(point(px(0.),px(0.)))
            .child(div().w(w.viewport_size().width).h(w.viewport_size().height).child(state.menu.clone())))
            .with_priority(100).into_any_element()
    }
}
