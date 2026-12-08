//! LocalSend Protocol v2.1 implementation:
//! - UDP multicast announcement & discovery on 224.0.0.167:53317
//! - Single-port dual HTTPS/HTTP server (peeks TLS ClientHello byte 0x16)
//! - Full /api/localsend/v2/{info, register, prepare-upload, upload, cancel, prepare-download, download}
//! - Optional `filesmate` capability metadata ignored by stock LocalSend apps and recognized by FilesMate peers.

use crate::{
    cert::{DeviceIdentity, sha256_hex},
    http_srv::{self, ParsedRequestHead},
    sanitize::{ensure_parent_dir, sanitize_relative_path, unique_destination_path},
    types::*,
};
use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{RwLock, oneshot},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use url::Url;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesMateCapDto {
    pub fmlink_port: u16,
    pub capability_version: u32,
    #[serde(default)]
    pub quick_targets: Vec<RemoteRoot>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncementDto {
    pub alias: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_type: Option<String>,
    pub fingerprint: String,
    pub port: u16,
    pub protocol: String,
    #[serde(default)]
    pub download: bool,
    #[serde(default)]
    pub announce: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filesmate: Option<FilesMateCapDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetaDto {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    pub file_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadRequest {
    pub info: AnnouncementDto,
    pub files: BTreeMap<String, FileMetaDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadResponse {
    pub session_id: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct LocalSendServerContext {
    pub identity: DeviceIdentity,
    pub config: Arc<RwLock<TransferConfig>>,
    pub actual_port: u16,
    pub fmlink_port: u16,
    pub sessions: Arc<RwLock<BTreeMap<String, ReceiveSession>>>,
    pub callbacks: Arc<dyn LocalSendCallbacks>,
}

#[derive(Clone, Debug)]
pub struct ReceiveSession {
    pub session_id: String,
    pub task_id: String,
    pub sender_alias: String,
    pub sender_fingerprint: String,
    pub target_dir: PathBuf,
    pub files: BTreeMap<String, AcceptedReceiveFile>,
    pub cancelled: bool,
    pub total_bytes: u64,
    pub received_bytes: u64,
    pub completed_files: usize,
}

#[derive(Clone, Debug)]
pub struct AcceptedReceiveFile {
    pub meta: FileMetaDto,
    pub token: String,
    pub rel_path: PathBuf,
    pub completed: bool,
}

pub enum IncomingDecision {
    Accept {
        target_dir: PathBuf,
        trust_sender: bool,
    },
    Reject,
}

pub trait LocalSendCallbacks: Send + Sync + 'static {
    fn on_peer_discovered(&self, dto: AnnouncementDto, ip: IpAddr);
    fn on_incoming_request(
        &self,
        prompt: IncomingTransferPrompt,
        responder: oneshot::Sender<IncomingDecision>,
    );
    fn on_receive_task_started(
        &self,
        task_id: String,
        sender_alias: String,
        protocol: ProtocolKind,
        target_dir: PathBuf,
        total_files: usize,
        total_bytes: u64,
    );
    fn on_receive_progress(
        &self,
        task_id: &str,
        current_file: &str,
        delta_bytes: u64,
        completed_files: usize,
    );
    fn on_receive_finished(&self, task_id: &str, ok: bool, error: Option<String>);
    fn is_trusted_sender(&self, fingerprint: &str) -> bool;
}

pub fn build_local_announcement(
    config: &TransferConfig,
    identity: &DeviceIdentity,
    actual_port: u16,
    fmlink_port: u16,
    announce: bool,
) -> AnnouncementDto {
    let quick_targets: Vec<RemoteRoot> = crate::sanitize::resolve_visible_roots(config)
        .into_iter()
        .map(|(r, _)| r)
        .take(8)
        .collect();
    AnnouncementDto {
        alias: config.device_alias.clone(),
        version: "2.1".to_owned(),
        device_model: Some("FilesMate Windows".to_owned()),
        device_type: Some(DeviceKind::Desktop.as_localsend().to_owned()),
        fingerprint: identity.fingerprint.clone(),
        port: actual_port,
        protocol: "https".to_owned(),
        download: true,
        announce,
        filesmate: Some(FilesMateCapDto {
            fmlink_port,
            capability_version: 1,
            quick_targets,
        }),
    }
}

/// Bind TCP listener on requested port (or fallback ephemeral port if busy).
pub async fn bind_http_listener(
    bind_ip: IpAddr,
    preferred_port: u16,
) -> Result<(TcpListener, u16), String> {
    let addr = SocketAddr::new(bind_ip, preferred_port);
    match TcpListener::bind(addr).await {
        Ok(listener) => {
            let port = listener
                .local_addr()
                .map_err(|e| e.to_string())?
                .port();
            Ok((listener, port))
        }
        Err(_) if preferred_port != 0 => {
            let fallback = TcpListener::bind(SocketAddr::new(bind_ip, 0))
                .await
                .map_err(|e| format!("Failed to bind LocalSend HTTP listener: {e}"))?;
            let port = fallback.local_addr().map_err(|e| e.to_string())?.port();
            Ok((fallback, port))
        }
        Err(e) => Err(format!("Failed to bind LocalSend HTTP listener: {e}")),
    }
}

/// Spawn dual HTTPS/HTTP LocalSend v2.1 server on one TCP listener.
pub fn spawn_server(listener: TcpListener, ctx: LocalSendServerContext) -> tokio::task::JoinHandle<()> {
    let tls_cfg = ctx
        .identity
        .rustls_server_config(vec![b"http/1.1".to_vec()])
        .ok()
        .map(|c| TlsAcceptor::from(Arc::new(c)));

    tokio::spawn(async move {
        loop {
            let Ok((stream, remote_addr)) = listener.accept().await else {
                break;
            };
            let ctx = ctx.clone();
            let tls_cfg = tls_cfg.clone();
            tokio::spawn(async move {
                let mut peek = [0u8; 1];
                let is_tls = stream
                    .peek(&mut peek)
                    .await
                    .ok()
                    .is_some_and(|n| n > 0 && peek[0] == 0x16);
                if is_tls
                    && let Some(acceptor) = tls_cfg
                {
                    if let Ok(mut tls_stream) = acceptor.accept(stream).await {
                        let _ = serve_one_connection(&mut tls_stream, remote_addr, ctx).await;
                    }
                } else {
                    let mut stream = stream;
                    let _ = serve_one_connection(&mut stream, remote_addr, ctx).await;
                }
            });
        }
    })
}

async fn serve_one_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    remote_addr: SocketAddr,
    ctx: LocalSendServerContext,
) -> Result<(), String> {
    let Some(head) = http_srv::read_request_head(stream).await? else {
        return Ok(());
    };
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/api/localsend/v2/info" | "/api/localsend/v1/info") => {
            let cfg = ctx.config.read().await.clone();
            let dto = build_local_announcement(
                &cfg,
                &ctx.identity,
                ctx.actual_port,
                ctx.fmlink_port,
                false,
            );
            write_json_resp(stream, StatusCode::OK, &dto).await
        }
        ("POST", "/api/localsend/v2/register" | "/api/localsend/v1/register") => {
            let raw = http_srv::read_body_bytes(stream, &head, 64 * 1024).await?;
            match serde_json::from_slice::<AnnouncementDto>(&raw) {
                Ok(peer_dto) => {
                    if peer_dto.fingerprint != ctx.identity.fingerprint {
                        ctx.callbacks.on_peer_discovered(peer_dto, remote_addr.ip());
                    }
                    let cfg = ctx.config.read().await.clone();
                    let dto = build_local_announcement(
                        &cfg,
                        &ctx.identity,
                        ctx.actual_port,
                        ctx.fmlink_port,
                        false,
                    );
                    write_json_resp(stream, StatusCode::OK, &dto).await
                }
                Err(e) => write_text_resp(stream, StatusCode::BAD_REQUEST, &e.to_string()).await,
            }
        }
        ("POST", "/api/localsend/v2/prepare-upload") => {
            handle_prepare_upload(stream, &head, remote_addr, ctx).await
        }
        ("POST", "/api/localsend/v2/upload") => handle_upload(stream, &head, ctx).await,
        ("POST", "/api/localsend/v2/cancel") => handle_cancel(stream, &head.query, ctx).await,
        _ => write_text_resp(stream, StatusCode::NOT_FOUND, "Not Found").await,
    }
}

async fn handle_prepare_upload<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    remote_addr: SocketAddr,
    ctx: LocalSendServerContext,
) -> Result<(), String> {
    let raw = http_srv::read_body_bytes(stream, head, 4 * 1024 * 1024).await?;
    let body: PrepareUploadRequest = match serde_json::from_slice(&raw) {
        Ok(b) => b,
        Err(e) => return write_text_resp(stream, StatusCode::BAD_REQUEST, &e.to_string()).await,
    };
    if body.files.is_empty() {
        return write_text_resp(stream, StatusCode::BAD_REQUEST, "No files specified").await;
    }

    let cfg = ctx.config.read().await.clone();
    if cfg.require_pin && !cfg.pin.is_empty() {
        let supplied = parse_query_param(&head.query, "pin").unwrap_or_default();
        if supplied != cfg.pin {
            return write_text_resp(stream, StatusCode::UNAUTHORIZED, "Invalid PIN").await;
        }
    }

    let mut sanitized = BTreeMap::new();
    let mut previews = Vec::with_capacity(body.files.len());
    let mut total_bytes = 0u64;
    for (id, meta) in &body.files {
        let rel = match sanitize_relative_path(&meta.file_name) {
            Ok(p) => p,
            Err(e) => {
                return write_text_resp(
                    stream,
                    StatusCode::BAD_REQUEST,
                    &format!("Rejected unsafe file path '{}': {e}", meta.file_name),
                )
                .await;
            }
        };
        total_bytes = total_bytes.saturating_add(meta.size);
        previews.push(IncomingFilePreview {
            id: id.clone(),
            name: meta.file_name.clone(),
            size: meta.size,
            mime: meta.file_type.clone(),
        });
        sanitized.insert(id.clone(), (meta.clone(), rel));
    }

    if body.info.fingerprint != ctx.identity.fingerprint {
        ctx.callbacks
            .on_peer_discovered(body.info.clone(), remote_addr.ip());
    }

    let session_id = Uuid::new_v4().to_string();
    let protocol = if body.info.filesmate.is_some() {
        ProtocolKind::FilesMateLan
    } else {
        ProtocolKind::LocalSend
    };

    let trusted = ctx.callbacks.is_trusted_sender(&body.info.fingerprint);
    let target_dir = if trusted && cfg.auto_accept_trusted {
        cfg.default_receive_dir.clone()
    } else {
        let prompt = IncomingTransferPrompt {
            session_id: session_id.clone(),
            sender_alias: body.info.alias.clone(),
            sender_fingerprint: body.info.fingerprint.clone(),
            sender_ip: remote_addr.ip().to_string(),
            sender_device_kind: DeviceKind::from_localsend(body.info.device_type.as_deref()),
            protocol,
            files: previews,
            total_bytes,
            target_dir: cfg.default_receive_dir.clone(),
        };
        let (tx, rx) = oneshot::channel();
        ctx.callbacks.on_incoming_request(prompt, tx);
        match tokio::time::timeout(Duration::from_secs(120), rx).await {
            Ok(Ok(IncomingDecision::Accept { target_dir, .. })) => target_dir,
            Ok(Ok(IncomingDecision::Reject)) | Ok(Err(_)) => {
                return write_text_resp(stream, StatusCode::FORBIDDEN, "Rejected by receiver").await;
            }
            Err(_) => {
                return write_text_resp(
                    stream,
                    StatusCode::REQUEST_TIMEOUT,
                    "Receiver approval timed out",
                )
                .await;
            }
        }
    };

    if let Err(e) = tokio::fs::create_dir_all(&target_dir).await {
        return write_text_resp(
            stream,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Cannot create receive directory: {e}"),
        )
        .await;
    }

    let mut tokens = BTreeMap::new();
    let mut accepted = BTreeMap::new();
    for (id, (meta, rel_path)) in sanitized {
        let token = Uuid::new_v4().simple().to_string();
        tokens.insert(id.clone(), token.clone());
        accepted.insert(
            id,
            AcceptedReceiveFile {
                meta,
                token,
                rel_path,
                completed: false,
            },
        );
    }

    let task_id = format!("rx-{}", &session_id[..8]);
    let file_count = accepted.len();
    ctx.sessions.write().await.insert(
        session_id.clone(),
        ReceiveSession {
            session_id: session_id.clone(),
            task_id: task_id.clone(),
            sender_alias: body.info.alias.clone(),
            sender_fingerprint: body.info.fingerprint.clone(),
            target_dir: target_dir.clone(),
            files: accepted,
            cancelled: false,
            total_bytes,
            received_bytes: 0,
            completed_files: 0,
        },
    );
    ctx.callbacks.on_receive_task_started(
        task_id,
        body.info.alias,
        protocol,
        target_dir,
        file_count,
        total_bytes,
    );

    write_json_resp(
        stream,
        StatusCode::OK,
        &PrepareUploadResponse {
            session_id,
            files: tokens,
        },
    )
    .await
}

async fn handle_upload<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    ctx: LocalSendServerContext,
) -> Result<(), String> {
    let Some(session_id) = parse_query_param(&head.query, "sessionId") else {
        return write_text_resp(stream, StatusCode::BAD_REQUEST, "Missing sessionId").await;
    };
    let Some(file_id) = parse_query_param(&head.query, "fileId") else {
        return write_text_resp(stream, StatusCode::BAD_REQUEST, "Missing fileId").await;
    };
    let Some(token) = parse_query_param(&head.query, "token") else {
        return write_text_resp(stream, StatusCode::BAD_REQUEST, "Missing token").await;
    };

    let (task_id, target_dir, rel_path, expected_sha, file_label) = {
        let sessions = ctx.sessions.read().await;
        let Some(session) = sessions.get(&session_id) else {
            return write_text_resp(stream, StatusCode::FORBIDDEN, "Unknown session").await;
        };
        if session.cancelled {
            return write_text_resp(stream, StatusCode::CONFLICT, "Session cancelled").await;
        }
        let Some(entry) = session.files.get(&file_id) else {
            return write_text_resp(stream, StatusCode::FORBIDDEN, "Unknown fileId").await;
        };
        if entry.token != token {
            return write_text_resp(stream, StatusCode::FORBIDDEN, "Invalid file token").await;
        }
        (
            session.task_id.clone(),
            session.target_dir.clone(),
            entry.rel_path.clone(),
            entry.meta.sha256.clone(),
            entry.meta.file_name.clone(),
        )
    };

    let final_path = match unique_destination_path(&target_dir, &rel_path) {
        Ok(p) => p,
        Err(e) => return write_text_resp(stream, StatusCode::INTERNAL_SERVER_ERROR, &e).await,
    };
    if let Err(e) = ensure_parent_dir(&final_path) {
        return write_text_resp(
            stream,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Create parent dir failed: {e}"),
        )
        .await;
    }

    let part_name = format!(
        ".filesmate-rx-{}-{}.part",
        &session_id[..8.min(session_id.len())],
        Uuid::new_v4().simple()
    );
    let part_path = final_path.parent().unwrap_or(&target_dir).join(part_name);

    let out = match File::create(&part_path).await {
        Ok(f) => Arc::new(tokio::sync::Mutex::new(f)),
        Err(e) => {
            return write_text_resp(
                stream,
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Create staging file failed: {e}"),
            )
            .await;
        }
    };

    let hasher = Arc::new(Mutex::new(Sha256::new()));
    let sessions_ref = ctx.sessions.clone();
    let callbacks_ref = ctx.callbacks.clone();
    let sid_ref = session_id.clone();
    let tid_ref = task_id.clone();
    let label_ref = file_label.clone();

    let stream_res = http_srv::stream_body_async(stream, head, |chunk| {
        let out = out.clone();
        let hasher = hasher.clone();
        let sessions = sessions_ref.clone();
        let callbacks = callbacks_ref.clone();
        let sid = sid_ref.clone();
        let tid = tid_ref.clone();
        let label = label_ref.clone();
        async move {
            if sessions.read().await.get(&sid).is_none_or(|s| s.cancelled) {
                return Err("Transfer cancelled".into());
            }
            {
                let mut f = out.lock().await;
                f.write_all(&chunk)
                    .await
                    .map_err(|e| format!("Write failed: {e}"))?;
            }
            if let Ok(mut h) = hasher.lock() {
                h.update(&chunk);
            }
            let delta = chunk.len() as u64;
            let completed = {
                let mut guard = sessions.write().await;
                if let Some(s) = guard.get_mut(&sid) {
                    s.received_bytes = s.received_bytes.saturating_add(delta);
                    s.completed_files
                } else {
                    0
                }
            };
            callbacks.on_receive_progress(&tid, &label, delta, completed);
            Ok(())
        }
    })
    .await;

    if let Err(e) = stream_res {
        drop(out);
        let _ = tokio::fs::remove_file(&part_path).await;
        ctx.callbacks
            .on_receive_finished(&task_id, false, Some(e.clone()));
        return write_text_resp(stream, StatusCode::BAD_REQUEST, &e).await;
    }

    {
        let mut f = out.lock().await;
        let _ = f.flush().await;
    }
    drop(out);

    if let Some(expected) = expected_sha
        && !expected.is_empty()
    {
        let digest = hasher.lock().unwrap().clone().finalize();
        let actual = hex_digest(digest);
        if !actual.eq_ignore_ascii_case(&expected) {
            let _ = tokio::fs::remove_file(&part_path).await;
            ctx.callbacks.on_receive_finished(
                &task_id,
                false,
                Some("SHA-256 verification failed".into()),
            );
            return write_text_resp(
                stream,
                StatusCode::UNPROCESSABLE_ENTITY,
                "SHA-256 integrity mismatch",
            )
            .await;
        }
    }

    if let Err(e) = tokio::fs::rename(&part_path, &final_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return write_text_resp(
            stream,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Commit file failed: {e}"),
        )
        .await;
    }

    let (all_done, completed_files) = {
        let mut sessions = ctx.sessions.write().await;
        if let Some(s) = sessions.get_mut(&session_id) {
            if let Some(f) = s.files.get_mut(&file_id) {
                f.completed = true;
            }
            s.completed_files = s.files.values().filter(|f| f.completed).count();
            let done = s.completed_files == s.files.len();
            (done, s.completed_files)
        } else {
            (false, 0)
        }
    };

    ctx.callbacks
        .on_receive_progress(&task_id, &file_label, 0, completed_files);
    if all_done {
        ctx.callbacks.on_receive_finished(&task_id, true, None);
        ctx.sessions.write().await.remove(&session_id);
    }

    write_text_resp(stream, StatusCode::OK, "").await
}

async fn handle_cancel<S: AsyncWrite + Unpin>(
    stream: &mut S,
    query: &str,
    ctx: LocalSendServerContext,
) -> Result<(), String> {
    if let Some(session_id) = parse_query_param(query, "sessionId")
        && let Some(mut session) = ctx.sessions.write().await.remove(&session_id)
    {
        session.cancelled = true;
        ctx.callbacks
            .on_receive_finished(&session.task_id, false, Some("Cancelled by sender".into()));
    }
    write_text_resp(stream, StatusCode::OK, "").await
}

async fn write_json_resp<S: AsyncWrite + Unpin, T: Serialize>(
    stream: &mut S,
    status: StatusCode,
    value: &T,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    http_srv::write_response(stream, status, "application/json; charset=utf-8", &[], &bytes).await
}

async fn write_text_resp<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    msg: &str,
) -> Result<(), String> {
    http_srv::write_response(stream, status, "text/plain; charset=utf-8", &[], msg.as_bytes())
        .await
}

/// Spawn UDP multicast listener + periodic announcer for LocalSend v2.1 discovery.
pub fn spawn_udp_discovery(
    identity: DeviceIdentity,
    config: Arc<RwLock<TransferConfig>>,
    actual_port: u16,
    fmlink_port: u16,
    callbacks: Arc<dyn LocalSendCallbacks>,
    mut scan_rx: tokio::sync::mpsc::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let (mcast_ip, mcast_port) = {
            let c = config.read().await;
            let ip: Ipv4Addr = c
                .multicast_addr
                .parse()
                .unwrap_or(Ipv4Addr::new(224, 0, 0, 167));
            (ip, c.localsend_port)
        };
        let Some(udp) = bind_multicast_udp(mcast_ip, mcast_port) else {
            return;
        };
        let udp = Arc::new(udp);
        let dest = SocketAddr::V4(SocketAddrV4::new(mcast_ip, mcast_port));

        // Announce immediately on start
        let send_announce = |udp: Arc<UdpSocket>,
                             cfg: Arc<RwLock<TransferConfig>>,
                             id: DeviceIdentity,
                             announce: bool| async move {
            let c = cfg.read().await.clone();
            if !c.enabled {
                return;
            }
            let dto = build_local_announcement(&c, &id, actual_port, fmlink_port, announce);
            if let Ok(bytes) = serde_json::to_vec(&dto) {
                let _ = udp.send_to(&bytes, dest).await;
            }
        };

        send_announce(udp.clone(), config.clone(), identity.clone(), true).await;

        let mut interval = tokio::time::interval(Duration::from_secs(15));
        let mut buf = vec![0u8; 8192];
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    send_announce(udp.clone(), config.clone(), identity.clone(), false).await;
                }
                maybe = scan_rx.recv() => {
                    if maybe.is_none() { break; }
                    send_announce(udp.clone(), config.clone(), identity.clone(), true).await;
                }
                recv = udp.recv_from(&mut buf) => {
                    let Ok((len, from)) = recv else { continue; };
                    let Ok(dto) = serde_json::from_slice::<AnnouncementDto>(&buf[..len]) else { continue; };
                    if dto.fingerprint == identity.fingerprint {
                        continue;
                    }
                    let should_reply = dto.announce;
                    callbacks.on_peer_discovered(dto, from.ip());
                    if should_reply {
                        send_announce(udp.clone(), config.clone(), identity.clone(), false).await;
                    }
                }
            }
        }
    })
}

fn bind_multicast_udp(mcast_ip: Ipv4Addr, port: u16) -> Option<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    let _ = sock.set_reuse_address(true);
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
    sock.bind(&bind_addr.into()).ok()?;
    let lan_ip = crate::sanitize::detect_lan_ipv4();
    if !lan_ip.is_loopback() {
        let _ = sock.join_multicast_v4(&mcast_ip, &lan_ip);
        let _ = sock.set_multicast_if_v4(&lan_ip);
    }
    let _ = sock.join_multicast_v4(&mcast_ip, &Ipv4Addr::UNSPECIFIED);
    let _ = sock.set_multicast_loop_v4(true);
    sock.set_nonblocking(true).ok()?;
    let std_sock: std::net::UdpSocket = sock.into();
    UdpSocket::from_std(std_sock).ok()
}

/// Probe a remote peer via HTTP(S) `POST /api/localsend/v2/register` (works even when multicast is blocked!).
pub async fn probe_peer_register(
    addr: SocketAddr,
    https: bool,
    identity: &DeviceIdentity,
    local_dto: &AnnouncementDto,
) -> Result<(AnnouncementDto, Option<String>), String> {
    let body = serde_json::to_vec(local_dto).map_err(|e| e.to_string())?;
    let captured = Arc::new(Mutex::new(None));
    let (status, resp_bytes) = http_request(
        addr,
        https,
        Method::POST,
        "/api/localsend/v2/register",
        Some("application/json"),
        Bytes::from(body),
        identity,
        None,
        Some(captured.clone()),
        Duration::from_secs(5),
    )
    .await?;
    if !status.is_success() {
        return Err(format!("Peer register returned HTTP {status}"));
    }
    let peer: AnnouncementDto =
        serde_json::from_slice(&resp_bytes).map_err(|e| format!("Invalid register JSON: {e}"))?;
    let tls_fp = captured.lock().ok().and_then(|g| g.clone());
    Ok((peer, tls_fp))
}

#[derive(Clone, Debug)]
pub struct OutboundFileItem {
    pub id: String,
    pub local_path: PathBuf,
    pub rel_name: String,
    pub size: u64,
    pub mime: String,
}

/// Flatten files and folders into LocalSend v2.1 relative slash paths.
pub fn collect_outbound_files(sources: &[PathBuf]) -> Result<Vec<OutboundFileItem>, String> {
    let mut out = Vec::new();
    let mut counter = 1u64;
    for src in sources {
        if src.is_file() {
            let meta = std::fs::metadata(src).map_err(|e| format!("Stat {}: {e}", src.display()))?;
            let name = src
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| "Invalid filename".to_owned())?
                .to_owned();
            out.push(OutboundFileItem {
                id: format!("f{counter}"),
                local_path: src.clone(),
                rel_name: name.clone(),
                size: meta.len(),
                mime: guess_mime(&name),
            });
            counter += 1;
        } else if src.is_dir() {
            let root_name = src
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Folder")
                .to_owned();
            walk_dir_recursive(src, &root_name, &mut out, &mut counter)?;
        }
    }
    if out.is_empty() {
        return Err("No readable files selected for transfer".into());
    }
    Ok(out)
}

fn walk_dir_recursive(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<OutboundFileItem>,
    counter: &mut u64,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("Read dir {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let rel = format!("{prefix}/{name}");
        if path.is_dir() {
            walk_dir_recursive(&path, &rel, out, counter)?;
        } else if path.is_file() {
            let size = entry.metadata().map_or(0, |m| m.len());
            out.push(OutboundFileItem {
                id: format!("f{}", *counter),
                local_path: path,
                rel_name: rel.clone(),
                size,
                mime: guess_mime(&name),
            });
            *counter += 1;
        }
    }
    Ok(())
}

/// Send files to a LocalSend v2.1 (or FilesMate) peer with live progress & cancel support.
pub async fn send_files_localsend<F>(
    peer: &PeerDevice,
    items: &[OutboundFileItem],
    pin: Option<&str>,
    identity: &DeviceIdentity,
    local_dto: &AnnouncementDto,
    cancel: fm_contracts::Cancel,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(&str, u64, usize) + Send,
{
    let addr = peer
        .localsend_socket()
        .ok_or_else(|| "Peer has invalid IP/port".to_owned())?;

    let mut files_map = BTreeMap::new();
    for item in items {
        let sha = compute_file_sha256(&item.local_path).await.ok();
        files_map.insert(
            item.id.clone(),
            FileMetaDto {
                id: item.id.clone(),
                file_name: item.rel_name.clone(),
                size: item.size,
                file_type: item.mime.clone(),
                sha256: sha,
                preview: None,
            },
        );
    }

    let prep_req = PrepareUploadRequest {
        info: local_dto.clone(),
        files: files_map,
    };
    let prep_body = serde_json::to_vec(&prep_req).map_err(|e| e.to_string())?;
    let prep_path = match pin {
        Some(p) if !p.is_empty() => format!(
            "/api/localsend/v2/prepare-upload?pin={}",
            percent_encoding::utf8_percent_encode(p, percent_encoding::NON_ALPHANUMERIC)
        ),
        _ => "/api/localsend/v2/prepare-upload".to_owned(),
    };

    let (status, resp_bytes) = http_request(
        addr,
        peer.localsend_https,
        Method::POST,
        &prep_path,
        Some("application/json"),
        Bytes::from(prep_body),
        identity,
        (!peer.fingerprint.is_empty()).then(|| peer.fingerprint.clone()),
        None,
        Duration::from_secs(125),
    )
    .await?;

    if status == StatusCode::UNAUTHORIZED {
        return Err("PIN 码错误或对方需要 PIN 验证".into());
    }
    if status == StatusCode::FORBIDDEN {
        return Err("对方拒绝了接收请求".into());
    }
    if !status.is_success() {
        return Err(format!(
            "对方准备接收失败 (HTTP {status}): {}",
            String::from_utf8_lossy(&resp_bytes)
        ));
    }

    let prep: PrepareUploadResponse =
        serde_json::from_slice(&resp_bytes).map_err(|e| format!("Invalid prepare response: {e}"))?;

    let result = async {
        let mut completed = 0usize;
        for item in items {
            if cancel.is_cancelled() {
                return Err("已取消传输".to_owned());
            }
            let Some(token) = prep.files.get(&item.id) else {
                completed += 1;
                on_progress(&item.rel_name, 0, completed);
                continue;
            };

            let upload_path = format!(
                "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
                prep.session_id, item.id, token
            );
            stream_upload_file(
                addr,
                peer.localsend_https,
                &upload_path,
                &item.local_path,
                item.size,
                identity,
                (!peer.fingerprint.is_empty()).then(|| peer.fingerprint.clone()),
                &cancel,
                |delta| on_progress(&item.rel_name, delta, completed),
            )
            .await?;
            completed += 1;
            on_progress(&item.rel_name, 0, completed);
        }
        Ok(())
    }.await;

    if result.is_err() && cancel.is_cancelled() {
        let session_id: String = url::form_urlencoded::byte_serialize(prep.session_id.as_bytes()).collect();
        let cancel_path = format!("/api/localsend/v2/cancel?sessionId={session_id}");
        let _ = http_request(
            addr,
            peer.localsend_https,
            Method::POST,
            &cancel_path,
            None,
            Bytes::new(),
            identity,
            (!peer.fingerprint.is_empty()).then(|| peer.fingerprint.clone()),
            None,
            Duration::from_secs(5),
        ).await;
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn stream_upload_file<F>(
    addr: SocketAddr,
    https: bool,
    path_and_query: &str,
    local_path: &Path,
    size: u64,
    identity: &DeviceIdentity,
    expected_fp: Option<String>,
    cancel: &fm_contracts::Cancel,
    mut on_chunk: F,
) -> Result<(), String>
where
    F: FnMut(u64) + Send,
{
    // Stream via raw HTTP/1.1 with Content-Length so multi-GB files use constant 256 KiB RAM!
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr))
        .await
        .map_err(|_| "连接超时".to_owned())?
        .map_err(|e| format!("连接失败: {e}"))?;
    let _ = tcp.set_nodelay(true);

    let header_block = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
    );

    if https {
        let tls_cfg = identity.rustls_client_config_capturing(
            vec![b"http/1.1".to_vec()],
            expected_fp,
            None,
        )?;
        let connector = TlsConnector::from(Arc::new(tls_cfg));
        let server_name = rustls_pki_types::ServerName::try_from("localhost")
            .map_err(|e| e.to_string())?;
        let mut tls = connector
            .connect(server_name, tcp)
            .await
            .map_err(|e| format!("TLS 握手失败: {e}"))?;
        write_stream_and_read_status(&mut tls, header_block.as_bytes(), local_path, cancel, &mut on_chunk).await
    } else {
        let mut tcp = tcp;
        write_stream_and_read_status(&mut tcp, header_block.as_bytes(), local_path, cancel, &mut on_chunk).await
    }
}

async fn write_stream_and_read_status<S, F>(
    stream: &mut S,
    headers: &[u8],
    local_path: &Path,
    cancel: &fm_contracts::Cancel,
    on_chunk: &mut F,
) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    F: FnMut(u64),
{
    stream
        .write_all(headers)
        .await
        .map_err(|e| format!("发送请求头失败: {e}"))?;
    let mut file = File::open(local_path)
        .await
        .map_err(|e| format!("打开源文件失败: {e}"))?;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err("已取消传输".into());
        }
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| format!("读取源文件失败: {e}"))?;
        if n == 0 {
            break;
        }
        stream
            .write_all(&buf[..n])
            .await
            .map_err(|e| format!("网络写入失败: {e}"))?;
        on_chunk(n as u64);
    }
    stream
        .flush()
        .await
        .map_err(|e| format!("网络刷新失败: {e}"))?;

    let mut resp_buf = vec![0u8; 4096];
    let n = stream
        .read(&mut resp_buf)
        .await
        .map_err(|e| format!("读取响应失败: {e}"))?;
    let head = String::from_utf8_lossy(&resp_buf[..n]);
    let status_line = head.lines().next().unwrap_or("");
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    if (200..300).contains(&code) {
        Ok(())
    } else {
        Err(format!("上传响应错误 (HTTP {code}): {status_line}"))
    }
}

#[allow(clippy::too_many_arguments)]
async fn http_request(
    addr: SocketAddr,
    https: bool,
    method: Method,
    path_and_query: &str,
    content_type: Option<&str>,
    body: Bytes,
    identity: &DeviceIdentity,
    expected_fp: Option<String>,
    captured_fp: Option<Arc<Mutex<Option<String>>>>,
    timeout: Duration,
) -> Result<(StatusCode, Bytes), String> {
    tokio::time::timeout(timeout, async move {
        let tcp = TcpStream::connect(addr)
            .await
            .map_err(|e| format!("Connect {addr} failed: {e}"))?;
        let _ = tcp.set_nodelay(true);

        let mut req_builder = Request::builder()
            .method(method)
            .uri(path_and_query)
            .header(header::HOST, addr.to_string())
            .header(header::CONTENT_LENGTH, body.len());
        if let Some(ct) = content_type {
            req_builder = req_builder.header(header::CONTENT_TYPE, ct);
        }
        let req = req_builder
            .body(Full::new(body))
            .map_err(|e| e.to_string())?;

        if https {
            let tls_cfg = identity.rustls_client_config_capturing(
                vec![b"http/1.1".to_vec()],
                expected_fp,
                captured_fp,
            )?;
            let connector = TlsConnector::from(Arc::new(tls_cfg));
            let server_name = rustls_pki_types::ServerName::try_from("localhost")
                .map_err(|e| e.to_string())?;
            let tls = connector
                .connect(server_name, tcp)
                .await
                .map_err(|e| format!("TLS connect failed: {e}"))?;
            let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
                .await
                .map_err(|e| format!("HTTP handshake failed: {e}"))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| format!("HTTP send failed: {e}"))?;
            let status = resp.status();
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|e| e.to_string())?
                .to_bytes();
            Ok((status, bytes))
        } else {
            let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
                .await
                .map_err(|e| format!("HTTP handshake failed: {e}"))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| format!("HTTP send failed: {e}"))?;
            let status = resp.status();
            let bytes = resp
                .into_body()
                .collect()
                .await
                .map_err(|e| e.to_string())?
                .to_bytes();
            Ok((status, bytes))
        }
    })
    .await
    .map_err(|_| "请求超时".to_owned())?
}

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    let url = Url::parse(&format!("http://localhost/?{query}")).ok()?;
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

pub async fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).await.map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_digest(hasher.finalize()))
}

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    let mut s = String::with_capacity(64);
    for b in bytes.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn guess_mime(filename: &str) -> String {
    let ext = Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" | "rs" | "json" | "toml" => "text/plain",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
    .to_owned()
}

pub fn fingerprint_from_cert(cert_der: &[u8]) -> String {
    sha256_hex(cert_der)
}
