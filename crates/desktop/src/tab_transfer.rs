use super::*;
use navigation::TabDrag;

pub(super) struct Pending {
    drag: TabDrag,
    destination: WindowHandle<Browser>,
    before: Option<u64>,
    deadline: Instant,
}
#[derive(Default)]
struct Gate(Option<WeakEntity<Browser>>);
impl Global for Gate {}

impl Browser {
    pub(super) fn workspace_snapshot(&self, cx: &App) -> fm_settings::Navigation {
        let mut nav = if self.is_primary {
            self.preferences.read(cx).prefs.navigation.clone()
        } else {
            self.preferences.read(cx).prefs.search_navigation.clone()
        };
        let indexes = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (t.kind == TabKind::Directory && t.pending_tab_admission.is_none()).then_some(i))
            .collect::<Vec<_>>();
        nav.tabs = indexes.iter().filter_map(|i| self.saved_tab(*i)).collect();
        let active = if self.tabs[self.active].kind == TabKind::Directory {
            self.tabs[self.active].session.id
        } else {
            self.settings_return_session
                .unwrap_or(self.tabs[indexes[0]].session.id)
        };
        nav.active = indexes
            .iter()
            .position(|i| self.tabs[*i].session.id == active)
            .unwrap_or(0);
        nav.closed = self.closed_tabs.iter().filter_map(|c| c.saved.as_ref()).filter(|saved| saved.options.index_directory.is_none()).cloned().collect();
        nav.initialized = true;
        nav
    }
    pub(super) fn captured_tab_drag(&self, index: usize, cx: &Context<Self>) -> TabDrag {
        let t = &self.tabs[index];
        TabDrag {
            source: cx.entity().downgrade(),
            handled: Default::default(),
            session: t.session.id,
            ticket: t.directory_ticket,
            revision: if t.sleeping {
                None
            } else {
                t.view.as_ref().map(|v| v.revision)
            },
            bound: if t.pending_tab_admission.is_some()||directory_startup::transfer_pending(t.pending_directory_startup.as_ref()){None}else{t.root_file.clone()},
            sleeping: t.sleeping,
            label: t
                .session
                .directory
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| t.session.directory.display().to_string()),
            theme: self.theme.clone(),
        }
    }
    pub(super) fn drop_tab(&mut self, drag: &TabDrag, before: u64, cx: &mut Context<Self>) {
        drag.handled.set(true);
        if workspace_host::drop_tab(self, drag, Some(before), cx) { return; }
        if drag.source.entity_id() == cx.entity_id() {
            self.move_tab(drag.session, before, cx);
            return;
        }
        let Some(destination) = self.session_window.and_then(|w| w.downcast::<Browser>()) else {
            return;
        };
        if drag
            .source
            .update(cx, |source, cx| {
                source.request_tab_transfer(drag.clone(), destination, Some(before), cx)
            })
            .is_err()
        {
            self.operation_error(fm_settings::localization::tr("来源窗口已关闭，标签未移入").into(), cx);
        }
    }
    pub(super) fn drop_tab_end(&mut self, drag: &TabDrag, cx: &mut Context<Self>) {
        drag.handled.set(true);
        if workspace_host::drop_tab(self, drag, None, cx) { return; }
        if drag.source.entity_id() == cx.entity_id() {
            let last = self.tabs.last().unwrap().session.id;
            self.move_tab(drag.session, last, cx);
            return;
        }
        let Some(destination) = self.session_window.and_then(|w| w.downcast::<Browser>()) else {
            return;
        };
        if drag
            .source
            .update(cx, |source, cx| {
                source.request_tab_transfer(drag.clone(), destination, None, cx)
            })
            .is_err()
        {
            self.operation_error(fm_settings::localization::tr("来源窗口已关闭，标签未移入").into(), cx);
        }
    }
    pub(super) fn transfer_active_to_other_window(&mut self, cx: &mut Context<Self>) {
        workspace_host::transfer_to_file_window(self, cx);
    }
    fn clear_transfer_gate(&self, cx: &mut Context<Self>) {
        if cx
            .try_global::<Gate>()
            .and_then(|g| g.0.as_ref())
            .is_some_and(|s| s.entity_id() == cx.entity_id())
        {
            cx.global_mut::<Gate>().0 = None;
        }
    }
    pub(super) fn cancel_tab_transfer(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.pending_tab_transfer.take() {
            record(
                serde_json::json!({"event":"tab_transfer_cancelled","session":p.drag.session,"reason":"source closing or cancelled; source retained"}),
            );
        }
        self.clear_transfer_gate(cx);
    }
    fn request_tab_transfer(
        &mut self,
        drag: TabDrag,
        destination: WindowHandle<Browser>,
        before: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if cx.try_global::<Gate>().is_none() {
            cx.set_global(Gate::default());
        }
        if cx
            .global::<Gate>()
            .0
            .as_ref()
            .and_then(|w| w.upgrade())
            .is_some()
        {
            self.operation_error(fm_settings::localization::tr("正在处理另一个标签转移，来源保持").into(), cx);
            return;
        }
        let Some(t) = self.tabs.iter().find(|t| t.session.id == drag.session) else {
            self.operation_error(fm_settings::localization::tr("来源标签已关闭或改变，未转移").into(), cx);
            return;
        };
        if directory_startup::transfer_pending(t.pending_directory_startup.as_ref()) || t.kind != TabKind::Directory
            || drag.bound.is_none()
            || t.unavailable
            || t.relocating
            || self.session_closing.is_some()
            || self.pending_tab_close.is_some()
            || self.naming.is_some()
            || self.batch_rename.is_some()
        {
            self.operation_error(fm_settings::localization::tr("标签尚未就绪或名称编辑/关闭未结束，来源保持").into(), cx);
            return;
        }
        self.pending_tab_transfer = Some(Pending {
            drag,
            destination,
            before,
            deadline: Instant::now() + Duration::from_secs(4),
        });
        cx.global_mut::<Gate>().0 = Some(cx.entity().downgrade());
        let p = self.pending_tab_transfer.as_ref().unwrap();
        record(
            serde_json::json!({"event":"tab_transfer_requested","session":p.drag.session,"ticket":p.drag.ticket,"revision":p.drag.revision,"bound":p.drag.bound,"source_hwnd":self.native_handle,"before_session":before}),
        );
        self.operation_error(fm_settings::localization::tr("正在保存标签视图并移入另一个窗口").into(), cx);
    }
    pub(super) fn tab_transfer_tick(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.pending_tab_transfer.take() else {
            return;
        };
        let mut fail = None;
        let index = self
            .tabs
            .iter()
            .position(|t| t.session.id == p.drag.session);
        if let Some(i) = index {
            let t = &self.tabs[i];
            if t.directory_ticket != p.drag.ticket
                || t.root_file != p.drag.bound
                || t.sleeping != p.drag.sleeping
                || (!t.sleeping && t.view.as_ref().map(|v| v.revision) != p.drag.revision)
            {
                fail = Some(fm_settings::localization::tr("来源标签在拖动后已变化，未转移").to_string());
            }
        } else {
            fail = Some(fm_settings::localization::tr("来源标签已关闭，未转移").into());
        }
        if self.session_closing.is_some() {
            fail = Some(fm_settings::localization::tr("来源窗口正在关闭，标签保持").into());
        }
        if Instant::now() >= p.deadline {
            fail = Some(fm_settings::localization::tr("标签视图或目标窗口未就绪，来源保持；稍后重试").into());
        }
        if let Some(error) = fail {
            self.clear_transfer_gate(cx);
            self.operation_error(error.clone(), cx);
            record(
                serde_json::json!({"event":"tab_transfer_rejected","session":p.drag.session,"reason":error}),
            );
            return;
        }
        let index = index.unwrap();
        let revision = self.operations.read(cx).revision;
        if !self.pending_operations.is_empty()
            || !self.tab_close_ready(index, cx)
            || self.seen_revision != revision
        {
            self.pending_tab_transfer = Some(p);
            return;
        }
        let source_session = self.tabs[index].session.id;
        let source_client = self.directories.client.clone();
        let source_active = self.tabs[self.active].session.id;
        let fallback = self.saved_tab(index).unwrap();
        let result=p.destination.update(cx,|destination,_window,dcx|->Result<Option<(fm_settings::Navigation,bool)>,String> {
            if destination.session_closing.is_some() || destination.pending_tab_close.is_some()
                || destination.pending_tab_transfer.is_some() || destination.naming.is_some() || destination.batch_rename.is_some() {
                return Err(fm_settings::localization::tr("目标窗口正在编辑或关闭，标签保持").into());
            }
            if destination.seen_revision!=revision || !destination.pending_operations.is_empty() {return Ok(None);}
            if destination.tabs.len()>=fm_settings::TAB_LIMIT {return Err(fm_settings::localization::tr("目标窗口标签已达32个，来源保持").into());}
            destination.preflight_tab_record(&fallback.directory.path,TabKind::Directory,Some(&fallback),dcx)?;
            destination.tabs.try_reserve(1).map_err(|_|"Destination cannot allocate a tab; source retained")?;
            self.tabs.try_reserve(1).map_err(|_|"Source cannot allocate recovery Home; source retained")?;
            let to=match p.before {
                Some(session)=>destination.tabs.iter().position(|t|t.session.id==session).ok_or(fm_settings::localization::tr("目标标签已关闭或转移，来源保持"))?,
                None=>destination.tabs.len(),
            };
            // One foreground callback moves ownership and the whole logical tab.
            // No backend panel recreation or catalog/index serialization occurs.
            #[cfg(feature="experimental-compact-index")]
            let experimental_pane=self.tabs[index].experimental.as_ref().map(|p|p.pane);
            #[cfg(not(feature="experimental-compact-index"))]
            let experimental_transferred=false;
            #[cfg(feature="experimental-compact-index")]
            let experimental_transferred=if let Some(pane)=experimental_pane {
                crate::pane_dispatch::transfer(pane,dcx.entity().downgrade(),dcx)?;true
            }else{false};
            if experimental_transferred {
                // The complete Tab, pending intent and lifetime token move below.
                // Global Registry retains native panel and reply relay ownership.
            } else if self.tabs[index].directory_ticket.is_some() {
                source_client.handoff_to(source_session,&destination.directories.client)?;
            } else if !self.tabs[index].sleeping {
                return Err(fm_settings::localization::tr("来源目录尚未就绪，标签保持").into());
            }
            let mut tab=self.tabs.remove(index);
            let (_old_preview,_cancel)=tab.session.begin(Lane::Preview);
            if let Some(media)=tab.media.take() {media.update(dcx,|m,cx|m.deactivate(cx));}
            crate::preview_images::replace(&mut tab.image, None, dcx);
            let sleeping=tab.sleeping;
            if fm_application::is_media(tab.primary.as_ref().map(|(_,f)|f.path.as_path()).unwrap_or(&tab.session.directory)) {
                tab.defer_restored_media=true;tab.preview=UiText::message("媒体选择已移入；打开预览后加载播放");
            }
            // The destination's active shared Inspector owns the next request. The
            // canceled lane above prevents reuse of the source actor's completed cache.
            let old_active=destination.tabs[destination.active].session.id;
            destination.tabs.insert(to,tab);
            destination.active=if sleeping {destination.tabs.iter().position(|t|t.session.id==old_active).unwrap()}else{to};
            destination.accessibility_epoch+=1;destination.restore_list_focus=true;
            destination.update_path(dcx);
            let nav=destination.workspace_snapshot(dcx);
            record(serde_json::json!({"event":"tab_transfer_arrived","session":source_session,"hwnd":destination.native_handle,"ticket":destination.tabs[to].directory_ticket,"primary":destination.tabs[to].primary,"selected":destination.tabs[to].view.as_ref().map(|v|v.selected),"query":destination.tabs[to].options.query,"anchor":destination.tabs[to].top_row,"sleeping":sleeping,"back":destination.tabs[to].back.len(),"forward":destination.tabs[to].forward.len(),"tab_count":destination.tabs.len()}));
            dcx.notify();Ok(Some((nav,destination.is_primary)))
        });
        match result {
            Ok(Ok(None)) => {
                self.pending_tab_transfer = Some(p);
                return;
            }
            Ok(Ok(Some((destination_nav, destination_primary)))) => {
                if !self.tabs.iter().any(|t| t.kind == TabKind::Directory) {
                    // Capacity was reserved before handoff. Home needs no actor or settings record.
                    let recovery=self.ensure_recovery_home(cx).expect("pre-reserved recovery Home");
                    record(serde_json::json!({"event":"tab_transfer_source_replacement","session":self.tabs[recovery].session.id,"moved_session":source_session}));
                }
                self.active = self
                    .tabs
                    .iter()
                    .position(|t| t.session.id == source_active)
                    .unwrap_or(index.min(self.tabs.len() - 1));
                if self.settings_return_session == Some(source_session) {
                    self.settings_return_session = self
                        .tabs
                        .iter()
                        .find(|t| t.kind == TabKind::Directory)
                        .map(|t| t.session.id);
                }
                if self.failed_tab_close == Some(source_session) {
                    self.failed_tab_close = None;
                }
                self.accessibility_epoch += 1;
                self.restore_list_focus = true;
                self.update_path(cx);
                let source_nav = self.workspace_snapshot(cx);
                let source_primary = self.is_primary;
                self.preferences.update(cx, |state, cx| {
                    state.change(
                        |prefs| {
                            if source_primary {
                                prefs.navigation = source_nav;
                            } else {
                                prefs.search_navigation = source_nav;
                            }
                            if destination_primary {
                                prefs.navigation = destination_nav;
                            } else {
                                prefs.search_navigation = destination_nav;
                            }
                        },
                        cx,
                    )
                });
                self.operation_error(fm_settings::localization::tr("标签已移入另一个窗口").into(), cx);
                record(
                    serde_json::json!({"event":"tab_transfer_committed","session":source_session,"source_hwnd":self.native_handle,"settings_revision":self.preferences.read(cx).revision,"source_sessions":self.tabs.iter().map(|t|t.session.id).collect::<Vec<_>>(),"source_closed_history":self.closed_tabs.len()}),
                );
                cx.notify();
            }
            Ok(Err(e)) => self.operation_error(e, cx),
            Err(_) => self.operation_error(fm_settings::localization::tr("目标窗口已关闭，来源标签保持").into(), cx),
        }
        self.clear_transfer_gate(cx);
    }
}
