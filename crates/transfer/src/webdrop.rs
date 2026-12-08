//! Zero-install Browser QR Web Drop (bidirectional LAN download + mobile browser upload).
//! Mobile-first clean UI with real XHR progress bars, live speed, file-type badges, and
//! automatic live polling (`GET /s/{token}/api/files`) without re-scanning the QR code.

use crate::{
    http_srv::{self, ParsedRequestHead},
    sanitize::{detect_lan_ipv4, unique_destination_path, validate_single_name},
    types::{IncomingFilePreview, WebDropSessionSnapshot, format_bytes},
};
use http::StatusCode;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};
use url::Url;
use uuid::Uuid;

#[derive(Clone)]
struct SharedFileItem {
    id: String,
    name: String,
    path: PathBuf,
    size: u64,
    mime: String,
}

pub trait WebDropCallbacks: Send + Sync + 'static {
    fn on_upload_received(&self, file_name: String, bytes: u64, dest_dir: PathBuf);
    fn on_download_served(&self, file_name: String);
}

pub struct ActiveWebDrop {
    pub url: String,
    pub token: String,
    pub upload_target_dir: PathBuf,
    shared: Arc<RwLock<Vec<SharedFileItem>>>,
    uploaded: Arc<AtomicUsize>,
    downloaded: Arc<AtomicUsize>,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl ActiveWebDrop {
    pub fn snapshot(&self) -> WebDropSessionSnapshot {
        let shared = self
            .shared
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
            upload_target_dir: self.upload_target_dir.clone(),
            uploaded_count: self.uploaded.load(Ordering::Relaxed),
            downloaded_count: self.downloaded.load(Ordering::Relaxed),
        }
    }

    /// Replace the shared downloadable file list in-place without restarting the HTTP listener
    /// or changing the session URL / QR code. Mobile clients pick up changes automatically.
    pub fn replace_shared_files(&self, files: Vec<PathBuf>) -> Result<WebDropSessionSnapshot, String> {
        let mut next = Vec::new();
        for (idx, p) in files.into_iter().enumerate() {
            if !p.is_file() {
                continue;
            }
            let meta = std::fs::metadata(&p).map_err(|e| format!("读取文件失败: {e}"))?;
            let name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_owned();
            next.push(SharedFileItem {
                id: format!("{idx}"),
                mime: crate::localsend::guess_mime(&name),
                name,
                path: p,
                size: meta.len(),
            });
        }
        if let Ok(mut guard) = self.shared.write() {
            *guard = next;
        }
        Ok(self.snapshot())
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ActiveWebDrop {
    fn drop(&mut self) {
        self.stop();
    }
}

pub async fn start_web_drop(
    bind_ip: Option<IpAddr>,
    host_alias: String,
    files: Vec<PathBuf>,
    upload_target_dir: PathBuf,
    callbacks: Arc<dyn WebDropCallbacks>,
) -> Result<ActiveWebDrop, String> {
    tokio::fs::create_dir_all(&upload_target_dir)
        .await
        .map_err(|e| format!("无法准备上传接收目录: {e}"))?;

    let mut shared_vec = Vec::new();
    for (idx, p) in files.into_iter().enumerate() {
        if !p.is_file() {
            continue;
        }
        let meta = std::fs::metadata(&p).map_err(|e| format!("读取文件失败: {e}"))?;
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_owned();
        shared_vec.push(SharedFileItem {
            id: format!("{idx}"),
            mime: crate::localsend::guess_mime(&name),
            name,
            path: p,
            size: meta.len(),
        });
    }

    let listen_ip = bind_ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let listener = TcpListener::bind(SocketAddr::new(listen_ip, 0))
        .await
        .map_err(|e| format!("启动网页快传服务失败: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let display_ip = match bind_ip {
        Some(ip) if !ip.is_unspecified() => ip.to_string(),
        _ => detect_lan_ipv4().to_string(),
    };

    let token = Uuid::new_v4().simple().to_string()[..10].to_owned();
    let url = format!("http://{display_ip}:{port}/s/{token}");

    let shared = Arc::new(RwLock::new(shared_vec));
    let uploaded = Arc::new(AtomicUsize::new(0));
    let downloaded = Arc::new(AtomicUsize::new(0));
    let (stop_tx, mut stop_rx) = oneshot::channel();

    let state = Arc::new(WebDropState {
        host_alias,
        token: token.clone(),
        shared: shared.clone(),
        upload_target_dir: upload_target_dir.clone(),
        uploaded: uploaded.clone(),
        downloaded: downloaded.clone(),
        callbacks,
    });

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break; };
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
        uploaded,
        downloaded,
        stop_tx: Some(stop_tx),
    })
}

struct WebDropState {
    host_alias: String,
    token: String,
    shared: Arc<RwLock<Vec<SharedFileItem>>>,
    upload_target_dir: PathBuf,
    uploaded: Arc<AtomicUsize>,
    downloaded: Arc<AtomicUsize>,
    callbacks: Arc<dyn WebDropCallbacks>,
}

async fn handle_webdrop_conn<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    state: Arc<WebDropState>,
) -> Result<(), String> {
    let Some(head) = http_srv::read_request_head(stream).await? else {
        return Ok(());
    };
    let prefix = format!("/s/{}", state.token);
    if !head.path.starts_with(&prefix) {
        return write_text(stream, StatusCode::NOT_FOUND, "Invalid session link").await;
    }
    let tail = &head.path[prefix.len()..];

    match (head.method.as_str(), tail) {
        ("GET", "" | "/") => {
            let html = render_webdrop_html(&state);
            http_srv::write_response(
                stream,
                StatusCode::OK,
                "text/html; charset=utf-8",
                &[("Cache-Control", "no-store")],
                html.as_bytes(),
            )
            .await
        }
        ("GET", "/api/files") => {
            let items: Vec<serde_json::Value> = state
                .shared
                .read()
                .map(|g| {
                    g.iter()
                        .map(|f| {
                            serde_json::json!({
                                "id": f.id,
                                "name": f.name,
                                "size": f.size,
                                "sizeLabel": format_bytes(f.size),
                                "mime": f.mime,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let payload = serde_json::json!({
                "host": state.host_alias,
                "files": items,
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
        ("GET", sub) if sub.starts_with("/file/") => {
            let id = &sub["/file/".len()..];
            let found = state
                .shared
                .read()
                .ok()
                .and_then(|g| g.iter().find(|f| f.id == id).cloned());
            if let Some(item) = found {
                match tokio::fs::read(&item.path).await {
                    Ok(data) => {
                        state.downloaded.fetch_add(1, Ordering::Relaxed);
                        state.callbacks.on_download_served(item.name.clone());
                        let encoded = percent_encoding::utf8_percent_encode(
                            &item.name,
                            percent_encoding::NON_ALPHANUMERIC,
                        )
                        .to_string();
                        let disp = format!("attachment; filename*=UTF-8''{encoded}");
                        http_srv::write_response(
                            stream,
                            StatusCode::OK,
                            &item.mime,
                            &[("Content-Disposition", &disp)],
                            &data,
                        )
                        .await
                    }
                    Err(e) => {
                        write_text(
                            stream,
                            StatusCode::INTERNAL_SERVER_ERROR,
                            &format!("Read failed: {e}"),
                        )
                        .await
                    }
                }
            } else {
                write_text(stream, StatusCode::NOT_FOUND, "File not found").await
            }
        }
        ("POST", "/upload") => handle_web_upload(stream, &head, state).await,
        _ => write_text(stream, StatusCode::NOT_FOUND, "Not Found").await,
    }
}

async fn handle_web_upload<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    state: Arc<WebDropState>,
) -> Result<(), String> {
    let raw_name = Url::parse(&format!("http://localhost/?{}", head.query))
        .ok()
        .and_then(|u| {
            u.query_pairs()
                .find(|(k, _)| k == "name")
                .map(|(_, v)| v.into_owned())
        })
        .unwrap_or_else(|| "upload.bin".to_owned());

    let clean_name = match validate_single_name(&raw_name) {
        Ok(n) => n,
        Err(e) => {
            return write_text(stream, StatusCode::BAD_REQUEST, &format!("非法文件名: {e}")).await;
        }
    };
    let final_path = match unique_destination_path(&state.upload_target_dir, Path::new(&clean_name)) {
        Ok(p) => p,
        Err(e) => return write_text(stream, StatusCode::INTERNAL_SERVER_ERROR, &e).await,
    };
    let part_path = state
        .upload_target_dir
        .join(format!(".fm-webdrop-{}.part", Uuid::new_v4().simple()));

    let out = match File::create(&part_path).await {
        Ok(f) => Arc::new(tokio::sync::Mutex::new(f)),
        Err(e) => {
            return write_text(
                stream,
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("创建文件失败: {e}"),
            )
            .await;
        }
    };
    let written = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stream_res = http_srv::stream_body_async(stream, head, |chunk| {
        let out = out.clone();
        let written = written.clone();
        async move {
            let mut f = out.lock().await;
            f.write_all(&chunk)
                .await
                .map_err(|e| format!("写入失败: {e}"))?;
            written.fetch_add(chunk.len() as u64, Ordering::Relaxed);
            Ok(())
        }
    })
    .await;

    if let Err(e) = stream_res {
        drop(out);
        let _ = tokio::fs::remove_file(&part_path).await;
        return write_text(stream, StatusCode::BAD_REQUEST, &format!("上传中断: {e}")).await;
    }
    {
        let mut f = out.lock().await;
        let _ = f.flush().await;
    }
    drop(out);
    if let Err(e) = tokio::fs::rename(&part_path, &final_path).await {
        let _ = tokio::fs::remove_file(&part_path).await;
        return write_text(
            stream,
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("保存失败: {e}"),
        )
        .await;
    }

    let final_name = final_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or(clean_name);
    let total_written = written.load(Ordering::Relaxed);
    state.uploaded.fetch_add(1, Ordering::Relaxed);
    state.callbacks.on_upload_received(
        final_name.clone(),
        total_written,
        state.upload_target_dir.clone(),
    );
    write_text(stream, StatusCode::OK, &format!("OK: {final_name}")).await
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

fn render_webdrop_html(state: &WebDropState) -> String {
    let alias = escape_html(&state.host_alias);
    let token = &state.token;
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover"/>
<title>FilesMate 快传 · {alias}</title>
<style>
:root{{
  --bg:#f4f7f6;
  --surface:#ffffff;
  --surface-soft:#f7faf9;
  --text:#10221d;
  --muted:#5c706a;
  --accent:#0f9d76;
  --accent-soft:rgba(15,157,118,.11);
  --border:rgba(16,34,29,.09);
  --danger:#dc2626;
  --shadow:0 8px 28px rgba(16,34,29,.06);
}}
@media(prefers-color-scheme:dark){{
  :root{{
    --bg:#111615;
    --surface:#18201e;
    --surface-soft:#1e2825;
    --text:#edf5f2;
    --muted:#91a59e;
    --accent:#2ec49b;
    --accent-soft:rgba(46,196,155,.14);
    --border:rgba(255,255,255,.09);
    --danger:#f87171;
    --shadow:0 10px 30px rgba(0,0,0,.35);
  }}
}}
*{{box-sizing:border-box;-webkit-tap-highlight-color:transparent;}}
body{{
  margin:0;
  min-height:100vh;
  padding:max(16px,env(safe-area-inset-top)) 14px max(24px,env(safe-area-inset-bottom));
  font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text","Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;
  background:radial-gradient(900px 420px at 85% -10%,var(--accent-soft),transparent 60%),var(--bg);
  color:var(--text);
  display:flex;
  justify-content:center;
}}
.app{{width:100%;max-width:520px;display:flex;flex-direction:column;gap:14px;}}
.topbar{{
  display:flex;align-items:center;justify-content:space-between;gap:10px;
  padding:14px 16px;border-radius:16px;
  background:var(--surface);border:1px solid var(--border);box-shadow:var(--shadow);
}}
.brand{{display:flex;align-items:center;gap:11px;min-width:0;}}
.logo{{
  width:36px;height:36px;border-radius:11px;flex:none;
  background:var(--accent-soft);color:var(--accent);
  display:flex;align-items:center;justify-content:center;
}}
.title{{font-size:16px;font-weight:700;letter-spacing:-.01em;}}
.sub{{font-size:12px;color:var(--muted);margin-top:2px;display:flex;align-items:center;gap:6px;}}
.dot{{width:7px;height:7px;border-radius:50%;background:var(--accent);flex:none;}}
.pill-badge{{
  flex:none;font-size:11px;font-weight:600;color:var(--accent);
  background:var(--accent-soft);padding:5px 10px;border-radius:999px;
}}
.card{{
  background:var(--surface);border:1px solid var(--border);
  border-radius:16px;padding:16px;box-shadow:var(--shadow);
  display:flex;flex-direction:column;gap:12px;
}}
.card-head{{display:flex;align-items:center;justify-content:space-between;gap:8px;}}
.card-title{{font-size:14px;font-weight:650;}}
.ghost-btn{{
  border:1px solid var(--border);background:var(--surface-soft);color:var(--text);
  border-radius:9px;padding:5px 10px;font-size:12px;font-weight:500;cursor:pointer;
}}
.ghost-btn:active{{transform:scale(.97);}}
.dropzone{{
  border:1.5px dashed var(--accent);border-radius:14px;
  padding:20px 14px;text-align:center;cursor:pointer;
  background:var(--accent-soft);transition:background .15s,transform .12s;
  display:flex;flex-direction:column;align-items:center;gap:8px;
}}
.dropzone.over{{background:rgba(15,157,118,.2);transform:scale(.99);}}
.drop-icon{{
  width:42px;height:42px;border-radius:12px;background:var(--surface);
  color:var(--accent);display:flex;align-items:center;justify-content:center;
  box-shadow:0 4px 12px rgba(0,0,0,.06);
}}
.drop-main{{font-size:14px;font-weight:600;}}
.drop-hint{{font-size:12px;color:var(--muted);}}
.pick-row{{display:flex;gap:8px;width:100%;margin-top:4px;}}
.pick-btn{{
  flex:1;height:40px;border-radius:11px;border:none;cursor:pointer;
  font-size:13px;font-weight:600;display:flex;align-items:center;justify-content:center;gap:6px;
}}
.pick-primary{{background:var(--accent);color:#fff;}}
.pick-secondary{{background:var(--surface-soft);color:var(--text);border:1px solid var(--border);}}
.pick-btn:active{{opacity:.88;transform:scale(.98);}}
.list{{display:flex;flex-direction:column;gap:8px;}}
.item{{
  display:flex;align-items:center;gap:10px;padding:10px 12px;
  border-radius:12px;background:var(--surface-soft);border:1px solid var(--border);
}}
.fbadge{{
  width:34px;height:34px;border-radius:9px;flex:none;
  display:flex;align-items:center;justify-content:center;
  font-size:11px;font-weight:700;letter-spacing:.02em;
}}
.meta{{flex:1;min-width:0;}}
.fname{{font-size:13px;font-weight:600;word-break:break-all;line-height:1.35;}}
.fsub{{font-size:11.5px;color:var(--muted);margin-top:2px;}}
.dl-btn{{
  flex:none;background:var(--accent);color:#fff;text-decoration:none;
  border-radius:9px;padding:7px 13px;font-size:12.5px;font-weight:600;
}}
.dl-btn:active{{opacity:.85;}}
.pbar{{width:100%;height:4px;border-radius:99px;background:var(--border);overflow:hidden;margin-top:6px;}}
.pfill{{height:100%;width:0%;background:var(--accent);border-radius:99px;transition:width .12s linear;}}
.empty{{font-size:12.5px;color:var(--muted);text-align:center;padding:10px 6px;}}
.ok{{color:var(--accent);font-weight:600;}}
.err{{color:var(--danger);font-weight:600;}}
</style>
</head>
<body>
<div class="app">
  <div class="topbar">
    <div class="brand">
      <div class="logo">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12v8a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-8"/><polyline points="16 6 12 2 8 6"/><line x1="12" y1="2" x2="12" y2="15"/></svg>
      </div>
      <div style="min-width:0">
        <div class="title">FilesMate 快传</div>
        <div class="sub"><span class="dot"></span><span>已连至 <b>{alias}</b></span></div>
      </div>
    </div>
    <span class="pill-badge">局域网直连</span>
  </div>

  <div class="card">
    <div class="card-head">
      <div class="card-title">发送到电脑</div>
      <span style="font-size:11.5px;color:var(--muted)">原图原画质 · 免压缩</span>
    </div>
    <div id="dropzone" class="dropzone">
      <div class="drop-icon">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/></svg>
      </div>
      <div class="drop-main">选择照片、视频或文件上传</div>
      <div class="drop-hint">自动保存到电脑默认接收目录，支持一次多选</div>
      <div class="pick-row">
        <button type="button" class="pick-btn pick-primary" id="btn-media">相册 / 拍照</button>
        <button type="button" class="pick-btn pick-secondary" id="btn-files">选择文件</button>
      </div>
      <input id="pick-media" type="file" accept="image/*,video/*" multiple style="display:none"/>
      <input id="pick-files" type="file" multiple style="display:none"/>
    </div>
    <div id="upload-list" class="list" style="display:none"></div>
  </div>

  <div class="card">
    <div class="card-head">
      <div class="card-title">电脑分享的文件 <span id="file-count" style="color:var(--muted);font-weight:500"></span></div>
      <div style="display:flex;gap:6px">
        <button type="button" class="ghost-btn" id="btn-dl-all" style="display:none">全部下载</button>
        <button type="button" class="ghost-btn" id="btn-refresh">刷新</button>
      </div>
    </div>
    <div id="shared-list" class="list">
      <div class="empty">正在读取电脑分享的文件…</div>
    </div>
  </div>
</div>
<script>
const TOKEN = "{token}";
const dropzone = document.getElementById('dropzone');
const pickMedia = document.getElementById('pick-media');
const pickFiles = document.getElementById('pick-files');
const uploadList = document.getElementById('upload-list');
const sharedList = document.getElementById('shared-list');
const fileCount = document.getElementById('file-count');
const btnDlAll = document.getElementById('btn-dl-all');
let latestFiles = [];

document.getElementById('btn-media').addEventListener('click', e => {{ e.stopPropagation(); pickMedia.click(); }});
document.getElementById('btn-files').addEventListener('click', e => {{ e.stopPropagation(); pickFiles.click(); }});
dropzone.addEventListener('click', () => pickFiles.click());
dropzone.addEventListener('dragover', e => {{ e.preventDefault(); dropzone.classList.add('over'); }});
dropzone.addEventListener('dragleave', () => dropzone.classList.remove('over'));
dropzone.addEventListener('drop', e => {{
  e.preventDefault();
  dropzone.classList.remove('over');
  if (e.dataTransfer && e.dataTransfer.files.length) uploadBatch(e.dataTransfer.files);
}});
pickMedia.addEventListener('change', e => {{ uploadBatch(e.target.files); e.target.value = ''; }});
pickFiles.addEventListener('change', e => {{ uploadBatch(e.target.files); e.target.value = ''; }});

function fmtBytes(n) {{
  if (n < 1024) return n + ' B';
  if (n < 1048576) return (n / 1024).toFixed(1) + ' KB';
  if (n < 1073741824) return (n / 1048576).toFixed(1) + ' MB';
  return (n / 1073741824).toFixed(2) + ' GB';
}}

function extBadge(name) {{
  const m = /\.([^.]+)$/.exec(name || '');
  const ext = (m ? m[1] : 'FILE').toUpperCase().slice(0, 4);
  if (/^(PNG|JPG|JPEG|GIF|WEBP|HEIC|AVIF|BMP|SVG)$/.test(ext)) return {{ t: ext, bg: 'rgba(16,185,129,.15)', fg: '#10b981' }};
  if (/^(MP4|MOV|MKV|AVI|WEBM)$/.test(ext)) return {{ t: ext, bg: 'rgba(139,92,246,.15)', fg: '#8b5cf6' }};
  if (/^(MP3|FLAC|WAV|AAC|M4A)$/.test(ext)) return {{ t: ext, bg: 'rgba(236,72,153,.15)', fg: '#ec4899' }};
  if (/^(ZIP|RAR|7Z|TAR|GZ)$/.test(ext)) return {{ t: ext, bg: 'rgba(245,158,11,.16)', fg: '#d97706' }};
  if (/^(PDF|DOC|DOCX|XLS|XLSX|PPT|PPTX)$/.test(ext)) return {{ t: ext, bg: 'rgba(59,130,246,.15)', fg: '#2563eb' }};
  return {{ t: ext, bg: 'var(--accent-soft)', fg: 'var(--accent)' }};
}}

function esc(s) {{
  return String(s).replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;');
}}

function sendOne(file) {{
  return new Promise(resolve => {{
    uploadList.style.display = 'flex';
    const b = extBadge(file.name);
    const el = document.createElement('div');
    el.className = 'item';
    el.innerHTML = `<div class="fbadge" style="background:${{b.bg}};color:${{b.fg}}">${{esc(b.t)}}</div>`
      + `<div class="meta"><div class="fname">${{esc(file.name)}}</div>`
      + `<div class="fsub">准备发送 · ${{fmtBytes(file.size)}}</div>`
      + `<div class="pbar"><div class="pfill"></div></div></div>`;
    uploadList.prepend(el);
    const sub = el.querySelector('.fsub');
    const fill = el.querySelector('.pfill');
    const startAt = performance.now();
    const xhr = new XMLHttpRequest();
    xhr.open('POST', `/s/${{TOKEN}}/upload?name=${{encodeURIComponent(file.name)}}`);
    xhr.upload.onprogress = ev => {{
      if (!ev.lengthComputable) return;
      const pct = Math.min(100, Math.round(ev.loaded * 100 / Math.max(1, ev.total)));
      const sec = Math.max(0.05, (performance.now() - startAt) / 1000);
      const bps = ev.loaded / sec;
      fill.style.width = pct + '%';
      sub.textContent = `${{pct}}% · ${{fmtBytes(bps)}}/s · ${{fmtBytes(ev.loaded)}} / ${{fmtBytes(ev.total)}}`;
    }};
    xhr.onload = () => {{
      if (xhr.status >= 200 && xhr.status < 300) {{
        fill.style.width = '100%';
        sub.innerHTML = `<span class="ok">✓ 已保存到电脑</span> · ${{fmtBytes(file.size)}}`;
      }} else {{
        sub.innerHTML = `<span class="err">✗ 发送失败</span> · ${{esc(xhr.responseText || xhr.status)}}`;
      }}
      resolve();
    }};
    xhr.onerror = () => {{
      sub.innerHTML = `<span class="err">✗ 连接断开，请确认在同一 Wi-Fi</span>`;
      resolve();
    }};
    xhr.send(file);
  }});
}}

async function uploadBatch(list) {{
  for (const file of Array.from(list || [])) {{
    await sendOne(file);
  }}
}}

async function refreshShared() {{
  try {{
    const res = await fetch(`/s/${{TOKEN}}/api/files`, {{ cache: 'no-store' }});
    if (!res.ok) return;
    const data = await res.json();
    latestFiles = data.files || [];
    fileCount.textContent = latestFiles.length ? `(${{latestFiles.length}})` : '';
    btnDlAll.style.display = latestFiles.length > 1 ? 'inline-block' : 'none';
    if (!latestFiles.length) {{
      sharedList.innerHTML = '<div class="empty">电脑暂未添加分享文件；在电脑「扫码」页拖入文件后此处会自动出现。</div>';
      return;
    }}
    sharedList.innerHTML = latestFiles.map(f => {{
      const b = extBadge(f.name);
      return `<div class="item">`
        + `<div class="fbadge" style="background:${{b.bg}};color:${{b.fg}}">${{esc(b.t)}}</div>`
        + `<div class="meta"><div class="fname">${{esc(f.name)}}</div><div class="fsub">${{esc(f.sizeLabel)}}</div></div>`
        + `<a class="dl-btn" href="/s/${{TOKEN}}/file/${{encodeURIComponent(f.id)}}" download>下载</a>`
        + `</div>`;
    }}).join('');
  }} catch (_) {{}}
}}

document.getElementById('btn-refresh').addEventListener('click', refreshShared);
btnDlAll.addEventListener('click', () => {{
  latestFiles.forEach((f, idx) => {{
    setTimeout(() => {{
      const a = document.createElement('a');
      a.href = `/s/${{TOKEN}}/file/${{encodeURIComponent(f.id)}}`;
      a.download = f.name;
      document.body.appendChild(a);
      a.click();
      a.remove();
    }}, idx * 350);
  }});
}});

refreshShared();
setInterval(refreshShared, 3000);
</script>
</body>
</html>"#
    )
}
