//! Policy adapters only. Existing actors, session snapshots and window hosts do the work.
pub(crate) mod cloud;
pub(crate) mod home;
mod pinned_open;
pub(crate) mod recent_files;
use crate::*;
use fm_settings::workspace_policy::{
    ActivationHistory, OpenTarget, StartupConsumer, StartupPlan, WorkspaceCommand,
};

#[derive(Default)]
pub(crate) struct State {
    pub activation: ActivationHistory,
    pub(crate) shell_reveal: Option<Task<()>>,
    pub home: home::State,
    pub cloud: cloud::State,
    pub(crate) page_search: crate::main_chrome::PageSearch,
    rename_task: Option<Task<()>>,
    rename_owner: Option<u64>,
    pub(crate) inline_rename: Option<InlineRename>,
    pub(crate) inline_create: Option<(u64,PathBuf)>,
    pub(crate) inline_create_ready: bool,
    pub(crate) pending_operation_focus: Option<crate::directory_focus::OperationFocus>,
    pub(crate) pasted: Option<crate::clipboard_paste::Pending>,
    pub(crate) focus_inline_rename: bool,
    pub(crate) inline_name_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}
pub(crate) struct InlineRename {
    session: u64,
    file: LocatedFile,
    vertical: f32,
    horizontal: f32,
}
impl State {
    pub(crate) fn cancel_rename(&mut self) {
        self.rename_task = None;
        self.rename_owner = None;
        self.inline_rename = None;
        self.inline_create = None;
        self.inline_create_ready = false;
        self.pending_operation_focus = None;
        self.pasted = None;
        self.focus_inline_rename = false;
        self.inline_name_bounds.set(None);
    }
}
use fm_settings::single_instance::{Target as LaunchTarget, activation_reply::Reply};

use crate::shell_reveal::PendingSelection;

struct InitialLaunch(Option<(LaunchTarget, Option<PendingSelection>)>);
impl Global for InitialLaunch {}
/// Install once immediately before main's first open_browser call; auxiliary windows cannot consume it.
pub(crate) fn install_initial_launch(
    explicit: LaunchTarget,
    selection: Option<PendingSelection>,
    cx: &mut App,
) {
    install_home_route(home::route, cx);
    cx.set_global(InitialLaunch(Some((explicit, selection))));
}

/// Home owner supplies the existing page/session mount, not a second settings store or registry.
/// It must leave at least one valid Browser tab and active index on success.
pub(crate) type HomeRoute = fn(&mut Browser, &mut Context<Browser>) -> Result<(), String>;
struct HomeProvider(HomeRoute);
impl Global for HomeProvider {}
pub(crate) fn install_home_route(route: HomeRoute, cx: &mut App) {
    cx.set_global(HomeProvider(route));
}

struct Bootstrap<'a, 'b, 'cx> {
    explicit_path: bool,
    selection: Option<PendingSelection>,
    browser: &'a mut Browser,
    default_path: PathBuf,
    cx: &'b mut Context<'cx, Browser>,
}
impl StartupConsumer for Bootstrap<'_, '_, '_> {
    type Error = String;
    fn home(&mut self) -> Result<(), String> {
        let route = self
            .cx
            .try_global::<HomeProvider>()
            .map(|p| p.0)
            .ok_or_else(|| fm_settings::localization::tr("主页暂不可用，已打开默认目录。").to_owned())?;
        route(self.browser, self.cx)?;
        if self.browser.tabs.is_empty() || self.browser.active >= self.browser.tabs.len() {
            return Err("Home route did not install a live session".into());
        }
        self.browser.initialize_navigation(false, self.cx);
        Ok(())
    }
    fn restore(&mut self) -> Result<(), String> {
        self.browser.initialize_navigation(true, self.cx);
        Ok(())
    }
    fn restore_home(&mut self) -> Result<(), String> {
        self.restore()?;
        match self.browser.open_home_page_reason(self.cx) {
            Reply::Accepted => Ok(()),
            reply => Err(reply.message().into()),
        }
    }
    fn directory(&mut self, path: &std::path::Path) -> Result<(), String> {
        let target=fm_application::input_path::resolve_normalized(path)?;
        let index=self.browser.add_policy_directory(target.directory.clone(),self.cx)?;
        self.browser.active=index;
        self.browser.initialize_navigation(false, self.cx);
        if target.selected.is_some() {
            self.browser.navigate_input_target(index, target, self.cx);
        } else if self.explicit_path {
            self.browser.listen_for_shell_selection(target.directory, self.selection.take(), self.cx);
        }
        Ok(())
    }
    fn restore_directory(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.browser.initialize_navigation(true, self.cx);
        let file=fm_application::input_path::resolve_normalized(path)?;
        let reply = if self.explicit_path {
            self.browser.open_external_target(ExternalTarget::File(file, self.selection.take()), self.cx)
        } else {
            self.browser.open_external_input_target(file, self.cx)
        };
        if reply != Reply::Accepted {
            return Err(fm_settings::localization::tr("标签已达上限，未替换当前页面。").into());
        }
        Ok(())
    }
    fn legacy_default(&mut self) -> Result<(), String> {
        self.browser.add_tab(self.default_path.clone(), self.cx)?;
        if self.browser.workspace.is_none() {
            self.browser.add_tab(self.browser.target.clone(), self.cx)?;
        }
        self.browser.initialize_navigation(false, self.cx);
        Ok(())
    }
}

pub(crate) enum ExternalTarget {
    File(fm_application::input_path::Target, Option<PendingSelection>),
    ThisPc,
    RecycleBin,
}

impl Browser {
    pub(crate) fn open_external_target(&mut self, target: ExternalTarget, cx: &mut Context<Self>) -> Reply {
        self.workspace_policy.shell_reveal = None;
        match target {
            ExternalTarget::File(file, selection) => {
                let folder = file.selected.is_none().then(|| file.directory.clone());
                let result = self.open_external_input_target(file, cx);
                if result == Reply::Accepted && let Some(folder) = folder {
                    self.listen_for_shell_selection(folder, selection, cx);
                }
                result
            },
            ExternalTarget::ThisPc if self.operations.read(cx).user_operations => self.open_home_page_reason(cx),
            ExternalTarget::ThisPc => Reply::DirectoryRejected,
            ExternalTarget::RecycleBin => {
                if !self.operations.read(cx).user_operations { return Reply::DirectoryRejected; }
                if self.open_recycle_page_local(cx) { Reply::Accepted }
                else if self.tabs.len() >= fm_settings::TAB_LIMIT { Reply::TabLimit }
                else { Reply::TabActivation }
            },
        }
    }
    /// Cold restoration and hot activation share identity reuse and the same bounded admission.
    pub(crate) fn open_external_input_target(&mut self,target:fm_application::input_path::Target,cx:&mut Context<Self>)->fm_settings::single_instance::activation_reply::Reply {
        let reply=self.open_external_directory_reason(target.directory.clone(),cx);
        if reply == Reply::Accepted && let Some(file) = target.selected.as_ref() {
            // An already visible tab may have a nonzero sort generation or
            // manual scroll position. Use the same focus command as a later
            // Shell callback, keeping the current sort and folder binding.
            if !self.focus_external_file(&target.directory, file, cx) {
                self.navigate_input_target(self.active, target, cx);
            }
        }
        reply
    }
    pub(crate) fn open_external_directory(&mut self, file: LocatedFile, cx: &mut Context<Self>) -> bool {
        self.open_external_directory_reason(file,cx)==fm_settings::single_instance::activation_reply::Reply::Accepted
    }
    pub(crate) fn open_external_directory_reason(&mut self, file: LocatedFile, cx: &mut Context<Self>) -> fm_settings::single_instance::activation_reply::Reply {
        use fm_settings::single_instance::activation_reply::Reply;
        let existing = self.tabs.iter().position(|tab| tab.kind == TabKind::Directory
            && tab.root_file.as_ref().is_some_and(|root| root.id == file.id));
        let index = if let Some(index) = existing { index } else {
            if self.tabs.len() >= fm_settings::TAB_LIMIT { return Reply::TabLimit; }
            match self.add_policy_directory(file.clone(),cx){Ok(i)=>i,Err(e)=>{self.operation_error(e,cx);return Reply::TabLimit;}}
        };
        let session = self.tabs[index].session.id;
        let rebind = self.tabs[index].root_file.clone().filter(|root|
            root.path != file.path || self.tabs[index].session.directory != file.path
                || self.tabs[index].unavailable);
        let accepted = self.activate_page_host(session, cx);
        if accepted {
            self.resume_tab(index, cx);
            if let Some(source) = rebind {
                // Same identity, new location: retain this tab's options/history. Issue
                // the explicit binding after wake so its generation supersedes old-path reads.
                self.rebind_roots_for(vec![fm_application::LocationChange {
                    source, destination: Some(file.clone()),
                }], Some(index), cx);
            }
        }
        record(serde_json::json!({"event":"folder_open_received","path":file.path,"file":file.id,"session":session,"accepted":accepted}));
        if accepted {Reply::Accepted}else{Reply::TabActivation}
    }
    pub(crate) fn initialize_policy_startup(
        &mut self,
        path: PathBuf,
        bound: Option<LocatedFile>,
        cx: &mut Context<Self>,
    ) {
        if let Some(bound) = bound {
            match self.add_policy_directory(bound,cx){Ok(i)=>self.active=i,Err(e)=>{self.active=self.ensure_recovery_home(cx).expect("startup recovery allocation");self.operation_error(e,cx);}}
            return;
        }
        let initial = if self.is_primary && self.workspace.is_none() {
            if cx.try_global::<InitialLaunch>().is_some() {
                cx.global_mut::<InitialLaunch>().0.take()
            } else {
                None
            }
        } else {
            None
        };
        let (initial, selection) = initial.map_or((None, None), |(target, selection)| (Some(target), selection));
        let explicit_path = matches!(&initial, Some(LaunchTarget::Path(_)));
        let recycle = initial == Some(LaunchTarget::RecycleBin);
        let plan = if let Some(explicit) = initial {
            let p = &self.preferences.read(cx).prefs;
            let path = match &explicit {
                LaunchTarget::Path(path) => Some(path.as_path()),
                _ => None,
            };
            if explicit == LaunchTarget::ThisPc {
                p.workspace.this_pc_startup_plan(&p.navigation)
            } else if self.operations.read(cx).user_operations {
                p.workspace.ordinary_startup_plan(&p.navigation, path)
            } else {
                p.workspace.startup_plan(&p.navigation, path)
            }
        } else if self.workspace.is_some() {
            StartupPlan::Directory(path.clone())
        } else {
            let p = &self.preferences.read(cx).prefs;
            // Preserve the independent search window's existing restore policy.
            let nav = if self.is_primary {
                &p.navigation
            } else {
                &p.search_navigation
            };
            fm_settings::workspace_policy::WorkspacePreferences::default().startup_plan(nav, None)
        };
        self.active = 0;
        let result = plan.consume(&mut Bootstrap {
            explicit_path,
            selection,
            browser: self,
            default_path: path.clone(),
            cx,
        });
        if let Err(error) = result {
            // Keep the preference and report the missing provider/failure; never pretend Home is a directory.
            if self.tabs.is_empty() {
                self.ensure_recovery_home(cx).expect("startup recovery allocation");
            }
            self.active = self.active.min(self.tabs.len().saturating_sub(1));
            self.operation_error(error, cx);
        }
        if self.tabs.is_empty(){self.active=self.ensure_recovery_home(cx).expect("startup recovery allocation");}
        self.enforce_navigation_policy(cx);
        if recycle && self.operations.read(cx).user_operations {
            self.open_recycle_page_local(cx);
        }
        record(
            serde_json::json!({"event":"startup_policy_consumed", "plan":format!("{plan:?}"), "tabs":self.tabs.len()}),
        );
    }
    pub(super) fn add_policy_directory(&mut self, file: LocatedFile, cx: &mut Context<Self>) -> Result<usize,String> {
        let p = &self.preferences.read(cx).prefs;
        let saved = fm_settings::SavedTab {
            page_kind: fm_settings::SavedPageKind::Directory,
            pinned: false,
            custom_title: None,
            panes: None,
            directory: SavedRoot {
                id: Some(file.id),
                path: file.path.clone(),
            },
            options: ViewOptions {
                sort: p.sort,
                grouping: p.view.grouping,
                show_hidden: p.view.show_hidden,
                descending: p.descending,
                ..Default::default()
            },
            scope: p.search_scope,
            depth: p.recursive_depth,
            recursive: Some(p.view.default_recursive),
            sleeping: false,
            view: None,
            unavailable: None,
            back: Vec::new(),
            forward: Vec::new(),
        };
        // install_saved runs before reload, retaining the captured identity for the first read.
        self.add_tab_saved(file.path, TabKind::Directory, Some(&saved), cx)
    }
    pub(crate) fn route_verified_directory(
        &mut self,
        index: usize,
        file: LocatedFile,
        explicit: Option<OpenTarget>,
        cx: &mut Context<Self>,
    ) {
        if index >= self.tabs.len() {
            return;
        }
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        let destination = policy.open_destination(explicit, self.tabs[index].kind == TabKind::Directory);
        let source = self.tabs[index].session.id;
        record(serde_json::json!({"event":"directory_open_routed","session":source,"destination":destination}));
        if destination == OpenTarget::CurrentTab
            && let Some(target) = self.pinned_open_destination(index, &file.path, cx)
        {
            self.open_from_pinned_tab(index, target, fm_application::input_path::Target {
                directory: file,
                selected: None,
            }, cx);
            return;
        }
        if explicit.is_none() && self.reuse_open_directory(index, &file, destination, cx) {
            // An accepted click on the open directory still supersedes older asynchronous Opens.
            self.operations.update(cx, |hub, _| hub.navigation_intents.navigated(source));
            return;
        }
        match destination {
            OpenTarget::CurrentTab => {
                self.navigate_expected_at(index, file.path, Some(file.id), cx)
            }
            OpenTarget::NewTab => {
                if self.tabs.len() >= fm_settings::TAB_LIMIT {
                    self.operation_error(fm_settings::localization::tr("标签已达上限，未替换当前页面。").into(), cx);
                    return;
                }
                self.stash_search_draft(cx);
                match self.add_policy_directory(file,cx) {
                    Ok(i) => {
                        let session = self.tabs[i].session.id;
                        let activated = self.activate_page_host(session,cx);
                        record(serde_json::json!({"event":"directory_tab_opened","source":source,"session":session,"activated":activated}));
                    }
                    Err(e) => {
                        record(serde_json::json!({"event":"directory_tab_rejected","session":source,
                            "reason":if e=="Settings exceed 1 MiB" {"settings_size"} else {"tab_preflight"}}));
                        self.operation_error(e,cx);
                    }
                }
            }
            OpenTarget::NewWindow => {
                if let Err(error) = crate::workspace_host::open_verified(
                    file,
                    self.root.clone(),
                    self.target.clone(),
                    self.theme.clone(),
                    self.operations.clone(),
                    self.display,
                    cx,
                ) {
                    self.operation_error(error, cx);
                }
            }
        }
    }
    pub(crate) fn record_policy_activation(&mut self) {
        if self.workspace_policy.rename_owner.is_some_and(|owner| {
            self.tabs
                .get(self.active)
                .is_none_or(|tab| tab.session.id != owner)
        }) {
            if self.workspace_policy.inline_rename.is_some() { self.naming = None; }
            self.workspace_policy.cancel_rename();
        }
        let Some(active) = self.tabs.get(self.active).map(|tab| tab.session.id) else {
            return;
        };
        let now = std::time::Instant::now();
        let history = &mut self.workspace_policy.activation;
        // A long visit is active until the user leaves it. Refresh both sides
        // here so all switches use the same clock, including sleep and transfer.
        if let Some(previous) = history.latest().filter(|id| *id != active) {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.session.id == previous) {
                tab.last_top_activity = now;
            }
        }
        self.tabs[self.active].last_top_activity = now;
        let live: Vec<_> = self.tabs.iter().map(|tab| tab.session.id).collect();
        history.activated(active, &live);
    }
    pub(crate) fn policy_after_close(&self, index: usize, cx: &App) -> usize {
        let ids: Vec<_> = self.tabs.iter().map(|tab| tab.session.id).collect();
        let returned = (self.tabs[index].kind == TabKind::Settings)
            .then_some(self.settings_return_session)
            .flatten();
        let next = self
            .preferences
            .read(cx)
            .prefs
            .workspace
            .navigation
            .active_after_close(
                &ids,
                self.tabs[self.active].session.id,
                ids[index],
                returned,
                &self.workspace_policy.activation,
            );
        ids.iter()
            .filter(|id| **id != ids[index])
            .position(|id| Some(*id) == next)
            .unwrap_or(0)
    }
    pub(crate) fn enforce_navigation_policy(&mut self, cx: &mut Context<Self>) {
        let policy = self.preferences.read(cx).prefs.workspace.navigation;
        if policy.trim_closed(&mut self.closed_tabs, |tab| tab.bytes) > 0 {
            self.persist_workspace(cx);
        }
    }
    pub(crate) fn apply_workspace_command(
        &mut self,
        command: WorkspaceCommand,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut next = self.preferences.read(cx).prefs.clone();
        next.workspace_command(command)?;
        self.preferences.update(cx, |state, cx| {
            state.change(
                |p| {
                    p.workspace = next.workspace;
                    p.navigation.closed = next.navigation.closed;
                    p.search_navigation.closed = next.search_navigation.closed;
                },
                cx,
            )
        });
        self.enforce_navigation_policy(cx);
        Ok(())
    }
    pub(crate) fn inline_rename_matches(&self, entry: &Entry) -> bool {
        self.naming.as_ref().is_some_and(|request| matches!(&request.command, FileCommand::Rename { .. }))
            && self.workspace_policy.inline_rename.as_ref().is_some_and(|edit|
                edit.session == self.tabs[self.active].session.id && edit.file == entry.file)
    }
    pub(crate) fn cancel_inline_rename(&mut self, reason: &str, restore_focus: bool, cx: &mut Context<Self>) -> bool {
        if self.workspace_policy.inline_rename.is_none() && self.workspace_policy.inline_create.is_none() { return false; }
        self.naming = None;
        self.workspace_policy.cancel_rename();
        self.name_input.update(cx, |input, cx| {
            input.buffer.cancel_composition();
            input.role = input::InputRole::Standard;
            input.inline_name_size = None;
            cx.notify();
        });
        self.restore_list_focus = restore_focus;
        record(serde_json::json!({"event":"inline_rename_cancel","reason":reason}));
        cx.notify();
        true
    }
    // Commit only on an intentional press in the same directory. General blur,
    // switching tabs/windows, navigation and Escape keep their cancel semantics.
    pub(crate) fn finish_name_on_list_press(&mut self, e: &MouseDownEvent, w: &Window, cx: &mut Context<Self>) -> bool {
        let policy = &self.workspace_policy;
        let Some(bounds) = policy.inline_name_bounds.get() else { return false; };
        if bounds.contains(&e.position) || e.first_mouse || e.modifiers.modified()
            || cx.has_active_drag() || !self.directory_projection_current() { return false; }
        let tab = &self.tabs[self.active];
        let creating = self.inline_create_visible() && policy.inline_create.as_ref()
            .is_some_and(|(session, path)| *session == tab.session.id && path == &tab.session.directory)
            && self.naming.as_ref().is_some_and(|r| self.new_file_destination() == Some(&r.captured.target));
        let renaming = policy.inline_rename.as_ref().is_some_and(|edit| edit.session == tab.session.id
            && self.naming.as_ref().and_then(|r| r.captured.sources.first()) == Some(&edit.file));
        if !creating && !renaming { return false; }
        let input = self.name_input.read(cx);
        if !input.focus.is_focused(w) { return false; }
        if input.buffer.marked.is_none() {
            self.submit_name(cx);
        }
        // Keep an invalid draft editable and prevent the press from starting
        // a marquee or changing selection underneath the validation hint.
        true
    }
    pub(crate) fn inline_create_visible(&self) -> bool {
        self.workspace_policy.inline_create.is_some() && self.workspace_policy.inline_create_ready
    }
    pub(crate) fn directory_display_count(&self, count: usize) -> usize {
        count.saturating_add(usize::from(self.inline_create_visible()))
    }
    pub(crate) fn sync_inline_rename(&mut self, cx: &mut Context<Self>) {
        // Wait for authoritative Clear feedback; never repaint old selections away locally.
        if self.workspace_policy.inline_create.is_some() && !self.workspace_policy.inline_create_ready {
            let tab=&self.tabs[self.active];
            if tab.view.as_ref().is_some_and(|v|v.selected==0 && v.primary.is_none())
                && tab.cache.values().all(|row|!row.selected) {
                self.workspace_policy.inline_create_ready=true;
                self.workspace_policy.focus_inline_rename=true;
                record(serde_json::json!({"event":"inline_create_selection_cleared","actual_count":self.count(),"selected":0}));
            }
        }
        if self.workspace_policy.inline_create.as_ref().is_some_and(|(owner,path)|{
            let tab=&self.tabs[self.active];tab.session.id!=*owner||tab.kind!=TabKind::Directory||tab.session.directory!=*path||tab.unavailable||tab.sleeping
        }) {self.cancel_inline_rename("create-view-change",false,cx);}

        let stale = self.workspace_policy.inline_rename.as_ref().is_some_and(|edit| {
            let tab = &self.tabs[self.active];
            let vertical = f32::from(tab.scroll.0.borrow().base_handle.offset().y);
            let horizontal = f32::from(tab.horizontal.offset().x);
            let stale = tab.session.id != edit.session
                || (vertical - edit.vertical).abs() > 0.5
                || (horizontal - edit.horizontal).abs() > 0.5;
            if stale {
                record(serde_json::json!({"event":"inline_rename_stale_view",
                    "owner_session":edit.session,"current_session":tab.session.id,"file":edit.file,
                    "primary":tab.primary,"ticket":tab.view.as_ref().map(|v|v.ticket),
                    "revision":tab.view.as_ref().map(|v|v.revision),"band_height":tab.geometry.band_height,
                    "captured_scroll":[edit.vertical,edit.horizontal],"current_scroll":[vertical,horizontal]}));
            }
            stale
        });
        if stale { self.cancel_inline_rename("view-change", false, cx); }
    }
    /// Read the captured identity off the UI thread; a directory containing dots is never a file stem.
    pub(crate) fn begin_policy_rename(&mut self, request: FileRequest, cx: &mut Context<Self>) {
        self.begin_rename_with_origin(request,None,cx);
    }
    pub(crate) fn begin_reference_rename(&mut self,request:FileRequest,capture:crate::main_menu::reference_context::Capture,cx:&mut Context<Self>){
        self.begin_rename_with_origin(request,Some(capture),cx);
    }
    fn begin_rename_with_origin(&mut self, request: FileRequest, reference:Option<crate::main_menu::reference_context::Capture>, cx: &mut Context<Self>) {
        let Some(file) = request.captured.sources.first().cloned() else {
            return;
        };
        let owner = self.tabs[self.active].session.id;
        self.workspace_policy.rename_owner = Some(owner);
        let probe = cx.background_executor().spawn(async move {
            let entry = fm_platform_windows::inspect(&file.path).map_err(|e| e.to_string())?;
            if entry.file.id != file.id {
                return Err(fm_settings::localization::tr("重命名目标已变化，请重新选择。").to_owned());
            }
            Ok(entry.is_dir)
        });
        self.workspace_policy.rename_task = Some(cx.spawn(async move |host, cx| {
            let result = probe.await;
            let _ = host.update(cx, |host, cx| {
                if reference.as_ref().is_some_and(|capture|!host.reference_capture_matches(capture,cx)){host.workspace_policy.rename_owner=None;return;}
                if host.workspace_policy.rename_owner != Some(owner) {
                    return;
                }
                if host.naming.is_some()
                    || host
                        .tabs
                        .get(host.active)
                        .is_none_or(|tab| tab.session.id != owner)
                {
                    host.workspace_policy.rename_owner = None;
                    return;
                }
                match result {
                    Ok(directory) => {
                        let inline = reference.is_none() && host.is_primary && host.tabs[host.active].kind == TabKind::Directory;
                        if inline && !host.tabs[host.active].primary.as_ref().is_some_and(|(_, file)| *file == request.captured.sources[0]) {
                            host.workspace_policy.rename_owner = None;
                            return;
                        }
                        let name = request.captured.sources[0]
                            .path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let selection = host
                            .preferences
                            .read(cx)
                            .prefs
                            .opening
                            .rename_selection(&name, directory);
                        if inline {
                            let tab = &host.tabs[host.active];
                            host.workspace_policy.inline_rename = Some(InlineRename {
                                session: owner, file: request.captured.sources[0].clone(),
                                vertical: f32::from(tab.scroll.0.borrow().base_handle.offset().y),
                                horizontal: f32::from(tab.horizontal.offset().x),
                            });
                            host.workspace_policy.focus_inline_rename = true;
                        } else { host.workspace_policy.rename_owner = None; }
                        let inline_name_size = host.tabs[host.active].geometry.name_size;
                        host.name_input.update(cx, |input, cx| {
                            input.role = if inline { input::InputRole::InlineName } else { input::InputRole::Standard };
                            input.inline_name_size = inline.then_some(inline_name_size);
                            input.buffer.text = name;
                            input.buffer.selection = selection;
                            input.buffer.anchor = 0;
                            input.buffer.marked = None;
                            cx.notify();
                        });
                        record(serde_json::json!({"event":"inline_rename_begin","inline":inline,"file":request.captured.sources[0],"selection":host.name_input.read(cx).buffer.selection,"row":host.tabs[host.active].primary.as_ref().map(|(id,_)|*id),"ticket":host.tabs[host.active].view.as_ref().map(|v|v.ticket),"revision":host.tabs[host.active].view.as_ref().map(|v|v.revision),"band_height":host.tabs[host.active].geometry.band_height,"scroll":[f32::from(host.tabs[host.active].scroll.0.borrow().base_handle.offset().y),f32::from(host.tabs[host.active].horizontal.offset().x)]}));
                        host.naming = Some(request);
                        cx.notify();
                    }
                    Err(error) => { host.workspace_policy.rename_owner = None; host.operation_error(error, cx); }
                }
            });
        }));
    }
}
