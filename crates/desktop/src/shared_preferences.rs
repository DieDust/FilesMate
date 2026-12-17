#[path = "skin_editor/mod.rs"]
pub(crate) mod skin_editor;
#[path = "preference_history.rs"]
pub(super) mod history;
#[path = "shared_preferences_policy.rs"]
mod policy;
#[path = "filter_sort_store.rs"]
pub(crate) mod filter_sort_store;
use fm_contracts::ThemeSnapshot;
use fm_settings::{Preferences, Snapshot, Store};
use gpui::{App, Context, Entity, Global, ScrollHandle};
use std::{
    sync::mpsc::{Receiver, SyncSender},
    time::Duration,
};
type PreferenceReceipt = (Snapshot, Result<Option<String>, String>);
enum ReceiptPort {
    Legacy(Receiver<PreferenceReceipt>),
    #[cfg(feature="experimental-compact-index")]
    Compact(fm_application::compact_desktop_owner::PreferencePort),
}
impl ReceiptPort {
    fn try_recv(&mut self)->Result<PreferenceReceipt,std::sync::mpsc::TryRecvError>{
        match self{Self::Legacy(rx)=>rx.try_recv(),
            #[cfg(feature="experimental-compact-index")] Self::Compact(rx)=>rx.try_recv()}
    }
    fn recv_timeout(&mut self,timeout:Duration)->Result<PreferenceReceipt,std::sync::mpsc::RecvTimeoutError>{
        match self{Self::Legacy(rx)=>rx.recv_timeout(timeout),
            #[cfg(feature="experimental-compact-index")] Self::Compact(rx)=>rx.recv_timeout(timeout)}
    }
}
pub struct Shared(pub Entity<State>);
impl Global for Shared {}
use fm_settings::skin::builtin_skins::explorer_active as explorer_document;
pub struct State {
    explorer_list: std::cell::Cell<bool>,
    bookmark_drag_source: std::cell::RefCell<std::rc::Rc<[fm_settings::Pin]>>,
    pub prefs: Preferences,
    history: history::History,
    pub sessions: fm_settings::SessionRepository,
    pub revision: u64,
    last_sidebar_revision: Option<u64>,
    last_workspace_revision: Option<u64>,
    pub(crate) last_collection_revision: Option<u64>,
    pub saved: u64,
    pub last_save_failure: Option<(u64,String)>,
    collection_writable: bool,
    pub(crate) read_only_reason: Option<String>,
    observer: bool,
    compatibility_pending: Option<Snapshot>,
    pub compatibility_receipt: Option<(u64,String)>,
    pub notice: String,
    pub category: usize,
    pub scroll: [ScrollHandle; crate::settings_tab::category::Category::COUNT],
    skin_preview: Option<skin_editor::state::PreviewSession>,
    skin_preview_id: u64,
    system_appearance: Option<fm_settings::skin::theme_policy::SystemAppearance>,
    theme: Entity<ThemeSnapshot>,
    compact_closing: bool,
    compact_final: Option<Snapshot>,
    tx: SyncSender<Snapshot>,
    rx: ReceiptPort,
}
impl State {
    pub(crate) fn explorer_list(&self) -> bool { self.explorer_list.get() }
    // A drag owns the original order. An edit replaces this immutable snapshot,
    // leaving any in-flight drag's stale-source check intact.
    pub(crate) fn bookmark_drag_source(&self) -> std::rc::Rc<[fm_settings::Pin]> {
        let pins = self.prefs.navigation.references(fm_settings::bookmarks::Surface::Bar);
        let mut cached = self.bookmark_drag_source.borrow_mut();
        if &**cached != pins { *cached = pins.into(); }
        cached.clone()
    }

    pub(crate) fn theme(&self) -> Entity<ThemeSnapshot> {
        self.theme.clone()
    }
    pub(crate) fn uses_explorer_light_colors(&self, theme: &ThemeSnapshot) -> bool {
        self.explorer_list() && theme.skin == fm_contracts::Skin::Light
    }
    pub(crate) fn uses_explorer_dark_colors(&self, theme: &ThemeSnapshot) -> bool {
        self.explorer_list() && theme.skin == fm_contracts::Skin::Dark
    }
    pub fn new(store: Store, loaded: fm_settings::Loaded, theme: Entity<ThemeSnapshot>) -> Self {
        fm_settings::localization::apply_preference(loaded.snapshot.preferences.language);
        let sessions = store.sessions();
        let (tx, rx) = store.writer_with_receipts();
        Self::from_channels(sessions,loaded,theme,tx,ReceiptPort::Legacy(rx))
    }
    pub(crate) fn observe_snapshot(snapshot: Snapshot, directory: &std::path::Path, theme: Entity<ThemeSnapshot>) -> Self {
        let sessions = Store::read_only_sessions(directory);
        let (tx, receiver) = std::sync::mpsc::sync_channel(1);
        drop(receiver);
        let (_, rx) = std::sync::mpsc::sync_channel(1);
        let loaded = fm_settings::Loaded { snapshot, notice: String::new(), writable: false };
        let mut state = Self::from_channels(sessions, loaded, theme, tx, ReceiptPort::Legacy(rx));
        state.observer = true;
        state.saved = state.revision;
        state
    }

    pub(crate) fn update_observed(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        if !self.observer || self.revision >= snapshot.revision { return; }
        self.revision = snapshot.revision;
        self.saved = snapshot.revision;
        self.prefs = snapshot.preferences;
        crate::directory_sort::adopt_legacy_columns(&mut self.prefs);
        crate::search_order_bridge::adopt_extension_order(&mut self.prefs);
        self.explorer_list.set(explorer_document(&self.prefs));
        fm_settings::localization::apply_preference(self.prefs.language);
        self.theme.update(cx, |theme, cx| {
            *theme = self.prefs.theme(self.revision);
            cx.notify();
        });
        cx.notify();
    }
    fn from_channels(sessions:fm_settings::SessionRepository,mut loaded:fm_settings::Loaded,
        theme:Entity<ThemeSnapshot>,tx:SyncSender<Snapshot>,rx:ReceiptPort)->Self {
        crate::directory_sort::adopt_legacy_columns(&mut loaded.snapshot.preferences);
        crate::search_order_bridge::adopt_extension_order(&mut loaded.snapshot.preferences);
        fm_settings::localization::apply_preference(loaded.snapshot.preferences.language);
        let revision = loaded.snapshot.revision;
        Self {
            explorer_list: std::cell::Cell::new(explorer_document(&loaded.snapshot.preferences)),
            bookmark_drag_source: Default::default(),
            history: history::History::default(), prefs: loaded.snapshot.preferences,
            sessions,
            revision,
            last_sidebar_revision: None,
            last_workspace_revision: None,
            last_collection_revision: None,
            saved: if loaded.writable { revision } else { 0 },
            last_save_failure: None,
            collection_writable: loaded.writable,
            read_only_reason: (!loaded.writable && !loaded.notice.is_empty()).then(|| loaded.notice.clone()),
            observer: false,
            compatibility_pending: None, compatibility_receipt: None,
            notice: loaded.notice,
            category: 0,
            scroll: std::array::from_fn(|_| ScrollHandle::new()),
            skin_preview: None,
            skin_preview_id: 0,
            system_appearance: None,
            theme,
            compact_closing: false, compact_final: None,
            tx,
            rx,
        }
    }
    /// Installs the one supervisor's downstream receipt consumer. No Store is opened here.
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn from_compact(sessions:fm_settings::SessionRepository,loaded:fm_settings::Loaded,
        theme:Entity<ThemeSnapshot>,tx:SyncSender<Snapshot>,rx:fm_application::compact_desktop_owner::PreferencePort)->Self {
        Self::from_channels(sessions,loaded,theme,tx,ReceiptPort::Compact(rx))
    }
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn begin_compact_shutdown(&mut self)->Result<(),String>{
        if !matches!(&self.rx,ReceiptPort::Compact(_)){return Err("not a compact settings port".into())}
        if !self.compact_closing {
            self.compact_closing=true;
            if self.saved < self.compatibility_pending.as_ref().map_or(self.revision,|s|s.revision){
                self.compact_final=Some(self.compatibility_pending.clone().unwrap_or_else(||Snapshot{
                    schema:fm_settings::SCHEMA,revision:self.revision,preferences:self.prefs.clone()}));
            }
        }
        Ok(())
    }
    /// UI tick only: never file-polls, sends synchronously, or joins the settings worker.
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn poll_compact_shutdown(&mut self,cx:&mut Context<Self>)->Result<bool,String>{
        self.poll(cx);
        if !self.compact_closing{return Err("settings producer cutoff not requested".into())}
        if let Some((_,e))=&self.last_save_failure{return Err(e.clone())}
        if let Some(snapshot)=self.compact_final.take(){
            match self.tx.try_send(snapshot){
                Ok(())=>{},
                Err(std::sync::mpsc::TrySendError::Full(s))=>{self.compact_final=Some(s);return Ok(false)},
                Err(std::sync::mpsc::TrySendError::Disconnected(_))=>return Err("settings writer disconnected before final save".into()),
            }
        }
        Ok(self.saved>=self.revision&&self.compatibility_pending.is_none())
    }
    /// Caller has already stopped preference-producing UI actions. Every outstanding
    /// save must have reached this State, not merely the upstream owner's ACK queue.
    #[cfg(feature="experimental-compact-index")]
    pub(crate) fn seal_compact_preferences(&mut self)->Result<(),String>{
        if !matches!(&self.rx,ReceiptPort::Compact(_)){return Err("not a compact settings port".into())}
        if self.compatibility_pending.is_some() || self.saved < self.revision {
            return Err("final preferences have not been acknowledged by the UI".into())
        }
        if let Some((_,error))=&self.last_save_failure{return Err(error.clone())}
        let (closed,rx)=std::sync::mpsc::sync_channel(0);drop(rx);
        drop(std::mem::replace(&mut self.tx,closed));
        Ok(())
    }
    pub fn change(&mut self, change: impl FnOnce(&mut Preferences), cx: &mut Context<Self>) {
        let _timing=fm_contracts::directory_timing::Span::new("ui_preferences_prepare_queue",std::path::Path::new(""));
        if self.observer || self.compact_closing || self.compatibility_pending.is_some() { return; }
        let mut next = self.prefs.clone();
        change(&mut next);
        // Existing callers that select a fixed mode by skin keep their original meaning.
        if next.skin != self.prefs.skin {
            next.set_theme_policy(fm_settings::skin::theme_policy::ThemePolicy::Fixed(next.skin));
        }
        if let Err(e) = next.validate() {
            if self.notice != e {
                crate::record(serde_json::json!({"event":"preferences_validation_rejected","reason":e}));
                self.notice=e;cx.notify();
            }
            return;
        }
        match policy::preference_edit(&self.prefs, &next) {
            Ok(None) => return,
            Ok(Some((before, after))) => self.history.record(&before, &after),
            Err(_) => {} // As before, let the writer report an unencodable change.
        }
        fm_settings::localization::apply_preference(next.language);
        self.prefs = next;
        self.revision += 1;
        self.publish_theme(cx);
        let snapshot = Snapshot {
            schema: fm_settings::SCHEMA,
            revision: self.revision,
            preferences: self.prefs.clone(),
        };
        self.queue_snapshot(snapshot, cx);
    }

    pub(crate) fn workspace_only_update_since(&self, previous: u64) -> bool {
        self.last_workspace_revision == Some(self.revision) && previous.checked_add(1) == Some(self.revision)
    }

    // This is the exact snapshot just checked by fit_navigation_history. Closing
    // tabs has its own history. Session checkpoints must not consume settings undo.
    pub(crate) fn save_workspace(&mut self, snapshot: Snapshot, primary: bool, cx: &mut Context<Self>) {
        if self.observer || self.compact_closing || self.compatibility_pending.is_some()
            || !self.collection_writable || self.revision.checked_add(1) != Some(snapshot.revision) { return; }
        let (current, next) = if primary {
            (&mut self.prefs.navigation, &snapshot.preferences.navigation)
        } else {
            (&mut self.prefs.search_navigation, &snapshot.preferences.search_navigation)
        };
        if current == next { return; }
        current.clone_from(next);
        self.revision = snapshot.revision;
        self.last_workspace_revision = Some(self.revision);
        self.queue_snapshot(snapshot, cx);
    }

    fn queue_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        self.notice = match self.tx.try_send(snapshot) {
            Ok(()) => fm_settings::localization::tr("正在保存独立设置").into(),
            Err(e) => {
                let error=e.to_string();
                self.last_save_failure=Some((self.revision,error.clone()));
                fm_settings::localization::format("尚未保存：{e}", &[("e", error)])
            },
        };
        if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_preferences_queued",std::path::Path::new(""),serde_json::json!({"revision":self.revision}));}
        if crate::record_enabled() {
            crate::record(settings_event(self.revision, &self.prefs));
        }
        cx.notify();
    }
    fn record_edit(&mut self, next: &Preferences) {
        if let (Ok(before), Ok(after)) = (serde_json::to_value(&self.prefs), serde_json::to_value(next)) {
            self.history.record(&before, &after);
        }
    }

    pub(crate) fn preview_history(&self, redo: bool) -> Result<Option<Preferences>, String> {
        if self.compact_closing || !self.sidebar_writable() || self.compatibility_pending.is_some() {
            return Err(fm_settings::localization::tr("当前设置无法修改").into());
        }
        let current = serde_json::to_value(&self.prefs).map_err(|e| e.to_string())?;
        self.history.preview(current, redo).map_err(str::to_owned)?
            .map(|value| serde_json::from_value(value).map_err(|e| e.to_string())).transpose()
    }

    pub(crate) fn settings_history_target(&self, redo: bool) -> Option<u64> {
        self.settings_history_step(redo).map(|step| step.id)
    }

    pub(crate) fn settings_history_step(&self, redo: bool) -> Option<history::Step> {
        if self.compact_closing || !self.sidebar_writable() || self.compatibility_pending.is_some() { return None; }
        self.history.target(redo)
    }

    pub(crate) fn appearance_history(&self) -> impl Iterator<Item = crate::operation_history::WorkspaceRecord> + '_ {
        self.history.appearance_records(self.settings_history_target(false))
    }

    pub(crate) fn hide_appearance_history(&mut self, edit: Option<u64>, cx: &mut Context<Self>) {
        if self.history.hide_appearance(edit) {
            cx.notify();
        }
    }

    pub(crate) fn apply_history(&mut self, prefs: Preferences, redo: bool, cx: &mut Context<Self>) -> Result<(u64, u64), String> {
        let edit = self.settings_history_target(redo).ok_or(fm_settings::localization::tr("设置记录已变化，请重新选择"))?;
        prefs.validate()?;
        let revision = self.revision.checked_add(1).ok_or(fm_settings::localization::tr("设置版本已达上限"))?;
        self.tx.try_send(Snapshot { schema: fm_settings::SCHEMA, revision, preferences: prefs.clone() })
            .map_err(|e| fm_settings::localization::format("无法保存撤回结果：{e}", &[("e", e.to_string())]))?;
        self.history.applied(redo);
        self.revision = revision;
        fm_settings::localization::apply_preference(prefs.language);
        self.prefs = prefs;
        self.publish_theme(cx);
        self.notice = fm_settings::localization::tr("正在保存设置更改").into();
        cx.notify();
        Ok((revision, edit))
    }

    pub(crate) fn preview_window_size(
        &mut self, file: &fm_contracts::LocatedFile, directory: bool, cx: &mut Context<Self>,
    ) -> Option<crate::preview_window::size_memory::Record> {
        let (record, adopt) = crate::preview_window::size_preferences::resolve(&self.prefs, file, directory)?;
        if adopt {
            let _ = self.remember_preview_window_size(file, directory, record, cx);
        }
        Some(record)
    }

    pub(crate) fn remember_preview_window_size(&mut self,file:&fm_contracts::LocatedFile,directory:bool,record:crate::preview_window::size_memory::Record,cx:&mut Context<Self>)->Result<u64,String>{
        if self.compact_closing {return Err("settings closing".into());}
        if self.compatibility_pending.is_some()||!self.collection_writable{return Err(fm_settings::localization::tr("设置暂不可写，预览尺寸仅在本窗口保留").into());}
        if crate::preview_window::size_preferences::read(&self.prefs,file,directory)==Some(record){return Ok(self.revision);}
        let mut preferences=self.prefs.clone();crate::preview_window::size_preferences::put(&mut preferences,file,directory,record)?;preferences.validate()?;
        let revision=self.revision.checked_add(1).ok_or(fm_settings::localization::tr("设置版本已达上限"))?;
        let snapshot=Snapshot{schema:fm_settings::SCHEMA,revision,preferences};
        // Preserve the newest legitimate preference in memory even if the bounded
        // writer queue is full. Existing saved/revision and bounded exit flush
        // retain the unsaved state; never claim persistence before its receipt.
        self.prefs=snapshot.preferences.clone();self.revision=revision;
        let result=self.tx.try_send(snapshot).map_err(|_|fm_settings::localization::tr("预览尺寸尚未保存，设置写入队列暂不可用").to_owned());
        self.notice=if result.is_ok(){fm_settings::localization::tr("正在保存预览尺寸").into()}else{fm_settings::localization::tr("预览尺寸尚未保存").into()};cx.notify();result.map(|_|revision)
    }
    /// Save canonical order and compatible raw projection together.
    pub(crate) fn queue_search_type_order(
        &mut self,
        captured_revision: u64,
        requested: &serde_json::Value,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.compact_closing {return Err("settings closing".into());}
        if self.compatibility_pending.is_some() { return Err(fm_settings::localization::tr("确认结果正在保存，请稍后再改设置").into()); }
        if !self.collection_writable { return Err("Search preferences are read-only".into()); }
        let update = crate::search_order_bridge::queue_order_edit(
            &self.tx, &self.prefs, self.collection_writable,
            self.revision, captured_revision, requested,
        ).map_err(|reason| format!("Search type priority was not queued: {reason:?}"))?;
        if let Some(accepted) = update {
            self.record_edit(&accepted.preferences);
            self.prefs = accepted.preferences;
            self.revision = accepted.revision;
            self.notice = "Search preferences are saving".into();
            cx.notify();
        }
        Ok(())
    }

    pub(crate) fn clear_query_history(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        self.queue_search_preferences(|search| {
            search.clear_history();
            Ok(())
        }, cx)?;
        Ok(self.revision)
    }

    pub(crate) fn queue_search_preferences(&mut self,
        change: impl FnOnce(&mut fm_settings::search_preferences::SearchPreferences) -> Result<(), String>,
        cx: &mut Context<Self>) -> Result<(), String> {
        if self.compact_closing {return Err("settings closing".into());}
        if self.compatibility_pending.is_some() { return Err(fm_settings::localization::tr("确认结果正在保存，请稍后再改设置").into()); }
        if !self.collection_writable { return Err("Search preferences are read-only".into()); }
        let mut preferences = self.prefs.clone();
        change(&mut preferences.search)?;
        preferences.validate()?;
        if serde_json::to_vec(&preferences.search).map_err(|e| e.to_string())?
            == serde_json::to_vec(&self.prefs.search).map_err(|e| e.to_string())? { return Ok(()); }
        let revision = self.revision.checked_add(1).ok_or("Settings revision exhausted")?;
        let snapshot = Snapshot {schema: fm_settings::SCHEMA, revision, preferences};
        self.tx.try_send(snapshot.clone()).map_err(|e| format!("Search preferences not queued: {e}"))?;
        self.record_edit(&snapshot.preferences);
        self.prefs = snapshot.preferences; self.revision = revision;
        self.notice = "Search preferences are saving".into();
        cx.notify(); Ok(())
    }
    pub(crate) fn rollback_global_hotkey(&mut self,failed:&str,previous:String,cx:&mut Context<Self>) {
        if self.compact_closing {return;}
        if self.prefs.search.global_hotkey!=failed {return;}
        self.prefs.search.global_hotkey=previous;
        self.revision=self.revision.saturating_add(1);
        let snapshot=Snapshot {schema:fm_settings::SCHEMA,revision:self.revision,preferences:self.prefs.clone()};
        // Restore the in-memory value even if storage is still unavailable.
        // A later normal exit flush can retry the corrected snapshot.
        let _=self.tx.try_send(snapshot);
        cx.notify();
    }
    pub fn sidebar_writable(&self) -> bool { self.collection_writable }
    pub(crate) fn sidebar_only_update_since(&self, previous_revision: u64) -> bool {
        self.last_sidebar_revision == Some(self.revision) && previous_revision.checked_add(1) == Some(self.revision)
    }
    pub fn replace_sidebar(&mut self, next:fm_settings::sidebar::Sidebar, cx:&mut Context<Self>)->Result<(),String> {
        if self.compact_closing {return Err("settings closing".into());}
        if self.compatibility_pending.is_some() { return Err(fm_settings::localization::tr("确认结果正在保存，请稍后再改设置").into()); }
        if !self.collection_writable { return Err(fm_settings::localization::tr("当前配置为只读，侧栏设置未修改").into()); }
        if self.prefs.sidebar == next { return Ok(()); }
        next.validate()?;
        let revision=self.revision.checked_add(1).ok_or(fm_settings::localization::tr("设置版本已用尽"))?;
        let mut preferences=self.prefs.clone();
        preferences.sidebar=next.clone();
        let snapshot=Snapshot {schema:fm_settings::SCHEMA,revision,preferences};
        self.tx.try_send(snapshot).map_err(|error|fm_settings::localization::format("侧栏设置未保存：{error}", &[("error", format!("{}", error))]))?;
        if let (Ok(before), Ok(after)) = (serde_json::to_value(&self.prefs.sidebar), serde_json::to_value(&next)) {
            let after = serde_json::json!({"sidebar":after});
            self.history.record(&serde_json::json!({"sidebar":before}), &after);
            #[cfg(any(test, feature = "internal-diagnostics"))]
            crate::record(serde_json::json!({"event":"sidebar_settings_changed","revision":revision,"sidebar":&after["sidebar"]}));
        }
        self.prefs.sidebar=next;
        self.revision=revision;
        self.last_sidebar_revision=Some(revision);
        self.notice=fm_settings::localization::tr("正在保存侧栏设置").into();
        cx.notify(); Ok(())
    }
    pub fn replace_collection(&mut self,expected:u64,next:fm_settings::collection::Collection,cx:&mut Context<Self>)->Result<(),String> {
        if self.compact_closing {return Err("settings closing".into());}
        if self.compatibility_pending.is_some() { return Err(fm_settings::localization::tr("确认结果正在保存，请稍后再改设置").into()); }
        if !self.collection_writable {
            self.notice=fm_settings::localization::tr("Collection references cannot be saved to this read-only profile").into();cx.notify();return Err(self.notice.clone());
        }
        if self.prefs.collection.revision!=expected {
            return Err(fm_settings::localization::tr("Collection changed before persistence").into());
        }
        if self.prefs.collection==next{return Ok(());}
        match crate::host_collection::bridge::queue_snapshot(&self.prefs,self.revision,expected,next,&self.tx) {
            Ok(snapshot)=>{
                self.prefs=snapshot.preferences;self.revision=snapshot.revision;
                self.last_collection_revision = Some(self.revision);
                self.notice=fm_settings::localization::tr("Collection references are saving").into();
                crate::record(serde_json::json!({"event":"collection_reference_changed","revision":self.revision,"count":self.prefs.collection.items.len()}));
                cx.notify();Ok(())
            }
            Err(error)=>{self.notice=error.clone();cx.notify();Err(error)}
        }
    }
    pub(crate) fn queue_compatibility(&mut self,prepared:&fm_application::profile_compat::Prepared,cx:&mut Context<Self>)->Result<u64,String> {
        if self.compact_closing {return Err("settings closing".into());}
        if !self.collection_writable || self.compatibility_pending.is_some() || self.saved < self.revision { return Err(fm_settings::localization::tr("设置尚未保存或当前为只读，请稍后重新确认").into()); }
        let preferences=prepared.apply_to(&self.prefs)?;
        let revision=self.revision.checked_add(1).ok_or("设置版本已用尽")?;
        let snapshot=Snapshot{schema:fm_settings::SCHEMA,revision,preferences};
        self.tx.try_send(snapshot.clone()).map_err(|e|fm_settings::localization::format("确认结果未排队：{e}", &[("e", e.to_string())]))?;
        self.last_save_failure=None;self.compatibility_pending=Some(snapshot);self.notice=fm_settings::localization::tr("正在保存确认结果").into();cx.notify();Ok(revision)
    }
    fn compatibility_ack(&mut self,written:&Snapshot,result:&Result<Option<String>,String>) {
        let key=fm_application::profile_compat::PREFERENCE_KEY;
        if self.compatibility_pending.as_ref().is_some_and(|s|written.revision>=s.revision && written.preferences.extensions.get(key)==s.preferences.extensions.get(key)) {
            if result.is_ok() {
                if let Some(reference)=written.preferences.extensions.get(key).cloned() {
                    self.prefs.extensions.insert(key.into(),reference.clone());
                    self.prefs.bookmark_bar_visible=written.preferences.bookmark_bar_visible;
                    self.revision=self.revision.max(written.revision);
                    self.compatibility_receipt=reference.get("key").and_then(|k|k.as_str()).map(|k|(written.revision,k.to_owned()));
                }
            }
            self.compatibility_pending=None;
        }
    }
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        while let Ok((written, result)) = self.rx.try_recv() {
            if fm_contracts::directory_timing::enabled() {fm_contracts::directory_timing::emit("ui_preferences_receipt",std::path::Path::new(""),serde_json::json!({"revision":written.revision,"ok":result.is_ok()}));}
            self.compatibility_ack(&written,&result);let revision=written.revision;
            match result {
                Ok(warning) => {
                    #[cfg(all(windows, feature = "native-search-default"))]
                    if revision > self.saved {
                        crate::native_search_runtime::reload_preferences(&written.preferences);
                    }
                    self.saved = self.saved.max(revision);
                    if self.last_save_failure.as_ref().is_some_and(|(failed,_)| *failed<=revision) {self.last_save_failure=None;}
                    if revision == self.revision {
                        self.notice = warning
                            .map(|w| fm_settings::localization::format("独立设置已保存；会话回收暂停：{w}", &[("w", format!("{}", w))]))
                            .unwrap_or_else(|| fm_settings::localization::tr("独立设置已保存").into());
                    }
                }
                Err(e) => { self.last_save_failure=Some((revision,e.clone()));self.notice = fm_settings::localization::format("尚未保存：{e}", &[("e", format!("{}", e))]); },
            };
            crate::record(
                serde_json::json!({"event":"settings_saved","revision":revision,"saved":self.saved,"notice":self.notice}),
            );
            cx.notify();
        }
    }
    pub fn flush(&mut self) {
        if self.saved >= self.compatibility_pending.as_ref().map_or(self.revision,|s|s.revision) {
            return;
        }
        let target = self.compatibility_pending.as_ref().map_or(self.revision,|s|s.revision);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut pending = self.compatibility_pending.clone().or_else(||Some(Snapshot {
            schema: fm_settings::SCHEMA,
            revision: target,
            preferences: self.prefs.clone(),
        }));
        while self.saved < target {
            let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
                self.notice =
                    "Settings exit flush timed out; latest preference may be unsaved".into();
                break;
            };
            if let Some(snapshot) = pending.take() {
                match self.tx.try_send(snapshot) {
                    Ok(()) => {}
                    Err(std::sync::mpsc::TrySendError::Full(snapshot)) => pending = Some(snapshot),
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                        self.notice =
                            "Settings writer disconnected; latest preference is unsaved".into();
                        break;
                    }
                }
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(20))) {
                Ok((written, Ok(warning))) => {self.compatibility_ack(&written,&Ok(warning));self.saved=self.saved.max(written.revision);},
                Ok((_, Err(e))) => {
                    self.notice = e;
                    break;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => {
                    self.notice = "Settings writer disconnected before acknowledgement".into();
                    break;
                }
            }
        }
        crate::record(
            serde_json::json!({"event":"settings_exit_flush","revision":target,"saved":self.saved,"notice":self.notice}),
        );
    }
}
pub fn entity(cx: &App) -> Entity<State> {
    cx.global::<Shared>().0.clone()
}

/// Settings may include search history, folder names, saved extension
/// artwork and device metadata. A trace needs only the rendering inputs.
fn settings_event(revision: u64, prefs: &Preferences) -> serde_json::Value {
    serde_json::json!({
      "event":"settings_changed","revision":revision,"preferences":{
        "language":prefs.language,"ui_scale_percent":prefs.ui_scale_percent,
        "name_size":prefs.name_size,"details_size":prefs.details_size,
        "reduce_motion":prefs.reduce_motion,"use_system_file_icons":prefs.use_system_file_icons,
        "sort":prefs.sort,"descending":prefs.descending,"search_scope":prefs.search_scope,
        "recursive_depth":prefs.recursive_depth,
        "context_menu":{
            "third_party":prefs.context_menu.third_party,
            "windows_native_menu":prefs.context_menu.windows_native_menu,
            "known_count":prefs.context_menu.known_entries.len(),
            "hidden_count":prefs.context_menu.hidden_entries.len()
        }
      }
    })
}

#[cfg(test)]
#[test]
fn settings_trace_is_bounded_and_never_contains_paths_or_artwork() {
    let mut prefs = Preferences::default();
    prefs
        .context_menu
        .known_entries
        .push("Private file label".into());
    prefs.extensions.insert(
        "my-test".into(),
        serde_json::json!("Private file path".repeat(10000)),
    );
    let event = settings_event(27, &prefs);
    assert_eq!(event["revision"], 27);
    assert_eq!(event["preferences"]["context_menu"]["known_count"], 1);
    let text = event.to_string();
    assert!(!text.contains("Private"));
    assert!(text.len() < 1024);
}
