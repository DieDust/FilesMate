//! Live command menus. Frozen chrome components remain presentation-only.
use fm_settings::localization::tr;
use crate::*;
#[path="reference_context.rs"]
pub(crate) mod reference_context;
#[path="main_filter.rs"]
mod filter;
pub(crate) use filter::State as FilterState;
#[path="filter_menu_settings.rs"]pub(crate) mod filter_settings;
use crate::chrome_ui::{Icon,model::{Item,Model,RootLayout}};
use crate::ui_catalog::Glyph;
use fm_settings::view_preferences::{ViewMode,IconSize,ThumbnailFit};
use std::{collections::BTreeMap,rc::Rc};

pub(crate) fn bookmark_empty_folder_node(folder: u64) -> u64 { (1u64 << 44) + 71_000_000 + folder }
fn bookmark_folder_context_node(folder: u64) -> u64 { (1u64 << 44) + 72_000_000 + folder }

// Keep a menu's command artwork independent from its selection checkmark.
// The toolbar and the folder context menu both consume these same choices.
const THUMBNAIL_PARENT: Glyph = Glyph::Picture;
const THUMBNAIL_OPTIONS: [(u64, ThumbnailFit, &str, Glyph); 2] = [
    (52271, ThumbnailFit::Contain, "thumbnail.fit.contain", Glyph::ImageContain),
    (52272, ThumbnailFit::Cover, "thumbnail.fit.cover", Glyph::ImageCover),
];
const LIST_SCALES: [(u16, Glyph); 5] = [
    (80, Glyph::List80), (100, Glyph::List100), (120, Glyph::List120),
    (140, Glyph::List140), (160, Glyph::List160),
];

fn tile_size_glyph(size: IconSize) -> Glyph {
    match size {
        IconSize::Small => Glyph::TileSmall,
        IconSize::Medium => Glyph::TileMedium,
        IconSize::Large => Glyph::TileLarge,
        IconSize::ExtraLarge => Glyph::TileExtraLarge,
        IconSize::Huge => Glyph::TileHuge,
        IconSize::Jumbo => Glyph::TileJumbo,
        IconSize::Maximum => Glyph::TileMaximum,
    }
}

fn sort_item_icon(sort: SortKey) -> Icon {
    match sort {
        SortKey::Name => Glyph::Text.into(),
        SortKey::Type => Glyph::Files.into(),
        SortKey::Attributes => Glyph::Details.into(),
        SortKey::ReadOnly => Glyph::ReadOnly.into(),
        SortKey::Compressed => Glyph::Archive.into(),
        SortKey::Hidden => Glyph::Hidden.into(),
        SortKey::System => Glyph::Settings.into(),
        SortKey::ArchiveFlag => Glyph::Flag.into(),
        SortKey::Encrypted => Glyph::LockOwners.into(),
        SortKey::Extension => Glyph::Document.into(),
        SortKey::NameLength => Glyph::TextLength.into(),
        SortKey::PathLength => Glyph::Ruler.into(),
        SortKey::Location => Glyph::Locate.into(),
        SortKey::FolderName => Glyph::FolderText.into(),
        SortKey::FullPath => Glyph::Link.into(),
        SortKey::Tags => Icon::Tag,
        SortKey::Size => Icon::FolderSize,
        SortKey::Created => Glyph::Calendar.into(),
        SortKey::Accessed => Glyph::History.into(),
        SortKey::Modified => Glyph::Clock.into(),
    }
}

struct Commands {
    owner:u64,
    actions:BTreeMap<u64,semantic::Command>,
    icons:BTreeMap<u64,Icon>,
}
impl Commands {
    fn item(&mut self,id:u64,label:impl Into<String>,icon:Icon,enabled:bool,selected:Option<bool>,
        run:impl Fn(&mut Browser,&mut Context<Browser>)+'static)->Item {
        let owner=self.owner;
        self.actions.insert(id,Rc::new(move |s,cx| {
            if s.tabs[s.active].session.id==owner {run(s,cx);}
        }));
        self.icons.insert(id,icon);
        let item=Item::command(id,label).enabled(enabled);
        if let Some(selected)=selected {item.selected(selected)} else {item}
    }
}
impl Browser {
    fn command_palette_items(&self, builder: &mut Commands, cx: &Context<Self>) -> Vec<Item> {
        use fm_application::context_menu::{implementation, Implementation};
        use fm_contracts::context_menu::{MenuCommand, MENU_COMMANDS};


        let mut rows = Vec::new();
        let preferences = &self.preferences.read(cx).prefs;
        if let Some(current) = self.palette_context(cx) {
            if let Ok(model) = self.file_context_menu_model(current, cx) {
                let pinned = preferences.context_menu.quick_keys();
                let mut commands: Vec<_> = MENU_COMMANDS.iter().enumerate()
                    .filter(|(_, spec)| implementation(spec.command) == Implementation::ExistingRoute)
                    .filter(|(_, spec)| model.rows.iter().any(|row|
                        row.spec.command == spec.command && row.disabled.is_none())
                        && self.chrome_action_enabled(spec.key, cx))
                    .collect();
                commands.sort_by_key(|(_, spec)| pinned.iter().position(|key| key == spec.key).unwrap_or(usize::MAX));
                for (index, spec) in commands {
                    let command = spec.command;
                    let label = if command == MenuCommand::Rename && current.selected > 1 {
                        tr("批量重命名")
                    } else {
                        crate::shell_ui::context_menu::editor::editing::alias(preferences, spec.key)
                            .unwrap_or_else(|| tr(spec.label))
                    };
                    let icon = Glyph::file_action(command);
                    rows.push(builder.item(7_160_000 + index as u64, label, icon.into(), true, None, move |s, cx| {
                        let Some(now) = s.palette_context(cx).filter(|now| now.binding == current.binding) else { return };
                        if let Ok(model) = s.file_context_menu_model(now, cx) {
                            let _ = s.dispatch_file_context_command(&model, command, now, cx);
                        }
                    }));
                }
                if current.selected == 1 && !current.selected_unavailable {
                    rows.push(builder.item(7_160_101, tr("在文件夹中定位"), Glyph::Locate.into(), true, None,
                        move |s, cx| {
                            if s.palette_context(cx).is_some_and(|now| now.binding == current.binding) {
                                s.system_command(SystemCommand::Reveal, CommandOrigin::Menu, None, cx);
                            }
                        }));
                    rows.push(builder.item(7_160_102, tr("预览"), Glyph::Preview.into(), true, None,
                        move |s, cx| {
                            if s.palette_context(cx).is_some_and(|now| now.binding == current.binding) {
                                s.preview_popup(cx);
                            }
                        }));
                }
            }
        }
        let selected_file = self
            .tabs
            .get(self.active)
            .and_then(|t| t.view.as_ref())
            .and_then(|v| v.primary.as_ref())
            .map(|(_, e)| e.file.path.clone());
        if let Some(path) = selected_file.clone().filter(|p| crate::archive_extract::is_zip(p)) {
            let zip_sub = path.clone();
            rows.push(builder.item(7_160_110, tr("解压 ZIP 到同名文件夹"), Glyph::ExtractFolder.into(), true, None, move |s, cx| {
                s.run_zip_extract(zip_sub.clone(), crate::archive_extract::ExtractMode::IntoSubfolder, cx);
            }));
        }
        if let Some(path) = selected_file.filter(|p| p.is_file()) {
            rows.push(builder.item(7_160_111, tr("计算文件校验值 (MD5 / SHA-256)"), Glyph::Checksum.into(), true, None, move |s, cx| {
                let theme = s.theme.clone();
                let target = path.clone();
                cx.defer(move |cx| crate::file_hash::open_dialog(target, theme, cx));
            }));
        }
        rows.push(builder.item(7_160_113, tr("快捷命令面板 (Ctrl+K)"), Glyph::Search.into(), true, None, |s, cx| {
            s.open_command_palette_deferred(crate::command_palette::PaletteMode::Commands, cx);
        }));
        rows.push(builder.item(7_160_114, tr("高频目录快跳 (Ctrl+J)"), Glyph::Folder.into(), true, None, |s, cx| {
            s.open_command_palette_deferred(crate::command_palette::PaletteMode::FrecencyJump, cx);
        }));
        rows.push(builder.item(7_160_112, tr("用 FilesMate 文件夹选择器跳转…"), Glyph::Folder.into(), true, None, |s, cx| {
            let tab_dir = s.tabs.get(s.active).map(|t| t.session.directory.clone());
            let reply = crate::file_dialog::prompt_for_paths_with_dir(
                PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(tr("选择要跳转的文件夹").into()),
                },
                tab_dir,
                cx,
            );
            cx.spawn(async move |host, cx| {
                if let Ok(Ok(Some(paths))) = reply.await {
                    if let Some(dir) = paths.into_iter().next() {
                        let _ = host.update(cx, |host, cx| host.navigate(dir, cx));
                    }
                }
            })
            .detach();
        }));
        rows.push(builder.item(7_160_103, tr("设置"), Glyph::Settings.into(), true, None, Self::open_settings));
        rows.push(builder.item(7_160_104, tr("新建标签页"), Glyph::Add.into(), true, None, Self::new_navigation_tab));
        rows
    }

    fn main_pane_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let mut rows=Vec::new();
        use workspace_host::pane_geometry::Layout as PaneLayout;
        let layout=workspace_host::pane_layout(self,cx);
        for (id,label,next,icon) in [
            (52060,"单栏",PaneLayout::Single,Icon::PaneLayout(0)),
            (52061,"左右双栏",PaneLayout::LeftRight,Icon::PaneLayout(1)),
            (52062,"上下双栏",PaneLayout::TopBottom,Icon::PaneLayout(2)),
            (52063,"左1右2",PaneLayout::LeftOneRightTwo,Icon::PaneLayout(3)),
            (52064,"上1下2",PaneLayout::TopOneBottomTwo,Icon::PaneLayout(4)),
            (52065,"三栏",PaneLayout::ThreeColumns,Icon::PaneLayout(5)),
            (52066,"左2右1",PaneLayout::LeftTwoRightOne,Icon::PaneLayout(6)),
            (52067,"上2下1",PaneLayout::TopTwoBottomOne,Icon::PaneLayout(7)),
            (52068,"上下三栏",PaneLayout::ThreeRows,Icon::PaneLayout(8)),
            (52069,"四宫格",PaneLayout::FourGrid,Icon::PaneLayout(9)),
        ] {
            rows.push(b.item(id,fm_settings::localization::tr(label),icon,self.is_primary,
                Some(layout==next),move|s,cx|workspace_host::request_layout(s,next,cx)).radio(52060));
        }
        if layout.count() == 2 {
            rows.push(Item::separator());
            rows.push(b.item(52079, fm_settings::localization::tr("pane.compare.title"), Icon::Details,
                true, Some(workspace_host::comparison::enabled(self)), workspace_host::comparison::toggle));
        }
        rows
    }
    pub(crate) fn queue_main_menu(&mut self,key:&'static str,cx:&mut Context<Self>) {
        self.sync_navigation_popups(cx);
        if self.close_same_main_menu(key,cx){return;}
        self.refresh_main_menu(key,cx);
    }
    pub(crate) fn close_same_main_menu(&mut self,key:&str,cx:&mut Context<Self>)->bool {
        if !crate::chrome_host::popup_policy::should_close(key,self.approved_chrome.pending_main,
            self.approved_chrome.current_main,self.current_chrome_menu().is_some()){return false;}
        self.close_chrome_menu();self.discard_main_filter_draft();
        self.restore_list_focus=true;self.accessibility_epoch+=1;cx.notify();true
    }
    pub(crate) fn refresh_main_menu(&mut self,key:&'static str,cx:&mut Context<Self>) {
        self.directory_marquee_cancel(cx);
        self.approved_chrome.pending_main=Some(key);
        self.menu=false;self.view_menu.open=false;
        cx.notify();
    }
    pub(super) fn main_menu_anchor(&self, key: &str, cx: &App) -> Point<Pixels> {
        self.approved_chrome.anchors.get(key).copied().unwrap_or_else(|| {
            let m = chrome_ui::metrics(self.theme.read(cx));
            point(px(m.sidebar_width), px(m.title_height + 75. + m.control_height))
        })
    }
    pub(super) fn bind_main_menu_trigger(&self, key: &str, menu: &mut chrome_ui::menu::MenuView) {
        let bounds = self.approved_chrome.trigger_bounds.get(key).copied();
        menu.opener_bounds = bounds;
        menu.center_anchor = matches!(key, "filter-menu" | "sort-menu" | "command-palette");
        if let Some(bounds) = bounds.filter(|_| menu.center_anchor) {
            menu.anchor = point(bounds.center().x, bounds.bottom());
        }
    }
    pub(crate) fn consume_main_menu(&mut self,w:&mut Window,cx:&mut Context<Self>) {
        let Some(key)=self.approved_chrome.pending_main.take() else {return};
        let continued = self.approved_chrome.continued_main.take() == Some(key);
        if self.consume_reference_context(key,w,cx){return;}
        let anchor=if key == "command-palette" {
            point(w.viewport_size().width / 2., px(56.))
        } else { self.main_menu_anchor(key, cx) };
        let mut b=Commands {owner:self.tabs[self.active].session.id,actions:BTreeMap::new(),icons:BTreeMap::new()};
        let items=match key {
            "toolbar-new-folder"=>self.main_new_items(&mut b,cx),
            "sort-menu"=>self.main_sort_items(&mut b,cx),
            "column-sort-settings"=>self.column_sort_settings_items(&mut b,cx),
            "filter-menu"=>self.main_filter_items(&mut b,cx),
            "view-menu"=>self.main_view_items(&mut b,cx),
            "view-context-menu"=>self.main_context_view_items(&mut b,cx),
            "split-workspace"=>self.main_pane_items(&mut b,cx),
            "directory-blank-menu"=>self.main_blank_items(&mut b,cx),
            "search-scope-menu"=>self.main_scope_items(&mut b,cx),
            "page-search-mode"=>self.page_search_mode_items(&mut b,cx),
            "folder-size-menu"=>self.main_size_items(&mut b),
            "pin-tools-menu"=>self.main_pin_items(&mut b),
            "cloud-tools-menu"=>self.main_cloud_items(&mut b,cx),
            "bookmark-menu"=>self.main_bookmark_items(&mut b,cx),
            "bookmark-bar-menu"=>self.main_bookmark_bar_items(&mut b,cx),
            "bookmark-folder-menu"=>self.main_bookmark_folder_items(&mut b,cx),
            "bookmark-folder-context-menu"=>self.main_bookmark_folder_context_items(&mut b,cx),
            "bookmark-item-menu"=>self.main_bookmark_context_items(&mut b,cx),
            "command-palette"=>self.command_palette_items(&mut b,cx),
            _=>self.main_more_items(&mut b,cx),
        };
        let sort_settings_layout = if key == "column-sort-settings" {
            items.last().filter(|item| item.id == 69482).map(|footer| RootLayout::SortSettings {
                choices: items.iter().filter(|item| item.choice).map(|item| item.id).collect(),
                footer: footer.id,
            })
        } else {
            None
        };
        let model=Model::plain(items);
        let reused=continued&&self.refresh_open_main_menu(key,model.clone(),b.icons.clone(),b.actions.clone(),anchor,cx);
        if !reused {self.open_chrome_menu(model,b.icons,b.actions,anchor,w,cx);}
        self.approved_chrome.current_main = Some(key);
        if let Some(menu)=self.current_chrome_menu() {
            let context_commands=if matches!(key, "bookmark-menu" | "bookmark-folder-menu") {
                let prefs = &self.preferences.read(cx).prefs;
                let folders = crate::settings_tab::bookmarks::Folders::read(prefs);
                prefs.navigation.references(fm_settings::bookmarks::Surface::Bar)
                    .iter().map(|pin|{let node=(1u64<<44)+70_000_000+pin.id*4;(node,node+1)})
                    .chain(folders.names.keys().map(|&id|(1_200_000 + id, bookmark_folder_context_node(id))))
                    .collect()
            }else{BTreeMap::new()};
            let bookmarks = matches!(key, "bookmark-menu" | "bookmark-folder-menu");
            let row_behavior = bookmarks.then(|| self.bookmark_row_behavior(cx));
            let row_icon = bookmarks.then(|| self.bookmark_menu_icons(cx));
            menu.update(cx,|menu,_|{
                menu.context_commands=context_commands;
                menu.row_behavior=row_behavior;
                menu.row_icon=row_icon;
            });
        }
        if continued && !reused {
            if let Some(menu) = self.current_chrome_menu() {
                menu.update(cx, |menu, _| menu.animate_entry = false);
            }
        }
        if let Some(menu)=self.current_chrome_menu() {
            let title=match key {"filter-menu"=>Some("筛选条件"),"sort-menu"=>Some("排序"),"search-scope-menu"=>Some("搜索范围"),_=>None};
            let theme=self.theme.clone();
            menu.update(cx,|menu,cx|{
                let subtitle=match key{"filter-menu"=>Some(self.main_filter_scope_caption().into()),
                    "sort-menu"=>Some(self.directory_sort_label(self.tabs[self.active].options.sort).to_owned()),_=>None};
                menu.heading=title.map(|title|(fm_settings::localization::tr(title).into(),subtitle));
                menu.dismiss_on_choice = key == "search-scope-menu";
                self.bind_main_menu_trigger(key, menu);
                if key == "command-palette" {
                    menu.enable_named_filter(theme.clone(), "commands.search", "commands.empty", cx);
                }
                for (id,title) in [(69201,"文件类别"),(69206,"扩展名"),(69202,"文件大小"),(69203,"修改日期")] {menu.submenu_titles.insert(id,fm_settings::localization::tr(title).into());}
                let mut specs=Vec::new();
                if key=="filter-menu" {
                    for (owner,placeholder,empty,submit_text,hint) in [
                        (69201,"搜索类别","没有匹配的类别",false,None),
                        (69206,"输入扩展名，如 png pdf","没有匹配的扩展名，按 Enter 应用输入",true,None),
                        (69202,"搜索大小","没有匹配的大小",false,None),
                        (69203,"搜索日期","没有匹配的日期",false,None),
                    ]{specs.push(chrome_ui::menu::SecondaryPanel{owner,placeholder:fm_settings::localization::tr(placeholder),empty:fm_settings::localization::tr(empty),hint,submit_text,extension_badges:owner==69206});}
                }
                menu.configure_secondary(specs,theme,cx);
            });
        }
        self.configure_main_filter_tools(key,cx);
        if key == "filter-menu" {
            self.set_chrome_menu_layout(self.main_filter_layout(cx),cx);
        } else if let Some(layout) = sort_settings_layout {
            self.set_chrome_menu_layout(layout, cx);
        } else if key == "sort-menu" {
            let layout = RootLayout::Sort {
                methods: self.directory_sort_keys(cx).into_iter().map(crate::directory_sort::command_id).collect(),
                directions: [68510, 68511],
                order: vec![68530, 68531, 68532],
            };
            self.set_chrome_menu_layout(layout,cx);
        } else if matches!(key,"view-menu"|"view-context-menu"|"split-workspace") {
            // These compact choices use the same native rows as context menus.
            self.set_chrome_menu_layout(RootLayout::Commands,cx);
        }
    }
    fn main_cloud_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let writable=self.preferences.read(cx).sidebar_writable();
        let ready=writable && !self.cloud_location_picker_active();
        let mut rows=vec![
            b.item(62302,fm_settings::localization::tr("添加本地同步目录…"),Glyph::Add.into(),ready,None,|s,cx|s.pick_cloud_location(cx)),
            b.item(62300,fm_settings::localization::tr("刷新目录状态"),Glyph::Refresh.into(),true,None,|s,cx|s.refresh_cloud_locations(cx)),
        ];
        let mut remove=Vec::new();
        for folder in &self.preferences.read(cx).prefs.sidebar.cloud_folders {
            let id=folder.id;
            remove.push(b.item(semantic::ROW_NODE_BASE+(1<<44)+id,format!("{} — {}",folder.label,folder.directory.path.display()),
                Glyph::Folder.into(),writable,None,move|s,cx|s.remove_cloud_location(id,cx)));
        }
        if !remove.is_empty() {rows.push(Item::separator());rows.push(Item::submenu(62303,fm_settings::localization::tr("移除目录引用"),remove));}
        rows
    }
    fn main_scope_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let tab=&self.tabs[self.active];
        let current_scope=self.effective_search_scope(cx);
        let enabled=tab.kind==TabKind::Directory && !tab.sleeping && !tab.unavailable;
        let mut rows=Vec::new();
        for (i,label,scope,icon) in [
            (0,fm_settings::localization::tr("\u{5f53}\u{524d}\u{6587}\u{4ef6}\u{5939}"),SearchScope::Directory,Icon::SearchFolder { filled: false }),
            (1,fm_settings::localization::tr("\u{5f53}\u{524d}\u{6587}\u{4ef6}\u{5939}\u{53ca}\u{5b50}\u{6587}\u{4ef6}\u{5939}"),SearchScope::Subtree,Icon::SearchFolder { filled: true }),
            (2,fm_settings::localization::tr("\u{5168}\u{5c40}"),SearchScope::Global,Icon::Drive),
        ] {
            let mut choice = b.item(68700+i,label,icon,enabled,Some(current_scope==scope),move|s,cx|{
                s.scope(scope,cx);
            }).radio(68700);
            choice.show_choice_mark = false;
            rows.push(choice);
        }
        rows
    }
    fn main_blank_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let directory=self.tabs[self.active].kind==TabKind::Directory;
        b.icons.insert(56630,Glyph::Add.into());
        b.icons.insert(56631,Glyph::View.into());
        b.icons.insert(56632,Glyph::Sort.into());
        let bookmark_root=self.tabs[self.active].view.as_ref().and_then(|v|v.root_file.clone());
        let bookmark_ready=directory && bookmark_root.is_some() && !self.tabs[self.active].unavailable && !self.tabs[self.active].relocating;
        vec![
            Item::submenu(56630,fm_settings::localization::tr("新建"),self.main_new_items(b,cx)).enabled(directory),
            Item::submenu(56631,fm_settings::localization::tr("查看"),self.main_context_view_items(b,cx)),
            Item::submenu(56632,fm_settings::localization::tr("排序"),self.main_sort_items(b,cx)),
            Item::separator(),
            b.item(56633,fm_settings::localization::tr("刷新"),Glyph::Refresh.into(),self.chrome_action_enabled("refresh",cx),None,|s,cx|s.refresh_active(cx)),
            b.item(56634,fm_settings::localization::tr("粘贴"),Glyph::Paste.into(),directory && self.chrome_action_enabled("toolbar-paste",cx),None,|s,cx|s.paste_files(cx)),
            b.item(56635,fm_settings::localization::tr("添加书签"),Icon::Bookmark,bookmark_ready,None,move|s,cx| {
                if s.tabs[s.active].view.as_ref().and_then(|v|v.root_file.as_ref())==bookmark_root.as_ref() {
                    s.bookmark_current(cx);
                }
            }),
        ]
    }
    fn main_new_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let state = self.chrome_action_state("toolbar-new-folder", cx);
        self.new_file_menu_formats(cx).into_iter().map(|(id,format)| {
            let name=match &format {
                NewFileFormat::Folder=>"",NewFileFormat::Txt=>"_.txt",NewFileFormat::Word=>"_.docx",
                NewFileFormat::Excel=>"_.xlsx",NewFileFormat::PowerPoint=>"_.pptx",NewFileFormat::Markdown=>"_.md",
                NewFileFormat::Csv=>"_.csv",NewFileFormat::Rtf=>"_.rtf",NewFileFormat::Html=>"_.html",NewFileFormat::Json=>"_.json",
                NewFileFormat::Custom(_)=>"_",
            };
            b.item(id,crate::new_file_formats::format_label(&format),Icon::File{name,directory:format==NewFileFormat::Folder},
                state.enabled,None,move|s,cx|s.new_file_format(format.clone(),cx))
                .disabled_reason(state.disabled_reason.clone())
        }).collect()
    }
    fn page_search_mode_items(&self, b: &mut Commands, cx: &App) -> Vec<Item> {
        use fm_settings::search_preferences::GlobalSearchMode as Mode;
        let Some(page) = self.tabs[self.active].search_page.as_ref().map(|p|p.editor.clone()) else {
            return Vec::new();
        };
        let current = page.read(cx).content_mode(cx);
        let mut items = [
            (55070, "搜索文件名", Mode::Files),
            (55073, "仅搜索正文", Mode::Text),
            (55071, "搜索文件名与正文", Mode::Both),
        ].into_iter().map(|(id, label, mode)| {
            let editor = page.clone();
            b.item(id, fm_settings::localization::tr(label), Icon::SearchContent(mode), true,
                Some(mode == current), move |host,cx| {
                    if host.tabs[host.active].search_page.as_ref().is_none_or(|active| active.editor != editor) {
                        return;
                    }
                    if mode == Mode::Files {
                        editor.update(cx, |page,cx| page.choose_names(cx));
                    } else {
                        let visibility = host.indexed_body_visibility(cx);
                        editor.update(cx, |page,cx| page.choose_indexed_body(visibility,mode,None,cx));
                    }
                }).radio(55070)
        }).collect::<Vec<_>>();
        if current != Mode::Files {
            items.push(Item::separator());
            items.push(b.item(55072, fm_settings::localization::tr("更换搜索目录"), Glyph::Folder.into(), true, None,
                move |_,cx| page.update(cx, |page,cx|page.choose_body(cx))));
        }
        items
    }
    fn column_sort_settings_items(&self, b: &mut Commands, cx: &App) -> Vec<Item> {
        use fm_settings::Column;
        let preferences = self.preferences.read(cx);
        let recursive = self.recursive_view();
        let columns = preferences.prefs.directory_columns(recursive);
        let mut items = Vec::new();
        for column in [Column::Name, Column::Modified, Column::Type, Column::Size,
            Column::Created, Column::Tags, Column::Extension] {
            let key = column.sort_key();
            items.push(b.item(
                7_146_000 + crate::directory_sort::command_id(key) - 68_500,
                crate::directory_sort::label(column),
                sort_item_icon(key), preferences.sidebar_writable() && column != Column::Name,
                Some(columns.contains(&column)), move |browser, cx| {
                    browser.edit_directory_columns(recursive, |columns| {
                        let show = !columns.contains(&column);
                        crate::directory_sort::set_visible(columns, column, show);
                    }, cx);
                },
            ));
        }
        items.push(Item::separator());
        items.push(b.item(69482, fm_settings::localization::tr("管理排序"), Glyph::Settings.into(), true,
            None, |browser, cx| filter_settings::open(browser, filter_settings::Section::SortItems, cx)));
        items
    }

    fn main_sort_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let tab=&self.tabs[self.active];
        let enabled=matches!(tab.kind, TabKind::Directory | TabKind::Recycle) && self.chrome_action_enabled("sort-menu",cx);
        let mut rows=Vec::new();
        let active_id=tab.options.search.as_ref().map(|v|v.sort.as_str()).unwrap_or(tab.options.sort.id());
        for sort in self.directory_sort_keys(cx) {
            let id=crate::directory_sort::command_id(sort);
            let reason=crate::directory_sort::unavailable(sort.id()).map(|r|fm_settings::localization::tr(r).to_string());
            rows.push(b.item(id,self.directory_sort_label(sort),sort_item_icon(sort),enabled&&reason.is_none(),Some(active_id==sort.id()),move|s,cx|{
                s.activate_directory_sort(sort, cx);
            }).radio(68500).disabled_reason(reason));
        }
        rows.push(Item::separator());
        let key=active_id;
        let (up,down)=chrome_ui::menu::direction_labels(key);
        for (i,label,descending) in [(0,up,false),(1,down,true)] {
            rows.push(b.item(68510+i,fm_settings::localization::tr(label),(if descending {Glyph::SortDescending}else{Glyph::SortAscending}).into(),enabled&&crate::directory_sort::available(key),Some(tab.options.search.as_ref().map(|s|s.descending).unwrap_or(tab.options.descending)==descending),move|s,cx|{
                let options=&s.tabs[s.active].options;let key=options.search.as_ref().map(|v|v.sort.as_str()).unwrap_or(options.sort.id());
                if let Some(reason)=crate::directory_sort::unavailable(key){s.operation_error(fm_settings::localization::tr(reason).into(),cx);return;}
                s.set_directory_sort(options.sort, descending, cx);
            }).radio(68510).disabled_reason(Some(fm_settings::localization::tr(crate::directory_sort::unavailable(key).unwrap_or(if descending{"降序"}else{"升序"})).into())));
        }
        rows.push(Item::separator());
        for (i,label,grouping) in [(0,fm_settings::localization::tr("文件夹优先"),fm_contracts::EntryGrouping::FoldersFirst),
            (1,fm_settings::localization::tr("文件优先"),fm_contracts::EntryGrouping::FilesFirst),(2,fm_settings::localization::tr("混合排序"),fm_contracts::EntryGrouping::Mixed)] {
            rows.push(b.item(68530+i,label,match i {0=>Glyph::Folder.into(),1=>Glyph::Document.into(),_=>Glyph::Sort.into()},enabled,Some(tab.options.grouping==grouping),move|s,cx|{
                if s.tabs[s.active].options.grouping!=grouping {
                    let tab=&mut s.tabs[s.active];tab.capture_sort_viewport();tab.options.grouping=grouping;
                    s.commit_directory_sort(cx);
                }
            }).radio(68530));
        }
        rows
    }
    pub(crate) fn configure_main_filter_tools(&mut self,key:&str,cx:&mut Context<Self>){
        use filter_settings::Section;
        let Some(menu)=self.current_chrome_menu() else{return;};
        let mut tools=BTreeMap::new();let mut actions=BTreeMap::new();
        let targets:Vec<_>=match key{"filter-menu"=>vec![(69201,69480,Section::Categories),(69206,69481,Section::Extensions)],"sort-menu"=>vec![(0,69482,Section::SortItems)],_=>vec![]};
        for (owner,id,section) in targets {
            let label=match section{Section::Categories=>"管理类别",Section::Extensions=>"管理扩展名",Section::SortItems=>"管理排序"};
            tools.insert(owner,Item::command(id,fm_settings::localization::tr(label)));
            actions.insert(id,Rc::new(move|browser:&mut Browser,cx:&mut Context<Browser>|filter_settings::open(browser,section,cx))as semantic::Command);
        }
        self.extend_chrome_menu_commands(actions);
        menu.update(cx,|menu,_|{for item in tools.values(){menu.icons.insert(item.id,Glyph::Settings.into());}menu.panel_tools=tools;});
    }
    fn main_view_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        self.main_view_choices(b,cx,false)
    }
    fn main_context_view_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        self.main_view_choices(b,cx,true)
    }
    fn main_view_choices(&self,b:&mut Commands,cx:&App,context:bool)->Vec<Item> {
        let view=self.active_folder_view(cx);
        let mut rows=Vec::new();
        let presentation_ready=self.tabs[self.active].kind!=TabKind::Directory || self.tabs[self.active].memory_loaded;
        let fits=THUMBNAIL_OPTIONS.into_iter().map(|(id,fit,key,glyph)| {
            b.item(id,tr(key),glyph.into(),presentation_ready,
                Some(view.thumbnail_fit==fit),move|s,cx| {
                    s.preferences.update(cx,|state,cx|state.change(|p|p.view.thumbnail_fit=fit,cx));
                }).radio(52271)
        }).collect();
        b.icons.insert(52270,THUMBNAIL_PARENT.into());
        let thumbnail_fit=Item::submenu(52270,fm_settings::localization::tr("thumbnail.fit.label"),fits);
        for (i,mode,icon) in [(2,ViewMode::Details,Icon::Details),(0,ViewMode::List,Icon::List),
            (1,ViewMode::Icons,Glyph::View.into())] {
            rows.push(b.item(52020+i,fm_settings::localization::tr(mode.label()),icon,presentation_ready,Some(view.mode==mode && !self.recursive_view()),move|s,cx|{
                if !s.ordinary_view(cx) { return; }
                let tab=&s.tabs[s.active];
                record(serde_json::json!({"event":"view_mode_committed","mode":mode,"session":tab.session.id,
                    "primary":tab.primary.as_ref().map(|(id,_)|*id),"selected":tab.view.as_ref().map(|v|v.selected),
                    "revision":tab.view.as_ref().map(|v|v.revision),"primary_index":tab.view.as_ref().and_then(|v|v.primary_index)}));
                s.change_folder_view(|view| view.mode=mode,cx);
            }).radio(52020));
        }
        rows.push(Item::separator());
        let tab=&self.tabs[self.active];
        let recursive_enabled=tab.kind==TabKind::Directory && !tab.sleeping && !tab.unavailable
            && tab.view.is_some() && tab.memory_loaded && tab.options.query.is_none() && tab.options.search.is_none();
        // Per-tab presentation owns the checkmark; actor expansion still owns the rows.
        rows.push(b.item(52024,fm_settings::localization::tr("递归视图"),Icon::Tree,recursive_enabled,Some(self.recursive_view()),|s,cx|{
            let depth=s.preferences.read(cx).prefs.recursive_depth.max(1);
            if !s.request_expansion(None,Expansion::Depth(depth),cx) { return; }
            s.change_folder_view(|view| view.mode=ViewMode::Details,cx);
        }).radio(52020));
        if !context {
            rows.push(b.item(52023,fm_settings::localization::tr("类型卡片"),Glyph::TypeCards.into(),presentation_ready,
                Some(view.mode==ViewMode::TypeCards && !self.recursive_view()),|s,cx| {
                    let enabled=s.active_folder_view(cx).mode==ViewMode::TypeCards && !s.recursive_view();
                    if !s.ordinary_view(cx) { return; }
                    s.change_folder_view(|view| view.set_type_cards(!enabled),cx);
                    record(serde_json::json!({"event":"type_cards_toggled","enabled":!enabled}));
                }).radio(52020));
            rows.push(Item::separator());
            rows.push(thumbnail_fit);
            return rows;
        }
        rows.push(Item::separator());
        b.icons.insert(52030,Glyph::IconScale.into());
        b.icons.insert(52031,Glyph::ListScale.into());
        let icons=IconSize::ALL.into_iter().enumerate().map(|(i,size)| {
            b.item(52040+i as u64,fm_settings::localization::tr(size.label()),tile_size_glyph(size).into(),presentation_ready,Some(view.mode==ViewMode::Icons && !self.recursive_view() && view.icon_size==size),move|s,cx|{
                if !s.ordinary_view(cx) { return; }
                s.change_folder_view(|view| { view.icon_size=size; view.mode=ViewMode::Icons; },cx);
            })
        }).collect();
        rows.push(Item::submenu(52030,fm_settings::localization::tr("图标大小"),icons));
        let zoom=LIST_SCALES.into_iter().enumerate().map(|(i,(zoom,glyph))| {
            b.item(52050+i as u64,format!("{zoom}%"),glyph.into(),presentation_ready,Some(view.mode==ViewMode::List && !self.recursive_view() && view.list_zoom==zoom),move|s,cx|{
                if !s.ordinary_view(cx) { return; }
                s.change_folder_view(|view| { view.list_zoom=zoom; view.mode=ViewMode::List; },cx);
            })
        }).collect();
        rows.push(Item::submenu(52031,fm_settings::localization::tr("列表大小"),zoom));
        rows.push(thumbnail_fit);
        rows
    }
    fn main_pin_items(&self,b:&mut Commands)->Vec<Item> {
        let Some(id)=self.selected_pin else{return Vec::new()};
        let mut rows=Vec::new();
        for (node,label,icon,run) in [
            (68900,fm_settings::localization::tr("重命名"),Glyph::Rename,Self::rename_pin as fn(&mut Self,&mut Context<Self>)),
            (68901,fm_settings::localization::tr("取消固定"),Glyph::Unpin,Self::unpin),
        ] {
            rows.push(b.item(node,label,icon.into(),true,None,move|s,cx|{
                if s.selected_pin==Some(id){run(s,cx);}
            }));
        }
        for (node,label,down,icon) in [(68902,fm_settings::localization::tr("上移"),false,Glyph::SortAscending),(68903,fm_settings::localization::tr("下移"),true,Glyph::SortDescending)] {
            rows.push(b.item(node,label,icon.into(),true,None,move|s,cx|{
                if s.selected_pin==Some(id){s.shift_pin(down,cx);}
            }));
        }
        rows
    }
    fn main_bookmark_context_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        use fm_settings::bookmarks::{Surface,Command};
        let pins=self.preferences.read(cx).prefs.navigation.references(Surface::Bar);
        let Some((index,pin))=pins.iter().enumerate().find(|(_,p)|Some(p.id)==self.functionality.bookmark_context) else {return Vec::new();};
        let id=pin.id;
        vec![Item::heading(crate::known_folder_labels::pin_caption(&pin).to_owned()),
            b.item(68920,tr("打开"),Glyph::Open.into(),pin.unavailable.is_none(),None,move|s,cx|s.open_reference(Surface::Bar,id,cx)),
            b.item(68921,tr("从书签栏移除"),Glyph::Close.into(),true,None,move|s,cx|{s.apply_reference(Surface::Bar,Command::Remove(id),cx);}),
            b.item(68922,tr("前移"),Glyph::Back.into(),index>0,None,move|s,cx|{s.apply_reference(Surface::Bar,Command::Shift{id,down:false},cx);}),
            b.item(68923,tr("后移"),Glyph::Forward.into(),index+1<pins.len(),None,move|s,cx|{s.apply_reference(Surface::Bar,Command::Shift{id,down:true},cx);})]
    }
    fn main_bookmark_folder_context_items(&self, b: &mut Commands, cx: &App) -> Vec<Item> {
        use crate::settings_tab::bookmarks::{FolderAction, Folders};
        let state = self.preferences.read(cx);
        let folders = Folders::read(&state.prefs);
        let Some((id, name)) = self.functionality.bookmark_folder_context
            .and_then(|id| folders.names.get(&id).map(|name| (id, name))) else { return Vec::new(); };
        let writable = state.sidebar_writable();
        vec![Item::heading(name.clone()),
            b.item(68924, fm_settings::localization::tr("重命名文件夹"), Glyph::Rename.into(), writable, None,
                move |host, cx| host.begin_bookmark_folder_editor(FolderAction::Rename(id), cx)),
            b.item(68925, fm_settings::localization::tr("删除书签文件夹"), Glyph::Recycle.into(), writable, None,
                move |host, cx| host.remove_bookmark_folder(id, cx))]
    }

    fn main_bookmark_bar_items(&self, b: &mut Commands, cx: &App) -> Vec<Item> {
        let writable = self.preferences.read(cx).sidebar_writable();
        let mut items = Vec::new();
        if self.bookmark_bar_has_selection() {
            items.push(b.item(68914, fm_settings::localization::tr("移除选中书签"), Glyph::Close.into(), writable,
                None, |host, cx| host.remove_bookmark_bar_selection(cx)));
            items.push(Item::separator());
        }
        items.extend([
            b.item(68910, fm_settings::localization::tr("添加当前目录"), Glyph::Pin.into(),
                writable && self.current_bookmark_directory().is_some(), None,
                |host, cx| host.bookmark_current(cx)),
            b.item(68915, fm_settings::localization::tr("添加书签…"), Glyph::Add.into(), writable, None,
                |host, cx| host.open_bookmark_editor(None, cx)),
            b.item(68913, fm_settings::localization::tr("新建书签文件夹"), Glyph::NewFolder.into(), writable, None,
                  |host, cx| host.begin_bookmark_folder_editor(crate::settings_tab::bookmarks::FolderAction::Create(None), cx)),
            b.item(68911, "管理书签", Icon::Bookmark, true, None,
                |host, cx| host.open_bookmark_management(cx)),
            b.item(68912, tr("隐藏书签栏"), Glyph::Hidden.into(), writable, None, |host, cx| {
                host.preferences.update(cx, |state, cx| state.change(|prefs| prefs.bookmark_bar_visible = false, cx));
            }),
        ]);
        items
    }

    fn main_bookmark_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        // Migration nodes keep their source identity and ordinal. Labels are not keys.
        fn migrated_items<'a>(state:&'a fm_application::profile_compat::State,
            children:&BTreeMap<Option<&'a str>,Vec<usize>>,parent:Option<&'a str>,b:&mut Commands)->Vec<Item> {
            children.get(&parent).into_iter().flatten().map(|&index| {
                let bookmark=&state.bookmarks[index];
                let node=2_000_000+index as u64;
                if bookmark.is_group() {
                    b.icons.insert(node,Icon::BookmarkFolder);
                    Item::submenu(node,bookmark.label.clone(),migrated_items(state,children,Some(&bookmark.legacy_id),b))
                } else {
                    let id=bookmark.legacy_id.clone();
                    let label=if bookmark.needs_confirmation() {
                        fm_settings::localization::format("{} \u{b7} \u{5f85}\u{786e}\u{8ba4}", &[("0",bookmark.label.clone())])
                    } else {bookmark.label.clone()};
                    b.item(node,label,Icon::File{name:"",directory:bookmark.is_directory},!bookmark.needs_confirmation(),None,
                        move|s,cx|s.compat_bookmark_action(id.clone(),cx))
                }
            }).collect()
        }
        let prefs = &self.preferences.read(cx).prefs;
        let folders = crate::settings_tab::bookmarks::Folders::read(prefs);
        let mut rows = Vec::new();
        use crate::settings_tab::bookmarks::FolderItem;
        let bar = prefs.navigation.references(fm_settings::bookmarks::Surface::Bar);
        for item in folders.items(None, bar) {
            let pin = match item {
                FolderItem::Folder(id, name) => {
                    rows.push(Self::bookmark_folder_menu_item(id, name, &folders, bar, "bookmark-menu", b));
                    continue;
                }
                FolderItem::Bookmark(pin) => pin,
            };
            let id=pin.id;
            let node=(1u64<<44)+70_000_000+id*4;
            let icon = if pin.website().is_some() { Glyph::Globe.into() } else { Icon::File { name: "", directory: true } };
            rows.push(b.item(node,crate::known_folder_labels::pin_caption(pin).to_owned(),icon,pin.unavailable.is_none(),None,
                move|s,cx|s.open_reference(fm_settings::bookmarks::Surface::Bar,id,cx)));
            // One visible row per bookmark. Secondary actions never crowd the list.
            let owner=b.owner;
            b.actions.insert(node+1,Rc::new(move|s,cx|{
                if s.tabs[s.active].session.id!=owner{return;}
                s.functionality.bookmark_context=Some(id);
                let anchor=s.approved_chrome.anchors.get("bookmark-menu").copied();
                if let Some(anchor)=anchor{s.approved_chrome.anchors.insert("bookmark-item-menu",anchor);}
                s.refresh_main_menu("bookmark-item-menu",cx);
            }));
        }
        if let Some(state)=&self.profile_compat.state {
            let mut children:BTreeMap<Option<&str>,Vec<usize>>=BTreeMap::new();
            for (index,bookmark) in state.bookmarks.iter().enumerate() {
                children.entry(bookmark.parent.as_deref()).or_default().push(index);
            }
            for indexes in children.values_mut() {indexes.sort_by_key(|&index|state.bookmarks[index].ordinal);}
            let migrated=migrated_items(state,&children,None,b);
            if !rows.is_empty() && !migrated.is_empty() {rows.push(Item::separator());}
            rows.extend(migrated);
        }
        if !rows.is_empty() {rows.push(Item::separator());}
        rows.push(b.item(68910,fm_settings::localization::tr("添加当前目录"),Glyph::Pin.into(),self.chrome_action_enabled("pin-current",cx),None,
            |s,cx|s.bookmark_current(cx)));
        rows.push(b.item(68912, fm_settings::localization::tr("添加书签…"), Glyph::Add.into(),
            self.preferences.read(cx).sidebar_writable(), None, |host, cx| host.open_bookmark_editor(None, cx)));
        rows.push(b.item(68911,fm_settings::localization::tr("管理书签"),Icon::Bookmark,true,None,
            |s,cx|s.open_bookmark_management(cx)));
        rows
    }
    fn main_bookmark_folder_items(&self, b: &mut Commands, cx: &App) -> Vec<Item> {
        self.functionality.bookmark_folder_context.map_or_else(Vec::new, |id| self.bookmark_folder_items(id, b, cx))
    }
    fn bookmark_folder_items(&self, folder: u64, b: &mut Commands, cx: &App) -> Vec<Item> {
        let prefs = &self.preferences.read(cx).prefs;
        let folders = crate::settings_tab::bookmarks::Folders::read(prefs);
        Self::bookmark_folder_children(folder, &folders, prefs.navigation.references(fm_settings::bookmarks::Surface::Bar),
            "bookmark-folder-menu", b)
    }
    fn bookmark_folder_menu_item(folder: u64, name: &str, folders: &crate::settings_tab::bookmarks::Folders,
        bookmarks: &[fm_settings::Pin], menu_key: &'static str, b: &mut Commands) -> Item {
        let node = 1_200_000 + folder;
        b.icons.insert(node, Icon::BookmarkFolder);
        let owner = b.owner;
        b.actions.insert(bookmark_folder_context_node(folder), Rc::new(move |host, cx| {
            if host.tabs[host.active].session.id != owner { return; }
            if let Some(anchor) = host.approved_chrome.anchors.get(menu_key).copied() {
                host.open_bookmark_folder_context(folder, anchor, cx);
            }
        }));
        Item::submenu(node, name, Self::bookmark_folder_children(folder, folders, bookmarks, menu_key, b))
    }

    fn bookmark_folder_children(folder: u64, folders: &crate::settings_tab::bookmarks::Folders,
        bookmarks: &[fm_settings::Pin], menu_key: &'static str, b: &mut Commands) -> Vec<Item> {
        use fm_settings::bookmarks::Surface;
        let mut rows = Vec::new();
        use crate::settings_tab::bookmarks::FolderItem;
        for item in folders.items(Some(folder), bookmarks) {
            let pin = match item {
                FolderItem::Folder(id, name) => {
                    rows.push(Self::bookmark_folder_menu_item(id, name, folders, bookmarks, menu_key, b));
                    continue;
                }
                FolderItem::Bookmark(pin) => pin,
            };
            let id = pin.id;
            let node = (1u64 << 44) + 70_000_000 + id * 4;
            rows.push(b.item(node, crate::known_folder_labels::pin_caption(&pin).to_owned(), Icon::File { name: "", directory: true },
                pin.unavailable.is_none(), None, move |host, cx| host.open_reference(Surface::Bar, id, cx)));
            let owner = b.owner;
            b.actions.insert(node + 1, Rc::new(move |host, cx| {
                if host.tabs[host.active].session.id != owner { return; }
                host.functionality.bookmark_context = Some(id);
                if let Some(anchor) = host.approved_chrome.anchors.get("bookmark-folder-menu").copied()
                    .or_else(|| host.approved_chrome.anchors.get("bookmark-menu").copied()) {
                    host.approved_chrome.anchors.insert("bookmark-item-menu", anchor);
                }
                host.refresh_main_menu("bookmark-item-menu", cx);
            }));
        }
        if rows.is_empty() {
            rows.push(Item::command(bookmark_empty_folder_node(folder), fm_settings::localization::tr("空书签文件夹"))
                .enabled(false));
        }
        rows
    }
    fn main_size_items(&self,b:&mut Commands)->Vec<Item> {
        let bound=self.size_binding(self.tabs[self.active].session.id);
        let folder=self.tabs[self.active].view.as_ref().and_then(|v|v.primary.as_ref()).is_some_and(|(_,e)|e.is_dir&&!e.is_link);
        let count=self.tabs[self.active].view.as_ref().map_or(0,|v|v.selected);
        vec![
            b.item(56000,fm_settings::localization::tr("统计当前目录大小"),Icon::FolderSize,bound.is_some(),None,|s,cx|s.measure_current_folder(cx)),
            b.item(56003,fm_settings::localization::tr("统计选中文件夹大小"),Icon::FolderSize,bound.is_some()&&folder,None,|s,cx|s.measure_primary_folder(cx)),
            b.item(56001,fm_settings::localization::tr("批量统计选中目录"),Icon::FolderSize,bound.is_some()&&(1..=64).contains(&count),None,|s,cx|s.measure_selected_folders(cx)),
            b.item(56002,fm_settings::localization::tr("取消统计"),Glyph::Stop.into(),bound.is_some(),None,|s,cx|{
                let session=s.tabs[s.active].session.id;s.functionality.size_intents.insert(session,next());
                s.cancel_folder_sizes(cx);
            }),
        ]
    }
    fn main_more_items(&self,b:&mut Commands,cx:&App)->Vec<Item> {
        let mut rows=Vec::new();
        rows.push(b.item(68658, fm_settings::localization::tr("commands.title"), Glyph::Search.into(),
            true, None, |s, cx| s.queue_main_menu("command-palette", cx)).shortcut("Ctrl+Shift+P"));
        // A visible public command for the verified current directory also supports
        // keyboard/assistive clients whose provider has no ShowContextMenu support.
        let owner_directory=self.tabs.get(self.active)
            .filter(|tab|tab.kind==TabKind::Directory&&!tab.sleeping&&!tab.unavailable)
            .and_then(|tab|tab.root_file.clone());
        if let Some(directory) = &owner_directory {
            let root = directory.path.clone();
            rows.push(b.item(68672, tr("磁盘空间分析"), Glyph::SpaceMap.into(), true, None,
                move |s, cx| s.analyze_space(root.clone(), cx)));
        }
        rows.push(b.item(68657,fm_settings::localization::tr("当前目录占用"),Glyph::FolderSize.into(),owner_directory.is_some(),None,move|s,cx|{
            if let Some(directory)=&owner_directory{s.open_lock_owners(vec![directory.clone()],cx);}
        }));
        // Capture this pane's actual local root when the visible menu is built.
        // This command performs a read-only handle query across the captured local volume.
        let owner_root=(self.tabs[self.active].kind==TabKind::Directory).then(||self.tabs[self.active].session.directory.ancestors().last())
            .flatten().filter(|root|chrome_ui::drive_identity::root_letter(root).is_some())
            .and_then(|root|crate::host_lock_owners::drive_query_path(root).ok());
        rows.push(b.item(68656,fm_settings::localization::tr("磁盘谁在占用"),Glyph::LockOwners.into(),owner_root.is_some(),None,move|s,cx|{
            if let Some(root)=&owner_root{s.open_drive_lock_owners(root.clone(),cx);}
        }));
        #[cfg(windows)]
        {
            if fm_platform_windows::elevation::is_elevated() {
                rows.push(
                    Item::command(68670, tr("当前已以管理员身份运行"))
                        .enabled(false),
                );
                b.icons.insert(68670, Glyph::Info.into());
            } else {
                rows.push(b.item(
                    68670,
                    tr("以管理员身份重启"),
                    Glyph::Info.into(),
                    true,
                    None,
                    |s, cx| s.relaunch_as_administrator(cx),
                ));
            }
        }
        rows.push(b.item(
            68671,
            if crate::debug_console::is_debug_mode() {
                tr("诊断与调试台（记录中）")
            } else {
                tr("诊断与调试台")
            },
            Glyph::History.into(),
            true,
            None,
            |s, cx| s.open_diagnostics_console(cx),
        ));
        let plan=self.functionality.toolbar.borrow().clone();
        let keys=&plan.overflow;
        let has_toolbar_command=|key:&str|plan.primary.iter().chain(&plan.overflow).any(|item|item==key);
        if !keys.is_empty() { rows.push(Item::separator()); }
        if keys.iter().any(|key| key == crate::alphabet_rail::TOOLBAR_KEY) {
            rows.push(b.item(7_101_109, fm_settings::localization::tr("字母定位"),
                Glyph::Sort.into(), self.alphabet_eligible(cx), None, Self::toggle_alphabet_grid));
        }
        for key in keys.iter().filter_map(|key|chrome_ui::toolbar_plan::overflow_key(key)) {
            let spec=ui_catalog::from_action_key(key).unwrap().spec();
            let item=self.preview_toolbar(cx).item(key);
            if !item.visible {continue;}
            let label=if key=="folder-size-menu" {self.folder_size_toggle_label()}else{item.accessible_text(spec.label).to_owned()};
            rows.push(b.item(button_ids::node(key),label,match key {
                "new-file-window"=>Icon::NewWindow,"split-workspace"=>Icon::SplitVertical,
                "folder-size-menu"=>Icon::FolderSize,"collection"=>Icon::Collection,"preview-pane"=>Icon::RightPane,
                _=>spec.icon.unwrap_or(Glyph::Folder).into(),
            },
                self.chrome_action_enabled(key,cx),(key=="folder-size-menu").then_some(self.functionality.auto_sizes),move|s,cx|{
                    if s.chrome_action_enabled(key,cx) {s.toolbar_item_command(key,true,cx);}
                }));
        }
        if !rows.is_empty() {rows.push(Item::separator());}
        let count=self.tabs[self.active].view.as_ref().map_or(0,|v|v.selected);
        let sizes=self.main_size_items(b);
        rows.push(Item::submenu(68603,fm_settings::localization::tr("文件夹大小"),sizes));
        rows.push(b.item(68604,fm_settings::localization::tr("递归与筛选工具"),Icon::Tree,self.tabs[self.active].kind==TabKind::Directory,Some(self.tree_tools),|s,cx|{
            s.tree_tools=!s.tree_tools;cx.notify();
        }));
        b.icons.insert(68606,Icon::Bookmark);
        if !self.bookmark_strip_visible(cx) {
            let bookmarks = self.main_bookmark_items(b,cx);
            rows.push(Item::submenu(68606,fm_settings::localization::tr("所有书签"),bookmarks));
        }
        rows.push(b.item(68605,fm_settings::localization::tr("显示书签栏"),Icon::Bookmark,true,Some(self.preferences.read(cx).prefs.bookmark_bar_visible),|s,cx|{
            s.preferences.update(cx,|state,cx|state.change(|p|p.bookmark_bar_visible=!p.bookmark_bar_visible,cx));
        }));
        rows.push(Item::separator());
        for (i,key,command) in [
            (0,"system-open",SystemCommand::Open),(1,"system-open-with",SystemCommand::OpenWith),
            (2,"system-reveal",SystemCommand::Reveal),(3,"system-properties",SystemCommand::Properties),
            (4,"system-copy-path",SystemCommand::CopyPath),(5,"system-explorer",SystemCommand::Explorer),
            (6,"system-terminal",SystemCommand::Terminal),
        ] {
            let spec=ui_catalog::from_action_key(key).unwrap().spec();
            rows.push(b.item(68620+i,spec.label,spec.icon.unwrap_or(Glyph::Folder).into(),
                self.chrome_action_enabled(key,cx),None,move|s,cx|{
                    if s.chrome_action_enabled(key,cx) {s.system_command(command,CommandOrigin::Menu,None,cx);}
                }));
        }
        rows.push(b.item(68640,fm_settings::localization::tr("独立预览"),Icon::RightPane,self.tabs[self.active].primary.is_some(),None,|s,cx|s.preview_popup(cx)));
        rows.push(b.item(68641,fm_settings::localization::tr("批量重命名"),Glyph::Rename.into(),count>0,None,|s,cx|{
            s.selected_command(FileCommand::BatchRename{rule:RenameRule::default(),targets:Vec::new()},CommandOrigin::Menu,cx);
        }));
        rows.push(Item::separator());
        rows.push(b.item(68650,fm_settings::localization::tr("操作历史"),Glyph::History.into(),true,Some(self.show_history),|s,cx|{
            s.toggle_operation_details(cx);
        }));
        rows.push(b.item(68651,fm_settings::localization::tr("休眠当前标签页"),Glyph::Theme.into(),self.tabs[self.active].kind==TabKind::Directory,None,|s,cx|s.sleep_active_tab(cx)));
        rows.push(b.item(68652,fm_settings::localization::tr("重新打开关闭的标签页"),Glyph::History.into(),self.can_reopen_closed_tab(),None,|s,cx|s.reopen_closed_tab(cx)));
        let history=self.operations.read(cx);
        rows.push(b.item(68654,fm_settings::localization::tr("撤销"),Glyph::Undo.into(),self.recent_undo_action(cx).is_some(),None,|s,cx|s.undo_recent(cx)));
        rows.push(b.item(68655,fm_settings::localization::tr("重做"),Glyph::Redo.into(),history.history.as_ref().and_then(|h|operation_history::redo_target(h,history.busy)).is_some(),None,|s,cx|s.operations.update(cx,|h,cx|h.history_command(FileCommand::Redo,cx))));
        let tabs=vec![
            b.item(68660,fm_settings::localization::tr("移到另一个窗口"),Glyph::Move.into(),true,None,|s,cx|s.transfer_active_to_other_window(cx)),
            b.item(68661,fm_settings::localization::tr("标签左移"),Glyph::Back.into(),self.active>0,None,|s,cx|s.shift_tab(false,cx)),
            b.item(68662,fm_settings::localization::tr("标签右移"),Glyph::Forward.into(),self.active+1<self.tabs.len(),None,|s,cx|s.shift_tab(true,cx)),
            b.item(68663,fm_settings::localization::tr("关闭标签"),Glyph::Close.into(),true,None,|s,cx|s.close_active_tab(cx)),
        ];
        rows.push(Item::submenu(68659,fm_settings::localization::tr("标签页"),tabs));
        if !has_toolbar_command("new-file-window") {
            rows.push(b.item(68664,fm_settings::localization::tr("新建窗口"),Icon::SinglePane,true,None,|s,cx|workspace_host::open_from_browser(s,false,cx)));
        }
        if !has_toolbar_command("settings") {
            rows.push(b.item(68653,fm_settings::localization::tr("设置"),Glyph::Settings.into(),true,None,|s,cx|s.open_settings(cx)));
        }
        rows
    }
}
fn main_sort_node(column:fm_query::ordering::SortColumn)->u64{
    use fm_query::ordering::SortColumn::*;
    match column{Name=>68500,Size=>68501,Modified=>68502,Type=>68503,Created=>68504,Tags=>68505,
        Extension=>68506,Attributes=>68507,Accessed=>68508,Location=>68509,FullPath=>68512,Priority=>68513}
}

#[cfg(test)]
mod view_art_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn view_choices_have_distinct_art_even_before_selection() {
        let mut seen = std::collections::BTreeSet::new();
        let views = [
            Glyph::View, Glyph::List, Glyph::Details, Glyph::Tree, Glyph::TypeCards,
            THUMBNAIL_PARENT, Glyph::IconScale, Glyph::ListScale,
        ];
        for glyph in views.into_iter()
            .chain(THUMBNAIL_OPTIONS.map(|(_, _, _, glyph)| glyph))
            .chain(IconSize::ALL.map(tile_size_glyph))
            .chain(LIST_SCALES.map(|(_, glyph)| glyph))
        {
            assert!(seen.insert(Glyph::asset(glyph.path()).unwrap()), "{glyph:?}");
        }
    }
}
