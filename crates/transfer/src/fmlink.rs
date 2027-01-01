//! FilesMate Native Dual-Pane Protocol (`FM-Link v1`) over QUIC (quinn + TLS 1.3).
//!
//! - Multiplexed QUIC streams: Control RPC (list, mkdir, rename, same-host copy/move, recycle,
//!   streaming preview) never blocks behind multi-GB file pushes/pulls.
//! - Zero-trust pairing: 6-digit pairing verification exchanges mutual TLS certificate fingerprints.
//! - Enforces host Blacklist (default) or Whitelist share policy on every path!
//! - Remote delete ALWAYS recycles into Windows Recycle Bin (via `fm-platform-windows`).

use crate::{
    cert::{DeviceIdentity, sha256_hex},
    sanitize::{
        ensure_parent_dir, is_path_permitted, resolve_remote_target, resolve_visible_roots,
        unique_destination_path, validate_single_name,
    },
    types::*,
};
use quinn::{
    ClientConfig as QuinnClientConfig, Endpoint, RecvStream, SendStream,
    ServerConfig as QuinnServerConfig,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls_pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    sync::{RwLock, oneshot},
};
use uuid::Uuid;

pub const FMLINK_ALPN: &[u8] = b"filesmate-fmlink/1";
const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RpcRequest {
    PairRequest {
        alias: String,
        pairing_code: String,
        requested_permission: RemotePermission,
    },
    ListRoots,
    ReceiveDirectory { session_id: String },
    ListDir {
        root_id: String,
        rel_path: String,
    },
    Mkdir {
        root_id: String,
        rel_path: String,
        name: String,
    },
    Rename {
        root_id: String,
        rel_path: String,
        new_name: String,
    },
    LocalCopyOrMove {
        root_id: String,
        sources: Vec<String>,
        dest_rel_path: String,
        is_move: bool,
    },
    Recycle {
        root_id: String,
        rel_paths: Vec<String>,
    },
    ReadPreviewChunk {
        root_id: String,
        rel_path: String,
        offset: u64,
        max_bytes: u32,
    },
    PushFile {
        root_id: String,
        dest_rel_path: String,
        file_name: String,
        size: u64,
        sha256: Option<String>,
        resume_id: Option<String>,
    },
    PullFile {
        root_id: String,
        rel_path: String,
        offset: u64,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RpcResponse {
    Ok,
    Paired {
        granted_permission: RemotePermission,
    },
    Roots {
        roots: Vec<RemoteRoot>,
        permission: RemotePermission,
    },
    ReceiveDirectory { path: Option<String> },
    DirListing {
        entries: Vec<RemoteEntry>,
    },
    PreviewChunk {
        total_size: u64,
        offset: u64,
        data_base64: String,
        eof: bool,
    },
    PushReady {
        resume_offset: u64,
    },
    PushCommitted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directory: Option<String>,
        final_name: String,
        sha256: String,
    },
    PullHeader {
        size: u64,
        file_name: String,
    },
    Error {
        code: String,
        message: String,
    },
}

pub enum PairingDecision {
    Approve(RemotePermission),
    Reject,
}

pub trait FmLinkCallbacks: Send + Sync + 'static {
    fn on_file_received(&self, _root: &Path, _file: &Path) {}
    fn peer_permission(&self, fingerprint: &str) -> Option<RemotePermission>;
    fn on_pairing_request(
        &self,
        prompt: IncomingPairingPrompt,
        responder: oneshot::Sender<PairingDecision>,
    );
    fn on_remote_push_started(
        &self,
        task_id: String,
        sender_alias: String,
        target_label: String,
        target_dir: PathBuf,
        file_name: String,
        size: u64,
    );
    fn on_remote_push_progress(&self, task_id: &str, file_name: &str, delta_bytes: u64);
    fn on_remote_push_finished(&self, task_id: &str, ok: bool, error: Option<String>);
    fn on_remote_action_notice(&self, notice: String);
}

#[derive(Clone)]
pub struct FmLinkServerContext {
    pub identity: DeviceIdentity,
    pub config: Arc<RwLock<TransferConfig>>,
    pub callbacks: Arc<dyn FmLinkCallbacks>,
    pub sessions: Arc<RwLock<std::collections::BTreeMap<String, crate::localsend::ReceiveSession>>>,
}

/// Bind QUIC server endpoint for FM-Link v1 (falls back to ephemeral port if occupied).
pub fn bind_fmlink_server(
    bind_ip: IpAddr,
    preferred_port: u16,
    identity: &DeviceIdentity,
) -> Result<(Endpoint, u16), String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client_verifier = Arc::new(AnyClientCertVerifier {
        provider: provider.clone(),
    });
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(client_verifier)
        .with_single_cert(
            vec![CertificateDer::from(identity.cert_der.clone())],
            rustls_pki_types::PrivateKeyDer::Pkcs8(rustls_pki_types::PrivatePkcs8KeyDer::from(
                identity.pkcs8_key_der.clone(),
            )),
        )
        .map_err(|e| format!("QUIC server cert error: {e}"))?;
    tls.alpn_protocols = vec![FMLINK_ALPN.to_vec()];

    let quic_crypto = QuicServerConfig::try_from(tls)
        .map_err(|e| format!("QuicServerConfig conversion failed: {e}"))?;
    let mut server_cfg = QuinnServerConfig::with_crypto(Arc::new(quic_crypto));
    let mut transport = quinn::TransportConfig::default();
    transport.max_idle_timeout(Some(
        Duration::from_secs(90).try_into().expect("valid timeout"),
    ));
    transport.keep_alive_interval(Some(Duration::from_secs(15)));
    server_cfg.transport_config(Arc::new(transport));

    let addr = SocketAddr::new(bind_ip, preferred_port);
    let endpoint = match Endpoint::server(server_cfg.clone(), addr) {
        Ok(ep) => ep,
        Err(_) if preferred_port != 0 => Endpoint::server(server_cfg, SocketAddr::new(bind_ip, 0))
            .map_err(|e| format!("Bind FM-Link QUIC endpoint failed: {e}"))?,
        Err(e) => return Err(format!("Bind FM-Link QUIC endpoint failed: {e}")),
    };
    let port = endpoint.local_addr().map_err(|e| e.to_string())?.port();
    Ok((endpoint, port))
}

pub fn spawn_fmlink_server(
    endpoint: Endpoint,
    ctx: FmLinkServerContext,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let ctx = ctx.clone();
            tokio::spawn(async move {
                let Ok(conn) = incoming.await else {
                    return;
                };
                let peer_ip = conn.remote_address().ip().to_string();
                let peer_fp = extract_peer_fingerprint(&conn).unwrap_or_default();
                if peer_fp.is_empty() {
                    conn.close(1u32.into(), b"missing client certificate");
                    return;
                }
                loop {
                    let Ok((send, recv)) = conn.accept_bi().await else {
                        break;
                    };
                    let ctx = ctx.clone();
                    let peer_fp = peer_fp.clone();
                    let peer_ip = peer_ip.clone();
                    tokio::spawn(async move {
                        let _ = handle_stream(send, recv, &peer_fp, &peer_ip, ctx).await;
                    });
                }
            });
        }
    })
}

async fn handle_stream(
    mut send: SendStream,
    mut recv: RecvStream,
    peer_fp: &str,
    peer_ip: &str,
    ctx: FmLinkServerContext,
) -> Result<(), String> {
    let req: RpcRequest = read_frame(&mut recv).await?;
    match req {
        RpcRequest::PairRequest {
            alias,
            pairing_code,
            requested_permission,
        } => {
            if let Some(existing) = ctx.callbacks.peer_permission(peer_fp) {
                write_frame(
                    &mut send,
                    &RpcResponse::Paired {
                        granted_permission: existing,
                    },
                )
                .await?;
                let _ = send.finish();
                return Ok(());
            }
            let (tx, rx) = oneshot::channel();
            ctx.callbacks.on_pairing_request(
                IncomingPairingPrompt {
                    request_id: Uuid::new_v4().simple().to_string(),
                    peer_alias: alias,
                    peer_fingerprint: peer_fp.to_owned(),
                    peer_ip: peer_ip.to_owned(),
                    pairing_code,
                    requested_permission,
                },
                tx,
            );
            let resp = match tokio::time::timeout(Duration::from_secs(90), rx).await {
                Ok(Ok(PairingDecision::Approve(perm))) => RpcResponse::Paired {
                    granted_permission: perm,
                },
                _ => RpcResponse::Error {
                    code: "pairing_rejected".into(),
                    message: "对方拒绝或超时未确认配对".into(),
                },
            };
            write_frame(&mut send, &resp).await?;
            let _ = send.finish();
            Ok(())
        }
        other => {
            let Some(perm) = ctx.callbacks.peer_permission(peer_fp) else {
                write_frame(
                    &mut send,
                    &RpcResponse::Error {
                        code: "unpaired".into(),
                        message: "设备尚未配对授权，请先发起 6 位配对码验证".into(),
                    },
                )
                .await?;
                let _ = send.finish();
                return Ok(());
            };
            handle_authorized_rpc(other, perm, peer_fp, &mut send, &mut recv, ctx).await
        }
    }
}

async fn handle_authorized_rpc(
    req: RpcRequest,
    perm: RemotePermission,
    peer_fp: &str,
    send: &mut SendStream,
    recv: &mut RecvStream,
    ctx: FmLinkServerContext,
) -> Result<(), String> {
    let cfg = ctx.config.read().await.clone();
    match req {
        RpcRequest::ReceiveDirectory { session_id } => {
            // LocalSend's announcement is not proof of identity. Only release a
            // path over the paired channel to the actual sender of this upload.
            let target = ctx.sessions.read().await.get(&session_id)
                .filter(|s| !s.cancelled && s.sender_fingerprint.eq_ignore_ascii_case(peer_fp))
                .map(|s| s.target_dir.clone());
            let path = target.filter(|p| perm.can_browse() && is_path_permitted(&cfg, p))
                .map(|p| p.display().to_string());
            write_frame(send, &RpcResponse::ReceiveDirectory { path }).await?;
        }
        RpcRequest::ListRoots => {
            if !perm.can_browse() {
                // DropOnly peers only see Inbox as a drop target.
                let inbox = RemoteRoot {
                    id: "inbox".into(),
                    label: "默认接收目录".into(),
                    kind: RemoteRootKind::Inbox,
                    display_path: None,
                    total_bytes: None,
                    free_bytes: None,
                };
                write_frame(
                    send,
                    &RpcResponse::Roots {
                        roots: vec![inbox],
                        permission: perm,
                    },
                )
                .await?;
            } else {
                let roots = resolve_visible_roots(&cfg)
                    .into_iter()
                    .map(|(mut root, path)| {
                        root.display_path = Some(path.display().to_string());
                        root
                    })
                    .collect();
                write_frame(
                    send,
                    &RpcResponse::Roots {
                        roots,
                        permission: perm,
                    },
                )
                .await?;
            }
        }
        RpcRequest::ListDir { root_id, rel_path } => {
            if !perm.can_browse() {
                write_err(send, "forbidden", "该设备仅有发送权限，无目录浏览权限").await?;
            } else {
                match list_dir_under_policy(&cfg, &root_id, &rel_path) {
                    Ok(entries) => write_frame(send, &RpcResponse::DirListing { entries }).await?,
                    Err(msg) => write_err(send, "io_error", &msg).await?,
                }
            }
        }
        RpcRequest::Mkdir {
            root_id,
            rel_path,
            name,
        } => {
            if !perm.can_write() {
                write_err(send, "forbidden", "该设备无写入权限").await?;
            } else {
                match (
                    resolve_remote_target(&cfg, &root_id, &rel_path),
                    validate_single_name(&name),
                ) {
                    (Ok((_, parent)), Ok(clean_name)) => {
                        let target = parent.join(clean_name);
                        if !is_path_permitted(&cfg, &target) {
                            write_err(send, "forbidden", "目标路径被共享策略禁止").await?;
                        } else if let Err(e) = fs::create_dir(&target) {
                            write_err(send, "io_error", &format!("新建文件夹失败: {e}")).await?;
                        } else {
                            ctx.callbacks
                                .on_remote_action_notice(format!("远端新建文件夹：{name}"));
                            write_frame(send, &RpcResponse::Ok).await?;
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::Rename {
            root_id,
            rel_path,
            new_name,
        } => {
            if !perm.can_write() {
                write_err(send, "forbidden", "该设备无写入权限").await?;
            } else {
                match (
                    resolve_remote_target(&cfg, &root_id, &rel_path),
                    validate_single_name(&new_name),
                ) {
                    (Ok((_, source)), Ok(clean_name)) => {
                        let Some(parent) = source.parent() else {
                            write_err(send, "invalid_path", "不能重命名根目录").await?;
                            let _ = send.finish();
                            return Ok(());
                        };
                        let dest = parent.join(&clean_name);
                        if dest.exists() {
                            write_err(send, "exists", "目标名称已存在").await?;
                        } else if !is_path_permitted(&cfg, &dest) {
                            write_err(send, "forbidden", "目标路径被共享策略禁止").await?;
                        } else if let Err(e) = fs::rename(&source, &dest) {
                            write_err(send, "io_error", &format!("重命名失败: {e}")).await?;
                        } else {
                            ctx.callbacks
                                .on_remote_action_notice(format!("远端重命名为：{clean_name}"));
                            write_frame(send, &RpcResponse::Ok).await?;
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::LocalCopyOrMove {
            root_id,
            sources,
            dest_rel_path,
            is_move,
        } => {
            if !perm.can_write() {
                write_err(send, "forbidden", "该设备无写入权限").await?;
            } else {
                match resolve_remote_target(&cfg, &root_id, &dest_rel_path) {
                    Ok((_, dest_dir)) if dest_dir.is_dir() => {
                        let mut err_msg = None;
                        for src_rel in &sources {
                            match resolve_remote_target(&cfg, &root_id, src_rel) {
                                Ok((_, src_path)) => {
                                    let Some(name) = src_path.file_name() else {
                                        continue;
                                    };
                                    let dest_path = match unique_destination_path(
                                        &dest_dir,
                                        Path::new(name),
                                    ) {
                                        Ok(p) => p,
                                        Err(e) => {
                                            err_msg = Some(e);
                                            break;
                                        }
                                    };
                                    let op_res = if is_move {
                                        fs::rename(&src_path, &dest_path)
                                    } else {
                                        copy_recursive(&src_path, &dest_path)
                                    };
                                    if let Err(e) = op_res {
                                        err_msg = Some(e.to_string());
                                        break;
                                    }
                                }
                                Err(e) => {
                                    err_msg = Some(e);
                                    break;
                                }
                            }
                        }
                        if let Some(msg) = err_msg {
                            write_err(send, "io_error", &msg).await?;
                        } else {
                            let verb = if is_move { "移动" } else { "复制" };
                            ctx.callbacks.on_remote_action_notice(format!(
                                "远端同机{verb} {} 项",
                                sources.len()
                            ));
                            write_frame(send, &RpcResponse::Ok).await?;
                        }
                    }
                    Ok(_) => write_err(send, "invalid_path", "目标不是有效文件夹").await?,
                    Err(e) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::Recycle { root_id, rel_paths } => {
            if !perm.can_recycle() {
                write_err(
                    send,
                    "forbidden",
                    "对方未授予此设备「允许删除进回收站」权限",
                )
                .await?;
            } else {
                let mut err_msg = None;
                let mut count = 0usize;
                for rel in &rel_paths {
                    match resolve_remote_target(&cfg, &root_id, rel) {
                        Ok((base, full)) => {
                            if full == base {
                                err_msg = Some("禁止删除共享根目录本身".into());
                                break;
                            }
                            if let Err(e) = recycle_local_path(&full) {
                                err_msg = Some(e);
                                break;
                            }
                            count += 1;
                        }
                        Err(e) => {
                            err_msg = Some(e);
                            break;
                        }
                    }
                }
                if let Some(msg) = err_msg {
                    write_err(send, "io_error", &msg).await?;
                } else {
                    ctx.callbacks.on_remote_action_notice(format!(
                        "远端安全删除 {count} 项（已移入回收站）"
                    ));
                    write_frame(send, &RpcResponse::Ok).await?;
                }
            }
        }
        RpcRequest::ReadPreviewChunk {
            root_id,
            rel_path,
            offset,
            max_bytes,
        } => {
            if !perm.can_browse() {
                write_err(send, "forbidden", "该设备无浏览权限").await?;
            } else {
                match resolve_remote_target(&cfg, &root_id, &rel_path) {
                    Ok((_, full)) if full.is_file() => {
                        let cap = (max_bytes as usize).min(512 * 1024);
                        match read_preview_range(&full, offset, cap).await {
                            Ok((total, bytes, eof)) => {
                                use base64::Engine as _;
                                write_frame(
                                    send,
                                    &RpcResponse::PreviewChunk {
                                        total_size: total,
                                        offset,
                                        data_base64: base64::engine::general_purpose::STANDARD
                                            .encode(bytes),
                                        eof,
                                    },
                                )
                                .await?;
                            }
                            Err(e) => write_err(send, "io_error", &e).await?,
                        }
                    }
                    Ok(_) => write_err(send, "invalid_path", "目标不是文件").await?,
                    Err(e) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::PushFile {
            root_id,
            dest_rel_path,
            file_name,
            size,
            sha256,
            resume_id,
        } => {
            let can_push = perm.can_write() || root_id == "inbox";
            if !can_push {
                write_err(send, "forbidden", "无写入目标目录权限").await?;
            } else {
                match (
                    resolve_remote_target(&cfg, &root_id, &dest_rel_path),
                    crate::sanitize::sanitize_relative_path(&file_name),
                ) {
                    (Ok((_, dest_dir)), Ok(clean_rel)) => {
                        let part_key = resume_id
                            .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
                            .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
                        let final_path = match unique_destination_path(&dest_dir, &clean_rel) {
                            Ok(p) => p,
                            Err(e) => {
                                write_err(send, "io_error", &e).await?;
                                let _ = send.finish();
                                return Ok(());
                            }
                        };
                        let _ = ensure_parent_dir(&final_path);
                        let part_path = final_path
                            .parent()
                            .unwrap_or(&dest_dir)
                            .join(format!(".fm-part-{part_key}.part"));

                        let existing_len = tokio::fs::metadata(&part_path)
                            .await
                            .map_or(0, |m| m.len())
                            .min(size);
                        write_frame(
                            send,
                            &RpcResponse::PushReady {
                                resume_offset: existing_len,
                            },
                        )
                        .await?;

                        let sender_alias = cfg
                            .trusted_peers
                            .iter()
                            .find(|p| p.fingerprint.eq_ignore_ascii_case(peer_fp))
                            .map(|p| p.alias.clone())
                            .unwrap_or_else(|| "FilesMate 设备".into());
                        let task_id = format!("fmrx-{}", &Uuid::new_v4().simple().to_string()[..8]);
                        ctx.callbacks.on_remote_push_started(
                            task_id.clone(),
                            sender_alias,
                            root_id.clone(),
                            dest_dir.clone(),
                            file_name.clone(),
                            size,
                        );

                        let mut file = OpenOptions::new()
                            .create(true)
                            .write(true)
                            .open(&part_path)
                            .await
                            .map_err(|e| e.to_string())?;
                        file.seek(std::io::SeekFrom::Start(existing_len))
                            .await
                            .map_err(|e| e.to_string())?;

                        let mut remaining = size.saturating_sub(existing_len);
                        let mut buf = vec![0u8; 256 * 1024];
                        while remaining > 0 {
                            let want = (remaining as usize).min(buf.len());
                            let n = match recv.read(&mut buf[..want]).await {
                                Ok(Some(n)) if n > 0 => n,
                                Ok(_) => {
                                    ctx.callbacks.on_remote_push_finished(
                                        &task_id,
                                        false,
                                        Some("连接中断，断点已保留".into()),
                                    );
                                    return Err("Unexpected EOF while receiving file".into());
                                }
                                Err(e) => {
                                    ctx.callbacks.on_remote_push_finished(
                                        &task_id,
                                        false,
                                        Some(e.to_string()),
                                    );
                                    return Err(e.to_string());
                                }
                            };
                            file.write_all(&buf[..n])
                                .await
                                .map_err(|e| e.to_string())?;
                            remaining -= n as u64;
                            ctx.callbacks
                                .on_remote_push_progress(&task_id, &file_name, n as u64);
                        }
                        file.flush().await.map_err(|e| e.to_string())?;
                        drop(file);

                        let actual_sha = crate::localsend::compute_file_sha256(&part_path).await?;
                        if let Some(expected) = sha256
                            && !expected.is_empty()
                            && !expected.eq_ignore_ascii_case(&actual_sha)
                        {
                            let _ = tokio::fs::remove_file(&part_path).await;
                            ctx.callbacks.on_remote_push_finished(
                                &task_id,
                                false,
                                Some("SHA-256 校验不一致".into()),
                            );
                            write_err(send, "checksum_mismatch", "SHA-256 校验失败").await?;
                        } else {
                            tokio::fs::rename(&part_path, &final_path)
                                .await
                                .map_err(|e| e.to_string())?;
                            ctx.callbacks.on_file_received(&dest_dir, &final_path);
                            let final_name = final_path
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or(file_name);
                            ctx.callbacks.on_remote_push_finished(&task_id, true, None);
                            write_frame(
                                send,
                                &RpcResponse::PushCommitted {
                                    directory: perm.can_browse().then(|| dest_dir.display().to_string()),
                                    final_name,
                                    sha256: actual_sha,
                                },
                            )
                            .await?;
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::PullFile {
            root_id,
            rel_path,
            offset,
        } => {
            if !perm.can_browse() {
                write_err(send, "forbidden", "无浏览/下载权限").await?;
            } else {
                match resolve_remote_target(&cfg, &root_id, &rel_path) {
                    Ok((_, full)) if full.is_file() => {
                        let meta = tokio::fs::metadata(&full)
                            .await
                            .map_err(|e| e.to_string())?;
                        let size = meta.len();
                        let file_name = full
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".into());
                        write_frame(send, &RpcResponse::PullHeader { size, file_name }).await?;
                        let mut f = File::open(&full).await.map_err(|e| e.to_string())?;
                        let start = offset.min(size);
                        f.seek(std::io::SeekFrom::Start(start))
                            .await
                            .map_err(|e| e.to_string())?;
                        let mut buf = vec![0u8; 256 * 1024];
                        loop {
                            let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
                            if n == 0 {
                                break;
                            }
                            send.write_all(&buf[..n])
                                .await
                                .map_err(|e| e.to_string())?;
                        }
                    }
                    Ok(_) => write_err(send, "invalid_path", "目标不是文件").await?,
                    Err(e) => write_err(send, "invalid_path", &e).await?,
                }
            }
        }
        RpcRequest::PairRequest { .. } => {}
    }
    let _ = send.finish();
    Ok(())
}

fn list_dir_under_policy(
    cfg: &TransferConfig,
    root_id: &str,
    rel_path: &str,
) -> Result<Vec<RemoteEntry>, String> {
    let (base, dir) = resolve_remote_target(cfg, root_id, rel_path)?;
    let rd = fs::read_dir(&dir).map_err(|e| format!("读取远端目录失败: {e}"))?;
    let mut entries = Vec::new();
    for item in rd.flatten() {
        let path = item.path();
        if !is_path_permitted(cfg, &path) {
            continue;
        }
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with(".fm-part-") || name.starts_with(".filesmate-rx-") {
            continue;
        }
        let rel = path
            .strip_prefix(&base)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| name.clone());
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64);
        entries.push(RemoteEntry {
            name,
            rel_path: rel,
            is_dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
            modified_ms,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_file() {
        fs::copy(src, dst)?;
        return Ok(());
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
    }
    Ok(())
}

fn recycle_local_path(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let located = fm_platform_windows::locate(path)
            .map_err(|e| format!("定位待删除文件失败: {e}"))?;
        fm_platform_windows::mutations::recycle(&located, &fm_contracts::Cancel::default())
            .map_err(|e| format!("移入回收站失败: {e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("对方设备不支持移入回收站".into())
    }
}

async fn read_preview_range(
    path: &Path,
    offset: u64,
    cap: usize,
) -> Result<(u64, Vec<u8>, bool), String> {
    let mut f = File::open(path).await.map_err(|e| e.to_string())?;
    let total = f.metadata().await.map_err(|e| e.to_string())?.len();
    let start = offset.min(total);
    f.seek(std::io::SeekFrom::Start(start))
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; cap];
    let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
    buf.truncate(n);
    let eof = start + (n as u64) >= total;
    Ok((total, buf, eof))
}

// --- FM-Link QUIC Client ---

pub struct FmLinkClient {
    endpoint: Endpoint,
    identity: DeviceIdentity,
}

impl FmLinkClient {
    pub fn new(identity: DeviceIdentity) -> Result<Self, String> {
        let endpoint = Endpoint::client(SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0))
            .map_err(|e| format!("Create FM-Link client endpoint failed: {e}"))?;
        Ok(Self { endpoint, identity })
    }

    pub async fn connect(
        &self,
        addr: SocketAddr,
        expected_fingerprint: Option<String>,
    ) -> Result<quinn::Connection, String> {
        let tls = self.identity.rustls_client_config_capturing(
            vec![FMLINK_ALPN.to_vec()],
            expected_fingerprint,
            None,
        )?;
        let quic_crypto = QuicClientConfig::try_from(tls)
            .map_err(|e| format!("QuicClientConfig failed: {e}"))?;
        let mut client_cfg = QuinnClientConfig::new(Arc::new(quic_crypto));
        let mut transport = quinn::TransportConfig::default();
        transport.max_idle_timeout(Some(
            Duration::from_secs(60).try_into().expect("valid timeout"),
        ));
        transport.keep_alive_interval(Some(Duration::from_secs(15)));
        client_cfg.transport_config(Arc::new(transport));

        let connecting = self
            .endpoint
            .connect_with(client_cfg, addr, "filesmate.local")
            .map_err(|e| format!("QUIC connect setup failed: {e}"))?;
        tokio::time::timeout(Duration::from_secs(8), connecting)
            .await
            .map_err(|_| "连接远端 FilesMate 超时".to_owned())?
            .map_err(|e| format!("QUIC 握手失败: {e}"))
    }

    pub async fn call(
        &self,
        addr: SocketAddr,
        expected_fp: Option<String>,
        req: RpcRequest,
    ) -> Result<RpcResponse, String> {
        let conn = self.connect(addr, expected_fp).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("Open QUIC stream failed: {e}"))?;
        write_frame(&mut send, &req).await?;
        let _ = send.finish();
        let resp: RpcResponse = read_frame(&mut recv).await?;
        conn.close(0u32.into(), b"done");
        Ok(resp)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn push_file<F>(
        &self,
        addr: SocketAddr,
        expected_fp: Option<String>,
        root_id: &str,
        dest_rel_path: &str,
        local_path: &Path,
        remote_file_name: &str,
        cancel: &fm_contracts::Cancel,
        mut on_progress: F,
    ) -> Result<(String, Option<String>), String>
    where
        F: FnMut(u64) + Send,
    {
        let size = tokio::fs::metadata(local_path)
            .await
            .map_err(|e| e.to_string())?
            .len();
        let sha = crate::localsend::compute_file_sha256(local_path).await.ok();
        let resume_id = sha.as_ref().map(|s| s[..16.min(s.len())].to_owned());

        let conn = self.connect(addr, expected_fp).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("Open push stream failed: {e}"))?;
        write_frame(
            &mut send,
            &RpcRequest::PushFile {
                root_id: root_id.to_owned(),
                dest_rel_path: dest_rel_path.to_owned(),
                file_name: remote_file_name.to_owned(),
                size,
                sha256: sha,
                resume_id,
            },
        )
        .await?;

        let resume_offset = match read_frame::<RpcResponse>(&mut recv).await? {
            RpcResponse::PushReady { resume_offset } => resume_offset,
            RpcResponse::Error { message, .. } => return Err(message),
            other => return Err(format!("Unexpected push handshake: {other:?}")),
        };

        let mut f = File::open(local_path).await.map_err(|e| e.to_string())?;
        if resume_offset > 0 {
            f.seek(std::io::SeekFrom::Start(resume_offset))
                .await
                .map_err(|e| e.to_string())?;
            on_progress(resume_offset);
        }
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancel.is_cancelled() {
                conn.close(2u32.into(), b"cancelled");
                return Err("已取消传输".into());
            }
            let n = f.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            send.write_all(&buf[..n])
                .await
                .map_err(|e| format!("QUIC 发送失败: {e}"))?;
            on_progress(n as u64);
        }
        let _ = send.finish();

        let final_name = match read_frame::<RpcResponse>(&mut recv).await? {
            RpcResponse::PushCommitted { final_name, directory, .. } => (final_name, directory),
            RpcResponse::Error { message, .. } => return Err(message),
            other => return Err(format!("Unexpected commit reply: {other:?}")),
        };
        conn.close(0u32.into(), b"done");
        Ok(final_name)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn pull_file<F>(
        &self,
        addr: SocketAddr,
        expected_fp: Option<String>,
        root_id: &str,
        rel_path: &str,
        dest_dir: &Path,
        cancel: &fm_contracts::Cancel,
        mut on_progress: F,
    ) -> Result<PathBuf, String>
    where
        F: FnMut(u64, u64) + Send,
    {
        let conn = self.connect(addr, expected_fp).await?;
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("Open pull stream failed: {e}"))?;
        write_frame(
            &mut send,
            &RpcRequest::PullFile {
                root_id: root_id.to_owned(),
                rel_path: rel_path.to_owned(),
                offset: 0,
            },
        )
        .await?;
        let _ = send.finish();

        let (total_size, file_name) = match read_frame::<RpcResponse>(&mut recv).await? {
            RpcResponse::PullHeader { size, file_name } => (size, file_name),
            RpcResponse::Error { message, .. } => return Err(message),
            other => return Err(format!("Unexpected pull header: {other:?}")),
        };

        let clean = validate_single_name(&file_name)?;
        tokio::fs::create_dir_all(dest_dir)
            .await
            .map_err(|e| e.to_string())?;
        let final_path = unique_destination_path(dest_dir, Path::new(&clean))?;
        let part_path = dest_dir.join(format!(".fm-pull-{}.part", Uuid::new_v4().simple()));
        let mut out = File::create(&part_path).await.map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        let mut received = 0u64;
        loop {
            if cancel.is_cancelled() {
                drop(out);
                let _ = tokio::fs::remove_file(&part_path).await;
                conn.close(2u32.into(), b"cancelled");
                return Err("已取消下载".into());
            }
            match recv.read(&mut buf).await {
                Ok(Some(n)) if n > 0 => {
                    out.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
                    hasher.update(&buf[..n]);
                    received += n as u64;
                    on_progress(n as u64, total_size);
                }
                Ok(_) => break,
                Err(e) => {
                    drop(out);
                    let _ = tokio::fs::remove_file(&part_path).await;
                    return Err(format!("下载流错误: {e}"));
                }
            }
        }
        out.flush().await.map_err(|e| e.to_string())?;
        drop(out);
        if received != total_size {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(format!("下载不完整: 预期 {total_size} 字节，实际 {received} 字节"));
        }
        let _ = hasher.finalize();
        tokio::fs::rename(&part_path, &final_path)
            .await
            .map_err(|e| e.to_string())?;
        conn.close(0u32.into(), b"done");
        Ok(final_path)
    }
}

fn extract_peer_fingerprint(conn: &quinn::Connection) -> Option<String> {
    let any = conn.peer_identity()?;
    let certs = any.downcast_ref::<Vec<CertificateDer<'static>>>()?;
    let first = certs.first()?;
    Some(sha256_hex(first.as_ref()))
}

async fn write_frame<T: Serialize>(send: &mut SendStream, value: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    let len = (payload.len() as u32).to_be_bytes();
    send.write_all(&len).await.map_err(|e| e.to_string())?;
    send.write_all(&payload).await.map_err(|e| e.to_string())?;
    Ok(())
}

async fn read_frame<T: for<'de> Deserialize<'de>>(recv: &mut RecvStream) -> Result<T, String> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("Read RPC header failed: {e}"))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err("RPC frame exceeds maximum size".into());
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf)
        .await
        .map_err(|e| format!("Read RPC payload failed: {e}"))?;
    serde_json::from_slice(&buf).map_err(|e| format!("Decode RPC JSON failed: {e}"))
}

async fn write_err(send: &mut SendStream, code: &str, message: &str) -> Result<(), String> {
    write_frame(
        send,
        &RpcResponse::Error {
            code: code.to_owned(),
            message: message.to_owned(),
        },
    )
    .await
}

/// Accept any self-signed client certificate while verifying the TLS 1.3 signature;
/// trust & authorization are then enforced by SHA-256 fingerprint lookup on `conn.peer_identity()`.
#[derive(Debug)]
struct AnyClientCertVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::server::danger::ClientCertVerifier for AnyClientCertVerifier {
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::server::danger::ClientCertVerified, rustls::Error> {
        Ok(rustls::server::danger::ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
