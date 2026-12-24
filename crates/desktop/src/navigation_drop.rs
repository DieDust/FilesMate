//! Reference-only navigation plans. Filesystem identity/type admission remains
//! in host_collection::drag before these pure, atomic UI/settings plans run.
use crate::*;

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum TabTarget { Existing(u64), New(LocatedFile) }
pub(crate) fn tab_plan(files:&[LocatedFile],existing:&[(u64,Option<LocatedFile>)])->Result<Vec<TabTarget>,String> {
    if files.is_empty() || files.len()>DIRECTORY_OPERATION_LIMIT {
        return Err(fm_settings::localization::tr("拖放需要 1–1024 项；未新增标签").into());
    }
    let mut seen=Vec::new();let mut plan=Vec::new();let mut added=0;
    for file in files {
        fm_contracts::valid_saved_location(file)?;
        if seen.contains(&file.id) {continue;}
        seen.push(file.id);
        if let Some((session,_))=existing.iter().find(|(_,bound)|bound.as_ref().is_some_and(|f|f.id==file.id)) {
            plan.push(TabTarget::Existing(*session));
        } else {added+=1;plan.push(TabTarget::New(file.clone()));}
    }
    if existing.len().saturating_add(added)>fm_settings::TAB_LIMIT {
        return Err(fm_settings::localization::tr("标签数量将超过上限；未新增部分标签").into());
    }
    Ok(plan)
}

/// Ready is reserved for a current same-surface reorder, not an unverified path.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ReferenceDropPreview { Rejected, Pending, Ready }
pub(crate) fn reference_target_open(original:&fm_settings::Preferences,surface:fm_settings::bookmarks::Surface,
    before:Option<u64>,writable:bool,busy:bool)->bool {
    writable && !busy && before.is_none_or(|id|original.navigation.references(surface).iter().any(|pin|pin.id==id))
}
use crate::settings_tab::bookmarks::{BookmarkKey, Folders};
use fm_settings::bookmarks::Surface;

/// The bar uses the mixed order of bookmarks and logical folders, including
/// siblings beyond the visible width. The sidebar only has directory pins.
#[derive(Clone, Copy)]
pub(crate) enum ReferenceDropTarget {
    Sidebar(Option<u64>),
    Bar(Option<(BookmarkKey, bool)>),
    Folder(u64),
}

impl ReferenceDropTarget {
    pub(crate) fn surface(self) -> Surface {
        match self {
            Self::Sidebar(_) => Surface::Sidebar,
            Self::Bar(_) | Self::Folder(_) => Surface::Bar,
        }
    }

    pub(crate) fn exists(self, prefs: &fm_settings::Preferences) -> bool {
        match self {
            Self::Sidebar(before) => reference_target_open(prefs, Surface::Sidebar, before, true, false),
            Self::Bar(None) => true,
            Self::Bar(Some((key, _))) => Folders::read(prefs)
                .items(None, prefs.navigation.references(Surface::Bar)).iter().any(|item| item.key() == key),
            Self::Folder(id) => Folders::read(prefs).names.contains_key(&id),
        }
    }
}

pub(crate) fn prepare_reference_drop(original: &fm_settings::Preferences, target: ReferenceDropTarget,
    files: &[LocatedFile]) -> Result<(fm_settings::Preferences, Option<u64>), String> {
    if !target.exists(original) {
        return Err(fm_settings::localization::tr("书签目标已移除；未添加引用").into());
    }
    let before = match target { ReferenceDropTarget::Sidebar(before) => before, _ => None };
    let (mut candidate, ids) = prepare_reference_batch(original, target.surface(), files, before)?;
    match target {
        ReferenceDropTarget::Bar(Some(anchor)) => {
            let mut folders = Folders::read(&candidate);
            let sources = ids.iter().copied().filter(|id| folders.location(*id).is_none())
                .map(BookmarkKey::Bookmark).collect::<Vec<_>>();
            if !folders.place_items(None, candidate.navigation.references(Surface::Bar), &sources, Some(anchor)) {
                return Err(fm_settings::localization::tr("书签目标已移除；未添加引用").into());
            }
            folders.write(&mut candidate);
        }
        ReferenceDropTarget::Folder(folder) => {
            let mut folders = Folders::read(&candidate);
            for &id in &ids {
                folders.assign(id, Some(folder))?;
            }
            folders.write(&mut candidate);
        }
        _ => {}
    }
    Ok((candidate, ids.last().copied()))
}

/// Known captured identities use the EXACT atomic commit plan for capacity and
/// deduplication. Path-only/actor-backed payloads are still pending capture and
/// native identity inspection: accept a validation attempt, never paint Ready.
pub(crate) fn reference_incoming_preview(original:&fm_settings::Preferences,surface:fm_settings::bookmarks::Surface,
    before:Option<u64>,count:usize,files:Option<&[LocatedFile]>)->ReferenceDropPreview {
    if count==0 || count>DIRECTORY_OPERATION_LIMIT || !reference_target_open(original,surface,before,true,false) {
        return ReferenceDropPreview::Rejected;
    }
    if let Some(files)=files {
        if files.len()!=count || prepare_references(original,surface,files,before).is_err() {
            return ReferenceDropPreview::Rejected;
        }
    }
    ReferenceDropPreview::Pending
}

pub(crate) fn prepare_pins(original:&fm_settings::Preferences,files:&[LocatedFile],before:Option<u64>)
    ->Result<(fm_settings::Preferences,Option<u64>),String> {
    prepare_references(original,fm_settings::bookmarks::Surface::Sidebar,files,before)
}
pub(crate) fn prepare_references(original:&fm_settings::Preferences,surface:fm_settings::bookmarks::Surface,files:&[LocatedFile],before:Option<u64>)
    ->Result<(fm_settings::Preferences,Option<u64>),String> {
    let (candidate, ids) = prepare_reference_batch(original, surface, files, before)?;
    Ok((candidate, ids.last().copied()))
}

fn prepare_reference_batch(original: &fm_settings::Preferences, surface: Surface, files: &[LocatedFile],
    before: Option<u64>) -> Result<(fm_settings::Preferences, Vec<u64>), String> {
    if files.is_empty() || files.len()>DIRECTORY_OPERATION_LIMIT {
        return Err(fm_settings::localization::tr("拖放需要 1–1024 项；未添加引用").into());
    }
    if before.is_some_and(|id|!original.navigation.references(surface).iter().any(|pin|pin.id==id)) {
        return Err(fm_settings::localization::tr("书签目标已移除；未添加引用").into());
    }
    let mut candidate = original.clone();
    let mut ids = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for directory in files {
        fm_contracts::valid_saved_location(directory)?;
        if !seen.insert(directory.id) { continue; }
        let label=directory.path.file_name().unwrap_or(directory.path.as_os_str())
            .to_string_lossy().chars().filter(|c|!c.is_control()).take(64).collect();
        if let fm_settings::bookmarks::Changed::Selected(id)=candidate.reference_command(surface,
            fm_settings::bookmarks::Command::Add {directory:directory.clone(),label})? {
            ids.push(id);
            if let Some(before)=before {candidate.reference_command(surface,
                fm_settings::bookmarks::Command::MoveBefore {id,before})?;}
        }
    }
    candidate.validate()?;
    Ok((candidate, ids))
}
fn pin_reorder(original:&fm_settings::Preferences,expected:&[fm_settings::Pin],id:u64,before:Option<u64>)
    ->Result<fm_settings::Preferences,String> {
    reference_reorder(original,fm_settings::bookmarks::Surface::Sidebar,expected,id,before)
}
fn reference_reorder(original:&fm_settings::Preferences,surface:fm_settings::bookmarks::Surface,expected:&[fm_settings::Pin],id:u64,before:Option<u64>)
    ->Result<fm_settings::Preferences,String> {
    if !fm_settings::bookmarks::reorder_allowed(surface, surface, expected,
        original.navigation.references(surface), id, before) {
        return Err(fm_settings::localization::tr("固定项已变化；未应用旧拖放顺序").into());
    }
    let mut candidate=original.clone();
    if let Some(before)=before {candidate.reference_command(surface,fm_settings::bookmarks::Command::MoveBefore {id,before})?;}
    else { candidate.reference_command(surface, fm_settings::bookmarks::Command::MoveToEnd(id))?; }
    candidate.validate()?;Ok(candidate)
}

pub(crate) fn drop_reply_current(pending:Option<u64>,drop_pending:bool,request:u64)->bool {
    pending==Some(request) && drop_pending
}
// Layout spacing and motion must share the actual sidebar item's row metrics.
pub(crate) const PIN_ROW_GAP: f32 = 7.;

/// Fractions of one row, including half a gap beyond each outermost tile.
/// The end of a full row and the start of the next share a stable pin ID.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PinGridSlot {
    pub before: Option<u64>,
    pub left: f32,
    pub right: f32,
    pub line: f32,
}

pub(crate) fn pin_grid_slots(
    remaining: &[u64], columns: usize, reordering: bool,
) -> impl Iterator<Item = PinGridSlot> + '_ {
    let columns = columns.max(1);
    let used = remaining.len().min(columns);
    // A pin never drops *into* another pin. Files keep the middle half of
    // each tile as a normal directory destination.
    let reach = if reordering { 0.5 } else { 0.25 };
    let tracks = columns as f32;
    (0..=used).map(move |index| {
        let at = index as f32;
        let start = (at - reach).max(0.);
        // Blank cells in a short last row are all a single append target.
        let end = if index == used { tracks } else { at + reach };
        PinGridSlot {
            before: remaining.get(index).copied(),
            left: start / tracks,
            right: (tracks - end) / tracks,
            line: (at - start) / (end - start),
        }
    })
}
pub(crate) fn pin_row_pitch(t:&ThemeSnapshot)->f32 {
    crate::sidebar::presentation::metrics(t).row+PIN_ROW_GAP
}
pub(crate) fn pin_motion_offset(row_delta:i32,pitch:f32,progress:f32)->f32 {
    row_delta as f32*pitch*(1.-progress)
}

pub(crate) fn pin_shift(before:&[u64],after:&[u64],id:u64)->i32 {
    if before.len()!=after.len() || before.iter().any(|value|!after.contains(value)) {return 0;}
    match (before.iter().position(|value|*value==id),after.iter().position(|value|*value==id)) {
        (Some(from),Some(to))=>from as i32-to as i32,_=>0,
    }
}
impl Browser {
    pub(crate) fn navigation_drop_notice(&mut self,message:String,cx:&mut Context<Self>) {
        self.operation_error(message,cx);
    }
    // Successful reference updates are transient feedback, not operation errors.
    pub(crate) fn navigation_drop_feedback(&mut self,message:String,cx:&mut Context<Self>) {
        let generation=next();
        self.functionality.navigation_drop_notice=Some((generation,message));
        cx.notify();
        // One-shot presentation expiry; not a new polling/wake loop.
        cx.spawn(async move|owner,cx| {
            Timer::after(Duration::from_secs(3)).await;
            let _=owner.update(cx,|s,cx| {
                if s.functionality.navigation_drop_notice.as_ref().is_some_and(|(id,_)|*id==generation) {
                    s.functionality.navigation_drop_notice=None;cx.notify();
                }
            });
        }).detach();
    }
    pub(crate) fn commit_dropped_pins(&mut self,surface:fm_settings::bookmarks::Surface,candidate:fm_settings::Preferences,selected:Option<u64>,cx:&mut Context<Self>)->bool {
        if !self.preferences.read(cx).sidebar_writable() {
            self.navigation_drop_notice(fm_settings::localization::tr("当前配置为只读；未应用固定项").into(),cx);return false;
        }
        let before=self.preferences.read(cx).prefs.navigation.pins.iter().map(|pin|pin.id).collect::<Vec<_>>();
        use crate::settings_tab::bookmarks::FOLDERS;
        let expected=candidate.navigation.clone();let next_id=candidate.bookmark_next_id;
        let membership = candidate.extensions.get(FOLDERS).cloned();
        self.preferences.update(cx,|state,cx|state.change(|p| {
            p.navigation=candidate.navigation;p.bookmark_next_id=next_id;
            if let Some(folders) = &membership { p.extensions.insert(FOLDERS.into(), folders.clone()); }
        },cx));
        let actual=self.preferences.read(cx);
        if actual.prefs.navigation!=expected || actual.prefs.bookmark_next_id!=next_id
            || actual.prefs.extensions.get(FOLDERS) != membership.as_ref() {
            self.navigation_drop_notice(fm_settings::localization::tr("固定项未应用：设置正在处理其他保存事务，请稍后重试").into(),cx);return false;
        }
        self.functionality.bookmark_save_revision=Some(actual.revision);
        let after=actual.prefs.navigation.pins.iter().map(|pin|pin.id).collect::<Vec<_>>();
        if crate::host_functionality::reference_feedback::sidebar_reorder(
            surface==fm_settings::bookmarks::Surface::Sidebar,&before,&after) {
        let generation=next();self.functionality.pin_drop_motion=Some((generation,before,after));
        cx.spawn(async move|owner,cx| {
            Timer::after(Duration::from_millis(180)).await;
            let _=owner.update(cx,|s,cx| {
                if crate::host_functionality::reference_feedback::sidebar_motion_expiry_matches(s.functionality.pin_drop_motion.as_ref().map(|(id,_,_)|*id),generation) {
                    s.functionality.pin_drop_motion=None;cx.notify();
                }
            });
        }).detach();
        } else if surface==fm_settings::bookmarks::Surface::Sidebar {
            // Add/remove invalidates an older reorder animation; bar saves do not
            // restart or cancel an unrelated sidebar animation.
            self.functionality.pin_drop_motion=None;
        }
        if surface == fm_settings::bookmarks::Surface::Sidebar {
            self.selected_pin = selected;
        } else if let Some(key @ ("bookmark-menu" | "bookmark-folder-menu")) = self.approved_chrome.current_main {
            self.approved_chrome.continued_main = Some(key);
            self.refresh_main_menu(key, cx);
        }
        self.accessibility_epoch+=1;cx.notify();true
    }
    pub(crate) fn drop_pin(&mut self,drag:&navigation::PinDrag,before:Option<u64>,cx:&mut Context<Self>) {
        self.drop_reference_pin(fm_settings::bookmarks::Surface::Sidebar,drag,before,cx);
    }
    pub(crate) fn drop_reference_pin(&mut self,surface:fm_settings::bookmarks::Surface,drag:&navigation::PinDrag,before:Option<u64>,cx:&mut Context<Self>) {
        self.drop_reference_in_group(surface, drag, None, before, cx)
    }

    pub(crate) fn drop_bookmark_in_group(&mut self, drag: &navigation::PinDrag, folder: Option<u64>,
        before: Option<u64>, cx: &mut Context<Self>) {
        self.drop_reference_in_group(fm_settings::bookmarks::Surface::Bar, drag, folder, before, cx);
    }

    fn drop_reference_in_group(&mut self, surface: fm_settings::bookmarks::Surface,
        drag: &navigation::PinDrag, folder: Option<u64>, before: Option<u64>, cx: &mut Context<Self>) {
        use crate::settings_tab::bookmarks::Folders;
        if before == Some(drag.id) { return; }
        let original=self.preferences.read(cx).prefs.clone();
        if !fm_settings::bookmarks::reorder_allowed(surface,drag.surface,&drag.original,original.navigation.references(surface),drag.id,before) {
            self.navigation_drop_notice(fm_settings::localization::tr("排序来源或目标已失效；跨栏/自身目标不会移动或删除条目").into(),cx);return;
        }
        match reference_reorder(&original,surface,&drag.original,drag.id,before) {
            Ok(mut candidate) => {
                if surface == fm_settings::bookmarks::Surface::Bar {
                    let mut folders = Folders::read(&original);
                    if before.is_some_and(|target| folders.location(target) != folder) { return; }
                    if let Err(error) = folders.assign(drag.id, folder) {
                        self.navigation_drop_notice(error, cx);
                        return;
                    }
                    use crate::settings_tab::bookmarks::BookmarkKey;
                    if !folders.place_item(folder, candidate.navigation.references(surface), BookmarkKey::Bookmark(drag.id),
                        before.map(|target| (BookmarkKey::Bookmark(target), false))) { return; }
                    folders.write(&mut candidate);
                }
                if self.commit_dropped_pins(surface,candidate,Some(drag.id),cx) {
                    self.navigation_drop_feedback(fm_settings::localization::tr("已调整顺序").into(),cx);
                }
            },
            Err(error)=>self.navigation_drop_notice(error,cx),
        }
    }
    pub(crate) fn tab_folder_drop_target(
        &self, target: Stateful<Div>, pane: Option<workspace_host::FolderTabTarget>, cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use crate::host_collection::drag::DropDestination;
        let destination = move || pane.map_or(DropDestination::Tabs, DropDestination::PaneTabs);
        let hover = ui_style::surface(self.theme.read(cx), self.theme.read(cx).selected);
        target
            .drag_over::<FileDrag>(move |d, _, _, _| d.bg(hover))
            .drag_over::<ExternalPaths>(move |d, _, _, _| d.bg(hover))
            .drag_over::<navigation::PinDrag>(move |d, drag, _, _| {
                if drag.directory == Some(false) { d } else { d.bg(hover) }
            })
            .on_drop(cx.listener(move |host, files: &FileDrag, _, cx| {
                host.receive_internal_drop(files, destination(), Modifiers::default(), cx);
            }))
            .on_drop(cx.listener(move |host, paths: &ExternalPaths, _, cx| {
                host.receive_external_drop(paths, destination(), Modifiers::default(), cx);
            }))
            .on_drop(cx.listener(move |host, drag: &navigation::PinDrag, _, cx| {
                host.receive_tab_reference(drag, destination(), cx);
            }))
    }
    pub(crate) fn commit_dropped_tabs(&mut self,files:&[LocatedFile],cx:&mut Context<Self>) {
        if self.approved_chrome.batch_closing_tabs || self.pending_tab_close.is_some() || self.session_closing.is_some() {
            self.navigation_drop_notice(fm_settings::localization::tr("标签正在关闭；未新增标签").into(),cx);return;
        }
        let existing=self.tabs.iter().map(|t|(t.session.id,
            (t.kind==TabKind::Directory).then(||t.root_file.clone()).flatten())).collect::<Vec<_>>();
        let plan=match crate::navigation_drop::tab_plan(files,&existing) {
            Ok(plan)=>plan,Err(error)=>{self.navigation_drop_notice(error,cx);return;}
        };
        let original_len=self.tabs.len();let original_active=self.active;
        let mut records=Vec::new();
        for (i,t) in self.tabs.iter().enumerate(){if matches!(t.kind,TabKind::Directory|TabKind::Search){
            let Some(record)=self.saved_tab(i)else{self.navigation_drop_notice("New tab admission is pending".into(),cx);return;};records.push(record);
        }}
        // Construct all prospective records from exact verified files before any Open.
        for target in &plan {if let TabTarget::New(file)=target {
            let mut record=self.prospective_tab_record(&file.path,TabKind::Directory,None,cx).expect("directory record");
            record.directory.id=Some(file.id);records.push(record);
        }}
        if let Err(e)=self.preflight_tab_snapshot(records,cx){self.navigation_drop_notice(e,cx);return;}
        if self.tabs.try_reserve(plan.len()).is_err(){self.navigation_drop_notice("Not enough memory for dropped tabs".into(),cx);return;}
        self.stash_search_draft(cx);
        let mut selected=None;
        for target in plan {
            selected=Some(match target {
                TabTarget::Existing(session)=>session,
                TabTarget::New(file)=>{
                    // The existing constructor installs SavedRoot.id before reload.
                    match self.add_policy_directory(file,cx){Ok(i)=>self.tabs[i].session.id,Err(e)=>{
                        for tab in self.tabs.drain(original_len..){tab.task.cancel();let _=self.directories.client.send(crate::DirectoryCommand::Close(tab.session.id));}
                        self.active=original_active;self.navigation_drop_notice(e,cx);return;
                    }}
                },
            });
        }
        if let Some(session)=selected {self.activate_page_host(session,cx);}
        self.persist_workspace(cx);
        self.navigation_drop_feedback(fm_settings::localization::tr("已打开文件夹标签；原文件保持原位").into(),cx);
        cx.notify();
    }
}
#[cfg(test)]
#[path="navigation_drop_tests.rs"]
mod tests;
