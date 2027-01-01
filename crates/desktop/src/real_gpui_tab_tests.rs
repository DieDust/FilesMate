//! Real production GPUI caller boundary; not a physical held gesture.
//! Browser constructor is mechanically copied with exactly two unrelated I/O
//! adapters: empty management drive list and no cloud KnownFolder scan.
//! Root mounts the byte-bound production on_drag closure and real motion/surface.
use crate::*;
use ::core::prelude::v1::test;
use std::{cell::{Cell,RefCell},rc::Rc};

impl Browser {
    pub(super) fn for_tab_gpui_fixture(
        path: PathBuf,
        root: PathBuf,
        target: PathBuf,
        theme: Entity<ThemeSnapshot>,
        operations: Entity<OperationHub>,
        display: Option<DisplayId>,
        primary: bool,
        workspace: Option<workspace_host::Binding>,
        directories: Option<DirectoryRuntime>,
        initial_file: Option<LocatedFile>,
        cx: &mut Context<Self>,
    ) -> Self {
        let preferences = settings::entity(cx);
        let history_owner = cx.entity_id().as_u64();
        cx.on_release(move |s, cx| {
            for tab in &mut s.tabs { workspace_host::release_inspector(tab,cx); }
            s.cancel_settings_delete(cx);
            s.operations.update(cx, |hub, _| hub.runtime.set_history_checks_visible(history_owner, false));
        }).detach();
        let inspector_pdf_page = cx.new(|cx| {
            let mut input = input::Input::pdf("1", theme.clone(), cx);
            input.set_pdf_page_alignment();
            input
        });
        cx.subscribe(&inspector_pdf_page, |s, _, _: &input::Submitted, cx| {
            workspace_host::submit_inspector_pdf(s, cx);
        }).detach();
        cx.observe(&inspector_pdf_page, |_, _, cx| cx.notify()).detach();
        let settings_query = cx.new(|cx| input::Input::new("搜索设置 · Ctrl+F", theme.clone(), cx));
        cx.observe(&settings_query, |_, _, cx| cx.notify()).detach();
        let pin_name = cx.new(|cx| input::Input::new("固定目录名称", theme.clone(), cx));
        cx.subscribe(&pin_name, |s, _, _: &input::Submitted, cx| {
            s.submit_pin_name(cx)
        })
        .detach();
        cx.observe(&pin_name, |_, _, cx| cx.notify()).detach();
        let pref_font = cx.new(|cx| input::Input::new("字体名称", theme.clone(), cx));
        let pref_name_size = cx.new(|cx| input::Input::new("名称字号 10–24", theme.clone(), cx));
        let pref_details_size = cx.new(|cx| input::Input::new("详情字号 10–20", theme.clone(), cx));
        let pref_depth = cx.new(|cx| input::Input::new("递归层数 1–65535", theme.clone(), cx));
        let pref_hotkey = cx.new(|cx| {
            let mut input=input::Input::new("Ctrl+Alt+Shift+F10",theme.clone(),cx);
            input.buffer.text=preferences.read(cx).prefs.search.global_hotkey.clone();input
        });
        cx.subscribe(&pref_hotkey,|s,_,_: &input::Submitted,cx|s.apply_global_hotkey(cx)).detach();
        cx.observe(&pref_hotkey,|_,_,cx|cx.notify()).detach();
        for input in [&pref_font, &pref_name_size, &pref_details_size] {
            cx.subscribe(input, |s, _, _: &input::Submitted, cx| {
                s.apply_font_settings(cx)
            })
            .detach();
            cx.observe(input, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe(&pref_depth, |s, _, _: &input::Submitted, cx| {
            s.apply_recursive_depth_settings(cx)
        })
        .detach();
        cx.observe(&pref_depth, |_, _, cx| cx.notify()).detach();
        cx.observe(&preferences, |s, entity, cx| {
            let revision = entity.read(cx).revision;
            if s.settings_revision != revision {
                s.settings_revision = revision;
                let prefs = browser_preferences::AppliedPreferences::read(&entity.read(cx).prefs);
                let search = entity.read(cx).prefs.search.clone();
                let previous = s.applied_preferences.clone();
                if previous.search.global_hotkey != prefs.search.global_hotkey {s.sync_hotkey_setting(cx);}
                if previous.use_system_file_icons != prefs.use_system_file_icons {
                    ui_icons::system::configure(prefs.use_system_file_icons, cx);
                }
                if previous.language != prefs.language {
                    s.close_file_context(cx);
                    s.close_chrome_menu();
                    s.close_view_menu(cx);
                    s.close_active_settings_picker(cx);
                    s.close_font_picker(cx);
                }
                s.applied_preferences = prefs.clone();
                if previous.cloud_folders != prefs.cloud_folders { s.sync_cloud_locations(cx); }
                let sort_changed = previous.sort.default.key != prefs.sort.default.key;
                let order_changed = previous.sort.default.descending != prefs.sort.default.descending;
                let grouping_changed = previous.sort.default.grouping != prefs.sort.default.grouping;
                let depth_changed = previous.recursive_depth != prefs.recursive_depth;
                // A changed default applies to new folder contexts. Existing
                // accepted queries and unsubmitted per-query scopes stay owned
                // by their tab instead of being rewritten by preferences.
                for t in &mut s.tabs {
                    if t.kind == TabKind::Directory {
                        if sort_changed {
                            t.options.sort = prefs.sort.default.key;
                        }
                        if order_changed {
                            t.options.descending = prefs.sort.default.descending;
                        }
                        if grouping_changed {
                            t.options.grouping = prefs.sort.default.grouping;
                        }
                        if depth_changed {
                            t.depth = prefs.recursive_depth;
                        }
                        if (sort_changed || order_changed || grouping_changed)
                            && t.directory_ticket.is_some()
                        {
                            let ticket = t.directory_ticket.unwrap();
                            let _ = s.directories.client.send(DirectoryCommand::Options {
                                ticket,
                                query_generation: t.query_generation,
                                options: t.options.clone(),
                            });
                        }
                    }
                }
                if previous.show_hidden != prefs.show_hidden {
                    s.sync_hidden_file_visibility(prefs.show_hidden,cx);
                }
                s.search_panel.update(cx, |panel, cx| {
                    let _ = panel.preferences(&search, cx);
                });
                s.update_search_page_preferences(&search, cx);
                if crate::search_usage::reproject_after_preferences(&previous.search, &prefs.search) {
                    s.sync_search_ranking(&search, previous.search.sort != prefs.search.sort || previous.search.descending != prefs.search.descending, cx);
                }
                if previous.font != prefs.font
                    || previous.name_size != prefs.name_size
                    || previous.details_size != prefs.details_size
                {
                    s.sync_font_settings(cx);
                }
                if depth_changed {
                    s.sync_depth_settings(cx);
                }
            }
            cx.notify();
        })
        .detach();
        let name_input = cx.new(|cx| input::Input::new("输入名称 · Enter 确认", theme.clone(), cx));
        cx.subscribe(&name_input, |s, _, _: &input::Submitted, cx| {
            s.submit_name(cx)
        })
        .detach();
        cx.observe(&name_input, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&name_input, |s, _, _: &input::Cancelled, cx| {
            s.cancel_inline_rename("escape", true, cx);
        }).detach();
        cx.subscribe(&name_input, |s, _, _: &input::Blurred, cx| {
            s.cancel_inline_rename("blur", false, cx);
        }).detach();
        let q = cx.new(|cx| input::Input::new("当前文件夹名称搜索 · Enter", theme.clone(), cx));
        let search_panel = cx.new(|cx| search_ui::SearchPanel::new(q.clone(), theme.clone(), cx));
        // Establish the independent surface before startup/session restores or query callbacks.
        if !primary { search_panel.update(cx, |panel, cx| panel.configure_independent(cx)); }
        search_panel.update(cx, |panel, cx| panel.configure_filter_commands(search_ui::FilterCommands {
            apply: ui_catalog::CommandId::SearchApply,
            clear_current: ui_catalog::CommandId::SearchClearCurrent,
            clear_all: ui_catalog::CommandId::SearchClearAll,
        }, cx));
        // An unsubmitted edit must immediately redraw Quick's More capability.
        cx.observe(&search_panel, |_, _, cx| cx.notify()).detach();
        cx.subscribe(
            &search_panel,
            |s, _, event: &search_ui::SearchEvent, cx| match event {
                search_ui::SearchEvent::Submit(saved) | search_ui::SearchEvent::Preview(saved) => {
                    if s.is_primary && s.search_panel.read(cx).is_folder_filter() {
                        s.request_instant_main_filter(saved.clone(),cx);
                    } else {
                        let remember = matches!(event, search_ui::SearchEvent::Submit(_));
                        s.submit_search_request(saved.clone(), remember, cx);
                    }
                }
                search_ui::SearchEvent::Sort(saved) => s.submit_search_sort(s.active, saved.clone(), cx),
                search_ui::SearchEvent::Cancel => s.cancel_search_only(cx),
                search_ui::SearchEvent::Edited => {
                    if s.is_primary && s.search_panel.read(cx).is_folder_filter() {s.invalidate_instant_main_filter(cx);}
                    else {s.cancel_search_only(cx);}
                }
                search_ui::SearchEvent::ClearHistory => s.preferences.update(cx, |state, cx| {
                    state.change(|p| p.search.clear_history(), cx)
                }),
            },
        )
        .detach();
        let history_panel = cx.new(|cx| operation_history::HistoryPanel::new(theme.clone(), cx));
        cx.subscribe(
            &history_panel,
            |s, _, action: &operation_history::HistoryAction, cx| {
                s.history_action(action.clone(), cx)
            },
        )
        .detach();
        let p = cx.new(|cx| {
            let mut value = input::Input::new("地址栏", theme.clone(), cx);
            value.chrome = false;
            value.role = input::InputRole::ChromeField;
            value
        });
        let f = cx.new(|cx| input::Input::new("已读取树筛选 · Enter", theme.clone(), cx));
        cx.subscribe(&f, |s, _, _: &input::Submitted, cx| {
            s.tabs[s.active].options.filter = s.filter_input.read(cx).buffer.text.clone();
            s.apply_options(cx);
        })
        .detach();
        cx.observe(&f, |_, _, cx| cx.notify()).detach();
        let depth = cx.new(|cx| input::Input::new("层数 1–65535", theme.clone(), cx));
        depth.update(cx, |p, _| {
            p.buffer.text = "1".into();
            p.buffer.selection = 1..1;
        });
        cx.subscribe(&depth, |s, _, _: &input::Submitted, cx| s.expand_depth(cx))
            .detach();
        cx.observe(&depth, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&q, |s, _, _: &input::Submitted, cx| {
            if !s.is_primary
                && s.tabs[s.active]
                    .view
                    .as_ref()
                    .is_some_and(|v| v.selected > 0)
            {
                s.system_command(SystemCommand::Open, CommandOrigin::Keyboard, None, cx);
            } else {
                s.submit_search_panel(cx)
            }
        })
        .detach();
        cx.subscribe(&p, |s, _, _: &input::Submitted, cx| {
            let path = s.path_input.read(cx).buffer.text.clone();
            s.navigate(path.into(), cx);
        })
        .detach();
        cx.observe(&theme, |s, theme, cx| {
            let skin = theme.read(cx).clone();
            // Session-memory persistence also republishes the theme. Geometry
            // belongs to prepare_view_geometry, which uses the calibrated Main
            // Details metrics and updates only when the layout actually changes.
            // Recomputing with raw theme row heights here transiently moved the
            // viewport and cancelled a newly opened inline rename before paint.
            s.last_row_height = skin.row_height;
            record(serde_json::json!({"event":"window_theme","hwnd":s.native_handle,"snapshot":theme.read(cx)}));cx.notify();
        }).detach();
        cx.observe(&q, |_, _, cx| cx.notify()).detach();
        cx.observe(&p, |_, _, cx| cx.notify()).detach();
        cx.observe(&operations, |s, hub, cx| {
            let rev = hub.read(cx).revision;
            if rev != s.seen_revision {
                let changes: Vec<fm_application::LocationChange> = hub
                    .read(cx)
                    .locations
                    .iter()
                    .filter(|(r, _)| *r > s.seen_revision)
                    .flat_map(|(_, c)| c.clone())
                    .collect();
                s.seen_revision = rev;
                let paths = changes
                    .iter()
                    .flat_map(|c: &fm_application::LocationChange| {
                        std::iter::once(c.source.path.clone())
                            .chain(c.destination.iter().map(|f| f.path.clone()))
                    })
                    .collect();
                let mut paths: Vec<PathBuf> = paths;
                paths.extend(hub.read(cx).changed_paths.clone());
                view_thumbnail_source::invalidate_changed_paths(&paths, cx);
                if hub.read(cx).resync_required {
                    let _ = s.directories.client.invalidate();
                } else {
                    let _ = s.directories.client.changed(paths);
                }
                if s.directories.client.locations(changes.clone()).is_err() {
                    let _ = s.directories.client.invalidate();
                }
                s.rebind_roots(changes, cx);
            }
            cx.notify();
        })
        .detach();
        cx.spawn(async move |s, cx| {
            loop {
                let probe = fm_contracts::directory_timing::enabled()
                    .then(std::time::Instant::now);
                let interval = Duration::from_millis(25);
                let wake_probe = timer_wake_probe::begin(interval);
                let (_, wake_sample) = timer_wake_probe::observe(
                    Timer::after(interval), wake_probe).await;
                if s.update(cx, |s, cx| {
                    let closure_us = wake_sample.as_ref().map(|sample| sample.elapsed_us());
                    if let (Some(start), Some(tab)) = (probe, s.tabs.get(s.active)) {
                        let elapsed = start.elapsed();
                        if timer_wake_probe::late_drain(interval, elapsed) {
                            fm_contracts::directory_timing::emit("ui_drain_timer_late",
                                &tab.session.directory, serde_json::json!({
                                    "ticket": tab.directory_ticket, "requested_ms": interval.as_secs_f64() * 1000.,
                                    "elapsed_ms": elapsed.as_secs_f64() * 1000.,
                                    "overrun_ms": elapsed.saturating_sub(interval).as_secs_f64() * 1000.,
                                    "clock": "monotonic_wall", "cause": "unclassified"}));
                        }
                    }
                    let identity = wake_sample.as_ref().and_then(|_| s.tabs.get(s.active))
                        .map(|tab| (tab.session.id, tab.directory_ticket.map(|t| t.generation)));
                    let drain_enter_us = wake_sample.as_ref().map(|sample| sample.elapsed_us());
                    s.drain(cx);
                    if let (Some(sample), Some(closure), Some(enter), Some((session, generation))) =
                        (wake_sample, closure_us, drain_enter_us, identity) {
                        timer_wake_probe::record(sample, s.native_handle, session, generation,
                            closure, enter);
                    }
                }).is_err() {
                    break;
                }
            }
        })
        .detach();
        host_recycle_page::track_browser(cx);
        let seen_revision = operations.read(cx).revision;
        let command_palette = command_palette::PaletteState::new(theme.clone(), cx);
        let nas_index_path = cx.new(|cx| input::Input::new(r"\\NAS\Share", theme.clone(), cx));
        let transfer_ui = transfer_ui::State::new(&theme, cx);
        let mut s = Self {
            window_title: Default::default(),
            operation_notice: Default::default(),
            top_tab_rename: None,
            blank_projection_recovery: None,
            bookmark_editor: None,
            bookmark_editor_return_focus: None,
            workspace,
            workspace_transfer: None,
            search_panel,
            advanced_search: false,
            tree_tools: false,
            view_menu: Default::default(),
            approved_chrome: Default::default(),
            file_context: Default::default(),
            file_context_warm: Default::default(),
            file_context_layout: Default::default(),
            file_context_icons: Default::default(),
            recent_actions_hover: None,
            directory_feedback: Default::default(),
            tags: Default::default(),
            profile_compat: Default::default(),
            preview_sidebar: false,
            sidebar_state: Default::default(),
            preview_resize: None,
            preview_body_height: Default::default(),
            inspector_pdf_page,
            preview_mode_focus: [cx.focus_handle(), cx.focus_handle()],
            history_panel,
            show_history: false,
            restore_history_focus: false,
            seen_history_revision: 0,
            pending_tab_transfer: None,
            batch_rename: None,
            index_management: index_management::State::for_tab_gpui_fixture(),
            is_primary: primary,
            session_io: None,
            session_leases: vec![],
            tab_checkpoint: None,
            session_closing: None,
            session_close_ready: false,
            session_close_failed: false,
            session_close_hidden: false,
            pending_tab_close: None,
            failed_tab_close: None,
            session_window: None,
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            search_activation: None,
            #[cfg(all(windows, feature = "experimental-native-filename-index"))]
            search_window_active: true,
            quick_presentation: Default::default(),
            quick_folder: Default::default(),
            quick_transition: None,
            quick_blur: None,
            quick_native_configured: false,
            last_quick_trace: None,
            pin_name,
            settings_query,
            pin_edit: None,
            selected_pin: None,
            functionality: Default::default(),
            collection: host_collection::State::new(cx.focus_handle()),
            git: None,
            lock_owners: None,
            properties: None,
            properties_focus_return: false,
            properties_requests: Default::default(),
            command_palette,
            nas_index_path,
            transfer_ui,
            picker_session: None,
            pending_rebind_retry: None,
            pending_pin_bindings: Default::default(),
            preferences: preferences.clone(),
            font_picker: Default::default(),
            pref_font,
            pref_name_size,
            pref_details_size,
            pref_depth,
            pref_hotkey,
            settings_revision: preferences.read(cx).revision,
            last_row_height: theme.read(cx).row_height,
            applied_preferences: browser_preferences::AppliedPreferences::read(&preferences.read(cx).prefs),
            settings_return_session: None,
            tabs: vec![],
            closed_tabs: Default::default(),
            pending_tree_left234: None,
            active: 0,
            runtime: Runtime::new(),
            directories: directories.unwrap_or_else(|| DirectoryRuntime::new().expect("private directory catalog")),
            directory_adapter_dirty: false,
            native_drags: Default::default(),
            drop_notice: Default::default(),
            directory_marquee: Default::default(),
            recycle_input: Default::default(),
            pending_operations: Default::default(),
            pending_drag_claims: Default::default(),
            waiting_file_paste: None,
            pending_folder_drop: None,
            operation_target_picker: None,
            conflict_card: Default::default(),
            operation_dialog: None,
            naming: None,
            restore_list_focus: false,
            name_input,
            filter_input: f,
            depth_input: depth,
            theme,
            operations,
            seen_revision,
            query_input: q,
            path_input: p,
            focus: cx.focus_handle(),
            target,
            root,
            menu: false,
            display,
            native_observer: None,
            native_handle: 0,
            last_scale: None,
            accessibility: None,
            accessibility_frame: None,
            focus_visibility: Default::default(),
            directory_paint_timing: Default::default(),
            directory_projection_timing: Default::default(),
            directory_progress_paint: Default::default(),
            accessibility_pending: vec![],
            accessibility_scheduled: false,
            accessibility_epoch: 1,
            accessibility_dispatch: false,
            accessibility_ids: Default::default(),
            accessibility_focus: Default::default(),
            scroll_drag: None,
            preview_selection: cx.new(|_| preview_window::Selection::default()),
            requested_preview: None,
            external_session: Default::default(),
            quick_preview: Default::default(),
            selected_file: Default::default(),
            item_interaction: Default::default(),
            workspace_policy: Default::default(),
        };
        s.sync_font_settings(cx);
        s.sync_depth_settings(cx);
        if primary {
            s.initialize_policy_startup(path, initial_file, cx);
        } else {
            // Quick owns one global query host, not the browser's saved directory tabs.
            // Shared query history remains available through SearchPreferences.
            s.add_tab(path,cx).expect("test tab admission");
        }
        s.update_path(cx);
        if !primary {
            // Establish idle/global state before this window is presented.
            // Empty input does not enumerate the index; filters alone remain searchable.
            let saved = s.search_panel.read(cx).snapshot(cx);
            s.submit_structured_search(saved, cx);
        }
        // Omitted fixture-only cloud discovery: no KnownFolder/user metadata.
        s
    }

}
// Transparent observer of the actual production source Div, not a new layout.
#[derive(Clone)]
struct SourceObservation { bounds:Bounds<Pixels>, hitbox:Hitbox, down_hovered:bool }
thread_local! { static SOURCES:RefCell<std::collections::BTreeMap<u64,SourceObservation>>=Default::default(); }
struct ObservedDiv {inner:Stateful<Div>,session:u64}
pub(crate) fn observe_source(inner:Stateful<Div>,session:u64)->AnyElement {ObservedDiv{inner,session}.into_any_element()}
fn rect_json(b:Bounds<Pixels>)->serde_json::Value {serde_json::json!([f32::from(b.origin.x),f32::from(b.origin.y),f32::from(b.size.width),f32::from(b.size.height)])}
thread_local! {
    static ENABLED:Cell<bool>=const{Cell::new(false)};
    static CONTROL:Cell<bool>=const{Cell::new(false)};
    static RENDER_CONTROL_DONE:Cell<bool>=const{Cell::new(false)};
    static STAGES:RefCell<Vec<(u64,&'static str)>>=const{RefCell::new(Vec::new())};
}
fn receipt(event:&str,value:serde_json::Value){if ENABLED.with(Cell::get){println!("{}",serde_json::json!({"gpui441":event,"value":value}));}}
pub(crate) fn reject_unisolated_host(){assert!(!ENABLED.with(Cell::get),"motion regression refuses unisolated new Host before capacity/runtime/window/Browser construction");}
pub(crate) fn motion_stage(stage:&'static str,session:u64,w:&Window){
    if ENABLED.with(Cell::get){STAGES.with(|s|{let mut s=s.borrow_mut();assert!(s.len()<64);s.push((session,stage));});receipt(stage,serde_json::json!({"window":format!("{:?}",w.window_handle().window_id()),"session":session}));}
}
pub(crate) fn observe_render(s:&Browser,w:&Window,cx:&App){
    receipt("production_browser_render",serde_json::json!({"owner":format!("{:?}",s.session_window.map(|h|h.window_id())),"active":cx.has_active_drag(),"window_active":w.is_window_active(),"moving":s.functionality.insertion.borrow().moving(Instant::now()),"sessions":s.tabs.iter().map(|t|t.session.id).collect::<Vec<_>>()}));
    if ENABLED.with(Cell::get)&&CONTROL.with(Cell::get)&&!RENDER_CONTROL_DONE.with(Cell::get){
        receipt("render_context_frame_before",serde_json::json!({"control_only":true}));
        w.request_animation_frame();
        RENDER_CONTROL_DONE.with(|v|v.set(true));
        receipt("render_context_frame_after",serde_json::json!({"control_only":true}));
    }
}
impl IntoElement for ObservedDiv {type Element=Self;fn into_element(self)->Self{self}}
impl Element for ObservedDiv {
    type RequestLayoutState=<Div as Element>::RequestLayoutState;
    type PrepaintState=<Div as Element>::PrepaintState;
    fn id(&self)->Option<ElementId>{Element::id(&self.inner)}
    fn source_location(&self)->Option<&'static std::panic::Location<'static>>{self.inner.source_location()}
    fn request_layout(&mut self,id:Option<&GlobalElementId>,inspector:Option<&InspectorElementId>,w:&mut Window,cx:&mut App)->(LayoutId,Self::RequestLayoutState){self.inner.request_layout(id,inspector,w,cx)}
    fn prepaint(&mut self,id:Option<&GlobalElementId>,inspector:Option<&InspectorElementId>,b:Bounds<Pixels>,state:&mut Self::RequestLayoutState,w:&mut Window,cx:&mut App)->Self::PrepaintState{
        let h=self.inner.prepaint(id,inspector,b,state,w,cx);
        if let Some(h)=h.clone(){SOURCES.with(|v|{v.borrow_mut().insert(self.session,SourceObservation{bounds:b,hitbox:h.clone(),down_hovered:false});});receipt("source_div_prepaint",serde_json::json!({"session":self.session,"bounds":rect_json(b),"hitbox":rect_json(h.bounds),"mask":rect_json(h.content_mask.bounds)}));}
        h
    }
    fn paint(&mut self,id:Option<&GlobalElementId>,inspector:Option<&InspectorElementId>,b:Bounds<Pixels>,state:&mut Self::RequestLayoutState,h:&mut Self::PrepaintState,w:&mut Window,cx:&mut App){
        self.inner.paint(id,inspector,b,state,h,w,cx);
        if let Some(hit)=h.clone(){let down=hit.clone();let session=self.session;
            w.on_mouse_event(move|e:&MouseDownEvent,phase,w,_|{let hovered=down.is_hovered(w);if phase==DispatchPhase::Bubble&&e.button==MouseButton::Left&&hovered{SOURCES.with(|v|{if let Some(o)=v.borrow_mut().get_mut(&session){o.down_hovered=true;}});}receipt("source_down",serde_json::json!({"session":session,"phase":format!("{phase:?}"),"hovered":hovered,"contains":down.bounds.contains(&e.position)}));});
            w.on_mouse_event(move|e:&MouseMoveEvent,phase,w,cx|{receipt("source_move",serde_json::json!({"session":session,"phase":format!("{phase:?}"),"hovered":hit.is_hovered(w),"contains":hit.bounds.contains(&e.position),"active":cx.has_active_drag()}));});
        }
    }
}
#[link(name="user32")]
unsafe extern "system" {fn GetForegroundWindow()->isize;fn GetWindowThreadProcessId(hwnd:isize,pid:*mut u32)->u32;fn IsWindowVisible(hwnd:isize)->i32;}
fn source(session:u64)->SourceObservation {SOURCES.with(|v|v.borrow().get(&session).cloned().expect("actual production source Div required"))}
#[test]
#[ignore="requires explicit fresh owned GPUI fixture and bounded controller"]
fn no_hover_change_and_real_render_context_control(){run_owned_motion(false);}
#[test]
#[ignore="requires explicit fresh owned GPUI fixture and bounded controller"]
fn target_move_reorders_without_event_context_panic(){run_owned_motion(true);}
fn run_owned_motion(target_move:bool){
    ENABLED.with(|v|v.set(true));CONTROL.with(|v|v.set(!target_move));
    let root=PathBuf::from(std::env::var_os("FM_TAB_GPUI_ROOT").expect("explicit owned fixture"));
    assert!(root.is_absolute()&&root.is_dir());
    assert!(root.starts_with(std::path::Path::new("C:/FilesMate-QA/development"))&&root.file_name()==Some(std::ffi::OsStr::new("fixture")),"explicit fresh owned controller fixture required");
    let sample=root.join("sample");std::fs::create_dir(&sample).unwrap();
    let alpha=sample.join("alpha");let bravo=sample.join("bravo");let target=sample.join("target");
    for p in [&alpha,&bravo,&target]{std::fs::create_dir(p).unwrap();}
    let scope=fm_application::ReadScope::private(vec![sample.clone()]).unwrap();assert!(!scope.volume_allowed());
    fm_application::configure_index_read_scope(scope).unwrap();fm_application::configure_data_directory(&root.join("data")).unwrap();
    #[cfg(feature = "experimental-compact-index")]
    let directory_owner = crate::compact_product_startup::start_external().unwrap();
    TRACE.set(root.join("trace.jsonl")).unwrap();
    let initial=fm_platform_windows::locate(&alpha).unwrap();let directories=DirectoryRuntime::new().unwrap();
    let(store,mut loaded)=fm_settings::Store::open(root.join("settings"),None).unwrap();
    loaded.snapshot.preferences.navigation.initialized=true;loaded.snapshot.preferences.navigation.restore=false;
    loaded.snapshot.preferences.use_system_file_icons=false;loaded.snapshot.preferences.view.default_recursive=false;
    // Ordinary valid preference: avoid mounting drive-capacity discovery. No fake native state.
    loaded.snapshot.preferences.sidebar.retracted=true;loaded.snapshot.preferences.validate().unwrap();
    let outcome:Rc<RefCell<Option<std::thread::Result<()>>>>=Default::default();let done=outcome.clone();
    receipt("before_application",serde_json::json!({"pid":std::process::id(),"foreground":unsafe{GetForegroundWindow()},"sidebar_retracted":true,"physical_held":false,"second_tear_off":"NOT_RUN: unadapted new Host Browser constructor I/O"}));
    Application::new().with_assets(ui_icons::Assets).run(move|cx|{
        let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
            let theme=cx.new(|_|loaded.snapshot.preferences.theme(loaded.snapshot.revision));
            let preferences=cx.new(|_|settings::State::new(store,loaded,theme.clone()));cx.set_global(settings::Shared(preferences));
            let ops=cx.new(|cx|OperationHub::new(vec![sample.clone()],false,cx));
            let host=cx.new(|cx|Browser::for_tab_gpui_fixture(alpha,sample,target,theme,ops,None,true,None,Some(directories),Some(initial),cx));
            host.update(cx,|s,cx|{s.add_tab(bravo,cx).expect("test tab admission");});
            let before=host.read(cx).tabs.iter().map(|t|t.session.id).collect::<Vec<_>>();assert_eq!(before.len(),2);
            let for_root=host.clone();
            let window=cx.open_window(WindowOptions{focus:true,show:true,kind:WindowKind::Normal,
                window_bounds:Some(WindowBounds::Windowed(Bounds::new(point(px(40.),px(40.)),size(px(1000.),px(650.))))),
                ..Default::default()},move|_,_|for_root).unwrap();
            let owner=host.entity_id();let source_session=before[1];let destination_session=before[0];
            let deferred=Rc::new(Cell::new(false));let later=deferred.clone();
            AnyWindowHandle::from(window).update(cx,|root,w,cx|{
                let actual=root.downcast::<Browser>().ok().expect("actual Browser window root");assert_eq!(actual.entity_id(),owner);
                let hwnd=host_search::native_window_handle(w);let mut pid=0;unsafe{GetWindowThreadProcessId(hwnd,&mut pid);}
                receipt("owned_window",serde_json::json!({"pid":pid,"hwnd":hwnd,"active":w.is_window_active(),"visible":unsafe{IsWindowVisible(hwnd)},"foreground":unsafe{GetForegroundWindow()},"root_type":"Browser"}));
                assert_ne!(hwnd,0);assert_eq!(pid,std::process::id());assert_ne!(unsafe{IsWindowVisible(hwnd)},0);
                host.update(cx,|s,cx|{s.native_handle=hwnd;s.session_window=Some(w.window_handle());cx.observe_window_activation(w,|s,w,cx|{receipt("platform_activation_callback",serde_json::json!({"active":w.is_window_active(),"drag":cx.has_active_drag(),"sessions":s.tabs.iter().map(|t|t.session.id).collect::<Vec<_>>()}));}).detach();});
                // Never call activate_window: Windows' explicit implementation synthesizes input.
                assert!(w.is_window_active(),"ordinary creation did not naturally establish GPUI active; STOP before gesture");
                assert!(!cx.has_active_drag());
                let a=source(source_session);let target=source(destination_session);
                let from=a.bounds.origin+point(a.bounds.size.width*0.35,a.bounds.size.height*0.5);
                let to=from+point(px(12.),px(0.));
                let release=target.bounds.origin+point(target.bounds.size.width*0.35,target.bounds.size.height*0.5);
                receipt("source_geometry",serde_json::json!({"source_session":source_session,"target_session":destination_session,"source":rect_json(a.bounds),"hitbox":rect_json(a.hitbox.bounds),"mask":rect_json(a.hitbox.content_mask.bounds),"from":[f32::from(from.x),f32::from(from.y)],"to":[f32::from(to.x),f32::from(to.y)],"release":[f32::from(release.x),f32::from(release.y)]}));
                assert!(a.bounds.contains(&from)&&a.bounds.contains(&to)&&a.hitbox.bounds.contains(&from)&&a.hitbox.bounds.contains(&to)&&a.hitbox.content_mask.bounds.contains(&from)&&a.hitbox.content_mask.bounds.contains(&to));
                assert!(target.hitbox.bounds.contains(&release)&&target.hitbox.content_mask.bounds.contains(&release));
                w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position:from,modifiers:Modifiers::default(),click_count:1,first_mouse:false}),cx);
                assert!(!cx.has_active_drag());assert!(source(source_session).down_hovered,"actual original Div down Bubble admission");
                w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:to,pressed_button:Some(MouseButton::Left),modifiers:Modifiers::default()}),cx);
                let drag=tab_detach::fixture_live_drag(cx).expect("original on_drag must arm the actual payload");
                receipt("after_constructor",serde_json::json!({"active":cx.has_active_drag(),"window_active":w.is_window_active(),"session":drag.session,"preview_width":tab_detach::preview_width(&drag,cx),"placeholder":tab_detach::source_placeholder(owner,source_session,cx)}));
                assert!(cx.has_active_drag());assert_eq!(drag.session,source_session);assert_eq!(drag.source.entity_id(),owner);
                assert!(tab_detach::preview_width(&drag,cx).is_some());assert!(tab_detach::source_placeholder(owner,source_session,cx));
                receipt("before_active_full_draw",serde_json::json!({"active":cx.has_active_drag(),"window_active":w.is_window_active()}));
                w.draw(cx).clear();
                receipt("after_active_full_draw",serde_json::json!({"active":cx.has_active_drag(),"window_active":w.is_window_active()}));
                assert!(cx.has_active_drag()&&w.is_window_active(),"full active Browser render/preview must return with live drag");
                // A1 re-enters the unchanged own-source/no-hover path. A2/B1 use the real target.
                let destination=if target_move{release}else{to};
                receipt("before_motion_event",serde_json::json!({"target_move":target_move}));
                w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position:destination,pressed_button:Some(MouseButton::Left),modifiers:Modifiers::default()}),cx);
                receipt("after_motion_event",serde_json::json!({"target_move":target_move,"active":cx.has_active_drag()}));
                assert!(cx.has_active_drag());
                if target_move {
                    let stages=STAGES.with(|s|s.borrow().clone());
                    assert!(stages.iter().any(|(id,s)|*id==destination_session&&*s=="event_frame_before"));
                    assert!(stages.iter().any(|(id,s)|*id==destination_session&&*s=="event_frame_after"));
                    assert!(host.read(cx).functionality.insertion.borrow().moving(Instant::now()),"real hover starts animation");
                    receipt("before_hover_full_draw",serde_json::json!({"active":true,"moving":true}));
                    w.draw(cx).clear();
                    receipt("after_hover_full_draw",serde_json::json!({"active":cx.has_active_drag(),"window_active":w.is_window_active()}));
                    assert!(cx.has_active_drag()&&w.is_window_active());
                    // New Host construction is fail-fast guarded before any runtime/window side effect.
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position:release,modifiers:Modifiers::default(),click_count:1}),cx);
                    receipt("after_release",serde_json::json!({"active":cx.has_active_drag(),"window_active":w.is_window_active(),"handled":drag.handled.get(),"sessions":host.read(cx).tabs.iter().map(|t|t.session.id).collect::<Vec<_>>()}));
                    assert!(!cx.has_active_drag());assert!(drag.handled.get());assert!(!tab_detach::source_placeholder(owner,source_session,cx));
                    assert_eq!(host.read(cx).tabs.iter().map(|t|t.session.id).collect::<Vec<_>>(),vec![source_session,destination_session],"actual stable session reorder required");
                }else{
                    assert!(STAGES.with(|s|s.borrow().is_empty()),"no hover change must not request event-context frame");
                    assert!(RENDER_CONTROL_DONE.with(Cell::get),"real Browser render frame control must return");
                    assert!(!host.read(cx).functionality.insertion.borrow().moving(Instant::now()));
                    host.update(cx,|s,cx|{assert!(s.cancel_pointer_gestures("motion_no_hover_control",w,cx));});
                    assert!(!cx.has_active_drag());assert!(!tab_detach::source_placeholder(owner,source_session,cx));
                    assert_eq!(host.read(cx).tabs.iter().map(|t|t.session.id).collect::<Vec<_>>(),before);
                    receipt("normal_no_hover_cancelled",serde_json::json!({"active":false}));
                }
                w.defer(cx,move|_,_|{later.set(true);receipt("generic_window_defer",serde_json::json!({"reached":true}));});assert!(!deferred.get());
            }).unwrap();
            assert!(deferred.get(),"real effect flush required");
            AnyWindowHandle::from(window).update(cx,|_,w,cx|{w.draw(cx).clear();assert!(!cx.has_active_drag());w.remove_window();}).unwrap();
            receipt("normal_terminal",serde_json::json!({"root":"Browser","deferred":deferred.get(),"second_tear_off":"NOT_RUN"}));
        }));
        *done.borrow_mut()=Some(result);cx.quit();
    });
    fm_application::shutdown_index_background();
    #[cfg(feature = "experimental-compact-index")]
    directory_owner.shutdown(Duration::from_secs(30)).unwrap();
    let result=outcome.borrow_mut().take().expect("real GPUI callback terminal required");if let Err(primary)=result{std::panic::resume_unwind(primary);}
}
