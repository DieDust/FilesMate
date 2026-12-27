//! Read-only production component adapter. No Browser, actor, input entity or command binding.
use super::{self as chrome, Density, Icon, ShellSlots};
use crate::{ui_catalog::Glyph, ui_style};
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
pub enum Scene { Directory, Restore, Home }
pub struct ReadOnlyWindow {
    pub theme: ThemeSnapshot,
    pub preferences: fm_settings::Preferences,
    pub scene: Scene,
    pub content: Option<AnyElement>,
    rendered: Option<AnyElement>,
}
pub fn window(theme: ThemeSnapshot, preferences: fm_settings::Preferences, scene: Scene, content: AnyElement) -> ReadOnlyWindow {
    ReadOnlyWindow { theme, preferences, scene, content: Some(content), rendered: None }
}
fn compose(t: &ThemeSnapshot, p: &fm_settings::Preferences, scene: Scene, directory: AnyElement, width: f32, w: &Window) -> AnyElement {
    let home = matches!(scene, Scene::Home);
    let density = Density::for_width(width);
    let m = chrome::metrics(t);
    let action = |id: &'static str, glyph: Glyph| chrome::action(id, "", glyph.into(), false, true, false, t).into_any_element();
    let labels = if matches!(scene, Scene::Restore) { vec!["inbox", fm_settings::localization::tr("文档"), fm_settings::localization::tr("图片")] } else { vec![if home { fm_settings::localization::tr("主页") } else { "inbox" }] };
    let tab_divider = chrome::TabStripDivider::default();
    let tabs = labels.into_iter().enumerate().map(|(i, label)| chrome::tab_on_surface_in_strip(("preview-tab", i as u64), label,
        div().size(px(15.)).flex().items_center().justify_center().child(if home { Icon::Home } else { Icon::File { name: "", directory: true } }.render(t, if home {13.} else {12.}, t.text)).into_any_element(),
        div().size(px(18.)).flex().items_center().justify_center().child(ui_style::glyph(Glyph::Close, 7.5, t.muted)).into_any_element(), i == 0, chrome::tab_width(label, t, w), t, t.canvas, tab_divider.clone(), true, &[]).into_any_element()).collect();
    let tabs = chrome::tab_strip_in(div().w(px(33.)).h(px(m.control_height)).flex().items_center().justify_center().child(ui_style::glyph(Glyph::ChevronDown,m.command_icon_size,t.text)).into_any_element(), tabs,
        chrome::action("preview-new-tab","",Glyph::Add.into(),false,true,false,t).min_w(px(m.control_height)).into_any_element(),
        div().h_full().flex().items_center()
            .children([Glyph::Minimize, Glyph::Maximize, Glyph::Close].map(|g| div().w(px(36.)).h_full().flex().items_center().justify_center().child(chrome::caption_icon(g, t.text)))).into_any_element(), t, tab_divider).into_any_element();
    let link = |id: &'static str, label: &'static str, icon: Icon, selected: bool| {
        let tool = density.sidebar_labels() && matches!(id,"preview-recycle"|"preview-global"|"preview-settings");
        chrome::sidebar_item(id,label,icon.render(t,if tool {chrome::sidebar_tool_icon_size(t)} else {if density.sidebar_labels() {chrome::ChromeRoles::SIDEBAR_ICON} else {20.}},t.text).into_any_element(),selected,density,t)
            .when(tool,|d|d.h(px(chrome::sidebar_tool_height(t)))).into_any_element()
    };
    let pins = div().mt(px(if density.sidebar_labels() {t.gap + 3.} else {0.})).child(chrome::sidebar_group(chrome::group_heading(fm_settings::localization::tr("快速访问"), Icon::File { name: "", directory: true }, None, density, t).into_any_element(),
        vec![link("preview-docs", fm_settings::localization::tr("文档"), Icon::File { name: "", directory: true }, !home), link("preview-pictures", fm_settings::localization::tr("图片"), Icon::Picture, false), link("preview-downloads", fm_settings::localization::tr("下载"), Icon::Download, false)], true, t)).into_any_element();
    let drives = chrome::sidebar_group(chrome::compact_group_heading(fm_settings::localization::tr("驱动器"), Icon::SidebarDrive(None), density, t).into_any_element(),
        vec![chrome::drive("preview-drive", fm_settings::localization::tr("示例磁盘"), fm_settings::localization::tr("示例容量"), 128, 256, density, t).into_any_element()], false, t).into_any_element();
    let tools = chrome::sidebar_group(chrome::compact_group_heading(fm_settings::localization::tr("系统工具"), Icon::Tools, density, t).into_any_element(),
        vec![link("preview-recycle", fm_settings::localization::tr("回收站"), Icon::RecycleBin, false), link("preview-global", fm_settings::localization::tr("全局搜索"), Glyph::Search.into(), false), link("preview-settings", fm_settings::localization::tr("设置"), Glyph::Settings.into(), false)], false, t).into_any_element();
    let sidebar = chrome::sidebar_with_tools(chrome::sidebar_groups(link("preview-home", fm_settings::localization::tr("主页"), Icon::Home, home), pins, drives, tools), density, t).w(px(chrome::sidebar_width(width, density))).into_any_element();
    let (navigation, bookmarks, toolbar, content) = if home {
        let drives = div().flex().flex_col().gap(px(t.gap)).child(chrome::drive_card("preview-home-drive", fm_settings::localization::tr("示例磁盘"), fm_settings::localization::tr("示例容量 · 不查询实际磁盘"), 128, 256, t));
        let header = div().flex().items_center().gap(px(t.gap)).child(fm_settings::localization::tr("驱动器")).child(ui_style::glyph(Glyph::Refresh, 20., t.muted));
        (div().into_any_element(), div().into_any_element(), div().into_any_element(),
            crate::workspace_policy::home::home_content(header, drives, fm_settings::localization::tr("只读布局预览"), "", t).into_any_element())
    } else {
        let path = div().w_full().h(px(chrome::metrics(t).input_height)).rounded(px(chrome::metrics(t).address_radius)).border_1().border_color(rgb(t.border))
            .bg(ui_style::surface(t, t.panel)).px(px(8.)).flex().items_center().gap(px(8.))
            .child(ui_style::glyph(Glyph::Folder, 18., t.muted)).child("inbox").into_any_element();
        let navigation = chrome::navigation(vec![action("preview-back", Glyph::Back), action("preview-forward", Glyph::Forward), action("preview-up", Glyph::Up), action("preview-refresh", Glyph::Refresh)],
            path, action("preview-scope", Glyph::Folder), div().child(fm_settings::localization::tr("搜索此文件夹")).into_any_element(), Some(action("preview-search", Glyph::Search)), width, t).into_any_element();
        let bookmarks = chrome::bookmarks(vec![chrome::bookmark("preview-bookmark", fm_settings::localization::tr("文档"), t).into_any_element()], action("preview-bookmark-more", Glyph::More), t).into_any_element();
        let (keys, plan, more, normalized) = super::toolbar_plan::measured_plan(p.toolbar.clone(), (width - chrome::sidebar_width(width, density)).max(0.), t, w, true, false, false, p.operations.permanent_delete);
        let mut left = Vec::new(); let mut right = Vec::new();

        for key in plan.primary.iter().filter_map(|key| keys.iter().copied().find(|candidate| candidate == key)) {
            if let Some(command) = crate::ui_catalog::from_action_key(key) {
                let spec = command.spec(); let item = normalized.item(key);
                let label = item.accessible_text(if key=="toolbar-new-folder" {fm_settings::localization::tr("新建")}else{super::toolbar_plan::operation_label(key,spec.label,p.operations.permanent_delete)}).to_owned();
                let button = chrome::action(key,label,match key {
                    "new-file-window"=>Icon::NewWindow,"split-workspace"=>Icon::SplitVertical,
                    "folder-size-menu"=>Icon::FolderSize,"collection"=>Icon::Collection,"preview-pane"=>Icon::RightPane,
                    _=>spec.icon.unwrap_or(Glyph::More).into(),
                },item.text_visible(),true,false,t)
                    .when(key=="toolbar-new-folder",|d|d.gap(px(m.gap)).mr(px(4.)))
                    .when(key=="split-workspace" || (item.text_visible() && matches!(key,"toolbar-new-folder"|"sort-menu"|"view-menu"|"filter-menu")),|d|d.child(ui_style::glyph(Glyph::ChevronDown,chrome::ChromeRoles::CHEVRON,t.muted)))
                    .into_any_element();
                if fm_settings::toolbar_layout::edit_group(key)==Some(1){right.push(button);}else{left.push(button);}
            }
        }
        let more_button=more.then(||action("preview-more", Glyph::More));
        (navigation, bookmarks, chrome::toolbar_with_overflow(left, right, more_button, t).into_any_element(), directory)
    };
    chrome::shell(ShellSlots { tabs, navigation, sidebar, bookmarks, toolbar, content,
        collection: None, preview: None, status: if home { div().into_any_element() } else { chrome::status(fm_settings::localization::tr("7 项 · 已选 1 项"), div().into_any_element(), t).into_any_element() } }, t).into_any_element()
}
impl IntoElement for ReadOnlyWindow { type Element = Self; fn into_element(self) -> Self { self } }
impl Element for ReadOnlyWindow {
    type RequestLayoutState = (); type PrepaintState = bool;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default(); style.size.width = relative(1.).into(); style.size.height = relative(1.).into();
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) -> bool {
        if !bounds.intersects(&w.content_mask().bounds) { return false; }
        let content = self.content.take().unwrap_or_else(|| div().into_any_element());
        let mut child = compose(&self.theme, &self.preferences, self.scene, content, f32::from(bounds.size.width), w);
        child.prepaint_as_root(bounds.origin, bounds.size.into(), w, cx); self.rendered = Some(child); true
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), visible: &mut bool, w: &mut Window, cx: &mut App) {
        if *visible { if let Some(child) = &mut self.rendered { child.paint(w, cx); } }
    }
}
