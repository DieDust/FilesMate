//! Context-specific commands retain captured targets and existing admission paths.
pub(crate) mod policy;
mod tab_menu;
use crate::*;
use crate::ui_catalog::Glyph;
use fm_settings::sidebar::Group;
use chrome_ui::{
    Icon,
    model::{Item, Model},
};
use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

#[derive(Default)]
pub(crate) struct Menu {
    items: Vec<Item>,
    icons: BTreeMap<u64, Icon>,
    commands: BTreeMap<u64, semantic::Command>,
}
impl Menu {
    pub(crate) fn add(
        &mut self,
        id: u64,
        label: &str,
        icon: Icon,
        enabled: bool,
        run: impl Fn(&mut Browser, &mut Context<Browser>) + 'static,
    ) {
        self.items.push(Item::command(id, label).enabled(enabled));
        self.icons.insert(id, icon);
        self.commands.insert(id, Rc::new(run));
    }
    pub(crate) fn shortcut(&mut self, text: &str) {
        if let Some(item) = self.items.last_mut() {
            item.shortcut = Some(text.to_owned());
        }
    }
    pub(crate) fn separator(&mut self) {
        self.items.push(Item::separator());
    }
    pub(crate) fn submenu(&mut self, id: u64, label: &str, icon: Icon, child: Menu) {
        if child.items.is_empty() { return; }
        self.items.push(Item::submenu(id, label, child.items));
        self.icons.insert(id, icon);
        self.icons.extend(child.icons);
        self.commands.extend(child.commands);
    }
    pub(crate) fn sidebar_groups(&mut self, host: &Browser, current: Option<Group>, cx: &App) {
        use fm_settings::localization::tr;
        if !host.is_primary { return; }
        let prefs = host.preferences.read(cx);
        let enabled = prefs.sidebar_writable();
        let mut show = Menu::default();
        for &group in &prefs.prefs.sidebar.order {
            if !prefs.prefs.sidebar.hidden.contains(&group)
                || (group == Group::Devices && !prefs.prefs.transfer.enabled) {
                continue;
            }
            let (name, icon) = match group {
                Group::Pins => ("已固定", Glyph::Pin.into()),
                Group::Drives => ("驱动器", Icon::SidebarDrive(None)),
                Group::Tags => ("标签", Icon::Tag),
                Group::Cloud => ("云盘", Icon::Cloud),
                Group::Devices => ("附近与远程", Glyph::Devices.into()),
                Group::Tools => ("系统工具", Icon::Tools),
            };
            show.add(62982 + group as u64, tr(name), icon, enabled,
                move |s, cx| s.set_sidebar_hidden(group, false, cx));
        }
        if current.is_none() && show.items.is_empty() { return; }
        self.separator();
        if let Some(group) = current {
            self.add(62980, tr("sidebar.group.hide"), Glyph::Hidden.into(), enabled,
                move |s, cx| s.set_sidebar_hidden(group, true, cx));
        }
        self.submenu(62981, tr("sidebar.group.show"), Glyph::View.into(), show);
    }

    pub(crate) fn append_to(self, items: &mut Vec<Item>, icons: &mut BTreeMap<u64, Icon>,
        commands: &mut BTreeMap<u64, semantic::Command>) {
        items.extend(self.items);
        icons.extend(self.icons);
        commands.extend(self.commands);
    }

    pub(crate) fn open(
        self,
        s: &mut Browser,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Browser>,
    ) {
        s.open_chrome_menu(
            Model::plain(self.items),
            self.icons,
            self.commands,
            anchor,
            w,
            cx,
        );
    }
}
fn inspect_directory(path: PathBuf) -> Option<LocatedFile> {
    let entry = fm_platform_windows::inspect(&path).ok()?;
    entry.is_dir.then_some(entry.file)
}
impl Browser {
    pub(crate) fn tag_sidebar_context(&mut self, in_sidebar: bool, tag: Option<i64>, anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        use fm_settings::localization::tr;
        let mut menu = Menu::default();
        if let Some(id) = tag {
            menu.add(56671, tr("显示该标签的文件"), Icon::Tag, true, move |host, cx| host.open_tag_results(id, cx));
            menu.add(56672, tr("编辑标签"), Glyph::Rename.into(), true, move |host, cx| host.open_tag_manager(Some(id), cx));
            let visible = self.tag_sidebar_visible(id, cx);
            let visibility = if visible { tr("从侧栏隐藏") } else { tr("在侧栏显示") };
            menu.add(56680, visibility, Glyph::Hidden.into(), self.preferences.read(cx).sidebar_writable(),
                move |host, cx| host.set_tag_sidebar_visible(id, !visible, cx));
            if let Some(revision) = self.tag_removal_revision(id) {
                menu.add(56677, tr("删除标签"), Glyph::Recycle.into(), true,
                    move |host, cx| host.delete_catalog_tags(vec![id], revision, cx));
            }
            menu.separator();
        }
        menu.add(56673, tr("管理标签"), Glyph::Settings.into(), true, |host, cx| host.open_tag_manager(None, cx));
        if in_sidebar { menu.sidebar_groups(self, Some(Group::Tags), cx); }
        menu.open(self, anchor, w, cx);
    }

    pub(crate) fn tag_file_context(&mut self, file: LocatedFile, revision: u64,
        anchor: Point<Pixels>, w: &mut Window, cx: &mut Context<Self>) {
        let files = self.tag_result_files(&file);
        let multiple = files.len() > 1;
        let is_single_file = !multiple && !file.path.is_dir();
        let is_single_zip = is_single_file && crate::archive_extract::is_zip(&file.path);
        let transfer_enabled = self.preferences.read(cx).prefs.transfer.enabled;
        let mut menu = Menu::default();
        if !multiple {
            let preview_file = file.clone();
            menu.add(56673, fm_settings::localization::tr("预览"), Glyph::Preview.into(), true,
                move |host, cx| host.preview_popup_for_file(preview_file.clone(), false, cx));
            for (id, label, glyph, action) in [
                (56674, "打开", Glyph::Open, SystemCommand::Open),
                (56675, "打开所在文件夹", Glyph::Folder, SystemCommand::Reveal),
            ] {
                let target = file.clone();
                menu.add(id, fm_settings::localization::tr(label), glyph.into(), true,
                    move |host, cx| host.tag_result_action(target.clone(), revision, action.clone(), cx));
            }
        }
        let copy_files = files.clone();
        menu.add(56676, fm_settings::localization::tr("复制路径"), Glyph::Copy.into(), true,
            move |host, cx| {
                if copy_files.len() == 1 {
                    host.tag_result_action(copy_files[0].clone(), revision, SystemCommand::CopyPath, cx);
                } else {
                    let joined = copy_files.iter().map(|f| f.path.display().to_string()).collect::<Vec<_>>().join("\r\n");
                    cx.write_to_clipboard(ClipboardItem::new_string(joined));
                }
            });
        let collect_files = files.clone();
        menu.add(56677, fm_settings::localization::tr("加入收纳"), Icon::Collection, true,
            move |host, cx| host.collect_located_files(collect_files.clone(), cx));
        if transfer_enabled && !files.is_empty() {
            let send_paths: Vec<PathBuf> = files.iter().map(|f| f.path.clone()).collect();
            menu.add(56678, crate::transfer_ui::l10n("快速传送…", "快速傳送…", "Quick Transfer…", "クイック転送…"), Glyph::QuickSend.into(), true,
                move |host, cx| host.open_quick_send(send_paths.clone(), cx));
        }
        if is_single_zip {
            let zip_path = file.path.clone();
            menu.add(56680, crate::transfer_ui::l10n("解压到同名文件夹", "解壓到同名資料夾", "Extract to Subfolder", "同名フォルダーへ展開"), Glyph::ExtractFolder.into(), true,
                move |host, cx| host.run_zip_extract(zip_path.clone(), crate::archive_extract::ExtractMode::IntoSubfolder, cx));
        }
        if is_single_file {
            let hash_path = file.path.clone();
            menu.add(56681, crate::transfer_ui::l10n("计算校验值…", "計算校驗值…", "Verify Checksum…", "チェックサムを計算…"), Glyph::Checksum.into(), true,
                move |host, cx| {
                    let path = hash_path.clone();
                    let theme = host.theme.clone();
                    cx.defer(move |cx| crate::file_hash::open_dialog(path, theme, cx));
                });
        }
        menu.separator();
        menu.add(56679, fm_settings::localization::tr("编辑标签"), Icon::Tag, true,
            move |host, cx| host.edit_tagged_files(file.clone(), revision, cx));
        menu.open(self, anchor, w, cx);
    }

    pub(crate) fn sidebar_item_context(
        &mut self,
        group: Option<Group>,
        label: &str,
        run: semantic::Command,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        menu.add(
            56640,
            &fm_settings::localization::format("打开：{label}", &[("label", label.to_owned())]),
            Glyph::Open.into(),
            true,
            move |s, cx| run(s, cx),
        );
        menu.sidebar_groups(self, group, cx);
        menu.separator();
        menu.add(
            56604,
            fm_settings::localization::tr("侧栏与导航设置…"),
            Glyph::Settings.into(),
            true,
            |s, cx| {
                s.open_settings_category(crate::settings_tab::category::Category::General.index(), cx);
            },
        );
        menu.open(self, anchor, w, cx);
    }
    pub(crate) fn sidebar_drive_context(&mut self,in_sidebar:bool,label:&str,path:PathBuf,run:semantic::Command,anchor:Point<Pixels>,w:&mut Window,cx:&mut Context<Self>){
        let target=crate::host_lock_owners::drive_query_path(&path);
        let mut menu=Menu::default();
        let title=fm_settings::localization::format("打开“{label}”", &[("label",label.to_owned())]);
        menu.add(56640,&title,Glyph::Open.into(),true,move|s,cx|run(s,cx));
        let drive=path.clone();
        menu.add(56643,fm_settings::localization::tr("磁盘空间分析"),Glyph::SpaceMap.into(),true,move|s,cx|s.analyze_space(drive.clone(),cx));
        menu.add(56641,fm_settings::localization::tr("谁在占用"),Glyph::Info.into(),true,move|s,cx|match &target{Ok(path)=>s.open_drive_lock_owners(path.clone(),cx),Err(e)=>s.operation_error(e.clone(),cx)});
        if let Some(target) = self.drive_eject_target(&path) {
            menu.add(56642, fm_settings::localization::tr("drive.eject"), Glyph::Up.into(), true,
                move |s, cx| s.eject_drive(path.clone(), target.clone(), cx));
        }
        if in_sidebar { menu.sidebar_groups(self, Some(Group::Drives), cx); }
        menu.separator();
        menu.add(56604,fm_settings::localization::tr("侧栏与导航设置…"),Glyph::Settings.into(),true,|s,cx|s.open_settings_category(crate::settings_tab::category::Category::General.index(),cx));
        menu.open(self,anchor,w,cx);
    }
    pub(crate) fn toolbar_context(
        &mut self,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        menu.add(
            56600,
            fm_settings::localization::tr("自定义工具栏…"),
            Icon::Tools,
            true,
            |s, cx| {
                s.begin_toolbar_edit(cx);
            },
        );
        menu.open(self, anchor, w, cx);
    }
    pub(crate) fn sidebar_context(
        &mut self,
        group: Option<Group>,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        menu.add(
            56601,
            fm_settings::localization::tr("固定当前文件夹"),
            Glyph::Pin.into(),
            self.workspace_tools_enabled(),
            |s, cx| s.pin_current(cx),
        );
        menu.add(
            56602,
            fm_settings::localization::tr("展开所有分组"),
            Glyph::ChevronDown.into(),
            true,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.sidebar.collapsed.clear(), cx)
                })
            },
        );
        menu.add(
            56603,
            fm_settings::localization::tr("折叠所有分组"),
            Glyph::ChevronRight.into(),
            true,
            |s, cx| {
                s.preferences.update(cx, |state, cx| {
                    state.change(
                        |p| {
                            p.sidebar.collapsed =
                                fm_settings::sidebar::Group::ALL.into_iter().collect()
                        },
                        cx,
                    )
                })
            },
        );
        menu.sidebar_groups(self, group, cx);
        menu.separator();
        menu.add(
            56604,
            fm_settings::localization::tr("侧栏与导航设置…"),
            Glyph::Settings.into(),
            true,
            |s, cx| {
                s.open_settings_category(crate::settings_tab::category::Category::General.index(), cx);
            },
        );
        menu.open(self, anchor, w, cx);
    }



    pub(crate) fn address_context(
        &mut self,
        anchor: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut menu = Menu::default();
        let tab = &self.tabs[self.active];
        let session = tab.session.id;
        let path = self.address_directory(cx);
        let directory = matches!(tab.kind, TabKind::Directory | TabKind::Space) && path.is_absolute() && !tab.unavailable && !tab.relocating;
        let copy = path.clone();
        menu.add(
            56620,
            fm_settings::localization::tr("复制路径"),
            Glyph::Link.into(),
            directory,
            move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    copy.to_string_lossy().into_owned(),
                ))
            },
        );
        menu.add(
            56621,
            fm_settings::localization::tr("编辑路径"),
            Glyph::Rename.into(),
            tab.kind.has_address(),
            move |s, cx| {
                if s.tabs[s.active].session.id == session {
                    s.functionality.focus_path = true;
                    cx.notify();
                }
            },
        );
        menu.separator();
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        let probe_path = text.as_deref().and_then(policy::clipboard_path);
        let validated = Rc::new(RefCell::new(None::<LocatedFile>));
        let ready = validated.clone();
        let original_text = text.clone();
        let origin = path.clone();
        // i18n-key: 粘贴并转向
        menu.add(
            56623,
            fm_settings::localization::tr("粘贴并转向"),
            Glyph::Paste.into(),
            false,
            move |s, cx| {
                let Some(file) = ready.borrow().clone() else {
                    return;
                };
                if !s.address_context_matches(session, &origin, cx)
                    || cx.read_from_clipboard().and_then(|item| item.text()) != original_text
                {
                    return;
                }
                let expected = file.clone();
                let probe = cx
                    .background_executor()
                    .spawn(async move { inspect_directory(file.path) });
                let origin = origin.clone();
                let original_text = original_text.clone();
                cx.spawn(async move |host, cx| {
                    let result = probe.await;
                    let _ = host.update(cx, |s, cx| {
                        if !s.address_context_matches(session, &origin, cx)
                            || cx.read_from_clipboard().and_then(|item| item.text())
                                != original_text
                        {
                            return;
                        }
                        if let Some(file) = result.filter(|file| file.id == expected.id) {
                            s.route_verified_directory(
                                s.active, file, Some(fm_settings::workspace_policy::OpenTarget::CurrentTab), cx,
                            );
                        }
                    });
                })
                .detach();
            },
        );
        menu.open(self, anchor, w, cx);
        let Some(popup) = self.current_chrome_menu().filter(|_| directory) else {
            return;
        };
        let Some(probe_path) = probe_path else {
            return;
        };
        let popup_id = popup.entity_id();
        let probe = cx
            .background_executor()
            .spawn(async move { inspect_directory(probe_path) });
        cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |s, cx| {
                if !s.address_context_matches(session, &path, cx)
                    || cx.read_from_clipboard().and_then(|item| item.text()) != text
                {
                    return;
                }
                let Some(popup) = s
                    .current_chrome_menu()
                    .filter(|p| p.entity_id() == popup_id)
                else {
                    return;
                };
                let enabled = result.is_some();
                *validated.borrow_mut() = result;
                popup.update(cx, |menu, cx| {
                    if let Some(item) = menu.model.items.iter_mut().find(|item| item.id == 56623) {
                        item.enabled = enabled;
                    }
                    cx.notify();
                });
                s.accessibility_epoch += 1;
                cx.notify();
            });
        })
        .detach();
    }
    fn address_context_matches(&self, session: u64, path: &std::path::Path, cx: &App) -> bool {
        self.session_closing.is_none()
            && self.tabs.get(self.active).is_some_and(|tab| {
                tab.session.id == session
                    && matches!(tab.kind, TabKind::Directory | TabKind::Space)
                    && self.address_directory(cx) == path
                    && !tab.unavailable
                    && !tab.relocating
            })
    }
}
