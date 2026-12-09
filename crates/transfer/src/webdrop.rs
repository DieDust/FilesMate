//! Zero-install Browser QR Web Drop (bidirectional LAN download + mobile browser upload + text/clipboard drop).
//! Features:
//! - Constant-memory streaming downloads with HTTP `Range` support (no OOM on large videos/archives)
//! - Inline preview endpoint (`/preview/{id}`) for mobile image thumbnails, lightbox, and media streaming
//! - Zero-dependency streaming Stored-mode ZIP (`/download-all.zip`) for reliable 1-tap multi-file download on iOS/Android
//! - Recursive folder sharing & live in-place `replace_shared_files` without changing QR/URL
//! - Bidirectional text / link / clipboard drop (`GET /api/state`, `POST /api/text`, `DELETE /api/text/{id}`)

use crate::{
    http_srv::{self, ParsedRequestHead},
    sanitize::{detect_lan_ipv4, unique_destination_path, validate_single_name},
    types::{
        IncomingFilePreview, WebDropSessionSnapshot, WebDropTextItem, WebDropUploadedItem,
        format_bytes, now_ms,
    },
};
use fm_contracts::{Skin, ThemeSnapshot};
use http::StatusCode;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};
use url::Url;
use uuid::Uuid;

#[path = "webdrop/endpoint.rs"]
mod endpoint;
pub(crate) use endpoint::WebDropEndpoint;

const MAX_SHARED_FILES: usize = 2000;
const MAX_WALK_DEPTH: usize = 12;
const MAX_TEXT_ITEMS: usize = 30;
const MAX_RECENT_UPLOADS: usize = 40;
const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub(crate) struct SharedFileItem {
    id: String,
    /// Display & zip relative path (forward slashes, e.g. `photo.png` or `设计素材/海报.png`).
    name: String,
    /// Single-file download filename (leaf basename).
    download_name: String,
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    mime: String,
}

pub trait WebDropCallbacks: Send + Sync + 'static {
    fn on_upload_started(&self, _id: &str, _file_name: &str, _bytes: u64, _dest_dir: &Path) {}
    fn on_upload_progress(&self, _id: &str, _file_name: &str, _bytes: u64) {}
    fn on_upload_finished(&self, _id: &str, _saved: Result<(&str, u64), &str>) {}
    fn on_download_served(&self, file_name: String, bytes: u64, files: usize);
    fn on_download_started(&self, _id: &str, _name: &str, _bytes: u64, _files: usize) {}
    fn on_download_progress(&self, _id: &str, _name: &str, _bytes: u64, _completed: usize) {}
    fn on_download_finished(&self, _id: &str, name: &str, result: Result<(u64, usize), &str>) {
        if let Ok((bytes, files)) = result {
            self.on_download_served(name.to_owned(), bytes, files);
        }
    }
    fn on_text_received(&self, item: WebDropTextItem) {
        let _ = item;
    }
    fn on_state_changed(&self) {}
}

struct DownloadProgress<'a> {
    callbacks: &'a dyn WebDropCallbacks,
    id: String,
    name: &'a str,
    finished: bool,
}

impl<'a> DownloadProgress<'a> {
    fn start(state: &'a WebDropState, name: &'a str, bytes: u64, files: usize) -> Self {
        let callbacks = state.callbacks.as_ref();
        let id = format!("wd-{}", Uuid::new_v4().simple());
        callbacks.on_download_started(&id, name, bytes, files);
        Self { callbacks, id, name, finished: false }
    }

    fn advance(&self, bytes: u64, completed: usize) {
        self.callbacks.on_download_progress(&self.id, self.name, bytes, completed);
    }

    fn finish(mut self, result: Result<(u64, usize), &str>) {
        self.finished = true;
        self.callbacks.on_download_finished(&self.id, self.name, result);
    }
}

impl Drop for DownloadProgress<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.callbacks.on_download_finished(&self.id, self.name, Err("Web download was interrupted"));
        }
    }
}

pub struct ActiveWebDrop {
    pub url: String,
    pub token: String,
    pub upload_target_dir: PathBuf,
    shared: Arc<RwLock<Vec<SharedFileItem>>>,
    texts: Arc<RwLock<Vec<WebDropTextItem>>>,
    recent_uploads: Arc<RwLock<Vec<WebDropUploadedItem>>>,
    uploaded: Arc<AtomicUsize>,
    downloaded: Arc<AtomicUsize>,
    binding: Arc<RwLock<ShareBinding>>,
    address: SocketAddr,
    stop_tx: Option<oneshot::Sender<()>>,
    listener_task: Option<tokio::task::JoinHandle<()>>,
}

impl ActiveWebDrop {
    pub fn snapshot(&self) -> WebDropSessionSnapshot {
        let shared = self
            .shared
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let texts = self
            .texts
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let recent_uploads = self
            .recent_uploads
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        WebDropSessionSnapshot {
            active: true,
            url: self.url.clone(),
            token: self.token.clone(),
            shared_files: shared
                .iter()
                .map(|f| IncomingFilePreview {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    size: f.size,
                    mime: f.mime.clone(),
                })
                .collect(),
            shared_texts: texts,
            recent_uploads,
            upload_target_dir: self.upload_target_dir.clone(),
            uploaded_count: self.uploaded.load(Ordering::Relaxed),
            downloaded_count: self.downloaded.load(Ordering::Relaxed),
        }
    }

    /// Replace the shared downloadable file list in-place without restarting the HTTP listener
    /// or changing the session URL / QR code. Mobile clients pick up changes automatically.
    pub fn replace_shared_files(&self, files: Vec<PathBuf>) -> Result<WebDropSessionSnapshot, String> {
        Ok(self.replace_prepared_files(collect_shared_items(&files)?))
    }

    pub(crate) fn replace_prepared_files(&self, mut next: Vec<SharedFileItem>) -> WebDropSessionSnapshot {
        if let Ok(mut guard) = self.shared.write() {
            let previous: HashMap<_, _> = guard.iter().map(|file| (&file.path, file)).collect();
            for item in &mut next {
                if let Some(old) = previous.get(&item.path)
                    && old.size == item.size && old.modified == item.modified
                {
                    item.id.clone_from(&old.id);
                }
            }
            *guard = next;
        }
        self.snapshot()
    }

    pub(crate) fn set_destination(&mut self, destination: PathBuf) {
        let mut binding = self.binding.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        binding.destination.clone_from(&destination);
        self.upload_target_dir = destination;
    }

    pub(crate) fn save_endpoint(&self, path: &Path) -> Result<(), String> {
        WebDropEndpoint { port: self.address.port(), token: self.token.clone() }.save(path)
    }

    pub(crate) fn rotate(&mut self, path: &Path) -> Result<(), String> {
        let endpoint = WebDropEndpoint::new(self.address.port());
        endpoint.save(path)?;
        let mut binding = self.binding.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        binding.token.clone_from(&endpoint.token);
        self.token = endpoint.token;
        self.url = share_url(self.address, &self.token);
        Ok(())
    }

    pub fn push_text(
        &self,
        text: String,
        from_phone: bool,
    ) -> Result<(WebDropTextItem, WebDropSessionSnapshot), String> {
        let item = push_text_into(&self.texts, text, from_phone)?;
        Ok((item, self.snapshot()))
    }

    pub fn remove_text(&self, id: &str) -> WebDropSessionSnapshot {
        if let Ok(mut guard) = self.texts.write() {
            guard.retain(|t| t.id != id);
        }
        self.snapshot()
    }

    pub fn clear_texts(&self) -> WebDropSessionSnapshot {
        if let Ok(mut guard) = self.texts.write() {
            guard.clear();
        }
        self.snapshot()
    }

    pub fn shared_paths(&self) -> Vec<PathBuf> {
        self.shared
            .read()
            .map(|g| g.iter().map(|f| f.path.clone()).collect())
            .unwrap_or_default()
    }

    pub fn shared_texts(&self) -> Vec<WebDropTextItem> {
        self.texts
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            self.binding.write().unwrap_or_else(|poisoned| poisoned.into_inner()).enabled = false;
            let _ = tx.send(());
        }
    }

    pub(crate) fn shutdown(mut self) -> Option<tokio::task::JoinHandle<()>> {
        self.stop();
        self.listener_task.take()
    }
}

impl Drop for ActiveWebDrop {
    fn drop(&mut self) {
        self.stop();
    }
}

fn push_text_into(
    store: &Arc<RwLock<Vec<WebDropTextItem>>>,
    raw: String,
    from_phone: bool,
) -> Result<WebDropTextItem, String> {
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Err("发送内容不能为空".into());
    }
    if trimmed.len() > MAX_TEXT_BYTES {
        return Err("单条文本不能超过 64 KB".into());
    }
    let item = WebDropTextItem {
        id: format!("txt-{}", &Uuid::new_v4().simple().to_string()[..8]),
        text: trimmed,
        from_phone,
        created_at_ms: now_ms(),
    };
    if let Ok(mut guard) = store.write() {
        guard.insert(0, item.clone());
        guard.truncate(MAX_TEXT_ITEMS);
    }
    Ok(item)
}

fn collect_shared_items(inputs: &[PathBuf]) -> Result<Vec<SharedFileItem>, String> {
    let mut out = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut seen_names = HashSet::new();
    for p in inputs {
        if out.len() >= MAX_SHARED_FILES {
            break;
        }
        if p.is_file() {
            let leaf = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_owned();
            push_single_shared_file(p, &leaf, &leaf, &mut out, &mut seen_paths, &mut seen_names)?;
        } else if p.is_dir() {
            let root_name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Folder")
                .to_owned();
            walk_dir_shared(
                p,
                &root_name,
                0,
                &mut out,
                &mut seen_paths,
                &mut seen_names,
            )?;
        }
    }
    Ok(out)
}

fn walk_dir_shared(
    dir: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Vec<SharedFileItem>,
    seen_paths: &mut HashSet<PathBuf>,
    seen_names: &mut HashSet<String>,
) -> Result<(), String> {
    if depth > MAX_WALK_DEPTH || out.len() >= MAX_SHARED_FILES {
        return Ok(());
    }
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        if out.len() >= MAX_SHARED_FILES {
            break;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let fname = entry.file_name().to_string_lossy().into_owned();
        let lower = fname.to_ascii_lowercase();
        if lower == "desktop.ini" || lower == "thumbs.db" || lower == ".ds_store" {
            continue;
        }
        let rel = if prefix.is_empty() {
            fname.clone()
        } else {
            format!("{prefix}/{fname}")
        };
        if ft.is_dir() {
            walk_dir_shared(&path, &rel, depth + 1, out, seen_paths, seen_names)?;
        } else if ft.is_file() {
            push_single_shared_file(&path, &rel, &fname, out, seen_paths, seen_names)?;
        }
    }
    Ok(())
}

fn push_single_shared_file(
    path: &Path,
    display_rel: &str,
    leaf_name: &str,
    out: &mut Vec<SharedFileItem>,
    seen_paths: &mut HashSet<PathBuf>,
    seen_names: &mut HashSet<String>,
) -> Result<(), String> {
    let key_path = path.to_path_buf();
    if !seen_paths.insert(key_path.clone()) {
        return Ok(());
    }
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    let unique_name = deduplicate_display_name(display_rel, seen_names);
    let id = Uuid::new_v4().simple().to_string();
    out.push(SharedFileItem {
        id,
        mime: crate::localsend::guess_mime(leaf_name),
        name: unique_name,
        download_name: leaf_name.to_owned(),
        path: key_path,
        size: meta.len(),
        modified: meta.modified().ok(),
    });
    Ok(())
}

fn deduplicate_display_name(candidate: &str, seen: &mut HashSet<String>) -> String {
    let lower = candidate.to_ascii_lowercase();
    if seen.insert(lower) {
        return candidate.to_owned();
    }
    let (dir, leaf) = match candidate.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, candidate),
    };
    let (stem, ext) = match leaf.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, Some(e)),
        _ => (leaf, None),
    };
    for n in 2..=9999 {
        let next_leaf = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let next = match dir {
            Some(d) => format!("{d}/{next_leaf}"),
            None => next_leaf,
        };
        if seen.insert(next.to_ascii_lowercase()) {
            return next;
        }
    }
    candidate.to_owned()
}

pub async fn start_web_drop(
    bind_ip: Option<IpAddr>,
    host_alias: String,
    files: Vec<PathBuf>,
    upload_target_dir: PathBuf,
    callbacks: Arc<dyn WebDropCallbacks>,
) -> Result<ActiveWebDrop, String> {
    prepare_receive_directory(&upload_target_dir).await?;
    start_prepared_web_drop(bind_ip, host_alias, prepare_shared_files(files).await?,
        upload_target_dir, callbacks, Arc::default(), WebDropEndpoint::new(0)).await
}

pub(crate) async fn prepare_receive_directory(path: &Path) -> Result<(), String> {
    tokio::fs::create_dir_all(path).await.map_err(|error| format!("无法准备上传接收目录：{error}"))
}

pub(crate) async fn prepare_shared_files(files: Vec<PathBuf>) -> Result<Vec<SharedFileItem>, String> {
    tokio::task::spawn_blocking(move || collect_shared_items(&files)).await.map_err(|error| error.to_string())?
}

fn share_url(address: SocketAddr, token: &str) -> String {
    format!("http://{address}/s/{token}")
}

pub(crate) async fn start_prepared_web_drop(
    bind_ip: Option<IpAddr>,
    host_alias: String,
    shared_vec: Vec<SharedFileItem>,
    upload_target_dir: PathBuf,
    callbacks: Arc<dyn WebDropCallbacks>,
    theme: Arc<RwLock<String>>,
    endpoint: WebDropEndpoint,
) -> Result<ActiveWebDrop, String> {
    let listen_ip = bind_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let listener = TcpListener::bind(SocketAddr::new(listen_ip, endpoint.port)).await.map_err(|error| {
        if endpoint.port != 0 && error.kind() == std::io::ErrorKind::AddrInUse {
            format!("扫码链接的固定端口 {} 正在使用，请释放端口后重试", endpoint.port)
        } else {
            format!("启动网页快传服务失败：{error}")
        }
    })?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let display_ip = bind_ip.filter(|ip| !ip.is_unspecified())
        .unwrap_or_else(|| detect_lan_ipv4().into());
    let address = SocketAddr::new(display_ip, port);
    let token = endpoint.token;
    let url = share_url(address, &token);
    let binding = Arc::new(RwLock::new(ShareBinding {
        token: token.clone(), destination: upload_target_dir.clone(), enabled: true,
    }));

    let shared = Arc::new(RwLock::new(shared_vec));
    let texts = Arc::new(RwLock::new(Vec::new()));
    let recent_uploads = Arc::new(RwLock::new(Vec::new()));
    let uploaded = Arc::new(AtomicUsize::new(0));
    let downloaded = Arc::new(AtomicUsize::new(0));
    let (stop_tx, mut stop_rx) = oneshot::channel();

    let state = Arc::new(WebDropState {
        host_alias,
        theme,
        binding: binding.clone(),
        shared: shared.clone(),
        texts: texts.clone(),
        recent_uploads: recent_uploads.clone(),
        uploaded: uploaded.clone(),
        downloaded: downloaded.clone(),
        callbacks,
        downloads: Mutex::default(),
        active_uploads: Mutex::default(),
        failed_uploads: Mutex::default(),
        upload_commit: tokio::sync::Mutex::default(),
    });

    let listener_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    };
                    let _ = stream.set_nodelay(true);
                    let state = state.clone();
                    tokio::spawn(async move {
                        let _ = handle_webdrop_conn(&mut stream, state).await;
                    });
                }
            }
        }
    });

    Ok(ActiveWebDrop {
        url,
        token,
        upload_target_dir,
        shared,
        texts,
        recent_uploads,
        uploaded,
        downloaded,
        binding,
        address,
        stop_tx: Some(stop_tx),
        listener_task: Some(listener_task),
    })
}

#[derive(Clone)]
struct ShareBinding {
    token: String,
    destination: PathBuf,
    enabled: bool,
}

struct WebDropState {
    host_alias: String,
    theme: Arc<RwLock<String>>,
    binding: Arc<RwLock<ShareBinding>>,
    shared: Arc<RwLock<Vec<SharedFileItem>>>,
    texts: Arc<RwLock<Vec<WebDropTextItem>>>,
    recent_uploads: Arc<RwLock<Vec<WebDropUploadedItem>>>,
    uploaded: Arc<AtomicUsize>,
    downloaded: Arc<AtomicUsize>,
    callbacks: Arc<dyn WebDropCallbacks>,
    downloads: Mutex<VecDeque<DownloadReceipt>>,
    active_uploads: Mutex<HashSet<String>>,
    failed_uploads: Mutex<VecDeque<(String, String)>>,
    upload_commit: tokio::sync::Mutex<()>,
}

struct DownloadReceipt {
    request: String,
    file: String,
    ranges: Vec<(u64, u64)>,
    complete: bool,
}

impl WebDropState {
    fn upload_error(&self, request: Option<&str>, error: &str) {
        if let Some(request) = request && let Ok(mut failures) = self.failed_uploads.lock() {
            failures.retain(|(key, _)| key != request);
            failures.push_front((request.to_owned(), error.to_owned()));
            failures.truncate(MAX_RECENT_UPLOADS);
        }
    }

    // An attachment may be requested in several HTTP ranges by the browser.
    // Count it once, after the successfully written ranges cover the file.
    fn finish_download(&self, request: Option<&str>, file: &str, start: u64, end: u64, total: u64) -> bool {
        let Some(request) = request else { return start == 0 && end == total; };
        let Ok(mut receipts) = self.downloads.lock() else { return false; };
        let mut receipt = receipts.iter().position(|receipt| receipt.request == request && receipt.file == file)
            .and_then(|index| receipts.remove(index))
            .unwrap_or_else(|| DownloadReceipt {
                request: request.to_owned(), file: file.to_owned(), ranges: Vec::new(), complete: false,
            });
        let was_complete = receipt.complete;
        if !was_complete {
            receipt.ranges.push((start, end));
            receipt.ranges.sort_unstable();
            let mut merged: Vec<(u64, u64)> = Vec::with_capacity(receipt.ranges.len());
            for (first, last) in receipt.ranges.drain(..) {
                if let Some(tail) = merged.last_mut() && first <= tail.1 {
                    tail.1 = tail.1.max(last);
                } else {
                    merged.push((first, last));
                }
            }
            receipt.complete = merged.first() == Some(&(0, total));
            merged.truncate(64);
            receipt.ranges = merged;
        }
        let completed = !was_complete && receipt.complete;
        receipts.push_front(receipt);
        receipts.truncate(256);
        completed
    }
}

fn browser_id(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn browser_request(query: &str, key: &str) -> Option<String> {
    query_param(query, key).filter(|request| request.split_once('.').is_some_and(|(client, task)| {
        browser_id(client) && browser_id(task)
    }))
}

async fn handle_webdrop_conn<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    state: Arc<WebDropState>,
) -> Result<(), String> {
    let Some(head) = http_srv::read_request_head(stream).await? else {
        return Ok(());
    };
    let binding = state.binding.read().map_err(|_| "扫码链接状态异常")?.clone();
    let prefix = format!("/s/{}", binding.token);
    let Some(tail) = head.path.strip_prefix(&prefix)
        .filter(|tail| binding.enabled && (tail.is_empty() || tail.starts_with('/')))
    else {
        return write_text(stream, StatusCode::NOT_FOUND, "Invalid session link").await;
    };

    match (head.method.as_str(), tail) {
        ("GET", "" | "/") => {
            let html = render_webdrop_html(&state, &binding.token);
            http_srv::write_response(
                stream,
                StatusCode::OK,
                "text/html; charset=utf-8",
                &[("Cache-Control", "no-store")],
                html.as_bytes(),
            )
            .await
        }
        ("GET", "/api/files" | "/api/state") => handle_api_state(stream, &head, &state).await,
        ("POST", "/api/text") => handle_post_text(stream, &head, state).await,
        ("DELETE", sub) if sub.starts_with("/api/text/") => {
            let id = &sub["/api/text/".len()..];
            handle_delete_text(stream, id, state).await
        }
        ("POST", "/api/text/delete") => {
            let id = query_param(&head.query, "id").unwrap_or_default();
            handle_delete_text(stream, &id, state).await
        }
        ("GET" | "HEAD", sub) if sub.starts_with("/file/") => {
            let id = &sub["/file/".len()..];
            serve_shared_file(stream, &head, &state, id, true).await
        }
        ("GET" | "HEAD", sub) if sub.starts_with("/preview/") => {
            let id = &sub["/preview/".len()..];
            serve_shared_file(stream, &head, &state, id, false).await
        }
        ("GET", "/download-all.zip") => serve_download_all_zip(stream, &head, &state).await,
        ("POST", "/upload") => handle_web_upload(stream, &head, state, &binding.destination).await,
        _ => write_text(stream, StatusCode::NOT_FOUND, "Not Found").await,
    }
}

async fn handle_api_state<S: AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: &WebDropState,
) -> Result<(), String> {
    let client = query_param(&head.query, "client").filter(|value| browser_id(value));
    let is_my_request = |request: &str| request.split_once('.')
        .is_some_and(|(owner, _)| client.as_deref() == Some(owner));
    let mut total_bytes: u64 = 0;
    let items: Vec<serde_json::Value> = state
        .shared
        .read()
        .map(|g| {
            g.iter()
                .map(|f| {
                    total_bytes = total_bytes.saturating_add(f.size);
                    serde_json::json!({
                        "id": f.id,
                        "name": f.name,
                        "downloadName": f.download_name,
                        "size": f.size,
                        "sizeLabel": format_bytes(f.size),
                        "mime": f.mime,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let texts: Vec<serde_json::Value> = state
        .texts
        .read()
        .map(|g| {
            g.iter()
                .map(|t| {
                    serde_json::json!({
                        "id": t.id,
                        "text": t.text,
                        "fromPhone": t.from_phone,
                        "createdAtMs": t.created_at_ms,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let recent_uploads: Vec<serde_json::Value> = state
        .recent_uploads
        .read()
        .map(|g| {
            g.iter()
                .map(|u| {
                    serde_json::json!({
                        "name": u.name,
                        "size": u.size,
                        "sizeLabel": format_bytes(u.size),
                        "createdAtMs": u.created_at_ms,
                        "request": u.request.as_deref().filter(|id| is_my_request(id)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let completed_downloads: Vec<_> = state.downloads.lock().map(|downloads| downloads.iter()
        .filter(|receipt| receipt.complete && is_my_request(&receipt.request))
        .map(|receipt| receipt.request.clone()).collect()).unwrap_or_default();
    let failed_uploads: Vec<_> = state.failed_uploads.lock().map(|failures| failures.iter()
        .filter(|(request, _)| is_my_request(request))
        .map(|(request, message)| serde_json::json!({ "request": request, "message": message }))
        .collect()).unwrap_or_default();
    let active_uploads: Vec<_> = state.active_uploads.lock().map(|uploads| uploads.iter()
        .filter(|request| is_my_request(request)).cloned().collect()).unwrap_or_default();
    let payload = serde_json::json!({
        "host": state.host_alias,
        "completedDownloads": completed_downloads,
        "failedUploads": failed_uploads,
        "activeUploads": active_uploads,
        "themeCss": state.theme.read().map(|theme| theme.clone()).unwrap_or_default(),
        "files": items,
        "texts": texts,
        "recentUploads": recent_uploads,
        "totalBytes": total_bytes,
        "totalSizeLabel": format_bytes(total_bytes),
        "uploaded": state.uploaded.load(Ordering::Relaxed),
        "downloaded": state.downloaded.load(Ordering::Relaxed),
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    http_srv::write_response(
        stream,
        StatusCode::OK,
        "application/json; charset=utf-8",
        &[("Cache-Control", "no-store")],
        &bytes,
    )
    .await
}

async fn handle_post_text<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: Arc<WebDropState>,
) -> Result<(), String> {
    let body = match http_srv::read_body_bytes(stream, head, MAX_TEXT_BYTES + 2048).await {
        Ok(b) => b,
        Err(e) => return write_text(stream, StatusCode::BAD_REQUEST, &e).await,
    };
    let text = if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body)
        && let Some(s) = v.get("text").and_then(|x| x.as_str())
    {
        s.to_owned()
    } else {
        String::from_utf8_lossy(&body).into_owned()
    };

    match push_text_into(&state.texts, text, true) {
        Ok(item) => {
            state.callbacks.on_text_received(item.clone());
            let resp = serde_json::json!({
                "id": item.id,
                "text": item.text,
                "fromPhone": item.from_phone,
                "createdAtMs": item.created_at_ms,
            });
            let bytes = serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec());
            http_srv::write_response(
                stream,
                StatusCode::OK,
                "application/json; charset=utf-8",
                &[("Cache-Control", "no-store")],
                &bytes,
            )
            .await
        }
        Err(e) => write_text(stream, StatusCode::BAD_REQUEST, &e).await,
    }
}

async fn handle_delete_text<S: AsyncWrite + Unpin>(
    stream: &mut S,
    id: &str,
    state: Arc<WebDropState>,
) -> Result<(), String> {
    if let Ok(mut guard) = state.texts.write() {
        guard.retain(|t| t.id != id);
    }
    state.callbacks.on_state_changed();
    http_srv::write_response(
        stream,
        StatusCode::OK,
        "application/json; charset=utf-8",
        &[("Cache-Control", "no-store")],
        br#"{"ok":true}"#,
    )
    .await
}

async fn serve_shared_file<S: AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: &WebDropState,
    id: &str,
    as_attachment: bool,
) -> Result<(), String> {
    let found = state
        .shared
        .read()
        .ok()
        .and_then(|g| g.iter().find(|f| f.id == id).cloned());
    let Some(item) = found else {
        return write_text(stream, StatusCode::NOT_FOUND, "File not found").await;
    };
    let mut file = match File::open(&item.path).await {
        Ok(f) => f,
        Err(e) => {
            return write_text(
                stream,
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("Read failed: {e}"),
            )
            .await;
        }
    };
    let actual_len = file
        .metadata()
        .await
        .map(|m| m.len())
        .unwrap_or(item.size);
    let head_only = head.method == "HEAD";
    let range = head.header("range");

    let encoded = percent_encoding::utf8_percent_encode(
        &item.download_name,
        percent_encoding::NON_ALPHANUMERIC,
    )
    .to_string();
    let disp_kind = if as_attachment { "attachment" } else { "inline" };
    let disp = format!("{disp_kind}; filename*=UTF-8''{encoded}");
    let cache = if as_attachment {
        "no-store"
    } else {
        "private, max-age=60"
    };
    let bounds = if as_attachment && !head_only {
        match range {
            None => Some((0, actual_len)),
            Some(_) if actual_len == 0 => Some((0, 0)),
            Some(header) => http_srv::parse_single_byte_range(header, actual_len).map(|(start, end)| (start, end + 1)),
        }
    } else { None };
    // Split ranges only report completion when the browser has received all
    // ranges. Full-file responses have a measurable live stream.
    let progress = (bounds == Some((0, actual_len)))
        .then(|| DownloadProgress::start(state, &item.name, actual_len, 1));
    let result = http_srv::write_stream_file_response(
        stream,
        &mut file,
        actual_len,
        &item.mime,
        &[("Content-Disposition", &disp), ("Cache-Control", cache)],
        range,
        head_only,
        |bytes| {
            if let Some(progress) = &progress {
                progress.advance(bytes, 0);
            }
        },
    ).await;
    if let Some(progress) = progress {
        if result.is_ok()
            && state.finish_download(browser_request(&head.query, "download").as_deref(), id, 0, actual_len, actual_len)
        {
            state.downloaded.fetch_add(1, Ordering::Relaxed);
        }
        progress.finish(result.as_ref().map(|_| (actual_len, 1)).map_err(String::as_str));
        result?;
    } else {
        result?;
        if let Some((start, end)) = bounds
            && state.finish_download(browser_request(&head.query, "download").as_deref(), id, start, end, actual_len)
        {
            state.downloaded.fetch_add(1, Ordering::Relaxed);
            state.callbacks.on_download_served(item.name.clone(), actual_len, 1);
        }
    }
    Ok(())
}

/// Stream all shared files as a standard Stored-mode ZIP archive (`FilesMate-Share.zip`)
/// with UTF-8 filenames and Data Descriptor (bit 3 + bit 11) in constant 256 KiB RAM.
async fn serve_download_all_zip<S: AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: &WebDropState,
) -> Result<(), String> {
    let items: Vec<SharedFileItem> = state
        .shared
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    if items.is_empty() {
        return write_text(stream, StatusCode::NOT_FOUND, "No shared files").await;
    }

    let total_est: u64 = items.iter().map(|i| i.size).sum();
    if total_est >= 3_800_000_000 {
        return write_text(
            stream,
            StatusCode::PAYLOAD_TOO_LARGE,
            "共享总大小超过 3.8 GB，请逐个下载文件",
        )
        .await;
    }

    let progress = DownloadProgress::start(state, "FilesMate-Share.zip", total_est, items.len());
    let result = stream_download_zip(stream, &items, &progress).await;
    if let Ok((size, files)) = result
        && state.finish_download(browser_request(&head.query, "download").as_deref(), "zip", 0, size, size)
    {
        state.downloaded.fetch_add(files, Ordering::Relaxed);
    }
    progress.finish(result.as_ref().copied().map_err(String::as_str));
    result.map(|_| ())
}

async fn stream_download_zip<S: AsyncWrite + Unpin>(
    stream: &mut S,
    items: &[SharedFileItem],
    progress: &DownloadProgress<'_>,
) -> Result<(u64, usize), String> {
    http_srv::write_chunked_head(
        stream,
        StatusCode::OK,
        "application/zip",
        &[
            (
                "Content-Disposition",
                "attachment; filename=\"FilesMate-Share.zip\"",
            ),
            ("Cache-Control", "no-store"),
        ],
    )
    .await?;

    struct CdEntry {
        name_bytes: Vec<u8>,
        crc32: u32,
        size: u32,
        local_offset: u32,
    }

    let mut offset: u64 = 0;
    let mut cd_entries: Vec<CdEntry> = Vec::with_capacity(items.len());
    let mut buf = vec![0u8; 256 * 1024];

    for item in items {
        let Ok(mut file) = File::open(&item.path).await else {
            continue;
        };
        let entry_name = item.name.trim_start_matches('/').replace('\\', "/");
        let name_bytes = entry_name.into_bytes();
        let local_offset = offset as u32;

        // Local file header (30 bytes + name)
        // Flags: 0x0808 = bit 3 (data descriptor follows) | bit 11 (UTF-8 filename)
        let mut lfh = Vec::with_capacity(30 + name_bytes.len());
        lfh.extend_from_slice(&0x0403_4b50u32.to_le_bytes()); // signature
        lfh.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
        lfh.extend_from_slice(&0x0808u16.to_le_bytes()); // flags
        lfh.extend_from_slice(&0u16.to_le_bytes()); // method: Stored (0)
        lfh.extend_from_slice(&0u16.to_le_bytes()); // mod time
        lfh.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date (2024-01-01)
        lfh.extend_from_slice(&0u32.to_le_bytes()); // crc32 in descriptor
        lfh.extend_from_slice(&0u32.to_le_bytes()); // comp size in descriptor
        lfh.extend_from_slice(&0u32.to_le_bytes()); // uncomp size in descriptor
        lfh.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes()); // extra len
        lfh.extend_from_slice(&name_bytes);

        http_srv::write_chunk(stream, &lfh).await?;
        offset += lfh.len() as u64;

        let mut crc = 0xFFFF_FFFFu32;
        let mut written: u64 = 0;
        loop {
            let n = file.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            crc = crc32_update(crc, &buf[..n]);
            http_srv::write_chunk(stream, &buf[..n]).await?;
            written += n as u64;
            progress.advance(n as u64, cd_entries.len());
        }
        let final_crc = !crc;
        let size_u32 = written as u32;
        offset += written;

        // Data Descriptor (16 bytes with standard PKZIP signature 0x08074b50)
        let mut dd = Vec::with_capacity(16);
        dd.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
        dd.extend_from_slice(&final_crc.to_le_bytes());
        dd.extend_from_slice(&size_u32.to_le_bytes());
        dd.extend_from_slice(&size_u32.to_le_bytes());
        http_srv::write_chunk(stream, &dd).await?;
        offset += dd.len() as u64;

        cd_entries.push(CdEntry {
            name_bytes,
            crc32: final_crc,
            size: size_u32,
            local_offset,
        });
    }

    let cd_offset = offset as u32;
    let mut cd_buf = Vec::new();
    for entry in &cd_entries {
        cd_buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes()); // central header sig
        cd_buf.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd_buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd_buf.extend_from_slice(&0x0808u16.to_le_bytes()); // flags
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // method: Stored
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        cd_buf.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date
        cd_buf.extend_from_slice(&entry.crc32.to_le_bytes());
        cd_buf.extend_from_slice(&entry.size.to_le_bytes());
        cd_buf.extend_from_slice(&entry.size.to_le_bytes());
        cd_buf.extend_from_slice(&(entry.name_bytes.len() as u16).to_le_bytes());
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // disk number
        cd_buf.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd_buf.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd_buf.extend_from_slice(&entry.local_offset.to_le_bytes());
        cd_buf.extend_from_slice(&entry.name_bytes);
    }
    let cd_size = cd_buf.len() as u32;
    let count = cd_entries.len() as u16;
    // End of Central Directory (22 bytes)
    cd_buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    cd_buf.extend_from_slice(&0u16.to_le_bytes()); // disk number
    cd_buf.extend_from_slice(&0u16.to_le_bytes()); // start disk
    cd_buf.extend_from_slice(&count.to_le_bytes());
    cd_buf.extend_from_slice(&count.to_le_bytes());
    cd_buf.extend_from_slice(&cd_size.to_le_bytes());
    cd_buf.extend_from_slice(&cd_offset.to_le_bytes());
    cd_buf.extend_from_slice(&0u16.to_le_bytes()); // comment len

    http_srv::write_chunk(stream, &cd_buf).await?;
    http_srv::finish_chunked(stream).await?;

    Ok((offset + u64::from(cd_size), cd_entries.len()))
}

fn crc32_table() -> &'static [u32; 256] {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if (c & 1) != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        t
    })
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    let table = crc32_table();
    for &b in data {
        crc = table[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc
}

fn query_param(query: &str, key: &str) -> Option<String> {
    Url::parse(&format!("http://localhost/?{query}"))
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into_owned())
        })
}

struct UploadClaim<'a> {
    active: &'a Mutex<HashSet<String>>,
    request: &'a str,
}

impl Drop for UploadClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(self.request);
        }
    }
}

async fn handle_web_upload<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: Arc<WebDropState>,
    destination: &Path,
) -> Result<(), String> {
    let request = browser_request(&head.query, "upload");
    let _claim = if let Some(id) = request.as_deref() {
        let claim = {
            let mut active = state.active_uploads.lock().map_err(|error| error.to_string())?;
            active.insert(id.to_owned())
        };
        if !claim {
            return write_text(stream, StatusCode::CONFLICT, "电脑仍在接收此文件，请稍后查看结果").await;
        }
        Some(UploadClaim { active: &state.active_uploads, request: id })
    } else {
        None
    };
    let saved = state.recent_uploads.read().ok().and_then(|uploads| {
        let request = request.as_ref()?;
        uploads.iter().find(|upload| upload.request.as_ref() == Some(request)).cloned()
    });
    if let Some(saved) = saved {
        return write_text(stream, StatusCode::OK, &format!("OK: {}", saved.name)).await;
    }
    if let (Some(request), Ok(mut failures)) = (request.as_deref(), state.failed_uploads.lock()) {
        failures.retain(|(key, _)| key != request);
    }
    let (clean_name, expected_size) = match upload_metadata(head) {
        Ok(metadata) => metadata,
        Err((status, error)) => {
            state.upload_error(request.as_deref(), &error);
            return write_text(stream, status, &error).await;
        }
    };

    let task = format!("wd-{}", Uuid::new_v4().simple());
    let part_path = destination.join(format!(".fm-{task}.part"));
    state.callbacks.on_upload_started(&task, &clean_name, head.content_length().unwrap_or(0), destination);
    let result = save_web_upload(stream, head, &state, &task, &clean_name, &part_path, expected_size).await;
    match result {
        Ok((name, bytes)) => {
            state.uploaded.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut uploads) = state.recent_uploads.write() {
                uploads.insert(0, WebDropUploadedItem {
                    name: name.clone(), size: bytes, created_at_ms: now_ms(), request: request.clone(),
                });
                uploads.truncate(MAX_RECENT_UPLOADS);
            }
            state.callbacks.on_upload_finished(&task, Ok((&name, bytes)));
            write_text(stream, StatusCode::OK, &format!("OK: {name}")).await
        }
        Err((status, error)) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            state.upload_error(request.as_deref(), &error);
            state.callbacks.on_upload_finished(&task, Err(&error));
            write_text(stream, status, &error).await
        }
    }
}

fn upload_metadata(head: &ParsedRequestHead) -> Result<(String, Option<u64>), (StatusCode, String)> {
    let bad_request = |error: String| (StatusCode::BAD_REQUEST, error);
    let raw_name = query_param(&head.query, "name").unwrap_or_else(|| "upload.bin".to_owned());
    let clean_name = validate_single_name(&raw_name)
        .map_err(|error| bad_request(format!("电脑无法使用此文件名：{error}")))?;
    let expected_size = query_param(&head.query, "size").map(|size| size.parse::<u64>()).transpose()
        .map_err(|_| bad_request("上传大小无效".into()))?;
    if matches!((expected_size, head.content_length()), (Some(expected), Some(actual)) if expected != actual) {
        return Err(bad_request("手机浏览器发出的数据不完整，请重新选择文件后上传".into()));
    }
    if head.content_length().is_none() && !head.is_chunked() {
        return Err((StatusCode::LENGTH_REQUIRED, "缺少上传长度".into()));
    }
    Ok((clean_name, expected_size))
}

async fn save_web_upload<S: AsyncRead + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: &WebDropState,
    task: &str,
    name: &str,
    part_path: &Path,
    expected_size: Option<u64>,
) -> Result<(String, u64), (StatusCode, String)> {
    let storage_error = |error: String| (StatusCode::INTERNAL_SERVER_ERROR, error);
    let out = Arc::new(tokio::sync::Mutex::new(File::create(part_path).await
        .map_err(|error| storage_error(format!("创建文件失败: {error}")))?));
    let written = std::sync::atomic::AtomicU64::new(0);
    let mut last_progress = Instant::now();
    let mut reported = 0;
    http_srv::stream_body_async(stream, head, |chunk| {
        let out = out.clone();
        let written = &written;
        let progress = last_progress.elapsed() >= Duration::from_millis(230);
        let previous = reported;
        if progress {
            last_progress = Instant::now();
            reported = written.load(Ordering::Relaxed) + chunk.len() as u64;
        }
        async move {
            out.lock().await.write_all(&chunk).await
                .map_err(|error| format!("写入失败: {error}"))?;
            let bytes = chunk.len() as u64;
            let total = written.fetch_add(bytes, Ordering::Relaxed) + bytes;
            if progress {
                state.callbacks.on_upload_progress(task, name, total.saturating_sub(previous));
            }
            Ok(())
        }
    })
    .await.map_err(|error| (StatusCode::BAD_REQUEST, format!("上传未完成: {error}")))?;
    out.lock().await.flush().await
        .map_err(|error| storage_error(format!("保存失败: {error}")))?;
    drop(out);
    let bytes = written.load(Ordering::Relaxed);
    if expected_size.is_some_and(|expected| bytes != expected) {
        return Err((StatusCode::BAD_REQUEST, "上传未完成，已收到的数据长度和手机端不一致".into()));
    }

    // Resolve a free filename at commit time so concurrent uploads of the same
    // name cannot replace one another within this share.
    let _commit = state.upload_commit.lock().await;
    let destination = part_path.parent().ok_or_else(|| storage_error("接收目录无效".into()))?;
    let final_path = unique_destination_path(destination, Path::new(name)).map_err(storage_error)?;
    tokio::fs::rename(part_path, &final_path).await
        .map_err(|error| storage_error(format!("保存失败: {error}")))?;
    let final_name = final_path.file_name().map(|leaf| leaf.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    Ok((final_name, bytes))
}

async fn write_text<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    msg: &str,
) -> Result<(), String> {
    http_srv::write_response(stream, status, "text/plain; charset=utf-8", &[], msg.as_bytes()).await
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) fn theme_css(theme: &ThemeSnapshot) -> String {
    use std::fmt::Write as _;

    let scheme = if theme.skin == Skin::Light { "light" } else { "dark" };
    let mut css = format!(":root:not([data-theme]){{color-scheme:{scheme};");
    for (name, color) in [
        ("bg", theme.canvas),
        ("surface", theme.panel),
        ("surface-solid", theme.panel),
        ("surface-soft", theme.raised),
        ("surface-hover", theme.hover),
        ("text", theme.text),
        ("text-2", theme.text),
        ("muted", theme.muted),
        ("accent", theme.accent),
        ("accent-2", theme.accent),
        ("on-accent", theme.on_accent),
        ("border", theme.border),
        ("seg-bg", theme.raised),
        ("seg-active", theme.selected),
        ("danger", theme.danger),
    ] {
        let _ = write!(css, "--{name}:#{:06x};", color & 0xffffff);
    }
    for (name, color, alpha) in [
        ("bg-grad-a", theme.accent, 0x1a),
        ("bg-grad-b", theme.selected, 0x10),
        ("accent-soft", theme.accent, 0x20),
        ("accent-ring", theme.accent, 0x38),
        ("danger-soft", theme.danger, 0x20),
    ] {
        let _ = write!(css, "--{name}:#{:06x}{alpha:02x};", color & 0xffffff);
    }
    let _ = write!(
        css,
        "--radius-card:{}px;--radius-item:{}px;}}",
        theme.radius.clamp(0.0, 24.0).round() as u8,
        (theme.radius * 0.8).clamp(0.0, 20.0).round() as u8,
    );
    css
}

fn render_webdrop_html(state: &WebDropState, token: &str) -> String {
    let theme = state.theme.read().map(|theme| theme.clone()).unwrap_or_default();
    WEBDROP_HTML_TEMPLATE
        .replace("__HOST_THEME__", &theme)
        .replace("__TOKEN__", token)
        .replace("__HOST_ALIAS__", &escape_html(&state.host_alias))
}

const WEBDROP_HTML_TEMPLATE: &str = r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,viewport-fit=cover"/>
<meta name="color-scheme" content="light dark"/>
<title>FilesMate 快传 · __HOST_ALIAS__</title>
<style>
:root{
  --bg:#f1f5f9;
  --bg-grad-a:rgba(37,99,235,.13);
  --bg-grad-b:rgba(16,185,129,.10);
  --surface:rgba(255,255,255,.88);
  --surface-solid:#ffffff;
  --surface-soft:#f8fafc;
  --surface-hover:#eef2f7;
  --text:#0f172a;
  --text-2:#334155;
  --muted:#64748b;
  --accent:#2563eb;
  --accent-2:#0ea5e9;
  --on-accent:#ffffff;
  --accent-soft:rgba(37,99,235,.10);
  --accent-ring:rgba(37,99,235,.22);
  --ok:#10b981;
  --ok-soft:rgba(16,185,129,.12);
  --warn:#f59e0b;
  --danger:#ef4444;
  --danger-soft:rgba(239,68,68,.11);
  --border:rgba(15,23,42,.08);
  --shadow-sm:0 2px 10px rgba(15,23,42,.04);
  --shadow:0 12px 32px rgba(15,23,42,.07), 0 2px 6px rgba(15,23,42,.04);
  --seg-bg:rgba(15,23,42,.06);
  --seg-active:#ffffff;
  --radius-card:20px;
  --radius-item:15px;
}
@media(prefers-color-scheme:dark){
  :root:not([data-theme="light"]){
    --bg:#0b1120;
    --bg-grad-a:rgba(59,130,246,.22);
    --bg-grad-b:rgba(16,185,129,.14);
    --surface:rgba(20,28,46,.82);
    --surface-solid:#141c2e;
    --surface-soft:#1a243a;
    --surface-hover:#22304c;
    --text:#f1f5f9;
    --text-2:#cbd5e1;
    --muted:#94a3b8;
    --accent:#3b82f6;
    --accent-2:#38bdf8;
    --accent-soft:rgba(59,130,246,.18);
    --accent-ring:rgba(59,130,246,.34);
    --ok:#34d399;
    --ok-soft:rgba(52,211,153,.16);
    --warn:#fbbf24;
    --danger:#f87171;
    --danger-soft:rgba(248,113,113,.16);
    --border:rgba(255,255,255,.09);
    --shadow-sm:0 2px 10px rgba(0,0,0,.25);
    --shadow:0 16px 38px rgba(0,0,0,.38);
    --seg-bg:rgba(255,255,255,.07);
    --seg-active:#1e2b45;
  }
}
:root[data-theme="light"]{color-scheme:light;}
:root[data-theme="dark"]{
  color-scheme:dark;
  --bg:#0b1120;
  --bg-grad-a:rgba(59,130,246,.22);
  --bg-grad-b:rgba(16,185,129,.14);
  --surface:rgba(20,28,46,.82);
  --surface-solid:#141c2e;
  --surface-soft:#1a243a;
  --surface-hover:#22304c;
  --text:#f1f5f9;
  --text-2:#cbd5e1;
  --muted:#94a3b8;
  --accent:#3b82f6;
  --accent-2:#38bdf8;
  --accent-soft:rgba(59,130,246,.18);
  --accent-ring:rgba(59,130,246,.34);
  --ok:#34d399;
  --ok-soft:rgba(52,211,153,.16);
  --warn:#fbbf24;
  --danger:#f87171;
  --danger-soft:rgba(248,113,113,.16);
  --border:rgba(255,255,255,.09);
  --shadow-sm:0 2px 10px rgba(0,0,0,.25);
  --shadow:0 16px 38px rgba(0,0,0,.38);
  --seg-bg:rgba(255,255,255,.07);
  --seg-active:#1e2b45;
}
*{box-sizing:border-box;-webkit-tap-highlight-color:transparent;}
html,body{margin:0;padding:0;min-height:100%;}
body{
  font-family:-apple-system,BlinkMacSystemFont,"SF Pro Display","SF Pro Text","PingFang SC","HarmonyOS Sans SC","Segoe UI","Microsoft YaHei",sans-serif;
  background:
    radial-gradient(620px 340px at 88% -8%, var(--bg-grad-a), transparent 62%),
    radial-gradient(520px 300px at -10% 18%, var(--bg-grad-b), transparent 60%),
    var(--bg);
  background-attachment:fixed;
  color:var(--text);
  display:flex;
  justify-content:center;
  padding:max(14px, env(safe-area-inset-top)) 14px max(32px, env(safe-area-inset-bottom));
  -webkit-font-smoothing:antialiased;
}
.app{width:100%;max-width:520px;display:flex;flex-direction:column;gap:14px;}

/* Header */
.hero{
  display:flex;align-items:center;justify-content:space-between;gap:12px;
  padding:14px 16px;border-radius:var(--radius-card);
  background:var(--surface);
  backdrop-filter:blur(18px);-webkit-backdrop-filter:blur(18px);
  border:1px solid var(--border);
  box-shadow:var(--shadow);
}
.brand{display:flex;align-items:center;gap:12px;min-width:0;}
.brand-mark{
  width:42px;height:42px;border-radius:14px;flex:none;
  background:linear-gradient(135deg, var(--accent), var(--accent-2));
  color:#fff;display:flex;align-items:center;justify-content:center;
  box-shadow:0 6px 18px var(--accent-ring);
}
.brand-info{min-width:0;}
.brand-title{font-size:16px;font-weight:700;letter-spacing:-.02em;line-height:1.25;}
.brand-sub{
  font-size:12px;color:var(--muted);margin-top:3px;
  display:flex;align-items:center;gap:6px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;
}
.pulse{
  width:8px;height:8px;border-radius:50%;flex:none;
  background:var(--ok);box-shadow:0 0 0 0 rgba(16,185,129,.55);
  animation:pulse 2.2s infinite;
}
.pulse.offline{background:var(--warn);animation:none;box-shadow:none;}
@keyframes pulse{
  0%{box-shadow:0 0 0 0 rgba(16,185,129,.5);}
  70%{box-shadow:0 0 0 7px rgba(16,185,129,0);}
  100%{box-shadow:0 0 0 0 rgba(16,185,129,0);}
}
.hero-actions{display:flex;align-items:center;gap:8px;flex:none;}
.lan-chip{
  font-size:11px;font-weight:600;color:var(--ok);
  background:var(--ok-soft);padding:5px 10px;border-radius:999px;
}
.lan-chip.offline{color:var(--warn);background:rgba(245,158,11,.15);}
.icon-btn{
  width:34px;height:34px;border-radius:11px;border:1px solid var(--border);
  background:var(--surface-soft);color:var(--text-2);cursor:pointer;
  display:flex;align-items:center;justify-content:center;transition:transform .12s,background .15s;
}
.icon-btn:active{transform:scale(.93);}

/* Segmented Tabs */
.seg{
  display:grid;grid-template-columns:repeat(3,1fr);gap:4px;padding:4px;
  border-radius:16px;background:var(--seg-bg);
  border:1px solid var(--border);
}
.seg-btn{
  height:40px;border:none;border-radius:12px;background:transparent;
  color:var(--muted);font-size:13.5px;font-weight:600;cursor:pointer;
  display:flex;align-items:center;justify-content:center;gap:6px;
  transition:background .18s,color .18s,box-shadow .18s,transform .12s;
}
.seg-btn:active{transform:scale(.97);}
.seg-btn.active{
  background:var(--seg-active);color:var(--text);
  box-shadow:0 3px 12px rgba(15,23,42,.08);
}
.badge{
  min-width:19px;height:19px;padding:0 6px;border-radius:999px;
  font-size:11px;font-weight:700;display:none;align-items:center;justify-content:center;
  background:var(--accent);color:var(--on-accent);
}
.badge.show{display:inline-flex;}
.seg-btn:not(.active) .badge{background:var(--accent-soft);color:var(--accent);}

/* Panel & Card */
.panel{display:none;flex-direction:column;gap:12px;animation:fadeUp .2s ease;}
.panel.active{display:flex;}
@keyframes fadeUp{from{opacity:0;transform:translateY(6px);}to{opacity:1;transform:none;}}

.card{
  background:var(--surface);
  backdrop-filter:blur(16px);-webkit-backdrop-filter:blur(16px);
  border:1px solid var(--border);border-radius:var(--radius-card);
  padding:16px;box-shadow:var(--shadow);
  display:flex;flex-direction:column;gap:12px;
}
.card-head{display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap;}
.card-title{font-size:15px;font-weight:700;letter-spacing:-.01em;}
.card-meta{font-size:12px;color:var(--muted);margin-top:2px;}
.head-actions{display:flex;align-items:center;gap:7px;}

.btn{
  border:none;border-radius:11px;font-size:12.5px;font-weight:600;cursor:pointer;
  height:34px;padding:0 13px;display:inline-flex;align-items:center;justify-content:center;gap:5px;
  text-decoration:none;transition:transform .12s,opacity .15s,background .15s;
}
.btn:active{transform:scale(.96);opacity:.9;}
.btn-primary{
  background:linear-gradient(135deg, var(--accent), var(--accent-2));
  color:var(--on-accent);box-shadow:0 4px 14px var(--accent-ring);
}
.btn-soft{
  background:var(--surface-soft);color:var(--text-2);border:1px solid var(--border);
}
.btn-danger{background:var(--danger-soft);color:var(--danger);}
.btn-sm{height:30px;padding:0 11px;font-size:12px;border-radius:9px;}

/* Receive File Cards */
.list{display:flex;flex-direction:column;gap:9px;}
.file-row{
  display:flex;align-items:center;gap:12px;padding:11px 12px;
  border-radius:var(--radius-item);background:var(--surface-solid);
  border:1px solid var(--border);box-shadow:var(--shadow-sm);
  transition:border-color .15s,transform .12s;
}
.thumb-box{
  width:46px;height:46px;border-radius:12px;flex:none;overflow:hidden;
  display:flex;align-items:center;justify-content:center;
  position:relative;cursor:pointer;
}
.thumb-box img{width:100%;height:100%;object-fit:cover;display:block;}
.thumb-zoom{
  position:absolute;right:3px;bottom:3px;width:18px;height:18px;border-radius:6px;
  background:rgba(15,23,42,.58);color:#fff;display:flex;align-items:center;justify-content:center;
}
.fmeta{flex:1;min-width:0;}
.fname{
  font-size:13.5px;font-weight:600;color:var(--text);
  word-break:break-all;line-height:1.35;
  display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden;
}
.fsub{
  font-size:11.5px;color:var(--muted);margin-top:3px;
  display:flex;align-items:center;gap:6px;flex-wrap:wrap;
}
.folder-tag{
  font-size:10.5px;padding:1px 6px;border-radius:6px;
  background:var(--surface-soft);border:1px solid var(--border);color:var(--text-2);
  max-width:140px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;
}
.row-actions{display:flex;align-items:center;gap:6px;flex:none;}

/* Send Touch Action Grid */
.pick-grid{display:grid;grid-template-columns:1fr 1fr;gap:10px;}
.pick-tile{
  border:1px solid var(--border);border-radius:18px;padding:18px 14px;
  cursor:pointer;text-align:left;display:flex;flex-direction:column;gap:10px;
  transition:transform .14s,box-shadow .16s,border-color .16s;
}
.pick-tile:active{transform:scale(.97);}
.pick-tile.primary{
  background:linear-gradient(145deg, var(--accent), var(--accent-2));
  color:#fff;border-color:transparent;
  box-shadow:0 10px 24px var(--accent-ring);
}
.pick-tile.secondary{
  background:var(--surface-solid);color:var(--text);box-shadow:var(--shadow-sm);
}
.tile-ico{
  width:42px;height:42px;border-radius:13px;
  display:flex;align-items:center;justify-content:center;
}
.pick-tile.primary .tile-ico{background:rgba(255,255,255,.2);color:#fff;}
.pick-tile.secondary .tile-ico{background:var(--accent-soft);color:var(--accent);}
.tile-title{font-size:14.5px;font-weight:700;line-height:1.25;}
.tile-sub{font-size:11.5px;opacity:.82;line-height:1.35;}
.pick-tile.secondary .tile-sub{color:var(--muted);opacity:1;}

.drop-strip{
  border:1.5px dashed var(--border);border-radius:14px;padding:11px 14px;
  background:var(--surface-soft);color:var(--muted);font-size:12px;
  display:flex;align-items:center;justify-content:center;gap:7px;cursor:pointer;
  transition:border-color .15s,background .15s,color .15s;
}
.drop-strip.over{border-color:var(--accent);background:var(--accent-soft);color:var(--accent);}

/* Upload Progress */
.pbar{width:100%;height:5px;border-radius:99px;background:var(--seg-bg);overflow:hidden;margin-top:6px;}
.pfill{
  height:100%;width:0%;border-radius:99px;
  background:linear-gradient(90deg, var(--accent), var(--accent-2));
  transition:width .12s linear;
}
.pfill.done{background:var(--ok);}
.pfill.fail{background:var(--danger);}
.status-ok{color:var(--ok);font-weight:600;}
.status-err{color:var(--danger);font-weight:600;}

/* Text Drop */
.composer{
  background:var(--surface-solid);border:1px solid var(--border);
  border-radius:16px;padding:12px;display:flex;flex-direction:column;gap:10px;
  transition:border-color .15s,box-shadow .15s;
}
.composer:focus-within{border-color:var(--accent);box-shadow:0 0 0 3px var(--accent-soft);}
.composer textarea{
  width:100%;min-height:76px;max-height:200px;resize:vertical;border:none;outline:none;
  background:transparent;color:var(--text);font:inherit;font-size:14px;line-height:1.5;
}
.composer textarea::placeholder{color:var(--muted);}
.composer-foot{display:flex;align-items:center;justify-content:space-between;gap:8px;}
.char-hint{font-size:11.5px;color:var(--muted);}

.msg-card{
  padding:13px 14px;border-radius:16px;background:var(--surface-solid);
  border:1px solid var(--border);box-shadow:var(--shadow-sm);
  display:flex;flex-direction:column;gap:9px;
}
.msg-card.from-pc{border-left:3px solid var(--accent);}
.msg-card.from-phone{border-left:3px solid var(--ok);}
.msg-top{display:flex;align-items:center;justify-content:space-between;gap:8px;}
.msg-tag{
  font-size:11px;font-weight:700;padding:2px 8px;border-radius:999px;
}
.msg-card.from-pc .msg-tag{background:var(--accent-soft);color:var(--accent);}
.msg-card.from-phone .msg-tag{background:var(--ok-soft);color:var(--ok);}
.msg-time{font-size:11px;color:var(--muted);}
.msg-body{
  font-size:14px;line-height:1.55;color:var(--text);
  white-space:pre-wrap;word-break:break-word;
}
.msg-body a{color:var(--accent);text-decoration:underline;text-underline-offset:2px;}
.msg-actions{display:flex;align-items:center;justify-content:flex-end;gap:7px;}

/* Empty State */
.empty{
  padding:28px 16px;text-align:center;
  display:flex;flex-direction:column;align-items:center;gap:10px;
}
.empty-ico{
  width:52px;height:52px;border-radius:16px;background:var(--accent-soft);color:var(--accent);
  display:flex;align-items:center;justify-content:center;
}
.empty-title{font-size:14.5px;font-weight:700;}
.empty-sub{font-size:12.5px;color:var(--muted);max-width:290px;line-height:1.5;}

/* Drag Overlay */
.drag-cover{
  position:fixed;inset:0;z-index:80;display:none;align-items:center;justify-content:center;
  background:rgba(15,23,42,.45);backdrop-filter:blur(8px);
}
.drag-cover.show{display:flex;}
.drag-box{
  padding:28px 34px;border-radius:24px;background:var(--surface-solid);
  border:2px dashed var(--accent);text-align:center;box-shadow:var(--shadow);
}

/* Lightbox */
.lightbox{
  position:fixed;inset:0;z-index:90;display:none;flex-direction:column;
  background:rgba(6,10,20,.92);backdrop-filter:blur(12px);
  padding:max(14px, env(safe-area-inset-top)) 14px max(20px, env(safe-area-inset-bottom));
}
.lightbox.show{display:flex;}
.lb-head{display:flex;align-items:center;justify-content:space-between;gap:10px;color:#fff;padding-bottom:10px;}
.lb-name{font-size:14px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
.lb-stage{flex:1;min-height:0;display:flex;align-items:center;justify-content:center;overflow:hidden;}
.lb-stage img,.lb-stage video{max-width:100%;max-height:100%;border-radius:12px;object-fit:contain;}
.lb-stage audio{width:min(360px, 92%);}
.lb-foot{display:flex;justify-content:center;gap:10px;padding-top:12px;}

/* Inline status and download controls */
.toast{
  display:none;padding:8px 12px;border-radius:10px;border:1px solid var(--border);
  background:var(--surface-solid);color:var(--text-2);font-size:12px;line-height:1.4;
}
.toast.show{display:block;}
[data-download-key]{white-space:nowrap;}
[data-download-key][data-state="pending"]{background:var(--surface-soft);color:var(--text-2);box-shadow:none;}
[data-download-key][data-state="done"]{background:var(--ok-soft);color:var(--ok);box-shadow:none;}
.lb-foot [data-download-key][data-state="done"]{color:#fff;background:#16654e;}

@media(max-width:560px){
  body{background-attachment:scroll;}
  .hero,.card{background:var(--surface-solid);box-shadow:none;backdrop-filter:none;-webkit-backdrop-filter:none;}
  .file-row,.message,.btn-primary,.brand-mark{box-shadow:none;}
  .app{gap:10px;}
  .card{padding:13px;}
}

@media(max-width:360px){
  .pick-grid{grid-template-columns:1fr;}
  .lan-chip{display:none;}
}
</style>
<style id="host-theme">__HOST_THEME__</style>
</head>
<body>
<div class="app">
  <header class="hero">
    <div class="brand">
      <div class="brand-mark" aria-hidden="true">
        <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="m7 8 5-5 5 5"/><path d="M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/></svg>
      </div>
      <div class="brand-info">
        <div class="brand-title">FilesMate 快传</div>
        <div class="brand-sub"><span id="conn-dot" class="pulse"></span><span id="conn-text">已连至 <b>__HOST_ALIAS__</b></span></div>
      </div>
    </div>
    <div class="hero-actions">
      <span id="lan-chip" class="lan-chip">局域网直连</span>
      <button type="button" id="btn-theme" class="icon-btn" title="外观：跟随电脑" aria-label="外观：跟随电脑">
        <svg id="theme-ico" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"/></svg>
      </button>
    </div>
  </header>

  <nav class="seg" role="tablist">
    <button type="button" class="seg-btn active" data-tab="recv" role="tab">
      <span>接收文件</span><span id="badge-recv" class="badge">0</span>
    </button>
    <button type="button" class="seg-btn" data-tab="send" role="tab">
      <span>发给电脑</span><span id="badge-send" class="badge">0</span>
    </button>
    <button type="button" class="seg-btn" data-tab="text" role="tab">
      <span>传文字</span><span id="badge-text" class="badge">0</span>
    </button>
  </nav>
  <div id="toast" class="toast" role="status" aria-live="polite"></div>

  <!-- Panel 1: Receive from PC -->
  <section id="panel-recv" class="panel active">
    <div class="card">
      <div class="card-head">
        <div>
          <div class="card-title">电脑分享的文件</div>
          <div id="recv-summary" class="card-meta">正在同步电脑分享列表…</div>
        </div>
        <div class="head-actions">
          <a id="btn-zip" class="btn btn-primary btn-sm" style="display:none" href="/s/__TOKEN__/download-all.zip">
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/></svg>
            打包下载
          </a>
          <button type="button" id="btn-refresh" class="icon-btn" title="刷新列表" aria-label="刷新列表">
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/></svg>
          </button>
        </div>
      </div>
      <div id="shared-list" class="list"></div>
    </div>
  </section>

  <!-- Panel 2: Send to PC -->
  <section id="panel-send" class="panel">
    <div class="card">
      <div class="card-head">
        <div>
          <div class="card-title">发送到 __HOST_ALIAS__</div>
          <div class="card-meta">原图原画质免压缩 · 自动保存到默认接收目录</div>
        </div>
      </div>
      <div class="pick-grid">
        <button type="button" class="pick-tile primary" id="btn-media">
          <div class="tile-ico">
            <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/></svg>
          </div>
          <div>
            <div class="tile-title">相册 · 照片与视频</div>
            <div class="tile-sub">原画质直传，支持批量多选</div>
          </div>
        </button>
        <button type="button" class="pick-tile secondary" id="btn-files">
          <div class="tile-ico">
            <svg width="21" height="21" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>
          </div>
          <div>
            <div class="tile-title">选取手机文件</div>
            <div class="tile-sub">文档、安装包、音频、压缩包</div>
          </div>
        </button>
      </div>
      <div id="drop-strip" class="drop-strip">
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>
        <span>也可将文件直接拖放到页面任意位置上传</span>
      </div>
      <input id="pick-media" type="file" accept="image/*,video/*" multiple style="display:none"/>
      <input id="pick-files" type="file" multiple style="display:none"/>
    </div>

    <div id="upload-card" class="card" style="display:none">
      <div class="card-head">
        <div>
          <div class="card-title">上传进度</div>
          <div id="upload-summary" class="card-meta"></div>
        </div>
        <button type="button" id="btn-clear-uploads" class="btn btn-soft btn-sm">清空记录</button>
      </div>
      <div id="upload-list" class="list"></div>
    </div>

    <div id="server-uploads-card" class="card" style="display:none">
      <div class="card-head">
        <div>
          <div class="card-title">电脑本次已接收</div>
          <div id="server-uploads-meta" class="card-meta"></div>
        </div>
      </div>
      <div id="server-uploads-list" class="list"></div>
    </div>
  </section>

  <!-- Panel 3: Bidirectional Text / Clipboard -->
  <section id="panel-text" class="panel">
    <div class="card">
      <div class="card-head">
        <div>
          <div class="card-title">文字与链接互传</div>
          <div class="card-meta">网址、验证码、备忘录，电脑与手机实时同步</div>
        </div>
      </div>
      <div class="composer">
        <textarea id="text-input" placeholder="输入或粘贴要发给电脑的文字、网址…"></textarea>
        <div class="composer-foot">
          <span id="char-hint" class="char-hint">支持自动识别网址</span>
          <button type="button" id="btn-send-text" class="btn btn-primary btn-sm">发送到电脑</button>
        </div>
      </div>
      <div id="text-list" class="list"></div>
    </div>
  </section>
</div>

<div id="drag-cover" class="drag-cover">
  <div class="drag-box">
    <div style="font-size:17px;font-weight:700;margin-bottom:6px">松手立即上传到 __HOST_ALIAS__</div>
    <div style="font-size:13px;color:var(--muted)">原文件局域网直传，不经过云端</div>
  </div>
</div>

<div id="lightbox" class="lightbox" role="dialog" aria-modal="true">
  <div class="lb-head">
    <div id="lb-name" class="lb-name"></div>
    <button type="button" id="lb-close" class="icon-btn" style="background:rgba(255,255,255,.14);border-color:rgba(255,255,255,.16);color:#fff" aria-label="关闭预览">
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/></svg>
    </button>
  </div>
  <div id="lb-stage" class="lb-stage"></div>
  <div class="lb-foot">
    <a id="lb-dl" class="btn btn-primary" download>下载原文件</a>
  </div>
</div>

<script>
const TOKEN = "__TOKEN__";
const API_BASE = `/s/${TOKEN}`;

const els = {
  connDot: document.getElementById('conn-dot'),
  connText: document.getElementById('conn-text'),
  lanChip: document.getElementById('lan-chip'),
  btnTheme: document.getElementById('btn-theme'),
  badgeRecv: document.getElementById('badge-recv'),
  badgeSend: document.getElementById('badge-send'),
  badgeText: document.getElementById('badge-text'),
  recvSummary: document.getElementById('recv-summary'),
  btnZip: document.getElementById('btn-zip'),
  btnRefresh: document.getElementById('btn-refresh'),
  sharedList: document.getElementById('shared-list'),
  btnMedia: document.getElementById('btn-media'),
  btnFiles: document.getElementById('btn-files'),
  dropStrip: document.getElementById('drop-strip'),
  pickMedia: document.getElementById('pick-media'),
  pickFiles: document.getElementById('pick-files'),
  uploadCard: document.getElementById('upload-card'),
  uploadSummary: document.getElementById('upload-summary'),
  uploadList: document.getElementById('upload-list'),
  btnClearUploads: document.getElementById('btn-clear-uploads'),
  serverUploadsCard: document.getElementById('server-uploads-card'),
  serverUploadsMeta: document.getElementById('server-uploads-meta'),
  serverUploadsList: document.getElementById('server-uploads-list'),
  textInput: document.getElementById('text-input'),
  charHint: document.getElementById('char-hint'),
  btnSendText: document.getElementById('btn-send-text'),
  textList: document.getElementById('text-list'),
  dragCover: document.getElementById('drag-cover'),
  lightbox: document.getElementById('lightbox'),
  lbName: document.getElementById('lb-name'),
  lbStage: document.getElementById('lb-stage'),
  lbDl: document.getElementById('lb-dl'),
  lbClose: document.getElementById('lb-close'),
  toast: document.getElementById('toast'),
};

let activeTab = 'recv';
let userPickedTab = false;
let initialized = false;
let lastFilesSig = '';
let lastTextsSig = '';
let lastUploadsSig = '';
let knownFileIds = new Set();
let knownTextIds = new Set();
let toastTimer = null;
let uploadTasks = [];

function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('');
}

const storageKey = 'filesmate-webdrop-' + TOKEN;
let saved = {};
try { saved = JSON.parse(sessionStorage.getItem(storageKey)) || {}; } catch (_) {}
const browserClient = /^[0-9a-f]{32}$/.test(saved.client || '') ? saved.client : newRequestId();
const downloadStates = new Map(Array.isArray(saved.downloads) ? saved.downloads : []);
function saveDownloadStates() {
  try {
    sessionStorage.setItem(storageKey, JSON.stringify({
      client: browserClient, downloads: Array.from(downloadStates).slice(-128),
    }));
  } catch (_) {}
}
saveDownloadStates();

function updateDownloadButtons() {
  document.querySelectorAll('[data-download-key]').forEach(button => {
    const state = downloadStates.get(button.dataset.downloadKey);
    const pending = state && Date.now() - state.started < 90000;
    const label = state?.done ? '✓ 已下载'
      : pending ? '下载中…' : state ? '查看下载 / 重试' : button.dataset.defaultLabel;
    const status = state?.done ? 'done' : pending ? 'pending' : '';
    if (button.textContent !== label) button.textContent = label;
    button.dataset.state = status;
    button.title = state?.done ? '已传输到浏览器，点击可重新下载'
      : status === 'pending' ? '正在传输到浏览器'
      : state ? '可在浏览器下载列表查看，点击可重新下载' : label;
  });
}

function setDownloadLink(button, key, href, label) {
  button.dataset.downloadKey = key;
  button.dataset.defaultLabel = label;
  button.href = href;
  button.onclick = event => {
    if (downloadStates.get(key)?.done === false && Date.now() - downloadStates.get(key).started < 90000) {
      event.preventDefault();
      return;
    }
    const request = browserClient + '.' + newRequestId();
    downloadStates.delete(key);
    downloadStates.set(key, { request, started: Date.now(), done: false });
    if (downloadStates.size > 128) downloadStates.delete(downloadStates.keys().next().value);
    button.href = href + '?download=' + encodeURIComponent(request);
    saveDownloadStates();
    updateDownloadButtons();
    setTimeout(refreshState, 350);
  };
}

setDownloadLink(els.btnZip, 'zip', API_BASE + '/download-all.zip', '打包下载');
updateDownloadButtons();

const hostTheme = document.getElementById('host-theme');
els.btnTheme.addEventListener('click', () => {
  const root = document.documentElement;
  const current = root.getAttribute('data-theme');
  if (current === 'dark') {
    root.removeAttribute('data-theme');
  } else {
    root.setAttribute('data-theme', current === 'light' ? 'dark' : 'light');
  }
  const label = root.getAttribute('data-theme') === 'light' ? '外观：浅色'
    : root.getAttribute('data-theme') === 'dark' ? '外观：深色' : '外观：跟随电脑';
  els.btnTheme.title = label;
  els.btnTheme.setAttribute('aria-label', label);
});

function switchTab(tab, manual = true) {
  if (manual) userPickedTab = true;
  activeTab = tab;
  document.querySelectorAll('.seg-btn').forEach(b => b.classList.toggle('active', b.dataset.tab === tab));
  document.querySelectorAll('.panel').forEach(p => p.classList.toggle('active', p.id === `panel-${tab}`));
}
document.querySelectorAll('.seg-btn').forEach(b => b.addEventListener('click', () => switchTab(b.dataset.tab, true)));
(function initHashTab(){
  const h = (location.hash || '').replace(/^#/, '');
  if (h === 'recv' || h === 'send' || h === 'text') switchTab(h, true);
})();

function showToast(msg) {
  els.toast.textContent = msg;
  els.toast.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => els.toast.classList.remove('show'), 2400);
}

function esc(s) {
  return String(s ?? '').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}

function fmtBytes(n) {
  if (n < 1024) return n + ' B';
  if (n < 1048576) return (n / 1024).toFixed(1) + ' KB';
  if (n < 1073741824) return (n / 1048576).toFixed(1) + ' MB';
  return (n / 1073741824).toFixed(2) + ' GB';
}

function fmtTime(ms) {
  if (!ms) return '';
  const d = new Date(ms);
  return d.toTimeString().slice(0, 5);
}

function fileExt(name) {
  const m = /\.([^./\\]+)$/.exec(name || '');
  return (m ? m[1] : '').toLowerCase();
}
function isImage(mime, name) {
  return (mime || '').startsWith('image/') || /^(png|jpe?g|gif|webp|avif|bmp|svg)$/.test(fileExt(name));
}
function isVideo(mime, name) {
  return (mime || '').startsWith('video/') || /^(mp4|mov|webm|m4v)$/.test(fileExt(name));
}
function isAudio(mime, name) {
  return (mime || '').startsWith('audio/') || /^(mp3|wav|flac|m4a|aac|ogg)$/.test(fileExt(name));
}

function fileIconVisual(name, mime) {
  const ext = fileExt(name);
  if (isImage(mime, name)) return { bg: 'linear-gradient(135deg,#10b981,#14b8a6)', svg: '<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="m21 15-5-5L5 21"/>' };
  if (isVideo(mime, name)) return { bg: 'linear-gradient(135deg,#8b5cf6,#6366f1)', svg: '<polygon points="5 3 19 12 5 21 5 3"/>' };
  if (isAudio(mime, name)) return { bg: 'linear-gradient(135deg,#ec4899,#f43f5e)', svg: '<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>' };
  if (/^(zip|rar|7z|tar|gz|xz)$/.test(ext)) return { bg: 'linear-gradient(135deg,#f59e0b,#ea580c)', svg: '<path d="M21 8v13H3V8"/><path d="M1 3h22v5H1z"/><path d="M10 12h4"/>' };
  if (/^(pdf|doc|docx|xls|xlsx|ppt|pptx|txt|md)$/.test(ext)) return { bg: 'linear-gradient(135deg,#2563eb,#0ea5e9)', svg: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="8" y1="13" x2="16" y2="13"/><line x1="8" y1="17" x2="13" y2="17"/>' };
  return { bg: 'linear-gradient(135deg,#64748b,#475569)', svg: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/>' };
}

function linkifyHtml(raw) {
  const escaped = esc(raw);
  return escaped.replace(/(https?:\/\/[^\s<>"']+)/g, '<a href="$1" target="_blank" rel="noopener noreferrer">$1</a>');
}

async function copyText(str) {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(str);
      showToast('已复制到剪贴板');
      return;
    }
  } catch (_) {}
  const ta = document.createElement('textarea');
  ta.value = str;
  ta.setAttribute('readonly', '');
  ta.style.cssText = 'position:fixed;top:-999px;left:-999px;opacity:0';
  document.body.appendChild(ta);
  ta.select();
  ta.setSelectionRange(0, str.length);
  const ok = document.execCommand('copy');
  ta.remove();
  showToast(ok ? '已复制到剪贴板' : '请长按文本手动复制');
}

// Lightbox
function openLightbox(file) {
  const previewUrl = `${API_BASE}/preview/${encodeURIComponent(file.id)}`;
  const dlUrl = `${API_BASE}/file/${encodeURIComponent(file.id)}`;
  els.lbName.textContent = file.downloadName || file.name;
  setDownloadLink(els.lbDl, file.id, dlUrl, '下载原文件');
  els.lbDl.download = file.downloadName || file.name;
  updateDownloadButtons();
  if (isImage(file.mime, file.name)) {
    els.lbStage.innerHTML = `<img src="${previewUrl}" alt="${esc(file.name)}"/>`;
  } else if (isVideo(file.mime, file.name)) {
    els.lbStage.innerHTML = `<video src="${previewUrl}" controls autoplay playsinline></video>`;
  } else if (isAudio(file.mime, file.name)) {
    els.lbStage.innerHTML = `<audio src="${previewUrl}" controls autoplay></audio>`;
  }
  els.lightbox.classList.add('show');
}
function closeLightbox() {
  els.lightbox.classList.remove('show');
  els.lbStage.innerHTML = '';
}
els.lbClose.addEventListener('click', closeLightbox);
els.lightbox.addEventListener('click', e => { if (e.target === els.lightbox) closeLightbox(); });

// Render Shared Files (PC -> Phone)
function renderSharedFiles(files, totalSizeLabel) {
  els.badgeRecv.textContent = files.length;
  els.badgeRecv.classList.toggle('show', files.length > 0);
  els.btnZip.style.display = files.length > 1 ? 'inline-flex' : 'none';
  els.recvSummary.textContent = files.length
    ? `共 ${files.length} 个文件 · 总计 ${totalSizeLabel}`
    : '等待电脑添加分享文件';

  if (!files.length) {
    els.sharedList.innerHTML = `
      <div class="empty">
        <div class="empty-ico">
          <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
        </div>
        <div class="empty-title">电脑暂未添加文件</div>
        <div class="empty-sub">在电脑「扫码」页添加或拖入文件后，这里会自动出现，无需重新扫码。</div>
        <button type="button" class="btn btn-soft btn-sm" id="btn-go-send">先从手机发文件给电脑 →</button>
      </div>`;
    const goBtn = document.getElementById('btn-go-send');
    if (goBtn) goBtn.addEventListener('click', () => switchTab('send', true));
    return;
  }

  els.sharedList.innerHTML = files.map((f, idx) => {
    const parts = (f.name || '').split('/');
    const leaf = parts.pop() || f.name;
    const folder = parts.join('/');
    const img = isImage(f.mime, leaf);
    const media = isVideo(f.mime, leaf) || isAudio(f.mime, leaf);
    const ico = fileIconVisual(leaf, f.mime);
    const ext = fileExt(leaf).toUpperCase() || 'FILE';
    const previewUrl = `${API_BASE}/preview/${encodeURIComponent(f.id)}`;
    const dlUrl = `${API_BASE}/file/${encodeURIComponent(f.id)}`;
    const thumbHtml = img
      ? `<div class="thumb-box" data-preview="${idx}" style="background:var(--surface-soft)">
           <img src="${previewUrl}" loading="lazy" alt="${esc(leaf)}"/>
           <span class="thumb-zoom"><svg width="11" height="11" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5"><circle cx="11" cy="11" r="7"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg></span>
         </div>`
      : `<div class="thumb-box" ${media ? `data-preview="${idx}"` : ''} style="background:${ico.bg};color:#fff">
           <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${ico.svg}</svg>
         </div>`;
    return `<div class="file-row">
      ${thumbHtml}
      <div class="fmeta">
        <div class="fname">${esc(leaf)}</div>
        <div class="fsub">
          <span>${esc(f.sizeLabel)}</span>
          <span>· ${esc(ext)}</span>
          ${folder ? `<span class="folder-tag" title="${esc(folder)}">${esc(folder)}</span>` : ''}
        </div>
      </div>
      <div class="row-actions">
        ${media ? `<button type="button" class="btn btn-soft btn-sm" data-preview="${idx}">预览</button>` : ''}
        <a class="btn btn-primary btn-sm" data-dl="${idx}" href="${dlUrl}" download="${esc(leaf)}">下载</a>
      </div>
    </div>`;
  }).join('');

  els.sharedList.querySelectorAll('[data-preview]').forEach(el => {
    el.addEventListener('click', () => {
      const f = files[Number(el.dataset.preview)];
      if (f) openLightbox(f);
    });
  });
  els.sharedList.querySelectorAll('[data-dl]').forEach(button => {
    const file = files[Number(button.dataset.dl)];
    setDownloadLink(button, file.id, button.getAttribute('href'), '下载');
  });
  updateDownloadButtons();
}

// Render Texts (PC <-> Phone)
function renderTexts(texts) {
  els.badgeText.textContent = texts.length;
  els.badgeText.classList.toggle('show', texts.length > 0);
  if (!texts.length) {
    els.textList.innerHTML = `
      <div class="empty" style="padding:18px 12px">
        <div class="empty-sub">暂无消息。发送文字或网址后，电脑端与手机端会立即同步。</div>
      </div>`;
    return;
  }
  els.textList.innerHTML = texts.map((t, idx) => `
    <div class="msg-card ${t.fromPhone ? 'from-phone' : 'from-pc'}">
      <div class="msg-top">
        <span class="msg-tag">${t.fromPhone ? '手机发出' : '来自电脑'}</span>
        <span class="msg-time">${fmtTime(t.createdAtMs)}</span>
      </div>
      <div class="msg-body">${linkifyHtml(t.text)}</div>
      <div class="msg-actions">
        <button type="button" class="btn btn-soft btn-sm" data-copy-text="${idx}">复制内容</button>
        <button type="button" class="btn btn-danger btn-sm" data-del-text="${esc(t.id)}">删除</button>
      </div>
    </div>`).join('');

  els.textList.querySelectorAll('[data-copy-text]').forEach(btn => {
    btn.addEventListener('click', () => {
      const item = texts[Number(btn.dataset.copyText)];
      if (item) copyText(item.text);
    });
  });
  els.textList.querySelectorAll('[data-del-text]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const id = btn.dataset.delText;
      try {
        await fetch(`${API_BASE}/api/text/${encodeURIComponent(id)}`, { method: 'DELETE' });
        refreshState();
      } catch (_) {}
    });
  });
}

// Render Server Recent Uploads
function renderServerUploads(items, uploadedCount) {
  const totalBadge = Math.max(uploadedCount || 0, uploadTasks.filter(t => t.state === 'done').length);
  els.badgeSend.textContent = totalBadge;
  els.badgeSend.classList.toggle('show', totalBadge > 0);
  if (!items || !items.length) {
    els.serverUploadsCard.style.display = 'none';
    return;
  }
  els.serverUploadsCard.style.display = 'flex';
  els.serverUploadsMeta.textContent = `共 ${items.length} 项已写入电脑接收目录`;
  els.serverUploadsList.innerHTML = items.slice(0, 10).map(u => {
    const ico = fileIconVisual(u.name, '');
    return `<div class="file-row" style="padding:9px 11px">
      <div class="thumb-box" style="width:36px;height:36px;border-radius:10px;background:${ico.bg};color:#fff">
        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${ico.svg}</svg>
      </div>
      <div class="fmeta">
        <div class="fname" style="font-size:13px">${esc(u.name)}</div>
        <div class="fsub"><span class="status-ok">✓ 已保存</span><span>· ${esc(u.sizeLabel)}</span><span>· ${fmtTime(u.createdAtMs)}</span></div>
      </div>
    </div>`;
  }).join('');
}

// Upload Queue
function updateUploadSummary() {
  if (!uploadTasks.length) {
    els.uploadCard.style.display = 'none';
    return;
  }
  els.uploadCard.style.display = 'flex';
  const done = uploadTasks.filter(t => t.state === 'done').length;
  const active = uploadTasks.filter(t => ['uploading', 'queued', 'checking'].includes(t.state)).length;
  const failed = uploadTasks.filter(t => t.state === 'error').length;
  if (active > 0) {
    els.uploadSummary.textContent = `正在发送 · 已完成 ${done}/${uploadTasks.length}`;
  } else if (failed > 0) {
    els.uploadSummary.textContent = `已完成 ${done} 项 · ${failed} 项未完成`;
  } else {
    els.uploadSummary.textContent = `全部 ${done} 项已保存到电脑`;
  }
}

// Some mobile file providers give the page access to a selected File but
// cannot attach that File directly to an HTTP request. A plain Blob view
// avoids that path for large files without buffering the entire upload.
const BUFFERED_UPLOAD_BYTES = 8 * 1024 * 1024;
async function prepareUploadBody(file, size) {
  const blob = file.slice(0, size, 'application/octet-stream');
  if (size > BUFFERED_UPLOAD_BYTES) return blob;
  const bytes = typeof blob.arrayBuffer === 'function' ? await blob.arrayBuffer()
    : await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result);
      reader.onerror = () => reject(reader.error);
      reader.readAsArrayBuffer(blob);
    });
  if (bytes.byteLength !== size) throw new Error('读取到的数据长度与文件大小不一致');
  return bytes;
}

async function sendTask(task) {
  task.state = 'uploading';
  task.fill.className = 'pfill';
  task.fill.style.width = '2%';
  task.sub.textContent = `正在读取文件… · ${fmtBytes(task.size)}`;
  task.cancelled = false;
  task.actBtn.textContent = '取消';
  task.actBtn.style.display = 'inline-flex';
  updateUploadSummary();

  const finish = (success, label, detail = '') => {
    task.xhr = null;
    task.state = success ? 'done' : 'error';
    task.fill.classList.add(success ? 'done' : 'fail');
    if (success) task.fill.style.width = '100%';
    task.sub.innerHTML = '<span class="' + (success ? 'status-ok' : 'status-err') + '">' + esc(label) + '</span>'
      + (detail ? ' · ' + esc(detail) : '');
    task.actBtn.textContent = '重试';
    task.actBtn.style.display = success ? 'none' : 'inline-flex';
    updateUploadSummary();
    refreshState();
  };
  let body;
  try {
    body = await prepareUploadBody(task.file, task.size);
  } catch (_) {
    if (task.cancelled) {
      finish(false, '已取消', fmtBytes(task.size));
    } else {
      finish(false, '手机无法读取文件', '请确认文件已下载到手机，再重新选择');
    }
    return;
  }
  if (task.cancelled) {
    finish(false, '已取消', fmtBytes(task.size));
    return;
  }

  return await new Promise(resolve => {
    const complete = (success, label, detail) => {
      finish(success, label, detail);
      resolve();
    };
    const startAt = performance.now();
    const xhr = new XMLHttpRequest();
    task.xhr = xhr;
    task.sub.textContent = `正在连接电脑… · ${fmtBytes(task.size)}`;
    xhr.open('POST', API_BASE + '/upload?name=' + encodeURIComponent(task.file.name)
      + '&upload=' + encodeURIComponent(task.request) + '&size=' + task.size);
    xhr.setRequestHeader('Content-Type', 'application/octet-stream');
    let bytesSent = 0;
    xhr.upload.onprogress = ev => {
      bytesSent = Math.max(bytesSent, ev.loaded);
      if (!ev.lengthComputable) return;
      const pct = Math.min(99, Math.round(ev.loaded * 100 / Math.max(1, ev.total)));
      const sec = Math.max(0.05, (performance.now() - startAt) / 1000);
      const bps = ev.loaded / sec;
      task.fill.style.width = pct + '%';
      task.sub.textContent = ev.loaded === ev.total ? '电脑正在保存…'
        : `${pct}% · ${fmtBytes(bps)}/s · ${fmtBytes(ev.loaded)} / ${fmtBytes(ev.total)}`;
    };
    const checkReceipt = async () => {
      task.xhr = null;
      task.state = 'checking';
      task.sub.textContent = '正在核对电脑是否已保存…';
      task.actBtn.style.display = 'none';
      updateUploadSummary();
      let lastState = null;
      for (let attempt = 0; attempt < 3; attempt++) {
        if (attempt) await new Promise(done => setTimeout(done, 1200));
        const data = await refreshState();
        if (data) lastState = data;
        const receipt = data?.recentUploads?.find(item => item.request === task.request);
        if (receipt) {
          complete(true, '✓ 已保存到电脑', receipt.name);
          return;
        }
        const receiving = data?.activeUploads?.includes(task.request);
        const failure = data?.failedUploads?.find(item => item.request === task.request);
        if (failure && !receiving) {
          complete(false, '发送失败', failure.message);
          return;
        }
      }
      if (!lastState) {
        complete(false, '暂时联系不到电脑', '连接恢复后可以重试');
      } else if (lastState.activeUploads?.includes(task.request) || bytesSent >= task.size && task.size > 0) {
        complete(false, '电脑尚未确认保存', '可稍后重试，已保存的文件会直接确认');
      } else {
        complete(false, '电脑未收到完整文件', '可以重试或重新选择此文件');
      }
    };
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        complete(true, '✓ 已保存到电脑', xhr.responseText.replace(/^OK: /, ''));
      } else if (xhr.status === 409) {
        checkReceipt();
      } else {
        complete(false, '发送失败', xhr.responseText || String(xhr.status));
      }
    };
    xhr.onabort = () => complete(false, '已取消', fmtBytes(task.size));
    xhr.onerror = checkReceipt;
    try {
      xhr.send(body);
    } catch (_) {
      checkReceipt();
    }
  }).catch(() => finish(false, '暂时无法发送', '请重新选择文件后重试'));
}

let uploadingQueue = false;
async function processUploadQueue() {
  if (uploadingQueue) return;
  uploadingQueue = true;
  while (true) {
    const next = uploadTasks.find(t => t.state === 'queued');
    if (!next) break;
    await sendTask(next);
  }
  uploadingQueue = false;
}

function enqueueFiles(fileList) {
  const arr = Array.from(fileList || []);
  if (!arr.length) return;
  switchTab('send', true);
  for (const file of arr) {
    const el = document.createElement('div');
    el.className = 'file-row';
    const ico = fileIconVisual(file.name, file.type);
    const localThumb = (file.type || '').startsWith('image/') ? URL.createObjectURL(file) : null;
    el.innerHTML = `
      <div class="thumb-box" style="background:${localThumb ? 'var(--surface-soft)' : ico.bg};color:#fff">
        ${localThumb ? `<img src="${localThumb}" alt=""/>` : `<svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${ico.svg}</svg>`}
      </div>
      <div class="fmeta">
        <div class="fname">${esc(file.name)}</div>
        <div class="fsub">排队中 · ${fmtBytes(file.size)}</div>
        <div class="pbar"><div class="pfill"></div></div>
      </div>
      <button type="button" class="btn btn-soft btn-sm">取消</button>`;
    els.uploadList.prepend(el);
    const task = {
      file,
      size: file.size,
      request: browserClient + '.' + newRequestId(),
      el,
      sub: el.querySelector('.fsub'),
      fill: el.querySelector('.pfill'),
      actBtn: el.querySelector('button'),
      state: 'queued',
      xhr: null,
      thumbUrl: localThumb,
    };
    task.actBtn.addEventListener('click', () => {
      if (task.state === 'uploading') {
        task.cancelled = true;
        if (task.xhr) {
          task.xhr.abort();
        } else {
          task.sub.textContent = '正在取消…';
          task.actBtn.style.display = 'none';
        }
      } else if (task.state === 'queued') {
        task.state = 'error';
        task.sub.innerHTML = `<span class="status-err">已取消</span>`;
        task.actBtn.textContent = '重试';
        updateUploadSummary();
      } else if (task.state === 'error') {
        task.state = 'queued';
        task.sub.textContent = `等待重试 · ${fmtBytes(task.file.size)}`;
        task.actBtn.textContent = '取消';
        updateUploadSummary();
        processUploadQueue();
      }
    });
    uploadTasks.unshift(task);
  }
  updateUploadSummary();
  processUploadQueue();
}

function openUploadPicker(input) {
  input.value = '';
  input.click();
}
els.btnMedia.addEventListener('click', () => openUploadPicker(els.pickMedia));
els.btnFiles.addEventListener('click', () => openUploadPicker(els.pickFiles));
els.dropStrip.addEventListener('click', () => openUploadPicker(els.pickFiles));
els.pickMedia.addEventListener('change', event => enqueueFiles(event.target.files));
els.pickFiles.addEventListener('change', event => enqueueFiles(event.target.files));
els.btnClearUploads.addEventListener('click', () => {
  uploadTasks.forEach(t => { if (t.thumbUrl) URL.revokeObjectURL(t.thumbUrl); });
  uploadTasks = uploadTasks.filter(t => ['uploading', 'queued', 'checking'].includes(t.state));
  els.uploadList.innerHTML = '';
  uploadTasks.forEach(t => els.uploadList.appendChild(t.el));
  updateUploadSummary();
});

// Global drag & drop
let dragDepth = 0;
window.addEventListener('dragenter', e => {
  e.preventDefault();
  dragDepth++;
  els.dragCover.classList.add('show');
  els.dropStrip.classList.add('over');
});
window.addEventListener('dragover', e => e.preventDefault());
window.addEventListener('dragleave', () => {
  dragDepth = Math.max(0, dragDepth - 1);
  if (dragDepth === 0) {
    els.dragCover.classList.remove('show');
    els.dropStrip.classList.remove('over');
  }
});
window.addEventListener('drop', e => {
  e.preventDefault();
  dragDepth = 0;
  els.dragCover.classList.remove('show');
  els.dropStrip.classList.remove('over');
  if (e.dataTransfer && e.dataTransfer.files.length) enqueueFiles(e.dataTransfer.files);
});

// Send Text
async function sendText() {
  const val = els.textInput.value.trim();
  if (!val) { showToast('请先输入文字内容'); return; }
  els.btnSendText.disabled = true;
  try {
    const res = await fetch(`${API_BASE}/api/text`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ text: val }),
    });
    if (res.ok) {
      els.textInput.value = '';
      els.charHint.textContent = '支持自动识别网址';
      showToast('已发送到电脑');
      refreshState();
    } else {
      showToast('发送失败：' + (await res.text()));
    }
  } catch (_) {
    showToast('暂时无法确认电脑是否收到文字');
  } finally {
    els.btnSendText.disabled = false;
  }
}
els.btnSendText.addEventListener('click', sendText);
els.textInput.addEventListener('input', () => {
  const len = els.textInput.value.length;
  els.charHint.textContent = len ? `${len} 字` : '支持自动识别网址';
});
els.textInput.addEventListener('keydown', e => {
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); sendText(); }
});

// Only one state check runs at a time, including checks triggered by retries.
let stateInFlight = null;
let consecutiveFailures = 0;
function refreshState() {
  if (!stateInFlight) stateInFlight = loadState().finally(() => { stateInFlight = null; });
  return stateInFlight;
}

async function loadState() {
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 4500);
  try {
    const res = await fetch(API_BASE + '/api/state?client=' + encodeURIComponent(browserClient),
      { cache: 'no-store', signal: controller.signal });
    if (res.status === 404) {
      els.connDot.classList.add('offline');
      els.lanChip.classList.add('offline');
      els.lanChip.textContent = '扫码链接已失效';
      els.connText.textContent = '请扫电脑上的最新二维码';
      return null;
    }
    if (!res.ok) throw new Error('status ' + res.status);
    consecutiveFailures = 0;
    const data = await res.json();
    const themeCss = data.themeCss || '';
    if (hostTheme.textContent !== themeCss) hostTheme.textContent = themeCss;
    els.connDot.classList.remove('offline');
    els.lanChip.classList.remove('offline');
    els.lanChip.textContent = '局域网直连';
    const completed = new Set(data.completedDownloads || []);
    let changed = false;
    for (const state of downloadStates.values()) {
      if (!state.done && completed.has(state.request)) {
        state.done = true;
        changed = true;
      }
    }
    if (changed) saveDownloadStates();

    const files = data.files || [];
    const texts = data.texts || [];
    const uploads = data.recentUploads || [];

    if (!initialized) {
      initialized = true;
      files.forEach(f => knownFileIds.add(f.id + ':' + f.name));
      texts.forEach(t => knownTextIds.add(t.id));
      if (!userPickedTab && files.length === 0) {
        switchTab('send', false);
      }
    } else {
      const newFiles = files.filter(f => !knownFileIds.has(f.id + ':' + f.name));
      if (newFiles.length > 0 && activeTab !== 'recv') {
        showToast(`电脑新分享了 ${newFiles.length} 个文件`);
      }
      knownFileIds = new Set(files.map(f => f.id + ':' + f.name));

      const newPcTexts = texts.filter(t => !t.fromPhone && !knownTextIds.has(t.id));
      if (newPcTexts.length > 0 && activeTab !== 'text') {
        showToast('收到电脑发来的新文字');
      }
      knownTextIds = new Set(texts.map(t => t.id));
    }

    const fSig = JSON.stringify(files.map(f => [f.id, f.name, f.size]));
    if (fSig !== lastFilesSig) {
      lastFilesSig = fSig;
      renderSharedFiles(files, data.totalSizeLabel || '0 B');
    }
    const tSig = JSON.stringify(texts.map(t => [t.id, t.text]));
    if (tSig !== lastTextsSig) {
      lastTextsSig = tSig;
      renderTexts(texts);
    }
    const uSig = JSON.stringify([data.uploaded, uploads.map(u => [u.name, u.createdAtMs])]);
    if (uSig !== lastUploadsSig) {
      lastUploadsSig = uSig;
      renderServerUploads(uploads, data.uploaded);
    }
    updateDownloadButtons();
    return data;
  } catch (_) {
    if (++consecutiveFailures >= 2) {
      els.connDot.classList.add('offline');
      els.lanChip.classList.add('offline');
      els.lanChip.textContent = '正在重连…';
    }
    return null;
  } finally {
    clearTimeout(timeout);
  }
}

els.btnRefresh.addEventListener('click', async () => {
  const data = await refreshState();
  if (data) showToast('已刷新');
});

refreshState();
setInterval(() => { if (!document.hidden) refreshState(); }, 2000);
document.addEventListener('visibilitychange', () => { if (!document.hidden) refreshState(); });
window.addEventListener('online', refreshState);
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Default)]
    struct DownloadEvents(Mutex<Vec<(&'static str, String, u64)>>);

    impl WebDropCallbacks for DownloadEvents {
        fn on_download_served(&self, _: String, _: u64, _: usize) {}
        fn on_download_started(&self, id: &str, _: &str, bytes: u64, _: usize) {
            self.0.lock().unwrap().push(("start", id.into(), bytes));
        }
        fn on_download_progress(&self, id: &str, _: &str, bytes: u64, _: usize) {
            self.0.lock().unwrap().push(("bytes", id.into(), bytes));
        }
        fn on_download_finished(&self, id: &str, _: &str, result: Result<(u64, usize), &str>) {
            let (bytes, _) = result.expect("fixture download completed");
            self.0.lock().unwrap().push(("finish", id.into(), bytes));
        }
    }

    async fn http_get(port: u16, path: &str, extra_headers: &str) -> (u16, String, Vec<u8>) {
        let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{extra_headers}Connection: close\r\n\r\n"
        );
        sock.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        sock.read_to_end(&mut raw).await.unwrap();
        let split = raw
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("http headers");
        let head = String::from_utf8_lossy(&raw[..split]).to_string();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let body = raw[split + 4..].to_vec();
        (status, head, body)
    }

    fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let pos = data.windows(2).position(|w| w == b"\r\n").unwrap();
            let len = usize::from_str_radix(std::str::from_utf8(&data[..pos]).unwrap().trim(), 16)
                .unwrap();
            data = &data[pos + 2..];
            if len == 0 {
                break;
            }
            out.extend_from_slice(&data[..len]);
            data = &data[len + 2..];
        }
        out
    }

    #[tokio::test]
    async fn webdrop_streaming_range_zip_folder_and_text_drop() {
        let base = std::env::temp_dir().join(format!("fm-wd-test-{}", Uuid::new_v4().simple()));
        let dir = base.join("folder");
        let recv = base.join("recv");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&recv).unwrap();
        let f1 = base.join("alpha.txt");
        let f2 = dir.join("nested.txt");
        std::fs::write(&f1, b"0123456789ABCDEF").unwrap();
        std::fs::write(&f2, b"Hello Nested Folder!").unwrap();

        let mut desktop_theme = ThemeSnapshot::new(Skin::Forest, 1);
        desktop_theme.accent = 0x6da9c4;
        let theme = Arc::new(RwLock::new(theme_css(&desktop_theme)));
        let downloaded = Arc::new(DownloadEvents::default());
        let wd = start_prepared_web_drop(
            Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
            "Test-PC".into(),
            prepare_shared_files(vec![f1.clone(), dir.clone()]).await.unwrap(),
            recv,
            downloaded.clone(),
            theme.clone(),
            WebDropEndpoint::new(0),
        )
        .await
        .expect("start webdrop");

        let parsed = Url::parse(&wd.url).unwrap();
        let port = parsed.port().unwrap();
        let prefix = parsed.path().to_owned();

        // 1. HTML loads cleanly with host alias & token interpolated
        let (st, _, html_bytes) = http_get(port, &prefix, "").await;
        assert_eq!(st, 200);
        let html = String::from_utf8(html_bytes).unwrap();
        assert!(html.contains("Test-PC"));
        assert!(html.contains(&wd.token));
        assert!(!html.contains("__HOST_ALIAS__"));
        assert!(html.contains("color-scheme:dark;"));
        assert!(html.contains("--accent:#6da9c4;"));

        // Mutating the desktop palette updates the existing session.
        desktop_theme.skin = Skin::Light;
        desktop_theme.accent = 0x123456;
        *theme.write().unwrap() = theme_css(&desktop_theme);

        // 2. Folder expansion + state API returns both files
        let (st, _, state_bytes) = http_get(port, &format!("{prefix}/api/state"), "").await;
        assert_eq!(st, 200);
        let state_json: serde_json::Value = serde_json::from_slice(&state_bytes).unwrap();
        let css = state_json["themeCss"].as_str().unwrap();
        assert!(css.contains("color-scheme:light;"));
        assert!(css.contains("--accent:#123456;"));
        let files = state_json["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["name"], "alpha.txt");
        assert_eq!(files[1]["name"], "folder/nested.txt");

        // 3. Streaming range download works (206 Partial Content)
        let first_id = files[0]["id"].as_str().unwrap();
        let second_id = files[1]["id"].as_str().unwrap();
        let (st, head, body) =
            http_get(port, &format!("{prefix}/file/{first_id}"), "Range: bytes=4-9\r\n").await;
        assert_eq!(st, 206);
        assert!(head.contains("Content-Range: bytes 4-9/16"));
        assert_eq!(body, b"456789");
        assert_eq!(wd.snapshot().downloaded_count, 0);

        let client = "0123456789abcdef0123456789abcdef";
        let download = format!("{client}.{}", "a".repeat(32));
        let state_path = format!("{prefix}/api/state?client={client}");
        let attachment = format!("{prefix}/file/{first_id}?download={download}");
        let (st, _, _) = http_get(port, &attachment, "Range: bytes=0-7\r\n").await;
        assert_eq!(st, 206);
        assert_eq!(wd.snapshot().downloaded_count, 0);
        let (_, _, reply) = http_get(port, &state_path, "").await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["completedDownloads"],
            serde_json::json!([]));
        let (st, _, _) = http_get(port, &attachment, "Range: bytes=8-\r\n").await;
        assert_eq!(st, 206);
        assert_eq!(wd.snapshot().downloaded_count, 1);
        let (_, _, reply) = http_get(port, &state_path, "").await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["completedDownloads"],
            serde_json::json!([download]));
        let (_, _, reply) = http_get(port, &format!("{prefix}/api/state?client={}", "b".repeat(32)), "").await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["completedDownloads"],
            serde_json::json!([]));

        // 4. Inline preview endpoint sets Content-Disposition: inline
        let (st, head, body) = http_get(port, &format!("{prefix}/preview/{second_id}"), "").await;
        assert_eq!(st, 200);
        assert!(head.contains("Content-Disposition: inline"));
        assert_eq!(body, b"Hello Nested Folder!");

        assert!(downloaded.0.lock().unwrap().is_empty(), "preview and split ranges do not post full-stream progress");
        let (status, _, body) = http_get(port, &format!("{prefix}/file/{first_id}"), "").await;
        assert_eq!(status, 200);
        assert_eq!(body, b"0123456789ABCDEF");
        let events = std::mem::take(&mut *downloaded.0.lock().unwrap());
        assert_eq!(events.iter().map(|event| (event.0, event.2)).collect::<Vec<_>>(),
            [("start", 16), ("bytes", 16), ("finish", 16)]);
        assert!(events.iter().all(|event| event.1 == events[0].1));

        // 5. Streaming Stored ZIP archive contains valid PKZIP signatures + EOCD
        let (st, head, raw_zip) = http_get(port, &format!("{prefix}/download-all.zip"), "").await;
        assert_eq!(st, 200);
        assert!(head.contains("application/zip"));
        let zip_bytes = decode_chunked(&raw_zip);
        assert_eq!(&zip_bytes[0..4], &0x0403_4b50u32.to_le_bytes()); // local file header
        let eocd_pos = zip_bytes
            .windows(4)
            .rposition(|w| w == 0x0605_4b50u32.to_le_bytes())
            .expect("EOCD signature");
        let entry_count =
            u16::from_le_bytes([zip_bytes[eocd_pos + 10], zip_bytes[eocd_pos + 11]]);
        assert_eq!(entry_count, 2);

        let events = std::mem::take(&mut *downloaded.0.lock().unwrap());
        assert_eq!(events.first().map(|event| event.0), Some("start"));
        assert_eq!(events.last().map(|event| event.0), Some("finish"));
        assert_eq!(events.iter().filter(|event| event.0 == "bytes").map(|event| event.2).sum::<u64>(),
            events[0].2);
        assert!(events.iter().all(|event| event.1 == events[0].1));

        // 6. Bidirectional text drop (PC push + Phone POST + DELETE)
        let (pc_txt, snap) = wd.push_text("https://filesmate.dev".into(), false).unwrap();
        assert_eq!(snap.shared_texts.len(), 1);
        assert!(!pc_txt.from_phone);

        let mut sock = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let body_json = r#"{"text":"来自手机的验证码 849201"}"#;
        let post = format!(
            "POST {prefix}/api/text HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_json}",
            body_json.len()
        );
        sock.write_all(post.as_bytes()).await.unwrap();
        let mut post_resp = Vec::new();
        sock.read_to_end(&mut post_resp).await.unwrap();
        assert!(String::from_utf8_lossy(&post_resp).starts_with("HTTP/1.1 200"));
        assert_eq!(wd.snapshot().shared_texts.len(), 2);
        assert!(wd.snapshot().shared_texts[0].from_phone);

        // 7. Live in-place replace_shared_files updates file list without changing URL/token
        let old_url = wd.url.clone();
        let snap2 = wd.replace_shared_files(vec![f1.clone()]).unwrap();
        assert_eq!(snap2.url, old_url);
        assert_eq!(snap2.shared_files.len(), 1);
        assert_eq!(snap2.shared_files[0].id, first_id);

        // A repeated upload request reconciles the saved receipt instead of saving a duplicate.
        let upload = format!("{client}.{}", "c".repeat(32));
        let request = format!("POST {prefix}/upload?name=phone.txt&upload={upload}&size=5 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
        for _ in 0..2 {
            let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            socket.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            socket.read_to_end(&mut response).await.unwrap();
            assert!(response.starts_with(b"HTTP/1.1 200"));
        }
        let snap = wd.snapshot();
        assert_eq!(snap.uploaded_count, 1);
        assert_eq!(std::fs::read(snap.upload_target_dir.join("phone.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read_dir(&snap.upload_target_dir).unwrap().count(), 1);

        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let short_upload = format!("POST {prefix}/upload?name=short.txt&size=6 HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n0\r\n\r\n");
        socket.write_all(short_upload.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        socket.read_to_end(&mut response).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 400"));
        assert_eq!(wd.snapshot().uploaded_count, 1);
        assert_eq!(std::fs::read_dir(&snap.upload_target_dir).unwrap().count(), 1);
        let (_, _, reply) = http_get(port, &state_path, "").await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["recentUploads"][0]["request"],
            serde_json::json!(upload));

        // An empty browser request for a non-empty file must leave a correlated failure.
        let failed = format!("{client}.{}", "f".repeat(32));
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let empty = format!("POST {prefix}/upload?name=document.zip&upload={failed}&size=512 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        socket.write_all(empty.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        socket.read_to_end(&mut response).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 400"));
        assert!(!snap.upload_target_dir.join("document.zip").exists());
        let (_, _, reply) = http_get(port, &state_path, "").await;
        let reply: serde_json::Value = serde_json::from_slice(&reply).unwrap();
        assert_eq!(reply["failedUploads"][0]["request"], serde_json::json!(failed));
        assert_eq!(reply["activeUploads"], serde_json::json!([]));
        let (_, _, reply) = http_get(port, &format!("{prefix}/api/state?client={}", "b".repeat(32)), "").await;
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&reply).unwrap()["failedUploads"], serde_json::json!([]));

        drop(wd);
        let _ = std::fs::remove_dir_all(&base);
    }
}
