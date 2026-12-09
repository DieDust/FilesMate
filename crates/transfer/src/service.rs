//! Unified background TransferService and thread-safe TransferHandle for GPUI.

use crate::{
    cert::DeviceIdentity,
    fmlink::{self, FmLinkCallbacks, FmLinkClient, FmLinkServerContext, PairingDecision, RpcRequest, RpcResponse},
    localsend::{
        self, AnnouncementDto, IncomingDecision, LocalSendCallbacks, LocalSendServerContext,
        build_local_announcement, collect_outbound_files, probe_peer_register, send_files_localsend,
    },
    sanitize::detect_lan_ipv4,
    sftp,
    types::*,
    webdav,
    webdrop::{ActiveWebDrop, WebDropCallbacks, WebDropEndpoint, prepare_receive_directory,
        prepare_shared_files, start_prepared_web_drop, theme_css},
};
use base64::Engine as _;
use fm_contracts::{Cancel, LocatedFile, ThemeSnapshot};

#[path = "remote_download.rs"]
mod remote_download;
use std::{
    collections::{BTreeMap, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock as StdRwLock},
    time::{Duration, Instant},
};
use tokio::sync::{RwLock, mpsc, oneshot};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteSource {
    FmLink {
        peer_id: String,
    },
    WebDav {
        server_id: String,
    },
    Sftp {
        server_id: String,
    },
}

struct TaskControl {
    cancel: Cancel,
    last_tick: Instant,
    bytes_since_tick: u64,
}

struct SharedState {
    snapshot: TransferSnapshot,
    pending_incoming: BTreeMap<String, oneshot::Sender<IncomingDecision>>,
    pending_pairings: BTreeMap<String, (IncomingPairingPrompt, oneshot::Sender<PairingDecision>)>,
    task_controls: BTreeMap<String, TaskControl>,
    active_web_drop: Option<ActiveWebDrop>,
    web_drop_epoch: u64,
    web_drop_stopping: Option<tokio::task::JoinHandle<()>>,
    config_dirty_callback: Option<Arc<dyn Fn(TransferConfig) + Send + Sync>>,
}

/// Thread-safe handle owned by GPUI desktop app (cloning is cheap).
#[derive(Clone)]
pub struct TransferHandle {
    inner: Arc<ServiceInner>,
}

struct ServiceInner {
    identity: DeviceIdentity,
    config: Arc<RwLock<TransferConfig>>,
    web_drop_theme: Arc<StdRwLock<String>>,
    web_drop_edit: tokio::sync::Mutex<()>,
    web_drop_file: PathBuf,
    state: Arc<StdRwLock<SharedState>>,
    events_tx: async_channel::Sender<TransferEvent>,
    event_listeners: Arc<Mutex<Vec<async_channel::Sender<TransferEvent>>>>,
    scan_tx: mpsc::Sender<()>,
    runtime_handle: tokio::runtime::Handle,
    fmlink_client: Arc<FmLinkClient>,
    actual_localsend_port: u16,
    actual_fmlink_port: u16,
    _rt_guard: Arc<RuntimeOwner>,
}

impl ServiceInner {
    async fn apply_web_drop(
        &self,
        epoch: Option<u64>,
        files: Vec<PathBuf>,
        directory: Option<PathBuf>,
        rotate: bool,
    ) -> Result<WebDropSessionSnapshot, String> {
        let _edit = self.web_drop_edit.lock().await;
        let config = self.config.read().await.clone();
        let (destination, stopping) = {
            let mut state = self.state.write().map_err(|_| "扫码服务状态异常")?;
            state.check_web_drop_epoch(epoch)?;
            let destination = directory.or_else(|| state.active_web_drop.as_ref()
                .map(|existing| existing.upload_target_dir.clone())).unwrap_or(config.default_receive_dir);
            (destination, state.web_drop_stopping.take())
        };
        if let Some(stopping) = stopping {
            let _ = stopping.await;
        }
        prepare_receive_directory(&destination).await?;
        let files = prepare_shared_files(files).await?;
        {
            let mut state = self.state.write().map_err(|_| "扫码服务状态异常")?;
            state.check_web_drop_epoch(epoch)?;
            if let Some(existing) = state.active_web_drop.as_mut() {
                if rotate {
                    existing.rotate(&self.web_drop_file)?;
                }
                existing.set_destination(destination);
                let snapshot = existing.replace_prepared_files(files);
                state.snapshot.web_drop = Some(snapshot.clone());
                return Ok(snapshot);
            }
        }

        let saved = WebDropEndpoint::load(&self.web_drop_file)?;
        let persist = rotate || saved.is_none();
        let endpoint = match saved {
            Some(saved) if rotate => WebDropEndpoint::new(saved.port),
            Some(saved) => saved,
            None => WebDropEndpoint::new(0),
        };
        let callbacks = Arc::new(WebDropCb { state: self.state.clone(), events_tx: self.events_tx.clone() });
        let session = start_prepared_web_drop(config.bind_ip, config.device_alias, files,
            destination, callbacks, self.web_drop_theme.clone(), endpoint).await?;
        let mut state = self.state.write().map_err(|_| "扫码服务状态异常")?;
        let admitted = state.check_web_drop_epoch(epoch).and_then(|()| {
            if persist { session.save_endpoint(&self.web_drop_file) } else { Ok(()) }
        });
        if let Err(error) = admitted {
            state.web_drop_stopping = session.shutdown();
            return Err(error);
        }
        let snapshot = session.snapshot();
        state.snapshot.web_drop = Some(snapshot.clone());
        state.active_web_drop = Some(session);
        Ok(snapshot)
    }
}

impl SharedState {
    fn check_web_drop_epoch(&self, epoch: Option<u64>) -> Result<(), String> {
        if epoch == Some(self.web_drop_epoch) { Ok(()) } else { Err("扫码服务已停止".into()) }
    }
}

struct RuntimeOwner {
    shutdown_tx: Mutex<Option<oneshot::Sender<()>>>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for RuntimeOwner {
    fn drop(&mut self) {
        if let Ok(mut tx) = self.shutdown_tx.lock()
            && let Some(tx) = tx.take()
        {
            let _ = tx.send(());
        }
        if let Ok(mut join) = self.join.lock()
            && let Some(handle) = join.take()
        {
            let _ = handle.join();
        }
    }
}

impl TransferHandle {
    pub fn start(
        config: TransferConfig,
        identity_dir: PathBuf,
        on_config_persist: Option<Arc<dyn Fn(TransferConfig) + Send + Sync>>,
    ) -> Result<Self, String> {
        let identity = DeviceIdentity::load_or_create(&identity_dir, &config.device_alias)?;
        let (events_tx, events_rx) = async_channel::bounded::<TransferEvent>(256);
        let event_listeners = Arc::new(Mutex::new(Vec::<async_channel::Sender<TransferEvent>>::new()));
        let runtime_listeners = event_listeners.clone();
        let (scan_tx, scan_rx) = mpsc::channel(16);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();

        let shared_config = Arc::new(RwLock::new(config.clone()));
        let mut initial_snapshot = TransferSnapshot {
            running: true,
            local_alias: config.device_alias.clone(),
            local_fingerprint: identity.fingerprint.clone(),
            local_ip: config
                .bind_ip
                .filter(|ip| !ip.is_unspecified())
                .map(|ip| ip.to_string())
                .unwrap_or_else(|| detect_lan_ipv4().to_string()),
            localsend_port: config.localsend_port,
            fmlink_port: config.fmlink_port,
            speed_history_bps: VecDeque::from(vec![0; SPARKLINE_SAMPLES]),
            ..TransferSnapshot::default()
        };
        // Seed offline entries for remembered trusted peers so users can see/reconnect quickly.
        for tp in &config.trusted_peers {
            if let Some(ip) = &tp.last_ip {
                initial_snapshot.peers.push(PeerDevice {
                    id: tp.fingerprint.clone(),
                    fingerprint: tp.fingerprint.clone(),
                    alias: tp.alias.clone(),
                    device_model: "FilesMate".into(),
                    device_kind: DeviceKind::Desktop,
                    protocol: if tp.fmlink_port.is_some() {
                        ProtocolKind::FilesMateLan
                    } else {
                        ProtocolKind::LocalSend
                    },
                    ip: ip.clone(),
                    localsend_port: if tp.localsend_port == 0 {
                        LOCALSEND_DEFAULT_PORT
                    } else {
                        tp.localsend_port
                    },
                    localsend_https: true,
                    fmlink_port: tp.fmlink_port,
                    trusted: true,
                    permission: tp.permission,
                    online: false,
                    last_seen_ms: 0,
                    quick_targets: Vec::new(),
                });
            }
        }

        let state = Arc::new(StdRwLock::new(SharedState {
            snapshot: initial_snapshot,
            pending_incoming: BTreeMap::new(),
            pending_pairings: BTreeMap::new(),
            task_controls: BTreeMap::new(),
            active_web_drop: None,
            web_drop_epoch: 0,
            web_drop_stopping: None,
            config_dirty_callback: on_config_persist,
        }));

        let thread_identity = identity.clone();
        let thread_config = shared_config.clone();
        let thread_state = state.clone();
        let thread_events = events_tx.clone();

        let join = std::thread::Builder::new()
            .name("fm-transfer-rt".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .max_blocking_threads(4)
                    .thread_keep_alive(Duration::from_secs(10))
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("Create tokio runtime failed: {e}")));
                        return;
                    }
                };
                let handle = rt.handle().clone();
                rt.block_on(async move {
                    let broadcaster = tokio::spawn(async move {
                        while let Ok(event) = events_rx.recv().await {
                            if let Ok(mut listeners) = runtime_listeners.lock() {
                                listeners.retain(|sender| {
                                    !matches!(sender.try_send(event.clone()), Err(async_channel::TrySendError::Closed(_)))
                                });
                            }
                        }
                    });
                    let cfg_now = thread_config.read().await.clone();
                    let bind_ip = cfg_now.bind_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));

                    let mut fallback_notes: Vec<String> = Vec::new();
                    let (http_listener, actual_ls_port) =
                        match localsend::bind_http_listener(bind_ip, cfg_now.localsend_port).await {
                            Ok(v) => v,
                            Err(primary_err) if cfg_now.localsend_port != 0 => {
                                match localsend::bind_http_listener(bind_ip, 0).await {
                                    Ok(v) => {
                                        fallback_notes.push(format!(
                                            "LocalSend port {} busy, using {}",
                                            cfg_now.localsend_port, v.1
                                        ));
                                        v
                                    }
                                    Err(_) => {
                                        let _ = ready_tx.send(Err(primary_err));
                                        return;
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = ready_tx.send(Err(e));
                                return;
                            }
                        };

                    let (quic_ep, actual_fm_port) = match fmlink::bind_fmlink_server(
                        bind_ip,
                        cfg_now.fmlink_port,
                        &thread_identity,
                    ) {
                        Ok(v) => v,
                        Err(primary_err) if cfg_now.fmlink_port != 0 => {
                            match fmlink::bind_fmlink_server(bind_ip, 0, &thread_identity) {
                                Ok(v) => {
                                    fallback_notes.push(format!(
                                        "FM-Link port {} busy, using {}",
                                        cfg_now.fmlink_port, v.1
                                    ));
                                    v
                                }
                                Err(_) => {
                                    let _ = ready_tx.send(Err(primary_err));
                                    return;
                                }
                            }
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };

                    let fmlink_client = match FmLinkClient::new(thread_identity.clone()) {
                        Ok(c) => Arc::new(c),
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };

                    if let Ok(mut guard) = thread_state.write() {
                        guard.snapshot.localsend_port = actual_ls_port;
                        guard.snapshot.fmlink_port = actual_fm_port;
                        if !fallback_notes.is_empty() {
                            guard.snapshot.status_notice = Some(fallback_notes.join(" · "));
                        }
                    }

                    let cb = Arc::new(ServiceCallbacks {
                        config: thread_config.clone(),
                        state: thread_state.clone(),
                        events_tx: thread_events.clone(),
                    });

                    let ls_ctx = LocalSendServerContext {
                        identity: thread_identity.clone(),
                        config: thread_config.clone(),
                        actual_port: actual_ls_port,
                        fmlink_port: actual_fm_port,
                        sessions: Arc::new(RwLock::new(BTreeMap::new())),
                        callbacks: cb.clone(),
                    };
                    let h_ls = localsend::spawn_server(http_listener, ls_ctx);

                    let h_udp = if cfg_now.enable_multicast {
                        Some(localsend::spawn_udp_discovery(
                            thread_identity.clone(),
                            thread_config.clone(),
                            actual_ls_port,
                            actual_fm_port,
                            cb.clone(),
                            scan_rx,
                        ))
                    } else {
                        drop(scan_rx);
                        None
                    };

                    let fm_ctx = FmLinkServerContext {
                        identity: thread_identity.clone(),
                        config: thread_config.clone(),
                        callbacks: cb.clone(),
                    };
                    let h_fm = fmlink::spawn_fmlink_server(quic_ep.clone(), fm_ctx);

                    // Rolling 1-second sparkline + peer presence maintenance + saved manual IP auto-scan
                    let spark_state = thread_state.clone();
                    let spark_events = thread_events.clone();
                    let spark_config = thread_config.clone();
                    let spark_identity = thread_identity.clone();
                    let h_tick = tokio::spawn(async move {
                        let mut interval = tokio::time::interval(Duration::from_secs(1));
                        let mut tick_count: u64 = 0;
                        loop {
                            interval.tick().await;
                            tick_count = tick_count.wrapping_add(1);
                            let mut changed = false;
                            let now = now_ms();
                            if let Ok(mut guard) = spark_state.write() {
                                let total_speed = guard.snapshot.active_speed_bps();
                                let any_running = guard
                                    .snapshot
                                    .tasks
                                    .iter()
                                    .any(|t| t.status == TransferStatus::Running);
                                if any_running || total_speed > 0 {
                                    guard.snapshot.speed_history_bps.push_back(total_speed);
                                    while guard.snapshot.speed_history_bps.len() > SPARKLINE_SAMPLES
                                    {
                                        guard.snapshot.speed_history_bps.pop_front();
                                    }
                                    changed = true;
                                } else if guard
                                    .snapshot
                                    .speed_history_bps
                                    .back()
                                    .copied()
                                    .unwrap_or(0)
                                    > 0
                                {
                                    guard.snapshot.speed_history_bps.push_back(0);
                                    while guard.snapshot.speed_history_bps.len() > SPARKLINE_SAMPLES
                                    {
                                        guard.snapshot.speed_history_bps.pop_front();
                                    }
                                    changed = true;
                                }
                                for peer in &mut guard.snapshot.peers {
                                    if peer.online
                                        && peer.last_seen_ms > 0
                                        && now.saturating_sub(peer.last_seen_ms) > 65_000
                                    {
                                        peer.online = false;
                                        changed = true;
                                    }
                                }
                            }
                            if changed {
                                let _ = spark_events.try_send(TransferEvent::SnapshotChanged);
                            }
                            // Auto-probe persisted manual peer IPs on startup (tick 1) and every 15s
                            if tick_count == 1 || tick_count % 15 == 0 {
                                let cfg_snap = spark_config.read().await.clone();
                                if !cfg_snap.saved_manual_peers.is_empty() {
                                    let local_dto = build_local_announcement(
                                        &cfg_snap,
                                        &spark_identity,
                                        actual_ls_port,
                                        actual_fm_port,
                                        false,
                                    );
                                    for raw_addr in cfg_snap.saved_manual_peers.clone() {
                                        let trimmed = raw_addr.trim().to_owned();
                                        let addr_str = if trimmed.contains(':') {
                                            trimmed
                                        } else {
                                            format!("{trimmed}:{LOCALSEND_DEFAULT_PORT}")
                                        };
                                        let Ok(addr) = addr_str.parse::<SocketAddr>() else {
                                            continue;
                                        };
                                        let id_clone = spark_identity.clone();
                                        let dto_clone = local_dto.clone();
                                        let st_clone = spark_state.clone();
                                        let cfg_clone = cfg_snap.clone();
                                        let ev_clone = spark_events.clone();
                                        tokio::spawn(async move {
                                            let probed = match probe_peer_register(addr, true, &id_clone, &dto_clone).await {
                                                Ok((dto, tls_fp)) => Ok((dto, true, tls_fp)),
                                                Err(_) => probe_peer_register(addr, false, &id_clone, &dto_clone)
                                                    .await
                                                    .map(|(dto, _)| (dto, false, None)),
                                            };
                                            if let Ok((mut dto, used_https, tls_fp)) = probed {
                                                dto.port = addr.port();
                                                dto.protocol = if used_https { "https" } else { "http" }.into();
                                                if let Some(fp) = tls_fp && dto.fingerprint.is_empty() {
                                                    dto.fingerprint = fp;
                                                }
                                                let _ = register_discovered_peer(&st_clone, &cfg_clone, dto, addr.ip(), &ev_clone);
                                            }
                                        });
                                    }
                                }
                            }
                        }
                    });

                    let _ = ready_tx.send(Ok((handle, fmlink_client, actual_ls_port, actual_fm_port)));

                    let _ = shutdown_rx.await;
                    broadcaster.abort();
                    h_tick.abort();
                    h_ls.abort();
                    if let Some(h) = h_udp {
                        h.abort();
                    }
                    h_fm.abort();
                    quic_ep.close(0u32.into(), b"shutdown");
                });
            })
            .map_err(|e| format!("Spawn transfer runtime thread failed: {e}"))?;

        let (runtime_handle, fmlink_client, actual_localsend_port, actual_fmlink_port) = ready_rx
            .recv()
            .map_err(|_| "Transfer service exited prematurely".to_owned())??;

        let owner = Arc::new(RuntimeOwner {
            shutdown_tx: Mutex::new(Some(shutdown_tx)),
            join: Mutex::new(Some(join)),
        });

        Ok(Self {
            inner: Arc::new(ServiceInner {
                identity,
                config: shared_config,
                web_drop_theme: Arc::default(),
                web_drop_edit: tokio::sync::Mutex::default(),
                web_drop_file: identity_dir.join("qr-link.json"),
                state,
                events_tx,
                event_listeners,
                scan_tx,
                runtime_handle,
                fmlink_client,
                actual_localsend_port,
                actual_fmlink_port,
                _rt_guard: owner,
            }),
        })
    }

    pub fn events(&self) -> async_channel::Receiver<TransferEvent> {
        let (sender, receiver) = async_channel::bounded(256);
        if let Ok(mut listeners) = self.inner.event_listeners.lock() {
            listeners.retain(|listener| !listener.is_closed());
            listeners.push(sender);
        }
        receiver
    }

    pub fn snapshot(&self) -> TransferSnapshot {
        self.inner
            .state
            .read()
            .map(|g| g.snapshot.clone())
            .unwrap_or_default()
    }

    pub fn identity(&self) -> &DeviceIdentity {
        &self.inner.identity
    }

    pub fn actual_ports(&self) -> (u16, u16) {
        (self.inner.actual_localsend_port, self.inner.actual_fmlink_port)
    }

    pub fn update_config(&self, config: TransferConfig) {
        let cfg_arc = self.inner.config.clone();
        let state = self.inner.state.clone();
        let events = self.inner.events_tx.clone();
        let alias = config.device_alias.clone();
        let trusted = config.trusted_peers.clone();
        self.inner.runtime_handle.spawn(async move {
            *cfg_arc.write().await = config;
            if let Ok(mut guard) = state.write() {
                guard.snapshot.local_alias = alias;
                for peer in &mut guard.snapshot.peers {
                    if let Some(tp) = trusted
                        .iter()
                        .find(|t| t.fingerprint.eq_ignore_ascii_case(&peer.fingerprint))
                    {
                        peer.trusted = true;
                        peer.permission = tp.permission;
                    } else {
                        peer.trusted = false;
                        peer.permission = RemotePermission::DropOnly;
                    }
                }
            }
            let _ = events.try_send(TransferEvent::SnapshotChanged);
        });
    }

    pub fn set_active_local_dir(&self, dir: Option<PathBuf>) {
        let cfg_arc = self.inner.config.clone();
        self.inner.runtime_handle.spawn(async move {
            cfg_arc.write().await.active_local_dir = dir;
        });
    }

    pub fn trigger_scan(&self) {
        if let Ok(mut guard) = self.inner.state.write() {
            guard.snapshot.scanning = true;
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
        let _ = self.inner.scan_tx.try_send(());

        // Also actively probe all persisted manual peer IPs on every manual refresh!
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let cfg = inner.config.read().await.clone();
            if !cfg.saved_manual_peers.is_empty() {
                let local_dto = build_local_announcement(
                    &cfg,
                    &inner.identity,
                    inner.actual_localsend_port,
                    inner.actual_fmlink_port,
                    false,
                );
                for raw_addr in cfg.saved_manual_peers.clone() {
                    let trimmed = raw_addr.trim().to_owned();
                    let addr_str = if trimmed.contains(':') {
                        trimmed
                    } else {
                        format!("{trimmed}:{LOCALSEND_DEFAULT_PORT}")
                    };
                    let Ok(addr) = addr_str.parse::<SocketAddr>() else {
                        continue;
                    };
                    let id_clone = inner.identity.clone();
                    let dto_clone = local_dto.clone();
                    let st_clone = inner.state.clone();
                    let cfg_clone = cfg.clone();
                    let ev_clone = inner.events_tx.clone();
                    tokio::spawn(async move {
                        let probed = match probe_peer_register(addr, true, &id_clone, &dto_clone).await {
                            Ok((dto, tls_fp)) => Ok((dto, true, tls_fp)),
                            Err(_) => probe_peer_register(addr, false, &id_clone, &dto_clone)
                                .await
                                .map(|(dto, _)| (dto, false, None)),
                        };
                        if let Ok((mut dto, used_https, tls_fp)) = probed {
                            dto.port = addr.port();
                            dto.protocol = if used_https { "https" } else { "http" }.into();
                            if let Some(fp) = tls_fp && dto.fingerprint.is_empty() {
                                dto.fingerprint = fp;
                            }
                            let _ = register_discovered_peer(&st_clone, &cfg_clone, dto, addr.ip(), &ev_clone);
                        }
                    });
                }
            }
        });

        let state = self.inner.state.clone();
        let events = self.inner.events_tx.clone();
        self.inner.runtime_handle.spawn(async move {
            tokio::time::sleep(Duration::from_millis(1400)).await;
            if let Ok(mut guard) = state.write() {
                guard.snapshot.scanning = false;
            }
            let _ = events.try_send(TransferEvent::SnapshotChanged);
        });
    }

    /// Manually probe a peer by `IP` or `IP:PORT` (works even when routers block UDP multicast).
    pub fn probe_manual_peer(&self, input: String) -> oneshot::Receiver<Result<PeerDevice, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let trimmed = input.trim();
            let addr_str = if trimmed.contains(':') {
                trimmed.to_owned()
            } else {
                format!("{trimmed}:{LOCALSEND_DEFAULT_PORT}")
            };
            let addr: SocketAddr = match addr_str.parse() {
                Ok(a) => a,
                Err(_) => {
                    let _ = tx.send(Err("请输入有效的 IP 或 IP:端口（如 192.168.1.20:53317）".into()));
                    return;
                }
            };
            let cfg = inner.config.read().await.clone();
            let local_dto = build_local_announcement(
                &cfg,
                &inner.identity,
                inner.actual_localsend_port,
                inner.actual_fmlink_port,
                false,
            );
            // Try HTTPS first (LocalSend v2 default), then plain HTTP fallback.
            let probed = match probe_peer_register(addr, true, &inner.identity, &local_dto).await {
                Ok((dto, tls_fp)) => Ok((dto, true, tls_fp)),
                Err(_) => probe_peer_register(addr, false, &inner.identity, &local_dto)
                    .await
                    .map(|(dto, _)| (dto, false, None)),
            };
            match probed {
                Ok((mut dto, used_https, tls_fp)) => {
                    dto.port = addr.port();
                    dto.protocol = if used_https { "https" } else { "http" }.into();
                    if let Some(fp) = tls_fp
                        && dto.fingerprint.is_empty()
                    {
                        dto.fingerprint = fp;
                    }
                    let peer = register_discovered_peer(
                        &inner.state,
                        &cfg,
                        dto,
                        addr.ip(),
                        &inner.events_tx,
                    );
                    let _ = tx.send(Ok(peer));
                }
                Err(e) => {
                    let _ = tx.send(Err(format!("未能连接到 {addr}: {e}")));
                }
            }
        });
        rx
    }

    /// Send selected local files/folders to a peer (default inbox or specific shared root/rel_path).
    /// Always copies without deleting local sources.
    pub fn send_files(
        &self,
        peer_id: String,
        sources: Vec<PathBuf>,
        target_root: Option<(String, String, String)>, // (root_id, rel_path, label)
        pin: Option<String>,
    ) -> Result<String, String> {
        self.enqueue_send(peer_id, sources, target_root, pin).map(|(id, _)| id)
    }

    fn enqueue_send(
        &self,
        peer_id: String,
        sources: Vec<PathBuf>,
        target_root: Option<(String, String, String)>,
        pin: Option<String>,
    ) -> Result<(String, oneshot::Receiver<Result<(), String>>), String> {
        let peer = self
            .snapshot()
            .peers
            .into_iter()
            .find(|p| p.id == peer_id || p.fingerprint.eq_ignore_ascii_case(&peer_id))
            .ok_or_else(|| "未找到目标设备".to_owned())?;

        if target_root.is_some() && !peer.supports_fmlink() {
            return Err("该设备不支持向指定远端目录发送文件".into());
        }
        let items = collect_outbound_files(&sources)?;
        let total_files = items.len();
        let total_bytes: u64 = items.iter().map(|i| i.size).sum();
        let task_id = format!("tx-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let cancel = Cancel::default();
        let target_label = target_root
            .as_ref()
            .map(|(_, _, l)| l.clone())
            .unwrap_or_else(|| "默认接收目录".into());

        let use_fmlink = target_root.is_some();
        let protocol = if use_fmlink {
            ProtocolKind::FilesMateLan
        } else {
            peer.protocol
        };

        if let Ok(mut guard) = self.inner.state.write() {
            guard.snapshot.tasks.insert(
                0,
                TransferTaskSnapshot {
                    id: task_id.clone(),
                    direction: TransferDirection::Send,
                    protocol,
                    peer_alias: peer.alias.clone(),
                    target_label: target_label.clone(),
                    destination_dir: None,
                    total_files,
                    completed_files: 0,
                    current_file: items
                        .first()
                        .map(|i| i.rel_name.clone())
                        .unwrap_or_default(),
                    total_bytes,
                    transferred_bytes: 0,
                    speed_bps: 0,
                    status: TransferStatus::Running,
                    error: None,
                    started_ms: now_ms(),
                    finished_ms: None,
                    can_cancel: true,
                    can_pause: false,
                    can_retry: false,
                },
            );
            guard.task_controls.insert(
                task_id.clone(),
                TaskControl {
                    cancel: cancel.clone(),
                    last_tick: Instant::now(),
                    bytes_since_tick: 0,
                },
            );
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);

        let inner = self.inner.clone();
        let tid = task_id.clone();
        let (finished, completion) = oneshot::channel();
        self.inner.runtime_handle.spawn(async move {
            let result = if let Some((root_id, dest_rel, _)) = target_root {
                match peer.fmlink_socket() {
                    Some(addr) => {
                        let mut done_files = 0usize;
                        let mut err = None;
                        for item in &items {
                            let st = inner.state.clone();
                            let ev = inner.events_tx.clone();
                            let tid_c = tid.clone();
                            let fname = item.rel_name.clone();
                            let push_res = inner
                                .fmlink_client
                                .push_file(
                                    addr,
                                    Some(peer.fingerprint.clone()),
                                    &root_id,
                                    &dest_rel,
                                    &item.local_path,
                                    &item.rel_name,
                                    &cancel,
                                    move |delta| {
                                        update_task_progress(&st, &ev, &tid_c, &fname, delta, done_files);
                                    },
                                )
                                .await;
                            match push_res {
                                Ok(_) => {
                                    done_files += 1;
                                    update_task_progress(
                                        &inner.state,
                                        &inner.events_tx,
                                        &tid,
                                        &item.rel_name,
                                        0,
                                        done_files,
                                    );
                                }
                                Err(e) => {
                                    err = Some(e);
                                    break;
                                }
                            }
                        }
                        match err {
                            Some(e) => Err(e),
                            None => Ok(()),
                        }
                    }
                    None => Err("目标设备缺少 FM-Link 端口".into()),
                }
            } else {
                let cfg = inner.config.read().await.clone();
                let local_dto = build_local_announcement(
                    &cfg,
                    &inner.identity,
                    inner.actual_localsend_port,
                    inner.actual_fmlink_port,
                    false,
                );
                let st = inner.state.clone();
                let ev = inner.events_tx.clone();
                let tid_c = tid.clone();
                send_files_localsend(
                    &peer,
                    &items,
                    pin.as_deref(),
                    &inner.identity,
                    &local_dto,
                    cancel.clone(),
                    move |fname, delta, completed| {
                        update_task_progress(&st, &ev, &tid_c, fname, delta, completed);
                    },
                )
                .await
            };

            finish_task(&inner.state, &inner.events_tx, &tid, result.is_ok(), result.as_ref().err().cloned());
            let _ = finished.send(result);
        });

        Ok((task_id, completion))
    }

    pub fn respond_incoming_transfer(
        &self,
        session_id: &str,
        accept: bool,
        target_dir: Option<PathBuf>,
        trust_sender: bool,
    ) {
        let mut sender_to_trust: Option<(String, String, String)> = None;
        let decision_tx = if let Ok(mut guard) = self.inner.state.write() {
            let prompt = guard
                .snapshot
                .incoming_transfers
                .iter()
                .position(|p| p.session_id == session_id)
                .map(|idx| guard.snapshot.incoming_transfers.remove(idx));
            let dir = target_dir
                .or_else(|| prompt.as_ref().map(|p| p.target_dir.clone()))
                .unwrap_or_else(default_receive_directory);
            if accept && trust_sender && let Some(p) = &prompt {
                sender_to_trust = Some((
                    p.sender_fingerprint.clone(),
                    p.sender_alias.clone(),
                    p.sender_ip.clone(),
                ));
            }
            guard.pending_incoming.remove(session_id).map(|tx| (tx, dir))
        } else {
            None
        };

        if let Some((fp, alias, ip)) = sender_to_trust {
            self.trust_peer(fp, alias, RemotePermission::ReadWrite, Some(ip));
        }
        if let Some((tx, dir)) = decision_tx {
            let decision = if accept {
                IncomingDecision::Accept {
                    target_dir: dir,
                    trust_sender,
                }
            } else {
                IncomingDecision::Reject
            };
            let _ = tx.send(decision);
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    pub fn request_pairing(
        &self,
        peer_id: String,
        requested_permission: RemotePermission,
    ) -> oneshot::Receiver<Result<(String, RemotePermission), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let peer = {
                let g = inner.state.read().ok();
                g.and_then(|s| {
                    s.snapshot
                        .peers
                        .iter()
                        .find(|p| p.id == peer_id || p.fingerprint.eq_ignore_ascii_case(&peer_id))
                        .cloned()
                })
            };
            let Some(peer) = peer else {
                let _ = tx.send(Err("未找到目标 FilesMate 设备".into()));
                return;
            };
            let Some(addr) = peer.fmlink_socket() else {
                let _ = tx.send(Err("该设备不支持 FM-Link 实时远端浏览".into()));
                return;
            };
            let code = generate_six_digit_code();
            let alias = inner.config.read().await.device_alias.clone();
            let resp = inner
                .fmlink_client
                .call(
                    addr,
                    Some(peer.fingerprint.clone()),
                    RpcRequest::PairRequest {
                        alias,
                        pairing_code: code.clone(),
                        requested_permission,
                    },
                )
                .await;
            match resp {
                Ok(RpcResponse::Paired { granted_permission }) => {
                    trust_peer_inner(
                        &inner,
                        peer.fingerprint.clone(),
                        peer.alias.clone(),
                        granted_permission,
                        Some(peer.ip.clone()),
                    )
                    .await;
                    let _ = tx.send(Ok((code, granted_permission)));
                }
                Ok(RpcResponse::Error { message, .. }) => {
                    let _ = tx.send(Err(message));
                }
                Ok(_) => {
                    let _ = tx.send(Err("意外的配对响应".into()));
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            }
        });
        rx
    }

    pub fn respond_pairing(
        &self,
        request_id: &str,
        approve: bool,
        granted_permission: RemotePermission,
    ) {
        let entry = if let Ok(mut guard) = self.inner.state.write() {
            guard
                .snapshot
                .incoming_pairings
                .retain(|p| p.request_id != request_id);
            guard.pending_pairings.remove(request_id)
        } else {
            None
        };
        if let Some((prompt, tx)) = entry {
            if approve {
                self.trust_peer(
                    prompt.peer_fingerprint,
                    prompt.peer_alias,
                    granted_permission,
                    Some(prompt.peer_ip),
                );
                let _ = tx.send(PairingDecision::Approve(granted_permission));
            } else {
                let _ = tx.send(PairingDecision::Reject);
            }
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    pub fn trust_peer(
        &self,
        fingerprint: String,
        alias: String,
        permission: RemotePermission,
        last_ip: Option<String>,
    ) {
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            trust_peer_inner(&inner, fingerprint, alias, permission, last_ip).await;
        });
    }

    pub fn cancel_task(&self, task_id: &str) {
        if let Ok(mut guard) = self.inner.state.write() {
            let Some(control) = guard.task_controls.get(task_id) else { return };
            let cancel = control.cancel.clone();
            if let Some(task) = guard.snapshot.tasks.iter_mut()
                .find(|task| task.id == task_id && task.cancellation_available())
            {
                cancel.cancel();
                task.status = TransferStatus::Cancelled;
                task.speed_bps = 0;
                task.finished_ms = Some(now_ms());
            }
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    pub fn clear_finished_tasks(&self) {
        if let Ok(mut guard) = self.inner.state.write() {
            guard.snapshot.tasks.retain(|t| {
                matches!(
                    t.status,
                    TransferStatus::Running | TransferStatus::PendingApproval | TransferStatus::Paused
                )
            });
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    pub fn set_web_drop_theme(&self, theme: &ThemeSnapshot) {
        if let Ok(mut css) = self.inner.web_drop_theme.write() {
            *css = theme_css(theme);
        }
    }

    pub fn start_web_drop(
        &self,
        shared_files: Vec<PathBuf>,
        upload_target_dir: Option<PathBuf>,
    ) -> oneshot::Receiver<Result<WebDropSessionSnapshot, String>> {
        self.request_web_drop(shared_files, upload_target_dir, false)
    }

    fn request_web_drop(
        &self,
        files: Vec<PathBuf>,
        directory: Option<PathBuf>,
        rotate: bool,
    ) -> oneshot::Receiver<Result<WebDropSessionSnapshot, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        let epoch = inner.state.read().map(|state| state.web_drop_epoch).ok();
        self.inner.runtime_handle.spawn(async move {
            let result = inner.apply_web_drop(epoch, files, directory, rotate).await;
            if result.is_ok() {
                let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
            }
            let _ = tx.send(result);
        });
        rx
    }

    pub fn stop_web_drop(&self) {
        if let Ok(mut state) = self.inner.state.write() {
            state.web_drop_epoch = state.web_drop_epoch.wrapping_add(1);
            if let Some(session) = state.active_web_drop.take() {
                state.web_drop_stopping = session.shutdown();
            }
            state.snapshot.web_drop = None;
        }
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    pub fn push_web_drop_text(&self, text: String) -> Result<WebDropSessionSnapshot, String> {
        let snap = {
            let mut guard = self
                .inner
                .state
                .write()
                .map_err(|_| "传输状态锁异常".to_owned())?;
            let Some(wd) = guard.active_web_drop.as_ref() else {
                return Err("扫码网页服务尚未启动".into());
            };
            let (_, snap) = wd.push_text(text, false)?;
            guard.snapshot.web_drop = Some(snap.clone());
            snap
        };
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
        Ok(snap)
    }

    pub fn remove_web_drop_text(&self, id: &str) -> Option<WebDropSessionSnapshot> {
        let snap = if let Ok(mut guard) = self.inner.state.write() {
            let next = guard.active_web_drop.as_ref().map(|wd| wd.remove_text(id));
            if let Some(s) = next.clone() {
                guard.snapshot.web_drop = Some(s);
            }
            next
        } else {
            None
        };
        let _ = self.inner.events_tx.try_send(TransferEvent::SnapshotChanged);
        snap
    }

    /// Change the code on the current listener without interrupting transfers already in progress.
    pub fn rotate_web_drop_token(
        &self,
        shared_files: Vec<PathBuf>,
    ) -> oneshot::Receiver<Result<WebDropSessionSnapshot, String>> {
        self.request_web_drop(shared_files, None, true)
    }

    /// Probe a WebDAV server configuration before saving (returns root entry count on success).
    pub fn test_webdav_connection(
        &self,
        endpoint: WebDavEndpoint,
    ) -> oneshot::Receiver<Result<usize, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = webdav::list_dir(&endpoint, "", &inner.identity)
                .await
                .map(|entries| entries.len());
            let _ = tx.send(res);
        });
        rx
    }

    /// Probe an SFTP server configuration before saving (returns default-dir entry count on success).
    pub fn test_sftp_connection(
        &self,
        endpoint: SftpEndpoint,
    ) -> oneshot::Receiver<Result<usize, String>> {
        let (tx, rx) = oneshot::channel();
        self.inner.runtime_handle.spawn(async move {
            let res = sftp::list_dir(&endpoint, "")
                .await
                .map(|entries| entries.len());
            let _ = tx.send(res);
        });
        rx
    }

    // --- Unified Remote File Browser Operations (FM-Link + WebDAV + SFTP) ---

    pub fn remote_list_roots(
        &self,
        source: RemoteSource,
    ) -> oneshot::Receiver<Result<(Vec<RemoteRoot>, RemotePermission), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => {
                    match find_fmlink_peer(&inner, &peer_id) {
                        Ok((addr, fp)) => {
                            match inner
                                .fmlink_client
                                .call(addr, Some(fp), RpcRequest::ListRoots)
                                .await
                            {
                                Ok(RpcResponse::Roots { roots, permission }) => {
                                    // Refresh cached quick targets on peer
                                    if let Ok(mut g) = inner.state.write()
                                        && let Some(p) = g
                                            .snapshot
                                            .peers
                                            .iter_mut()
                                            .find(|p| p.id == peer_id)
                                    {
                                        p.quick_targets = roots.clone();
                                    }
                                    Ok((roots, permission))
                                }
                                Ok(RpcResponse::Error { message, .. }) => Err(message),
                                Ok(_) => Err("无效的远端根目录响应".into()),
                                Err(e) => Err(e),
                            }
                        }
                        Err(e) => Err(e),
                    }
                }
                RemoteSource::WebDav { server_id } => {
                    let cfg = inner.config.read().await;
                    match cfg.webdav_servers.iter().find(|s| s.id == server_id) {
                        Some(ep) => Ok((
                            vec![RemoteRoot {
                                id: "root".into(),
                                label: ep.label.clone(),
                                kind: RemoteRootKind::WebDav,
                                total_bytes: None,
                                free_bytes: None,
                            }],
                            RemotePermission::ReadWriteRecycle,
                        )),
                        None => Err("未找到 WebDAV 配置".into()),
                    }
                }
                RemoteSource::Sftp { server_id } => {
                    let cfg = inner.config.read().await;
                    match cfg.sftp_servers.iter().find(|s| s.id == server_id) {
                        Some(ep) => Ok((
                            vec![RemoteRoot {
                                id: "root".into(),
                                label: ep.label.clone(),
                                kind: RemoteRootKind::Sftp,
                                total_bytes: None,
                                free_bytes: None,
                            }],
                            RemotePermission::ReadWriteRecycle,
                        )),
                        None => Err("未找到 SFTP 配置".into()),
                    }
                }
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_list_dir(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_path: String,
    ) -> oneshot::Receiver<Result<Vec<RemoteEntry>, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => {
                        match inner
                            .fmlink_client
                            .call(
                                addr,
                                Some(fp),
                                RpcRequest::ListDir { root_id, rel_path },
                            )
                            .await
                        {
                            Ok(RpcResponse::DirListing { entries }) => Ok(entries),
                            Ok(RpcResponse::Error { message, .. }) => Err(message),
                            Ok(_) => Err("无效目录响应".into()),
                            Err(e) => Err(e),
                        }
                    }
                    Err(e) => Err(e),
                },
                RemoteSource::WebDav { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => webdav::list_dir(&ep, &rel_path, &inner.identity).await,
                        None => Err("未找到 WebDAV 服务器".into()),
                    }
                }
                RemoteSource::Sftp { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => sftp::list_dir(&ep, &rel_path).await,
                        None => Err("未找到 SFTP 服务器".into()),
                    }
                }
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_mkdir(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_path: String,
        name: String,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => match inner
                        .fmlink_client
                        .call(
                            addr,
                            Some(fp),
                            RpcRequest::Mkdir {
                                root_id,
                                rel_path,
                                name,
                            },
                        )
                        .await
                    {
                        Ok(RpcResponse::Ok) => Ok(()),
                        Ok(RpcResponse::Error { message, .. }) => Err(message),
                        Ok(_) => Err("无效响应".into()),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                },
                RemoteSource::WebDav { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => webdav::mkdir(&ep, &rel_path, &name, &inner.identity).await,
                        None => Err("未找到 WebDAV 服务器".into()),
                    }
                }
                RemoteSource::Sftp { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => sftp::mkdir(&ep, &rel_path, &name).await,
                        None => Err("未找到 SFTP 服务器".into()),
                    }
                }
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_rename(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_path: String,
        new_name: String,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => match inner
                        .fmlink_client
                        .call(
                            addr,
                            Some(fp),
                            RpcRequest::Rename {
                                root_id,
                                rel_path,
                                new_name,
                            },
                        )
                        .await
                    {
                        Ok(RpcResponse::Ok) => Ok(()),
                        Ok(RpcResponse::Error { message, .. }) => Err(message),
                        Ok(_) => Err("无效响应".into()),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                },
                RemoteSource::WebDav { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => webdav::rename(&ep, &rel_path, &new_name, &inner.identity).await,
                        None => Err("未找到 WebDAV 服务器".into()),
                    }
                }
                RemoteSource::Sftp { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => sftp::rename(&ep, &rel_path, &new_name).await,
                        None => Err("未找到 SFTP 服务器".into()),
                    }
                }
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_local_op(
        &self,
        source: RemoteSource,
        root_id: String,
        sources: Vec<String>,
        dest_rel_path: String,
        is_move: bool,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => match inner
                        .fmlink_client
                        .call(
                            addr,
                            Some(fp),
                            RpcRequest::LocalCopyOrMove {
                                root_id,
                                sources,
                                dest_rel_path,
                                is_move,
                            },
                        )
                        .await
                    {
                        Ok(RpcResponse::Ok) => Ok(()),
                        Ok(RpcResponse::Error { message, .. }) => Err(message),
                        Ok(_) => Err("无效响应".into()),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                },
                _ => Err("该协议暂不支持远端同机批量移动/复制".into()),
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_recycle_or_delete(
        &self,
        source: RemoteSource,
        root_id: String,
        entries: Vec<(String, bool)>,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => {
                        let rel_paths = entries.into_iter().map(|(p, _)| p).collect();
                        match inner
                            .fmlink_client
                            .call(addr, Some(fp), RpcRequest::Recycle { root_id, rel_paths })
                            .await
                        {
                            Ok(RpcResponse::Ok) => Ok(()),
                            Ok(RpcResponse::Error { message, .. }) => Err(message),
                            Ok(_) => Err("无效响应".into()),
                            Err(e) => Err(e),
                        }
                    }
                    Err(e) => Err(e),
                },
                RemoteSource::WebDav { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => {
                            let mut err = None;
                            for (rel, _) in entries {
                                if let Err(e) = webdav::delete(&ep, &rel, &inner.identity).await {
                                    err = Some(e);
                                    break;
                                }
                            }
                            err.map_or(Ok(()), Err)
                        }
                        None => Err("未找到 WebDAV 服务器".into()),
                    }
                }
                RemoteSource::Sftp { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => {
                            let mut err = None;
                            for (rel, is_dir) in entries {
                                if let Err(e) = sftp::delete(&ep, &rel, is_dir).await {
                                    err = Some(e);
                                    break;
                                }
                            }
                            err.map_or(Ok(()), Err)
                        }
                        None => Err("未找到 SFTP 服务器".into()),
                    }
                }
            };
            let _ = tx.send(res);
        });
        rx
    }

    pub fn remote_download_files(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_paths: Vec<String>,
        local_dest_dir: PathBuf,
    ) -> oneshot::Receiver<Result<Vec<PathBuf>, String>> {
        self.download(source, root_id, rel_paths, local_dest_dir, None)
    }

    pub fn remote_download_entries(
        &self,
        source: RemoteSource,
        root_id: String,
        entries: Vec<RemoteEntry>,
        target: LocatedFile,
    ) -> oneshot::Receiver<Result<Vec<PathBuf>, String>> {
        let rel_paths = entries.iter().map(|entry| entry.rel_path.clone()).collect();
        self.download(source, root_id, rel_paths, target.path.clone(), Some((entries, target)))
    }

    fn download(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_paths: Vec<String>,
        local_dest_dir: PathBuf,
        selection: Option<(Vec<RemoteEntry>, LocatedFile)>,
    ) -> oneshot::Receiver<Result<Vec<PathBuf>, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        let service = self.clone();
        let task_id = format!("dl-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let cancel = Cancel::default();
        self.inner.runtime_handle.spawn(async move {
            let (protocol, peer_alias) = match &source {
                RemoteSource::FmLink { peer_id } => {
                    let name = inner
                        .state
                        .read()
                        .ok()
                        .and_then(|g| {
                            g.snapshot
                                .peers
                                .iter()
                                .find(|p| p.id == *peer_id)
                                .map(|p| p.alias.clone())
                        })
                        .unwrap_or_else(|| "远端设备".into());
                    (ProtocolKind::FilesMateLan, name)
                }
                RemoteSource::WebDav { server_id } => {
                    let name = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == *server_id)
                        .map(|s| s.label.clone())
                        .unwrap_or_else(|| "WebDAV".into());
                    (ProtocolKind::WebDav, name)
                }
                RemoteSource::Sftp { server_id } => {
                    let name = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == *server_id)
                        .map(|s| s.label.clone())
                        .unwrap_or_else(|| "SFTP".into());
                    (ProtocolKind::Sftp, name)
                }
            };

            if let Ok(mut g) = inner.state.write() {
                g.snapshot.tasks.insert(
                    0,
                    TransferTaskSnapshot {
                        id: task_id.clone(),
                        direction: TransferDirection::Receive,
                        protocol,
                        peer_alias,
                        target_label: local_dest_dir.to_string_lossy().into_owned(),
                        destination_dir: Some(local_dest_dir.clone()),
                        total_files: rel_paths.len(),
                        completed_files: 0,
                        current_file: rel_paths.first().cloned().unwrap_or_default(),
                        total_bytes: 0,
                        transferred_bytes: 0,
                        speed_bps: 0,
                        status: TransferStatus::Running,
                        error: None,
                        started_ms: now_ms(),
                        finished_ms: None,
                        can_cancel: protocol == ProtocolKind::FilesMateLan,
                        can_pause: false,
                        can_retry: false,
                    },
                );
                g.task_controls.insert(
                    task_id.clone(),
                    TaskControl {
                        cancel: cancel.clone(),
                        last_tick: Instant::now(),
                        bytes_since_tick: 0,
                    },
                );
            }
            let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);

            let result = async {
                let staging = match selection {
                    Some((entries, target)) => Some(remote_download::prepare(
                        &service, &source, &root_id, entries, target, &cancel,
                    ).await?),
                    None => None,
                };
                let planned_total = staging.as_ref().map_or(0, |plan| plan.total_bytes);
                let files: Vec<_> = match &staging {
                    Some(plan) => plan.files.iter().map(|(rel, dir)| (rel.as_str(), dir.as_path())).collect(),
                    None => rel_paths.iter().map(|rel| (rel.as_str(), local_dest_dir.as_path())).collect(),
                };
                if let Ok(mut state) = inner.state.write()
                    && let Some(task) = state.snapshot.tasks.iter_mut().find(|task| task.id == task_id)
                {
                    task.total_files = files.len();
                    task.total_bytes = planned_total;
                }
                let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
                let mut saved = Vec::new();
                let mut completed_bytes = 0_u64;
                for (idx, (rel, write_dir)) in files.into_iter().enumerate() {
                    if cancel.is_cancelled() {
                        return Err("已取消下载".into());
                    }
                    if let Some(plan) = &staging {
                        plan.verify_target()?;
                    }
                    let st = inner.state.clone();
                    let ev = inner.events_tx.clone();
                    let tid = task_id.clone();
                    let label = rel.to_owned();
                    let report = move |delta, total| {
                        if let Ok(mut state) = st.write()
                            && let Some(task) = state.snapshot.tasks.iter_mut().find(|task| task.id == tid)
                        {
                            task.total_bytes = task.total_bytes.max(completed_bytes.saturating_add(total));
                        }
                        update_task_progress(&st, &ev, &tid, &label, delta, idx);
                    };
                    let res = match &source {
                        RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, peer_id) {
                            Ok((addr, fp)) => {
                                inner
                                    .fmlink_client
                                    .pull_file(
                                        addr,
                                        Some(fp),
                                        &root_id,
                                        rel,
                                        write_dir,
                                        &cancel,
                                        report,
                                    )
                                    .await
                            }
                            Err(e) => Err(e),
                        },
                        RemoteSource::WebDav { server_id } => {
                            let ep = inner
                                .config
                                .read()
                                .await
                                .webdav_servers
                                .iter()
                                .find(|s| s.id == *server_id)
                                .cloned();
                            match ep {
                                Some(ep) => {
                                    webdav::download_file(
                                        &ep,
                                        rel,
                                        write_dir,
                                        &inner.identity,
                                        report,
                                    )
                                    .await
                                }
                                None => Err("未找到 WebDAV 服务器".into()),
                            }
                        }
                        RemoteSource::Sftp { server_id } => {
                            let ep = inner
                                .config
                                .read()
                                .await
                                .sftp_servers
                                .iter()
                                .find(|s| s.id == *server_id)
                                .cloned();
                            match ep {
                                Some(ep) => sftp::download_file(&ep, rel, write_dir).await,
                                None => Err("未找到 SFTP 服务器".into()),
                            }
                        }
                    };
                    let path = res?;
                    let size = tokio::fs::metadata(&path).await.map(|meta| meta.len()).unwrap_or(0);
                    let delta = if protocol == ProtocolKind::Sftp { size } else { 0 };
                    if protocol == ProtocolKind::Sftp && let Ok(mut state) = inner.state.write()
                        && let Some(task) = state.snapshot.tasks.iter_mut().find(|task| task.id == task_id)
                    {
                        task.total_bytes = task.total_bytes.max(completed_bytes.saturating_add(size));
                    }
                    completed_bytes = completed_bytes.saturating_add(size);
                    update_task_progress(&inner.state, &inner.events_tx, &task_id, rel, delta, idx + 1);
                    saved.push(path);
                }
                if let Some(plan) = staging { plan.publish(&cancel) } else { Ok(saved) }
            }.await;
            finish_task(&inner.state, &inner.events_tx, &task_id, result.is_ok(), result.as_ref().err().cloned());
            let _ = tx.send(result);
        });
        rx
    }

    pub fn remote_upload_files(
        &self,
        source: RemoteSource,
        root_id: String,
        dest_rel_path: String,
        local_paths: Vec<PathBuf>,
    ) -> oneshot::Receiver<Result<(), String>> {
        let (tx, rx) = oneshot::channel();
        match source {
            RemoteSource::FmLink { peer_id } => {
                let service = self.clone();
                self.inner.runtime_handle.spawn(async move {
                    let send = tokio::task::spawn_blocking(move || {
                        let label = if dest_rel_path.is_empty() { root_id.clone() } else { dest_rel_path.clone() };
                        service.enqueue_send(peer_id, local_paths, Some((root_id, dest_rel_path, label)), None)
                    }).await;
                    let result = match send {
                        Ok(Ok((_, finished))) => finished.await.unwrap_or_else(|_| Err("远端传输结果未收到".into())),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err("准备上传文件失败".into()),
                    };
                    let _ = tx.send(result);
                });
            }
            RemoteSource::WebDav { server_id } => {
                let inner = self.inner.clone();
                self.inner.runtime_handle.spawn(async move {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    let Some(ep) = ep else {
                        let _ = tx.send(Err("未找到 WebDAV 服务器".into()));
                        return;
                    };
                    let task_id = format!("ul-{}", &Uuid::new_v4().simple().to_string()[..8]);
                    let items = match collect_outbound_files(&local_paths) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    };
                    let total_bytes: u64 = items.iter().map(|i| i.size).sum();
                    if let Ok(mut g) = inner.state.write() {
                        g.snapshot.tasks.insert(
                            0,
                            TransferTaskSnapshot {
                                id: task_id.clone(),
                                direction: TransferDirection::Send,
                                protocol: ProtocolKind::WebDav,
                                peer_alias: ep.label.clone(),
                                target_label: dest_rel_path.clone(),
                                destination_dir: None,
                                total_files: items.len(),
                                completed_files: 0,
                                current_file: items[0].rel_name.clone(),
                                total_bytes,
                                transferred_bytes: 0,
                                speed_bps: 0,
                                status: TransferStatus::Running,
                                error: None,
                                started_ms: now_ms(),
                                finished_ms: None,
                                can_cancel: false,
                                can_pause: false,
                                can_retry: false,
                            },
                        );
                    }
                    let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
                    let mut err = None;
                    for (idx, item) in items.iter().enumerate() {
                        let st = inner.state.clone();
                        let ev = inner.events_tx.clone();
                        let tid = task_id.clone();
                        let name = item.rel_name.clone();
                        if let Err(e) = webdav::upload_file(
                            &ep,
                            &dest_rel_path,
                            &item.local_path,
                            &inner.identity,
                            move |delta| {
                                update_task_progress(&st, &ev, &tid, &name, delta, idx + 1);
                            },
                        )
                        .await
                        {
                            err = Some(e);
                            break;
                        }
                    }
                    match err {
                        None => {
                            finish_task(&inner.state, &inner.events_tx, &task_id, true, None);
                            let _ = tx.send(Ok(()));
                        }
                        Some(e) => {
                            finish_task(
                                &inner.state,
                                &inner.events_tx,
                                &task_id,
                                false,
                                Some(e.clone()),
                            );
                            let _ = tx.send(Err(e));
                        }
                    }
                });
            }
            RemoteSource::Sftp { server_id } => {
                let inner = self.inner.clone();
                self.inner.runtime_handle.spawn(async move {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .sftp_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    let Some(ep) = ep else {
                        let _ = tx.send(Err("未找到 SFTP 服务器".into()));
                        return;
                    };
                    let items = match collect_outbound_files(&local_paths) {
                        Ok(v) => v,
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    };
                    let task_id = format!("ul-{}", &Uuid::new_v4().simple().to_string()[..8]);
                    let total_bytes: u64 = items.iter().map(|i| i.size).sum();
                    if let Ok(mut g) = inner.state.write() {
                        g.snapshot.tasks.insert(
                            0,
                            TransferTaskSnapshot {
                                id: task_id.clone(),
                                direction: TransferDirection::Send,
                                protocol: ProtocolKind::Sftp,
                                peer_alias: ep.label.clone(),
                                target_label: if dest_rel_path.is_empty() {
                                    ep.default_remote_dir.clone()
                                } else {
                                    dest_rel_path.clone()
                                },
                                destination_dir: None,
                                total_files: items.len(),
                                completed_files: 0,
                                current_file: items[0].rel_name.clone(),
                                total_bytes,
                                transferred_bytes: 0,
                                speed_bps: 0,
                                status: TransferStatus::Running,
                                error: None,
                                started_ms: now_ms(),
                                finished_ms: None,
                                can_cancel: false,
                                can_pause: false,
                                can_retry: false,
                            },
                        );
                    }
                    let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
                    let mut err = None;
                    for (idx, item) in items.iter().enumerate() {
                        if let Err(e) = sftp::upload_file(&ep, &dest_rel_path, &item.local_path).await {
                            err = Some(e);
                            break;
                        }
                        update_task_progress(
                            &inner.state,
                            &inner.events_tx,
                            &task_id,
                            &item.rel_name,
                            item.size,
                            idx + 1,
                        );
                    }
                    match err {
                        None => {
                            finish_task(&inner.state, &inner.events_tx, &task_id, true, None);
                            let _ = tx.send(Ok(()));
                        }
                        Some(e) => {
                            finish_task(
                                &inner.state,
                                &inner.events_tx,
                                &task_id,
                                false,
                                Some(e.clone()),
                            );
                            let _ = tx.send(Err(e));
                        }
                    }
                });
            }
        }
        rx
    }

    pub fn remote_read_preview(
        &self,
        source: RemoteSource,
        root_id: String,
        rel_path: String,
        max_bytes: usize,
    ) -> oneshot::Receiver<Result<Vec<u8>, String>> {
        let (tx, rx) = oneshot::channel();
        let inner = self.inner.clone();
        self.inner.runtime_handle.spawn(async move {
            let res = match source {
                RemoteSource::FmLink { peer_id } => match find_fmlink_peer(&inner, &peer_id) {
                    Ok((addr, fp)) => {
                        match inner
                            .fmlink_client
                            .call(
                                addr,
                                Some(fp),
                                RpcRequest::ReadPreviewChunk {
                                    root_id,
                                    rel_path,
                                    offset: 0,
                                    max_bytes: max_bytes.min(512 * 1024) as u32,
                                },
                            )
                            .await
                        {
                            Ok(RpcResponse::PreviewChunk { data_base64, .. }) => {
                                base64::engine::general_purpose::STANDARD
                                    .decode(data_base64)
                                    .map_err(|e| e.to_string())
                            }
                            Ok(RpcResponse::Error { message, .. }) => Err(message),
                            Ok(_) => Err("无效预览响应".into()),
                            Err(e) => Err(e),
                        }
                    }
                    Err(e) => Err(e),
                },
                RemoteSource::WebDav { server_id } => {
                    let ep = inner
                        .config
                        .read()
                        .await
                        .webdav_servers
                        .iter()
                        .find(|s| s.id == server_id)
                        .cloned();
                    match ep {
                        Some(ep) => {
                            webdav::read_preview_bytes(&ep, &rel_path, max_bytes, &inner.identity)
                                .await
                        }
                        None => Err("未找到 WebDAV 服务器".into()),
                    }
                }
                RemoteSource::Sftp { .. } => Err("SFTP 文件请先下载后预览".into()),
            };
            let _ = tx.send(res);
        });
        rx
    }
}

fn find_fmlink_peer(inner: &ServiceInner, peer_id: &str) -> Result<(SocketAddr, String), String> {
    let guard = inner
        .state
        .read()
        .map_err(|_| "State poisoned".to_owned())?;
    let peer = guard
        .snapshot
        .peers
        .iter()
        .find(|p| p.id == peer_id || p.fingerprint.eq_ignore_ascii_case(peer_id))
        .ok_or_else(|| "未找到目标远端设备".to_owned())?;
    let addr = peer
        .fmlink_socket()
        .ok_or_else(|| "目标设备不支持 FM-Link 协议".to_owned())?;
    Ok((addr, peer.fingerprint.clone()))
}

async fn trust_peer_inner(
    inner: &ServiceInner,
    fingerprint: String,
    alias: String,
    permission: RemotePermission,
    last_ip: Option<String>,
) {
    let updated_cfg = {
        let mut cfg = inner.config.write().await;
        if let Some(existing) = cfg
            .trusted_peers
            .iter_mut()
            .find(|p| p.fingerprint.eq_ignore_ascii_case(&fingerprint))
        {
            existing.alias = alias.clone();
            existing.permission = permission;
            if let Some(ip) = &last_ip {
                existing.last_ip = Some(ip.clone());
            }
        } else {
            let (ls_port, fm_port) = inner
                .state
                .read()
                .ok()
                .and_then(|g| {
                    g.snapshot
                        .peers
                        .iter()
                        .find(|p| p.fingerprint.eq_ignore_ascii_case(&fingerprint))
                        .map(|p| (p.localsend_port, p.fmlink_port))
                })
                .unwrap_or((LOCALSEND_DEFAULT_PORT, Some(FMLINK_DEFAULT_PORT)));
            cfg.trusted_peers.push(TrustedPeerRecord {
                fingerprint: fingerprint.clone(),
                alias: alias.clone(),
                permission,
                last_ip: last_ip.clone(),
                localsend_port: ls_port,
                fmlink_port: fm_port,
            });
        }
        cfg.clone()
    };

    let persist_cb = if let Ok(mut g) = inner.state.write() {
        for peer in &mut g.snapshot.peers {
            if peer.fingerprint.eq_ignore_ascii_case(&fingerprint) {
                peer.trusted = true;
                peer.permission = permission;
            }
        }
        g.config_dirty_callback.clone()
    } else {
        None
    };
    if let Some(cb) = persist_cb {
        cb(updated_cfg);
    }
    let _ = inner.events_tx.try_send(TransferEvent::SnapshotChanged);
}

fn register_discovered_peer(
    state: &Arc<StdRwLock<SharedState>>,
    cfg: &TransferConfig,
    dto: AnnouncementDto,
    ip: IpAddr,
    events_tx: &async_channel::Sender<TransferEvent>,
) -> PeerDevice {
    let trusted_entry = cfg
        .trusted_peers
        .iter()
        .find(|t| t.fingerprint.eq_ignore_ascii_case(&dto.fingerprint));
    let protocol = if dto.filesmate.is_some() {
        ProtocolKind::FilesMateLan
    } else {
        ProtocolKind::LocalSend
    };
    let peer = PeerDevice {
        id: dto.fingerprint.clone(),
        fingerprint: dto.fingerprint.clone(),
        alias: dto.alias,
        device_model: dto
            .device_model
            .unwrap_or_else(|| "Unknown Device".to_owned()),
        device_kind: DeviceKind::from_localsend(dto.device_type.as_deref()),
        protocol,
        ip: ip.to_string(),
        localsend_port: dto.port,
        localsend_https: !dto.protocol.eq_ignore_ascii_case("http"),
        fmlink_port: dto.filesmate.as_ref().map(|c| c.fmlink_port),
        trusted: trusted_entry.is_some(),
        permission: trusted_entry.map_or(RemotePermission::DropOnly, |t| t.permission),
        online: true,
        last_seen_ms: now_ms(),
        quick_targets: dto
            .filesmate
            .map(|c| c.quick_targets)
            .unwrap_or_default(),
    };
    if let Ok(mut g) = state.write() {
        if let Some(slot) = g
            .snapshot
            .peers
            .iter_mut()
            .find(|p| p.fingerprint.eq_ignore_ascii_case(&peer.fingerprint))
        {
            *slot = peer.clone();
        } else {
            g.snapshot.peers.push(peer.clone());
        }
        g.snapshot.peers.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| b.trusted.cmp(&a.trusted))
                .then_with(|| a.alias.to_lowercase().cmp(&b.alias.to_lowercase()))
        });
    }
    let _ = events_tx.try_send(TransferEvent::SnapshotChanged);
    peer
}

fn update_task_progress(
    state: &Arc<StdRwLock<SharedState>>,
    events_tx: &async_channel::Sender<TransferEvent>,
    task_id: &str,
    current_file: &str,
    delta_bytes: u64,
    completed_files: usize,
) {
    if let Ok(mut g) = state.write() {
        let now = Instant::now();
        let speed = if let Some(ctrl) = g.task_controls.get_mut(task_id) {
            ctrl.bytes_since_tick = ctrl.bytes_since_tick.saturating_add(delta_bytes);
            let elapsed = now.duration_since(ctrl.last_tick);
            if elapsed >= Duration::from_millis(250) {
                let bps = ((ctrl.bytes_since_tick as f64) / elapsed.as_secs_f64()) as u64;
                ctrl.last_tick = now;
                ctrl.bytes_since_tick = 0;
                Some(bps)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(task) = g.snapshot.tasks.iter_mut().find(|t| t.id == task_id) {
            task.current_file = current_file.to_owned();
            task.transferred_bytes = task.transferred_bytes.saturating_add(delta_bytes);
            task.completed_files = completed_files.max(task.completed_files);
            if let Some(bps) = speed {
                task.speed_bps = bps;
            }
        }
    }
    let _ = events_tx.try_send(TransferEvent::SnapshotChanged);
}

fn finish_task(
    state: &Arc<StdRwLock<SharedState>>,
    events_tx: &async_channel::Sender<TransferEvent>,
    task_id: &str,
    succeeded: bool,
    error: Option<String>,
) {
    let mut summary = String::new();
    if let Ok(mut g) = state.write() {
        g.task_controls.remove(task_id);
        if let Some(task) = g.snapshot.tasks.iter_mut().find(|t| t.id == task_id) {
            task.speed_bps = 0;
            task.finished_ms = Some(now_ms());
            if succeeded {
                task.status = TransferStatus::Completed;
                task.completed_files = task.total_files;
                task.transferred_bytes = task.total_bytes.max(task.transferred_bytes);
                summary = format!("已完成与 {} 的传输（{} 个文件）", task.peer_alias, task.total_files);
            } else if task.status != TransferStatus::Cancelled {
                task.status = TransferStatus::Failed;
                task.error = error.clone();
                summary = error
                    .clone()
                    .unwrap_or_else(|| "传输失败".to_owned());
            } else {
                summary = "已取消传输".to_owned();
            }
        }
        let mut finished = 0;
        g.snapshot.tasks.retain(|entry| {
            if entry.is_active() { return true; }
            finished += 1;
            finished <= 64
        });
    }
    let _ = events_tx.try_send(TransferEvent::TaskFinished {
        task_id: task_id.to_owned(),
        succeeded,
        message: summary,
    });
    let _ = events_tx.try_send(TransferEvent::SnapshotChanged);
}

struct ServiceCallbacks {
    config: Arc<RwLock<TransferConfig>>,
    state: Arc<StdRwLock<SharedState>>,
    events_tx: async_channel::Sender<TransferEvent>,
}

impl LocalSendCallbacks for ServiceCallbacks {
    fn on_peer_discovered(&self, dto: AnnouncementDto, ip: IpAddr) {
        let cfg = self
            .config
            .try_read()
            .map(|g| g.clone())
            .unwrap_or_default();
        register_discovered_peer(&self.state, &cfg, dto, ip, &self.events_tx);
    }

    fn on_incoming_request(
        &self,
        prompt: IncomingTransferPrompt,
        responder: oneshot::Sender<IncomingDecision>,
    ) {
        if let Ok(mut g) = self.state.write() {
            g.pending_incoming
                .insert(prompt.session_id.clone(), responder);
            g.snapshot.incoming_transfers.push(prompt.clone());
        }
        let _ = self
            .events_tx
            .try_send(TransferEvent::IncomingTransfer(prompt));
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn on_receive_task_started(
        &self,
        task_id: String,
        sender_alias: String,
        protocol: ProtocolKind,
        target_dir: PathBuf,
        total_files: usize,
        total_bytes: u64,
    ) {
        if let Ok(mut g) = self.state.write() {
            g.snapshot.tasks.insert(
                0,
                TransferTaskSnapshot {
                    id: task_id.clone(),
                    direction: TransferDirection::Receive,
                    protocol,
                    peer_alias: sender_alias,
                    target_label: target_dir.to_string_lossy().into_owned(),
                    destination_dir: Some(target_dir),
                    total_files,
                    completed_files: 0,
                    current_file: String::new(),
                    total_bytes,
                    transferred_bytes: 0,
                    speed_bps: 0,
                    status: TransferStatus::Running,
                    error: None,
                    started_ms: now_ms(),
                    finished_ms: None,
                    can_cancel: false,
                    can_pause: false,
                    can_retry: false,
                },
            );
            g.task_controls.insert(
                task_id,
                TaskControl {
                    cancel: Cancel::default(),
                    last_tick: Instant::now(),
                    bytes_since_tick: 0,
                },
            );
        }
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn on_receive_progress(
        &self,
        task_id: &str,
        current_file: &str,
        delta_bytes: u64,
        completed_files: usize,
    ) {
        update_task_progress(
            &self.state,
            &self.events_tx,
            task_id,
            current_file,
            delta_bytes,
            completed_files,
        );
    }

    fn on_receive_finished(&self, task_id: &str, ok: bool, error: Option<String>) {
        finish_task(&self.state, &self.events_tx, task_id, ok, error);
    }

    fn is_trusted_sender(&self, fingerprint: &str) -> bool {
        if let Ok(cfg) = self.config.try_read() {
            return cfg
                .trusted_peers
                .iter()
                .any(|p| p.fingerprint.eq_ignore_ascii_case(fingerprint));
        }
        self.state.read().is_ok_and(|g| {
            g.snapshot
                .peers
                .iter()
                .any(|p| p.trusted && p.fingerprint.eq_ignore_ascii_case(fingerprint))
        })
    }
}

impl FmLinkCallbacks for ServiceCallbacks {
    fn peer_permission(&self, fingerprint: &str) -> Option<RemotePermission> {
        if let Ok(cfg) = self.config.try_read() {
            return cfg
                .trusted_peers
                .iter()
                .find(|p| p.fingerprint.eq_ignore_ascii_case(fingerprint))
                .map(|p| p.permission);
        }
        self.state.read().ok().and_then(|g| {
            g.snapshot
                .peers
                .iter()
                .find(|p| p.trusted && p.fingerprint.eq_ignore_ascii_case(fingerprint))
                .map(|p| p.permission)
        })
    }

    fn on_pairing_request(
        &self,
        prompt: IncomingPairingPrompt,
        responder: oneshot::Sender<PairingDecision>,
    ) {
        if let Ok(mut g) = self.state.write() {
            g.pending_pairings
                .insert(prompt.request_id.clone(), (prompt.clone(), responder));
            g.snapshot.incoming_pairings.push(prompt.clone());
        }
        let _ = self
            .events_tx
            .try_send(TransferEvent::IncomingPairing(prompt));
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn on_remote_push_started(
        &self,
        task_id: String,
        sender_alias: String,
        target_label: String,
        target_dir: PathBuf,
        file_name: String,
        size: u64,
    ) {
        if let Ok(mut g) = self.state.write() {
            g.snapshot.tasks.insert(
                0,
                TransferTaskSnapshot {
                    id: task_id.clone(),
                    direction: TransferDirection::Receive,
                    protocol: ProtocolKind::FilesMateLan,
                    peer_alias: sender_alias,
                    target_label,
                    destination_dir: Some(target_dir),
                    total_files: 1,
                    completed_files: 0,
                    current_file: file_name,
                    total_bytes: size,
                    transferred_bytes: 0,
                    speed_bps: 0,
                    status: TransferStatus::Running,
                    error: None,
                    started_ms: now_ms(),
                    finished_ms: None,
                    can_cancel: false,
                    can_pause: false,
                    can_retry: false,
                },
            );
            g.task_controls.insert(
                task_id,
                TaskControl {
                    cancel: Cancel::default(),
                    last_tick: Instant::now(),
                    bytes_since_tick: 0,
                },
            );
        }
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn on_remote_push_progress(&self, task_id: &str, file_name: &str, delta_bytes: u64) {
        update_task_progress(&self.state, &self.events_tx, task_id, file_name, delta_bytes, 0);
    }

    fn on_remote_push_finished(&self, task_id: &str, ok: bool, error: Option<String>) {
        finish_task(&self.state, &self.events_tx, task_id, ok, error);
    }

    fn on_remote_action_notice(&self, notice: String) {
        if let Ok(mut g) = self.state.write() {
            g.snapshot.status_notice = Some(notice.clone());
        }
        let _ = self.events_tx.try_send(TransferEvent::Notice(notice));
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }
}

struct WebDropCb {
    state: Arc<StdRwLock<SharedState>>,
    events_tx: async_channel::Sender<TransferEvent>,
}

impl WebDropCb {
    fn record(&self, task: TransferTaskSnapshot) {
        if let Ok(mut guard) = self.state.write() {
            if let Some(wd) = guard.active_web_drop.as_ref() {
                guard.snapshot.web_drop = Some(wd.snapshot());
            }
            if task.status == TransferStatus::Running {
                guard.task_controls.insert(task.id.clone(), TaskControl {
                    cancel: Cancel::default(), last_tick: Instant::now(), bytes_since_tick: 0,
                });
            }
            guard.snapshot.tasks.insert(0, task);
            let mut finished = 0;
            guard.snapshot.tasks.retain(|entry| {
                if entry.is_active() { return true; }
                finished += 1;
                finished <= 64
            });
        }
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn task(&self, id: String, direction: TransferDirection, file_name: &str, bytes: u64, total_files: usize,
        destination: Option<&Path>,
    ) -> TransferTaskSnapshot {
        let now = now_ms();
        let sent = direction == TransferDirection::Send;
        TransferTaskSnapshot {
            id,
            direction,
            protocol: ProtocolKind::WebDrop,
            peer_alias: "网页扫码设备".into(),
            target_label: destination.map_or_else(String::new, |path| path.to_string_lossy().into_owned()),
            destination_dir: destination.map(Path::to_path_buf),
            total_files,
            completed_files: if sent { total_files } else { 0 },
            current_file: file_name.to_owned(),
            total_bytes: bytes,
            transferred_bytes: if sent { bytes } else { 0 },
            speed_bps: 0,
            status: if sent { TransferStatus::Completed } else { TransferStatus::Running },
            error: None,
            started_ms: now,
            finished_ms: sent.then_some(now),
            can_cancel: false,
            can_pause: false,
            can_retry: false,
        }
    }
}

impl WebDropCallbacks for WebDropCb {
    fn on_upload_started(&self, id: &str, file_name: &str, bytes: u64, dest_dir: &Path) {
        self.record(self.task(id.to_owned(), TransferDirection::Receive, file_name, bytes, 1, Some(dest_dir)));
    }

    fn on_upload_progress(&self, id: &str, file_name: &str, bytes: u64) {
        update_task_progress(&self.state, &self.events_tx, id, file_name, bytes, 0);
    }

    fn on_upload_finished(&self, id: &str, saved: Result<(&str, u64), &str>) {
        if let Ok(mut guard) = self.state.write() {
            if let Some(wd) = guard.active_web_drop.as_ref() {
                guard.snapshot.web_drop = Some(wd.snapshot());
            }
            if let Ok((name, bytes)) = saved
                && let Some(task) = guard.snapshot.tasks.iter_mut().find(|task| task.id == id)
            {
                task.current_file = name.to_owned();
                task.total_bytes = bytes;
            }
        }
        finish_task(&self.state, &self.events_tx, id, saved.is_ok(), saved.err().map(str::to_owned));
    }

    fn on_download_started(&self, id: &str, name: &str, bytes: u64, files: usize) {
        let mut task = self.task(id.to_owned(), TransferDirection::Send, name, bytes, files, None);
        task.status = TransferStatus::Running;
        task.completed_files = 0;
        task.transferred_bytes = 0;
        task.finished_ms = None;
        self.record(task);
    }

    fn on_download_progress(&self, id: &str, name: &str, bytes: u64, completed: usize) {
        update_task_progress(&self.state, &self.events_tx, id, name, bytes, completed);
    }

    fn on_download_finished(&self, id: &str, _name: &str, result: Result<(u64, usize), &str>) {
        if let Ok((bytes, files)) = result
            && let Ok(mut state) = self.state.write()
        {
            if let Some(web_drop) = state.active_web_drop.as_ref() {
                state.snapshot.web_drop = Some(web_drop.snapshot());
            }
            if let Some(task) = state.snapshot.tasks.iter_mut().find(|task| task.id == id) {
                task.total_bytes = bytes;
                task.total_files = files;
            }
        }
        finish_task(&self.state, &self.events_tx, id, result.is_ok(), result.err().map(str::to_owned));
    }

    fn on_download_served(&self, file_name: String, bytes: u64, files: usize) {
        self.record(self.task(format!("wd-{}", Uuid::new_v4().simple()), TransferDirection::Send,
            &file_name, bytes, files, None));
    }

    fn on_text_received(&self, _item: WebDropTextItem) {
        let notice = "收到扫码网页发来的文字";
        if let Ok(mut g) = self.state.write() {
            if let Some(wd) = g.active_web_drop.as_ref() {
                g.snapshot.web_drop = Some(wd.snapshot());
            }
            g.snapshot.status_notice = Some(notice.to_owned());
        }
        let _ = self
            .events_tx
            .try_send(TransferEvent::Notice(notice.to_owned()));
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }

    fn on_state_changed(&self) {
        if let Ok(mut g) = self.state.write()
            && let Some(wd) = g.active_web_drop.as_ref()
        {
            g.snapshot.web_drop = Some(wd.snapshot());
        }
        let _ = self.events_tx.try_send(TransferEvent::SnapshotChanged);
    }
}

fn generate_six_digit_code() -> String {
    let mut bytes = [0u8; 4];
    let rng = ring::rand::SystemRandom::new();
    let _ = ring::rand::SecureRandom::fill(&rng, &mut bytes);
    let num = u32::from_be_bytes(bytes) % 1_000_000;
    format!("{num:06}")
}
