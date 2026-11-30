//! Bounded presentation controls, using the existing shared chrome popup host.
use super::*;
use super::projection::{Filter, Options, Sort, Stamp};
use crate::chrome_ui::model::{Item, Model};
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Menu { Sort, Filter, View }
impl Menu {
    fn key(self)->&'static str {match self {Self::Sort=>"recycle-sort-menu",Self::Filter=>"recycle-filter-menu",Self::View=>"recycle-view-menu"}}
    fn from_key(key:&str)->Option<Self>{match key {"recycle-sort-menu"=>Some(Self::Sort),"recycle-filter-menu"=>Some(Self::Filter),"recycle-view-menu"=>Some(Self::View),_=>None}}
}
#[derive(Clone, Copy)]
enum Change { Sort(Sort), Descending(bool), Filter(Filter), Column(usize) }

impl Browser {
    pub(super) fn recycle_presentation_available(&self, stamp: Stamp, cx: &App) -> bool {
        if !self.recycle_projection_current(stamp, cx) { return false; }
        let hub = self.operations.read(cx);
        !hub.busy && hub.system_pending == 0 && !hub.recycle.is_busy()
            && !fm_platform_windows::native_drag::is_active() && self.session_closing.is_none()
    }
    fn apply_recycle_presentation(&mut self, stamp: Stamp, change: Change, cx: &mut Context<Self>) {
        if !self.recycle_presentation_available(stamp, cx) { return; }
        let mut options = self.recycle_input.options;
        match change {
            Change::Sort(sort) => options.sort = sort,
            Change::Descending(descending) => options.descending = descending,
            Change::Filter(filter) => options.filter = filter,
            Change::Column(index) if (1..5).contains(&index) => options.columns[index] = !options.columns[index],
            Change::Column(_) => return,
        }
        if options == self.recycle_input.options { return; }
        // Hidden selection must never remain in a later Restore request.
        if options.filter != self.recycle_input.options.filter
            && !self.recycle_selection_intent(stamp.session, stamp.ticket, Intent::Clear, Some(stamp), cx) { return; }
        self.recycle_marquee_cancel(cx);
        self.recycle_input.invalidate_presentation();
        self.recycle_input.options = options;
        if matches!(change, Change::Sort(_) | Change::Descending(_) | Change::Filter(_)) {
            self.tabs[self.active].scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        if matches!(change, Change::Filter(_)) {
            self.tabs[self.active].recycle_anchor = None;
            self.tabs[self.active].recycle_cursor = None;
        }
        self.accessibility_epoch += 1;
        cx.notify();
    }
    pub(super) fn recycle_presentation_action(&self, menu: Menu, frame: &semantic::Frame, cx: &mut Context<Self>) -> AnyElement {
        let (id, label, glyph) = match menu {
            Menu::Sort => (56540, "\u{6392}\u{5e8f}", ui_catalog::Glyph::Sort),
            Menu::Filter => (56541, "\u{7b5b}\u{9009}", ui_catalog::Glyph::Filter),
            Menu::View => (56542, "\u{89c6}\u{56fe}", ui_catalog::Glyph::View),
        };
        let stamp = self.recycle_projection(cx).map(|p| p.stamp);
        let enabled = stamp.is_some_and(|stamp| self.recycle_presentation_available(stamp, cx));
        let button = self.recycle_action(id, fm_settings::localization::tr(label), glyph, enabled, false, false,
            move |s, cx| {
                if let Some(stamp) = stamp.filter(|stamp| s.recycle_presentation_available(*stamp, cx)) {
                    if let Some(anchor)=s.recycle_input.menu_anchors.get(&menu).copied() {s.approved_chrome.anchors.insert(menu.key(),anchor);}
                    record(serde_json::json!({"event":"recycle_presentation_menu_requested","key":menu.key(),"session":stamp.session,"revision":stamp.revision,"presentation":stamp.presentation}));
                    s.queue_main_menu(menu.key(),cx);
                }
            }, frame, cx);
        let owner = cx.weak_entity();
        div().relative().flex_none().child(button).child(canvas(move |bounds, _, cx| {
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |s, _| { s.recycle_input.menu_anchors.insert(menu, bounds.bottom_left()); });
            });
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full()).into_any_element()
    }
    pub(crate) fn consume_recycle_shared_menu(&mut self,key:&'static str,continued:bool,w:&mut Window,cx:&mut Context<Self>)->bool {
        let Some(menu)=Menu::from_key(key) else {return false;};
        let Some(stamp)=self.recycle_projection(cx).map(|p|p.stamp).filter(|stamp|self.recycle_presentation_available(*stamp,cx)) else {self.close_chrome_menu();return true;};
        let options: Options = self.recycle_input.options;
        let mut commands = BTreeMap::<u64, semantic::Command>::new();
        let mut choice = |id, label: &'static str, selected, change| {
            commands.insert(id, Rc::new(move |s, cx| s.apply_recycle_presentation(stamp, change, cx)));
            let item=Item::command(id, fm_settings::localization::tr(label)).selected(selected);
            match change {Change::Sort(_)=>item.radio(56550),Change::Descending(_)=>item.radio(56556),Change::Filter(_)=>item.radio(56560),Change::Column(_)=>item}
        };
        let mut items = match menu {
            Menu::Sort => {
                let mut items = vec![
                    choice(56550, "\u{539f}\u{59cb}\u{987a}\u{5e8f}", options.sort == Sort::Native, Change::Sort(Sort::Native)),
                    choice(56551, "\u{540d}\u{79f0}", options.sort == Sort::Name, Change::Sort(Sort::Name)),
                    choice(56552, "\u{7c7b}\u{578b}", options.sort == Sort::Type, Change::Sort(Sort::Type)),
                    choice(56553, "\u{5927}\u{5c0f}", options.sort == Sort::Size, Change::Sort(Sort::Size)),
                    choice(56554, "\u{5220}\u{9664}\u{65f6}\u{95f4}", options.sort == Sort::Deleted, Change::Sort(Sort::Deleted)),
                    choice(56555, "\u{539f}\u{4f4d}\u{7f6e}", options.sort == Sort::Location, Change::Sort(Sort::Location)),
                    Item::separator(),
                ];
                items.push(choice(56556, "\u{5347}\u{5e8f}", !options.descending, Change::Descending(false)).enabled(options.sort != Sort::Native));
                items.push(choice(56557, "\u{964d}\u{5e8f}", options.descending, Change::Descending(true)).enabled(options.sort != Sort::Native));
                items
            }
            Menu::Filter => vec![
                Item::heading(fm_settings::localization::tr("\u{66f4}\u{6539}\u{7b5b}\u{9009}\u{4f1a}\u{6e05}\u{9664}\u{9009}\u{62e9}")),
                choice(56560, "\u{5168}\u{90e8}", options.filter == Filter::All, Change::Filter(Filter::All)),
                choice(56561, "\u{6587}\u{4ef6}", options.filter == Filter::Files, Change::Filter(Filter::Files)),
                choice(56562, "\u{6587}\u{4ef6}\u{5939}", options.filter == Filter::Folders, Change::Filter(Filter::Folders)),
                choice(56563, "\u{672a}\u{77e5}\u{7c7b}\u{578b}", options.filter == Filter::Unknown, Change::Filter(Filter::Unknown)),
            ],
            Menu::View => vec![
                Item::heading(fm_settings::localization::tr("\u{8be6}\u{7ec6}\u{4fe1}\u{606f}\u{5217}")),
                Item::command(56570, fm_settings::localization::tr("\u{540d}\u{79f0}\u{ff08}\u{59cb}\u{7ec8}\u{663e}\u{793a}\u{ff09}")).selected(true).enabled(false),
                choice(56571, "\u{7c7b}\u{578b}", options.columns[1], Change::Column(1)),
                choice(56572, "\u{5927}\u{5c0f}", options.columns[2], Change::Column(2)),
                choice(56573, "\u{5220}\u{9664}\u{65f6}\u{95f4}", options.columns[3], Change::Column(3)),
                choice(56574, "\u{539f}\u{4f4d}\u{7f6e}", options.columns[4], Change::Column(4)),
            ],
        };
        if menu==Menu::Sort {
            let visible = self.preferences.read(cx).prefs.directory_columns(false);
            let mut ordered=vec![items.iter().find(|item|item.id==56550).unwrap().clone()];
            for column in visible {
                let node = match column.id() {
                    "name" => 56551, "type" => 56552, "size" => 56553, "location" => 56555, _ => continue,
                };
                if let Some(item) = items.iter().find(|item|item.id == node) { ordered.push(item.clone()); }
            }
            // Deleted time and original enumeration order are real recycle-specific fields.
            for id in [56554,56556,56557]{ordered.push(items.iter().find(|item|item.id==id).unwrap().clone());}
            items=ordered;
        }else if menu==Menu::Filter{
            let caption=match options.filter{Filter::All=>"全部",Filter::Files=>"文件",Filter::Folders=>"文件夹",Filter::Unknown=>"未知类型"};
            items=vec![Item::submenu(56558,format!("{} · {}",fm_settings::localization::tr("文件类别"),fm_settings::localization::tr(caption)),items).selected(options.filter!=Filter::All)];
        }
        let sort_layout=(menu==Menu::Sort).then(||crate::chrome_ui::model::RootLayout::Sort{
            methods:items.iter().filter(|item|item.selection_group==Some(56550)).map(|item|item.id).collect(),
            directions:[56556,56557],order:vec![],
        });
        let anchor = self.recycle_input.menu_anchors.get(&menu).copied().unwrap_or_else(|| point(px(16.), px(120.)));
        let model=Model::plain(items);
        if !(continued&&self.refresh_open_main_menu(key,model.clone(),BTreeMap::new(),commands.clone(),anchor,cx)) {
            self.open_chrome_menu(model,BTreeMap::new(),commands,anchor,w,cx);
        }
        self.approved_chrome.current_main=Some(key);
        if let Some(popup)=self.current_chrome_menu(){let theme=self.theme.clone();
            popup.update(cx,|popup,cx|{
                if menu==Menu::Sort{
                    let selected=match options.sort{Sort::Native=>"原始顺序",Sort::Name=>"名称",Sort::Type=>"类型",Sort::Size=>"大小",Sort::Deleted=>"删除时间",Sort::Location=>"原位置"};
                    popup.heading=Some((fm_settings::localization::tr("排序").into(),Some(fm_settings::localization::tr(selected).into())));
                    if let Some(layout)=sort_layout{let _=popup.set_root_layout(layout);}
                }else if menu==Menu::Filter{
                    popup.heading=Some((fm_settings::localization::tr("筛选条件").into(),Some(fm_settings::localization::tr("回收站").into())));
                    popup.submenu_titles.insert(56558,fm_settings::localization::tr("文件类别").into());
                    popup.configure_secondary(vec![crate::chrome_ui::menu::SecondaryPanel{owner:56558,
                        placeholder:fm_settings::localization::tr("搜索类别"),empty:fm_settings::localization::tr("没有匹配的类别"),hint:None,submit_text:false}],theme,cx);
                }
            });
        }
        self.configure_main_filter_tools(key,cx);
        true
    }
}
