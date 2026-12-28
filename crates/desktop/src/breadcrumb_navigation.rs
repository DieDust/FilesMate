//! Address dropdowns share the existing popup and identity-checked navigation.
use crate::{Browser, chrome_ui::{Icon, model::{Item, Model}}, semantic, ui_catalog::Glyph};
use fm_contracts::{Entry, Ticket};
use gpui::{App, Context, Pixels, Point, Window, point, px};
use std::{collections::BTreeMap, path::{Path, PathBuf}, rc::Rc,
    sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

const LIMIT: usize = 512;
const MAX_RECORDS: usize = 8192;
const DEADLINE: Duration = Duration::from_secs(3);
const FIRST_ITEM: u64 = 78000;
static READING: AtomicBool = AtomicBool::new(false);
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Request { parent: PathBuf, index: usize, session: u64, origin: PathBuf, ticket: Option<Ticket> }
impl Request {pub(crate) fn index(&self)->usize{self.index}}
fn should_close(request:&Request,pending:Option<&Request>,current:Option<&Request>,popup_open:bool)->bool {
 pending==Some(request)||(popup_open&&current==Some(request))
}
struct ReadPermit;
impl ReadPermit {
    fn acquire() -> Option<Self> {
        READING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self)
    }
}
impl Drop for ReadPermit { fn drop(&mut self) { READING.store(false, Ordering::Release); } }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum ReadStage { RootInspect, RootEnumerate, RootRevalidate }
impl ReadStage {fn code(self)->&'static str{match self{Self::RootInspect=>"root_inspect",Self::RootEnumerate=>"root_enumerate",Self::RootRevalidate=>"root_revalidate"}}}
#[derive(Debug)]
struct ReadFailure { stage:Option<ReadStage>, os_code:Option<i32>, message:&'static str }
impl ReadFailure {
 fn io(stage:ReadStage,error:std::io::Error)->Self{
  let message=match error.kind(){
   std::io::ErrorKind::PermissionDenied=>fm_settings::localization::tr("无法读取此文件夹，请检查访问权限。"),
   std::io::ErrorKind::NotFound=>fm_settings::localization::tr("此文件夹已不存在或暂时不可用。"),
   _=>fm_settings::localization::tr("暂时无法读取此文件夹，请稍后重试。"),
  };
  Self{stage:Some(stage),os_code:error.raw_os_error(),message}
 }
 fn plain(message:&'static str)->Self{Self{stage:None,os_code:None,message}}
}

fn read_children(path: &Path) -> Result<(Vec<Entry>, bool), ReadFailure> {
    read_children_with(path, fm_platform_windows::inspect)
}

// Only verified children become clickable. A single inaccessible/disappearing
// child must not discard its accessible siblings; the existing limited heading
// explicitly signals an incomplete list. Root and root-identity failures remain
// fatal, so this never claims an unreadable root is empty.
fn read_children_with(path: &Path, mut inspect_child: impl FnMut(&Path) -> std::io::Result<Entry>) -> Result<(Vec<Entry>, bool), ReadFailure> {
    let started = Instant::now();
    let root = fm_platform_windows::inspect(path).map_err(|e| ReadFailure::io(ReadStage::RootInspect,e))?;
    if !root.is_dir { return Err(ReadFailure {stage:Some(ReadStage::RootInspect),os_code:None,message:fm_settings::localization::tr("此位置不是可用的文件夹。")}); }
    let mut entries = Vec::new();
    let mut truncated = false;
    for (index, child) in std::fs::read_dir(path).map_err(|e| ReadFailure::io(ReadStage::RootEnumerate,e))?.enumerate() {
        if started.elapsed() >= DEADLINE { return Err(ReadFailure::plain(fm_settings::localization::tr("读取文件夹超时，请稍后重试。"))); }
        if index >= MAX_RECORDS { truncated = true; break; }
        let child = match child { Ok(child) => child, Err(_) => { truncated = true; continue; } };
        let kind = match child.file_type() { Ok(kind) => kind, Err(_) => { truncated = true; continue; } };
        if !kind.is_dir() { continue; }
        let entry = match inspect_child(&child.path()) { Ok(entry) => entry, Err(_) => { truncated = true; continue; } };
        if !entry.is_dir { continue; }
        if entries.len() >= LIMIT { truncated = true; break; }
        entries.push(entry);
    }
    if fm_platform_windows::locate(path).map_err(|e| ReadFailure::io(ReadStage::RootRevalidate,e))?.id != root.file.id {
        return Err(ReadFailure {stage:Some(ReadStage::RootRevalidate),os_code:None,message:fm_settings::localization::tr("文件夹已发生变化，请重新打开列表。")});
    }
    entries.sort_by(|a, b| {
        fm_application::compare_natural_names(&a.name.to_lowercase(), &b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok((entries, truncated))
}

impl Browser {
    fn breadcrumb_scope_matches(&self, session: u64, origin: &Path, ticket: Option<Ticket>, cx: &App) -> bool {
        self.session_closing.is_none() && self.tabs.get(self.active).is_some_and(|tab|
            tab.session.id == session && matches!(tab.kind, crate::TabKind::Directory | crate::TabKind::Space)
                && self.address_directory(cx) == origin && tab.directory_ticket == ticket
                && !tab.unavailable && !tab.relocating)
    }
    pub(crate) fn queue_breadcrumb_children(&mut self, parent: PathBuf, index: usize, cx: &mut Context<Self>) {
        let tab = &self.tabs[self.active];
        let (session, origin, ticket) = (tab.session.id, self.address_directory(cx), tab.directory_ticket);
        let request=Request { parent, index, session, origin, ticket };
        if should_close(&request,self.approved_chrome.pending_breadcrumb.as_ref(),self.approved_chrome.current_breadcrumb.as_ref(),self.current_chrome_menu().is_some()) {
            self.close_chrome_menu();self.restore_list_focus=true;
        } else {
            self.close_chrome_menu();self.approved_chrome.pending_breadcrumb=Some(request);
        }
        self.accessibility_epoch+=1;cx.notify();
    }
    pub(crate) fn open_breadcrumb_request(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        let trigger=request.clone();
        let Request { parent, index, session, origin, ticket } = request;
        if !self.breadcrumb_scope_matches(session, &origin, ticket, cx) { return; }
        let anchor = self.approved_chrome.breadcrumb_anchors.get(&index).copied().unwrap_or(point(px(0.), px(80.)));
        let permit = ReadPermit::acquire();
        let status = fm_settings::localization::tr(if permit.is_some() {"navigation.breadcrumb.loading"} else {"navigation.breadcrumb.busy"});
        self.open_chrome_menu(Model::plain(vec![Item::heading(status)]), BTreeMap::new(), BTreeMap::new(), anchor, w, cx);
        self.approved_chrome.current_breadcrumb=Some(trigger);
        if let Some(popup)=self.current_chrome_menu(){let bounds=self.approved_chrome.breadcrumb_bounds.get(&index).copied();popup.update(cx,|menu,_|menu.opener_bounds=bounds);}
        let Some(permit) = permit else { return; };
        let popup = self.current_chrome_menu().expect("just opened breadcrumb menu");
        let popup_id = popup.entity_id();
        let read_path = parent.clone();
        let probe = cx.background_executor().spawn(async move { let _permit = permit; read_children(&read_path) });
        let timeout_origin = origin.clone();
        let timeout_popup = popup.clone();
        let timer = cx.background_executor().timer(DEADLINE);
        cx.spawn(async move |host, cx| {
            timer.await;
            let _ = host.update(cx, |s, cx| {
                if !s.breadcrumb_scope_matches(session, &timeout_origin, ticket, cx) { return; }
                let Some(current) = s.current_chrome_menu().filter(|p| p.entity_id() == popup_id) else { return; };
                if !current.read(cx).model.items.iter().any(|item| item.label == fm_settings::localization::tr("navigation.breadcrumb.loading")) { return; }
                s.replace_chrome_menu_data(&timeout_popup, Model::plain(vec![Item::heading(fm_settings::localization::tr("navigation.breadcrumb.timeout"))]), BTreeMap::new(), BTreeMap::new(), cx);
            });
        }).detach();
        let started = Instant::now();
        cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |s, cx| {
                if started.elapsed() >= DEADLINE || !s.breadcrumb_scope_matches(session, &origin, ticket, cx)
                    || !s.current_chrome_menu().is_some_and(|p| p.entity_id() == popup_id) { return; }
                let mut items = Vec::new(); let mut icons = BTreeMap::<u64, Icon>::new(); let mut commands = BTreeMap::<u64, semantic::Command>::new();
                match result {
                    Ok((entries, truncated)) => {
                        for (index, entry) in entries.into_iter().enumerate() {
                            let id = FIRST_ITEM + index as u64;
                            items.push(Item::command(id, crate::known_folder_labels::entry_name(&entry).to_owned()).selected(entry.file.path == origin));
                            icons.insert(id, Glyph::Folder.into());
                            let expected = entry.file; let captured_origin = origin.clone();
                            commands.insert(id, Rc::new(move |s, cx| {
                                if s.breadcrumb_scope_matches(session, &captured_origin, ticket, cx) {
                                    s.route_verified_directory(s.active, expected.clone(),
                                        Some(fm_settings::workspace_policy::OpenTarget::CurrentTab), cx);
                                }
                            }));
                        }
                        if truncated { items.push(Item::heading(fm_settings::localization::tr("navigation.breadcrumb.limited"))); }
                        else if items.is_empty() { items.push(Item::heading(fm_settings::localization::tr("navigation.breadcrumb.empty"))); }
                    }
                    Err(error) => {
                        if let Some(stage)=error.stage {crate::record(serde_json::json!({"event":"breadcrumb_root_read_failed","stage":stage.code(),"os_code":error.os_code}));}
                        items.push(Item::heading(fm_settings::localization::tr(error.message)));
                    },
                }
                crate::record(serde_json::json!({"event":"breadcrumb_children_ready","session":session,"items":commands.len()}));
                s.replace_chrome_menu_data(&popup, Model::plain(items), icons, commands, cx);
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_slot_remains_owned_until_actual_return() {
        let held = ReadPermit::acquire().expect("one read slot");
        assert!(ReadPermit::acquire().is_none());
        drop(held); assert!(ReadPermit::acquire().is_some());
    }
    #[test]
    fn empty_and_unreadable_are_distinct_results() {
        let root = std::env::temp_dir().join(format!("fm-breadcrumb-empty-{}", std::process::id()));
        assert!(!root.exists()); std::fs::create_dir(&root).unwrap();
        let result = read_children(&root).unwrap(); assert!(result.0.is_empty()); assert!(!result.1);
        std::fs::remove_dir(&root).unwrap(); assert!(read_children(&root).is_err());
    }
    #[test]
    fn child_listing_is_sorted_identity_checked_and_excludes_files() {
        let root = std::env::temp_dir().join(format!("fm-breadcrumb-{}", std::process::id()));
        assert!(!root.exists()); std::fs::create_dir(&root).unwrap();
        for name in ["zeta", "Alpha", "beta"] { std::fs::create_dir(root.join(name)).unwrap(); }
        std::fs::write(root.join("ordinary.txt"), b"owned breadcrumb unit fixture").unwrap();
        let (entries, limited) = read_children(&root).unwrap();
        assert!(!limited); assert_eq!(entries.iter().map(|e|e.name.as_str()).collect::<Vec<_>>(), ["Alpha", "beta", "zeta"]);
        assert!(entries.iter().all(|e|e.file.id == fm_platform_windows::locate(&e.file.path).unwrap().id));
        for entry in entries { std::fs::remove_dir(entry.file.path).unwrap(); }
        std::fs::remove_file(root.join("ordinary.txt")).unwrap(); std::fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]mod toggle_tests {
 use super::*;
 fn request()->Request {Request{parent:PathBuf::from(r"C:\owned"),index:1,session:9,origin:PathBuf::from(r"C:\owned\child"),ticket:None}}
 #[test]fn same_arrow_toggles_pending_loading_and_ready_popup(){let r=request();assert!(should_close(&r,Some(&r),None,false));assert!(should_close(&r,None,Some(&r),true));assert!(!should_close(&r,None,Some(&r),false));}
 #[test]fn another_arrow_path_or_session_opens_instead_of_toggling(){let r=request();let mut other=r.clone();other.index+=1;assert!(!should_close(&other,None,Some(&r),true));other=r.clone();other.parent.push("other");assert!(!should_close(&other,None,Some(&r),true));other=r.clone();other.session+=1;assert!(!should_close(&other,Some(&r),Some(&r),true));other=r.clone();other.origin.push("new");assert!(!should_close(&other,None,Some(&r),true));}
}

#[cfg(test)]
mod partial_children_tests {
    use super::*;
    #[test]
    fn denied_child_does_not_discard_verified_siblings() {
        let root = std::env::temp_dir().join(format!("fm-breadcrumb-partial-{}", std::process::id()));
        assert!(!root.exists()); std::fs::create_dir(&root).unwrap();
        for name in ["Alpha", "denied", "zeta"] { std::fs::create_dir(root.join(name)).unwrap(); }
        let (entries, partial) = read_children_with(&root, |path| {
            if path.file_name().unwrap() == "denied" { Err(std::io::Error::from_raw_os_error(5)) }
            else { fm_platform_windows::inspect(path) }
        }).unwrap();
        assert!(partial);
        assert_eq!(entries.iter().map(|e|e.name.as_str()).collect::<Vec<_>>(), ["Alpha", "zeta"]);
        for entry in &entries { assert_eq!(entry.file.id, fm_platform_windows::locate(&entry.file.path).unwrap().id); }
        for name in ["Alpha", "denied", "zeta"] { std::fs::remove_dir(root.join(name)).unwrap(); }
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn all_denied_children_are_partial_not_empty_and_root_failure_stays_fatal() {
        let root = std::env::temp_dir().join(format!("fm-breadcrumb-all-denied-{}", std::process::id()));
        assert!(!root.exists()); std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("denied")).unwrap();
        let (entries, partial) = read_children_with(&root, |_| Err(std::io::Error::from_raw_os_error(5))).unwrap();
        assert!(entries.is_empty()); assert!(partial);
        std::fs::remove_dir(root.join("denied")).unwrap(); std::fs::remove_dir(&root).unwrap();
        assert!(read_children_with(&root, |_| panic!("missing root must fail before children")).is_err());
    }
}

#[cfg(test)]mod failure_stage_tests {
 use super::*;
 #[test]fn fixed_stages_preserve_os_code_without_paths_in_user_message(){
  for(stage,code)in [(ReadStage::RootInspect,"root_inspect"),(ReadStage::RootEnumerate,"root_enumerate"),(ReadStage::RootRevalidate,"root_revalidate")]{let e=ReadFailure::io(stage,std::io::Error::from_raw_os_error(5));assert_eq!(e.stage,Some(stage));assert_eq!(stage.code(),code);assert_eq!(e.os_code,Some(5));assert!(e.message.contains("权限"));assert!(!e.message.contains(code));}
 }
 #[test]fn unknown_io_does_not_relabel_as_access_denied_or_leak_context(){let e=ReadFailure::io(ReadStage::RootRevalidate,std::io::Error::other("private-path-must-not-escape"));assert_eq!(e.os_code,None);assert!(!e.message.contains("权限"));assert!(!format!("{e:?}").contains("private-path"));}
}
