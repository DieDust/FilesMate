//! Reference drag adapters. File mutation always goes through OperationHub.
use super::*;
use fm_application::collection::Captured;
use crate::navigation_drop::{ReferenceDropTarget, prepare_reference_drop};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[derive(Clone, Copy)]
struct ReferencePreview {
    target: EntityId,
    target_revision: u64,
    source_revision: u64,
    result: crate::navigation_drop::ReferenceDropPreview,
}

#[derive(Clone)]
pub(crate) struct ReferenceDrag {
    original:Arc<Collection>,
    captured:Arc<Captured>,
    preferences:Entity<settings::State>,
    preview: Rc<Cell<[Option<ReferencePreview>; 2]>>,
}
impl ReferenceDrag {
    pub(crate) fn files(&self) -> &[LocatedFile] { &self.captured.files }
    pub(crate) fn preview_references(
        &self, target: &Entity<settings::State>, surface: fm_settings::bookmarks::Surface, cx: &App,
    ) -> crate::navigation_drop::ReferenceDropPreview {
        use crate::navigation_drop::{ReferenceDropPreview, reference_incoming_preview};
        use fm_settings::bookmarks::Surface;
        let target_settings = target.read(cx);
        let source_revision = self.preferences.read(cx).revision;
        let slot = match surface { Surface::Bar => 0, Surface::Sidebar => 1 };
        let mut previews = self.preview.get();
        if let Some(preview) = previews[slot].filter(|preview| preview.target == target.entity_id()
            && preview.target_revision == target_settings.revision && preview.source_revision == source_revision) {
            return preview.result;
        }
        // The target checks its anchor separately. Insertion order does not
        // change whether the same set of references fits on this surface.
        let result = if self.current(cx) {
            reference_incoming_preview(&target_settings.prefs, surface, None, self.files().len(), Some(self.files()))
        } else {
            ReferenceDropPreview::Rejected
        };
        previews[slot] = Some(ReferencePreview {
            target: target.entity_id(), target_revision: target_settings.revision, source_revision, result,
        });
        self.preview.set(previews);
        result
    }
    pub(crate) fn current(&self,cx:&App)->bool {
        &self.preferences.read(cx).prefs.collection==self.original.as_ref()
            && bridge::unchanged_capture(&self.original,&self.captured)
    }
}

/// Reference insertion and treating a saved filesystem directory as a destination are distinct gestures.
#[derive(Clone)]
pub(crate) enum DropDestination {
    References(ReferenceDropTarget),
    Tabs,
    PaneTabs(workspace_host::FolderTabTarget),
    Directory { file: LocatedFile, origin: CommandOrigin, row: Option<RowId> },
    Recycle { origin: CommandOrigin },
}
impl DropDestination {
    pub(crate) fn bookmark_group(folder: u64) -> Self {
        Self::References(ReferenceDropTarget::Folder(folder))
    }
}

enum PreparedDrop {
    Files { files: Vec<LocatedFile>, kind: Option<OperationKind> },
    Recycle(FileRequest),
}

impl Browser {
    pub(crate) fn recycle_file_drop_target(&self, target: Stateful<Div>, origin: CommandOrigin,
        priority: u8, cx: &mut Context<Self>) -> Stateful<Div> {
        target
            .on_drag_move(move |event: &DragMoveEvent<FileDrag>, w, cx| {
                crate::drag_destination::offer_recycle(event, w, cx, priority, event.bounds);
            })
            .on_drop(cx.listener(move |s, files: &FileDrag, w, cx| {
                s.receive_internal_drop(files, DropDestination::Recycle { origin }, w.modifiers(), cx);
                cx.stop_propagation();
            }))
    }

    pub(crate) fn receive_internal_drop(&mut self, source: &FileDrag,
        destination: DropDestination, modifiers: Modifiers, cx: &mut Context<Self>) {
        if !source.claim.valid() {self.operation_error("Selection changed before drag handoff; no operation was started".into(),cx);return;}
        if !source.claim.take() { return; }
        let incoming = if matches!(destination, DropDestination::References(_))
            && let Some(files) = self.bound_reference_files(source, cx.entity_id().as_u64())
        {
            // Reference preflight below still inspects every identity and rejects
            // links, incomplete selections, cancellation and stale destinations.
            Incoming::ReferenceFiles(files, source.claim.clone())
        } else {
            Incoming::Internal(source.source.clone(), source.claim.clone())
        };
        self.receive_drop(incoming, destination, modifiers, cx);
    }

    pub(crate) fn receive_external_drop(&mut self, paths: &ExternalPaths,
        destination: DropDestination, modifiers: Modifiers, cx: &mut Context<Self>) {
        if paths.move_transfer().is_some() {
            match destination {
                DropDestination::Directory{file,origin,row}=>self.receive_native_move(paths,file,origin,row,cx),
                DropDestination::References(_)|DropDestination::Tabs|DropDestination::PaneTabs(_)|DropDestination::Recycle{..}=>self.navigation_drop_notice(fm_settings::localization::tr("系统移动只能投放到文件目录；未添加导航引用").into(),cx),
            }
            return;
        }
        if matches!(destination, DropDestination::Recycle { .. }) { return; }
        // A path-only or unnegotiated platform event is still COPY-only.
        if matches!(destination, DropDestination::Directory { .. })
            && (modifiers.shift || modifiers.alt) {
            self.navigation_drop_notice(fm_settings::localization::tr("系统入站拖放目前只支持复制；未执行移动或链接").into(), cx);
            return;
        }
        self.receive_drop(Incoming::External(paths.paths().to_vec()), destination, modifiers, cx);
    }

    pub(crate) fn bookmark_group_drop_from_pin(&mut self, drag: &navigation::PinDrag, folder: u64, cx: &mut Context<Self>) {
        use fm_settings::bookmarks::Surface;
        if drag.surface == Surface::Bar {
            self.drop_bookmark_in_group(drag, Some(folder), None, cx);
            return;
        }
        let pins = self.preferences.read(cx).prefs.navigation.references(Surface::Sidebar);
        let file = (pins == drag.original.as_ref()).then(|| pins.iter()
            .find(|pin| pin.id == drag.id && pin.unavailable.is_none()))
            .flatten().and_then(fm_settings::Pin::location).cloned();
        if let Some(file) = file {
            self.receive_drop(Incoming::Pin(file), DropDestination::bookmark_group(folder),
                Modifiers::default(), cx);
        }
    }

    pub(crate) fn receive_tab_reference(&mut self, drag: &navigation::PinDrag,
        destination: DropDestination, cx: &mut Context<Self>) {
        if drag.directory == Some(false) { return; }
        let captured = drag.original.iter().find(|pin| pin.id == drag.id && pin.unavailable.is_none());
        let current = self.reference_drop_directory(drag.surface, drag.id, cx);
        if let Some(file) = current.filter(|file| captured.and_then(fm_settings::Pin::location) == Some(file)) {
            self.receive_drop(Incoming::Pin(file), destination, Modifiers::default(), cx);
        }
    }

    fn receive_drop(&mut self, incoming: Incoming, destination: DropDestination,
        modifiers: Modifiers, cx: &mut Context<Self>) {
        self.sync_collection(cx);
        if self.session_closing.is_some() || self.collection_busy(cx) || self.pending_operations.len() >= 4 {
            self.navigation_drop_notice(fm_settings::localization::tr("当前有操作进行中；未接受拖放").into(), cx); return;
        }
        let source_claim = match &incoming {
            Incoming::Internal(_, claim) | Incoming::ReferenceFiles(_, claim) => Some(claim.clone()),
            _ => None,
        };
        let reference = match &incoming {
            Incoming::Internal(FileDragSource::Collection(r),_) => Some(r.clone()), _ => None,
        };
        if reference.as_ref().is_some_and(|r| !r.current(cx)) {
            self.navigation_drop_notice(fm_settings::localization::tr("拖放引用源已变化；未执行操作").into(), cx); return;
        }
        if matches!(destination, DropDestination::Recycle { .. }) && !crate::drag_destination::recycle_allowed(modifiers) {
            self.navigation_drop_notice(fm_settings::localization::tr("drag.destination.invalid").into(), cx);
            return;
        }
        let original = self.preferences.read(cx).prefs.clone();
        if let DropDestination::References(target) = &destination {
            if !self.preferences.read(cx).sidebar_writable() {
                self.navigation_drop_notice(fm_settings::localization::tr("当前配置为只读；未添加书签引用").into(), cx); return;
            }
            if !target.exists(&original) {
                self.navigation_drop_notice(fm_settings::localization::tr("书签目标已移除；未添加引用").into(), cx); return;
            }
        }
        // Capture the destination before waiting for the source actor.
        if let DropDestination::Directory { file, .. } = &destination {
            if let Err(error) = fm_application::file_drop::capture(next(), CommandOrigin::List,
                OperationKind::Copy, vec![], &file.path, Some(file.id)) {
                self.navigation_drop_notice(error, cx); return;
            }
        }
        let request = next();
        let folder_selection = match &destination {
            DropDestination::Directory { file, row, .. } => self.capture_folder_drop(request, *row, file),
            _ => None,
        };
        let analysis=incoming.analysis();
        let mut captured = reference.as_ref().map(|r| r.captured.files.clone());
        let (source, paths) = match incoming {
            Incoming::Internal(FileDragSource::Directory {client,ticket,revision,selection_revision,one},_) => {
                // Queue capture in the UI event, before a subsequent click can
                // enqueue a selection change on the same directory actor.
                let (reply,rx)=std::sync::mpsc::sync_channel(1);
                if let Err(error)=client.send(DirectoryCommand::CaptureSelection {ticket,revision,expected_selection_revision:selection_revision,one,request,reply}) {
                    self.navigation_drop_notice(error,cx);return;
                }
                (Some((ticket,rx)), None)
            },
            Incoming::External(paths) => (None, Some(paths)),
            Incoming::ReferenceFiles(files, _) => {
                captured = Some(files);
                (None, None)
            }
            Incoming::Pin(file) => {
                captured = Some(vec![file]);
                (None, None)
            }
            _ => (None, None),
        };
        let external = paths.is_some();
        let epoch = self.collection.epoch;
        self.collection.pending = Some(request); self.collection.drop_pending = true;
        self.watch_drop_preflight(request, cx);
        let session = self.tabs[self.active].session.id;
        let source_directory = self.tabs[self.active].session.directory.clone();
        let background_destination = destination.clone();
        let task = cx.background_executor().spawn(async move {
            let files = if let Some(source)=analysis{source.capture()?}else if let Some((ticket,rx)) = source {
                match rx.recv_timeout(std::time::Duration::from_secs(5)).map_err(|e|e.to_string())? {
                    DirectoryUpdate::Captured {ticket:actual,request:id,result} if actual==ticket && id==request => {
                        result.map_err(|err| match err.as_str() {
                            "captured source session/revision changed; no partial operation"
                            | "captured source selection changed; no partial operation" =>
                                fm_settings::localization::tr("drag.source_changed").to_owned(),
                            _ => err,
                        })?
                    }
                    _ => return Err(fm_settings::localization::tr("拖放捕获回执不匹配；未执行操作").into()),
                }
            } else if let Some(paths) = paths {
                if paths.is_empty() || paths.len() > DIRECTORY_OPERATION_LIMIT {
                    return Err(fm_settings::localization::tr("拖放需要 1–1024 项；未执行部分操作").to_string());
                }
                paths.iter().map(|path| fm_platform_windows::locate(path).map_err(|e|e.to_string()))
                    .collect::<Result<Vec<_>,_>>()?
            } else { captured.ok_or(fm_settings::localization::tr("拖放源缺失"))? };
            use fm_platform_windows::native_drag as native;
            let kind = match &background_destination {
                DropDestination::Tabs | DropDestination::PaneTabs(_) => {native::validate_directory_references(&files)?; None},
                DropDestination::References(_) => {
                    for file in &files {
                        let entry=fm_platform_windows::inspect(&file.path).map_err(|e|e.to_string())?;
                        if entry.file!=*file || entry.is_link {return Err(fm_settings::localization::tr("引用源已变化或是链接；未添加部分引用").into());}
                    }
                    None
                },
                DropDestination::Directory { file, .. } => {
                    if !external && !modifiers.control && !files.is_empty() && files.iter().all(|source| {
                        source.path.parent().is_some_and(|parent| {
                            fm_platform_windows::locate(parent).is_ok_and(|parent| parent.id == file.id)
                        })
                    }) {
                        return Ok(None);
                    }
                    let kind = if external { OperationKind::Copy } else {
                        native::transfer_kind(native::DropModifiers { control:modifiers.control,
                            shift:modifiers.shift, alt:modifiers.alt }, &files, file)?
                    };
                    let duplicate = !external && modifiers.control && kind == OperationKind::Copy;
                    native::validate_transfer_for_drop(&files, file, duplicate)?;
                    Some(kind)
                },
                DropDestination::Recycle { origin } => {
                    let request = fm_application::file_drop::capture_recycle(request, *origin, files)?;
                    return Ok(Some(PreparedDrop::Recycle(request)));
                }
            };
            Ok::<_,String>(Some(PreparedDrop::Files { files, kind }))
        });
        cx.spawn(async move |owner,cx| {
            let result = task.await;
            let _ = owner.update(cx, |s,cx| {
                if !crate::navigation_drop::drop_reply_current(s.collection.pending,s.collection.drop_pending,request) { return; }
                s.collection.pending = None; s.collection.drop_pending = false;
                s.sync_collection(cx);
                if source_claim.as_ref().is_some_and(|claim|!claim.valid()) || s.collection.epoch != epoch || s.session_closing.is_some() || s.collection_busy(cx)
                    || s.tabs[s.active].session.id != session
                    || reference.as_ref().is_some_and(|r| !r.current(cx)) {
                    s.navigation_drop_notice(fm_settings::localization::tr("拖放期间窗口、来源或操作状态已变化；未执行操作").into(),cx); return;
                }
                let (files,kind) = match result {
                    Ok(Some(PreparedDrop::Files { files, kind })) => (files, kind),
                    Ok(Some(PreparedDrop::Recycle(request))) => {
                        s.restore_list_focus = true;
                        s.operations.update(cx, |hub, cx| hub.request(request, cx));
                        cx.notify();
                        return;
                    }
                    Ok(None) => { cx.notify(); return; },
                    Err(error) => { s.navigation_drop_notice(error,cx); return; },
                };
                match destination {
                    DropDestination::Tabs => {
                        if s.tabs[s.active].session.directory != source_directory {
                            s.navigation_drop_notice(fm_settings::localization::tr("拖放期间目录已变化；未新增标签").into(),cx);return;
                        }
                        s.commit_dropped_tabs(&files,cx);
                    },
                    DropDestination::PaneTabs(target) => {
                        if s.tabs[s.active].session.directory == source_directory {
                            workspace_host::open_dropped_folder_tabs(s, target, files, cx);
                        }
                    },
                    DropDestination::References(target) => {
                        // Prepare the entire batch against a clone. Capacity, bad
                        // entries and concurrent edits cannot partially add pins.
                        use crate::settings_tab::bookmarks::FOLDERS;
                        let state = s.preferences.read(cx);
                        if !state.sidebar_writable() || state.prefs.navigation != original.navigation
                            || state.prefs.bookmark_next_id != original.bookmark_next_id
                            || target.surface() == fm_settings::bookmarks::Surface::Bar
                                && state.prefs.extensions.get(FOLDERS) != original.extensions.get(FOLDERS) {
                            s.navigation_drop_notice(fm_settings::localization::tr("书签列表已变化；未添加引用").into(),cx); return;
                        }
                        let result = prepare_reference_drop(&state.prefs, target, &files);
                        match result {
                            Ok((candidate,selected)) => {
                                if s.commit_dropped_pins(target.surface(), candidate, selected, cx) {
                                    s.navigation_drop_feedback(fm_settings::localization::tr("已添加快捷入口").into(), cx);
                                    if let ReferenceDropTarget::Folder(folder) = target {
                                        s.refresh_bookmark_drop_folder(folder, cx);
                                    }
                                }
                            }, Err(error) => s.navigation_drop_notice(error,cx),
                        }
                    },
                    DropDestination::Directory {file,origin,..} => {
                        let origin=if s.accessibility_dispatch {CommandOrigin::Accessibility}else{origin};
                        match fm_application::file_drop::capture(request,origin,kind.expect("directory kind"),
                            files,&file.path,Some(file.id)) {
                            Ok(intent) => {
                                s.restore_list_focus = true;
                                if s.operations.update(cx, |hub, cx| hub.admit_file_request(intent.into(), None, cx))
                                    && folder_selection.is_some()
                                {
                                    s.pending_folder_drop = folder_selection;
                                }
                            },
                            Err(error) => s.navigation_drop_notice(error,cx),
                        }
                    },
                    DropDestination::Recycle { .. } => unreachable!("prepared Recycle request was handled above"),
                }
                cx.notify();
            });
        }).detach(); cx.notify();
    }
}

enum Incoming {
    Internal(FileDragSource, bridge::DropClaim),
    ReferenceFiles(Vec<LocatedFile>, bridge::DropClaim),
    External(Vec<PathBuf>),
    Pin(LocatedFile),
}
impl Incoming{
    fn analysis(&self)->Option<crate::space_map::drag::Source>{
        if let Self::Internal(FileDragSource::Space(source),_)=self{Some(source.clone())}else{None}
    }
}

#[derive(Clone)]
pub(super) struct DragPlan {
    original: Arc<Collection>,
    selected: Arc<std::collections::BTreeSet<u64>>,
    batch: Option<Arc<Captured>>,
}

impl Browser {
    pub(super) fn collection_drag_plan(&self) -> DragPlan {
        // Like directory rows, picking up a reference does not reserve a file
        // operation. The shared drop handler checks availability on release.
        let controller = &self.collection.controller;
        let revision = controller.persisted().revision;
        let selection = &controller.selection().selected;
        let mut cached = self.collection.drag_plan.borrow_mut();
        let retained = cached.as_ref().filter(|plan| plan.original.revision == revision);
        if let Some(plan) = retained.filter(|plan| plan.selected.as_ref() == selection) {
            return plan.clone();
        }
        let original = retained.map_or_else(|| Arc::new(controller.persisted().clone()), |plan| plan.original.clone());
        let plan = DragPlan {
            original,
            selected: Arc::new(selection.clone()),
            batch: controller.capture(revision).ok().map(Arc::new),
        };
        *cached = Some(plan.clone());
        plan
    }
    pub(super) fn collection_row_drag(&self, plan: &DragPlan, id: u64, file: &LocatedFile) -> Option<FileDrag> {
        let captured = if plan.selected.contains(&id) { plan.batch.clone()? } else {
            Arc::new(Captured { revision: plan.original.revision, ids: vec![id], files: vec![file.clone()] })
        };
        let icons = captured.ids.iter().zip(&captured.files).take(3).map(|(id, file)| crate::drag_visuals::FileIcon {
            name: file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy().into_owned(),
            directory: self.collection.visual.get(id).is_some_and(|row| row.file == *file && row.directory),
        }).collect();
        Some(FileDrag { preview: Default::default(), native_press: Default::default(), destination: Default::default(),
            count: captured.files.len(), icons, theme: self.theme.clone(), claim: Default::default(),
            source: FileDragSource::Collection(ReferenceDrag { original: plan.original.clone(), captured,
                preferences: self.preferences.clone(), preview: Default::default() }) })
    }
    pub(super) fn watch_drop_preflight(&self, request: u64, cx: &mut Context<Self>) {
        let deadline = cx.background_executor().timer(std::time::Duration::from_secs(15));
        cx.spawn(async move |owner, cx| {
            deadline.await;
            let _ = owner.update(cx, |host, cx| {
                if crate::navigation_drop::drop_reply_current(host.collection.pending, host.collection.drop_pending, request) {
                    host.cancel_collection_drop(cx);
                    host.operation_error(fm_settings::localization::tr("drop.preflight_timeout").into(), cx);
                }
            });
        }).detach();
    }

    pub(crate) fn cancel_collection_drop(&mut self,cx:&mut Context<Self>)->bool {
        if !self.collection.drop_pending {return false;}
        self.collection.drop_pending=false;self.collection.pending=None;
        cx.notify();
        true
    }
    pub(crate) fn collection_drop_internal(&mut self,source:&FileDrag,cx:&mut Context<Self>) {
        if !source.claim.valid(){self.operation_error("Selection changed before drag handoff; no operation was started".into(),cx);return;}
        if !source.claim.take(){return;}
        if source.count==0 || source.count>fm_settings::collection::ITEM_LIMIT {
            self.operation_error(fm_settings::localization::tr("收纳每次最多接收 256 项；未添加部分引用").into(),cx);return;
        }
        self.collection_receive(Incoming::Internal(source.source.clone(),source.claim.clone()),cx);
    }
    pub(crate) fn collection_drop_external(&mut self,paths:&ExternalPaths,cx:&mut Context<Self>) {
        if paths.move_transfer().is_some(){self.operation_error(fm_settings::localization::tr("系统移动不能加入收纳引用；未执行操作").into(),cx);return;}
        if paths.paths().is_empty() || paths.paths().len()>fm_settings::collection::ITEM_LIMIT {
            self.operation_error(fm_settings::localization::tr("收纳每次最多接收 256 项；未添加部分引用").into(),cx);return;
        }
        self.collection_receive(Incoming::External(paths.paths().to_vec()),cx);
    }
    fn collection_receive(&mut self,incoming:Incoming,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        if !self.collection_available() || self.collection_busy(cx) {
            self.operation_error(fm_settings::localization::tr("收纳当前不可接收拖入；未添加引用").into(),cx);return;
        }
        let source_claim=match &incoming {Incoming::Internal(_,claim)=>Some(claim.clone()),_=>None};
        let reference=match &incoming {Incoming::Internal(FileDragSource::Collection(r),_)=>Some(r.clone()),_=>None};
        if reference.as_ref().is_some_and(|r|!r.current(cx)) {
            self.operation_error(fm_settings::localization::tr("收纳来源已变化；未添加引用").into(),cx);return;
        }
        let id=next();let epoch=self.collection.epoch;
        let original=self.preferences.read(cx).prefs.collection.clone();let copy=original.clone();
        // Strip UI entities before crossing to the background executor.
        let analysis=incoming.analysis();
        let (source,paths)=match incoming {
            Incoming::Internal(FileDragSource::Directory{client,ticket,revision,selection_revision,one},_)=>(Some((client,ticket,revision,selection_revision,one)),None),
            Incoming::External(paths)=>(None,Some(paths)),
            _=>(None,None),
        };
        let captured=reference.as_ref().map(|r|r.captured.files.clone());
        self.collection.pending=Some(id);self.collection.drop_pending=true;
        self.watch_drop_preflight(id, cx);
        let task=cx.background_executor().spawn(async move {
            let files=if let Some(source)=analysis{source.capture()?}else if let Some((client,ticket,revision,selection_revision,one))=source {bridge::capture_directory(client,ticket,revision,selection_revision,one,id)?}
                else if let Some(paths)=paths {paths.iter().map(|p|fm_platform_windows::locate(p).map_err(|e|e.to_string())).collect::<Result<Vec<_>,_>>()?}
                else {captured.ok_or(fm_settings::localization::tr("收纳来源缺失"))?};
            bridge::prepare_references(&copy,files)
        });
        cx.spawn(async move|owner,cx| {
            let result:Result<Collection,String>=task.await;
            let _=owner.update(cx,|s,cx| {
                if s.collection.pending!=Some(id) || !s.collection.drop_pending {return;}
                s.collection.pending=None;s.collection.drop_pending=false;s.sync_collection(cx);
                if source_claim.as_ref().is_some_and(|claim|!claim.valid()) || s.collection.epoch!=epoch || s.preferences.read(cx).prefs.collection!=original
                    || reference.as_ref().is_some_and(|r|!r.current(cx)) || s.session_closing.is_some() || s.collection_busy(cx) {
                    s.operation_error(fm_settings::localization::tr("收纳或来源已变化；未添加引用").into(),cx);return;
                }
                match result {
                    Ok(candidate) => s.accept_collection_add(original.revision, candidate, None, cx),
                    Err(error)=>s.operation_error(error,cx),
                }
                cx.notify();
            });
        }).detach();cx.notify();
    }
    pub(crate) fn drop_collection_files(&mut self,source:&ReferenceDrag,target:PathBuf,expected:Option<FileId>,
        kind:OperationKind,origin:CommandOrigin,cx:&mut Context<Self>) {
        self.sync_collection(cx);
        if self.collection_busy(cx) || self.pending_operations.len()>=4 || !source.current(cx) || self.session_closing.is_some() {
            self.operation_error(fm_settings::localization::tr("收纳来源已变化或共享操作忙碌；未执行拖出").into(),cx);return;
        }
        let id=next();
        let origin=if self.accessibility_dispatch {CommandOrigin::Accessibility}else{origin};
        let target=match fm_application::file_drop::capture(id,origin,kind,vec![],&target,expected) {
            Ok(intent)=>intent.target,Err(error)=>{self.operation_error(error,cx);return;}
        };
        let reference=source.clone();let original=source.original.clone();let captured=source.captured.clone();
        self.collection.pending=Some(id);self.collection.drop_pending=true;
        self.watch_drop_preflight(id, cx);
        let task=cx.background_executor().spawn(async move {bridge::prepare_transfer(&original,&captured,&target,kind,id,origin)});
        cx.spawn(async move|owner,cx| {
            let result=task.await;
            let _=owner.update(cx,|s,cx| {
                if s.collection.pending!=Some(id) || !s.collection.drop_pending {return;}
                s.collection.pending=None;s.collection.drop_pending=false;
                if !reference.current(cx) || s.session_closing.is_some() || s.collection_busy(cx) {
                    s.operation_error(fm_settings::localization::tr("收纳来源已变化或共享操作忙碌；未执行拖出").into(),cx);return;
                }
                match result {
                    Ok(request)=>{
                        s.restore_list_focus=true;
                        s.operations.update(cx,|hub,cx|hub.request(request,cx));
                    },
                    Err(error)=>s.operation_error(error,cx),
                }
                cx.notify();
            });
        }).detach();cx.notify();
    }
}
