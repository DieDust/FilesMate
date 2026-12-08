//! Zero-install Browser QR Web Drop (bidirectional LAN download + mobile browser upload).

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
        Arc,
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
    shared: Vec<SharedFileItem>,
    uploaded: Arc<AtomicUsize>,
    downloaded: Arc<AtomicUsize>,
    stop_tx: Option<oneshot::Sender<()>>,
}

impl ActiveWebDrop {
    pub fn snapshot(&self) -> WebDropSessionSnapshot {
        WebDropSessionSnapshot {
            active: true,
            url: self.url.clone(),
            token: self.token.clone(),
            shared_files: self
                .shared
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

    let mut shared = Vec::new();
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
        shared.push(SharedFileItem {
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
    shared: Vec<SharedFileItem>,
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
                &[],
                html.as_bytes(),
            )
            .await
        }
        ("GET", sub) if sub.starts_with("/file/") => {
            let id = &sub["/file/".len()..];
            if let Some(item) = state.shared.iter().find(|f| f.id == id) {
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
        Err(e) => return write_text(stream, StatusCode::BAD_REQUEST, &format!("非法文件名: {e}")).await,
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
    state
        .callbacks
        .on_upload_received(final_name.clone(), total_written, state.upload_target_dir.clone());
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
    let mut rows = String::new();
    for item in &state.shared {
        let name = escape_html(&item.name);
        let size = format_bytes(item.size);
        rows.push_str(&format!(
            r#"<div class="row"><div class="meta"><div class="name">{name}</div><div class="size">{size}</div></div><a class="btn" href="/s/{}/file/{}">下载</a></div>"#,
            state.token, item.id
        ));
    }
    if rows.is_empty() {
        rows.push_str(r#"<div class="empty">当前未附带分享文件，你可以直接向这台电脑上传文件或照片。</div>"#);
    }
    let alias = escape_html(&state.host_alias);
    let token = &state.token;
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1"/>
<title>FilesMate 网页快传 · {alias}</title>
<style>
:root{{--bg:#eef3fb;--card:rgba(255,255,255,0.82);--text:#132033;--muted:#5b6b82;--accent:#2563eb;--border:rgba(19,32,51,0.1);}}
@media(prefers-color-scheme:dark){{:root{{--bg:#0f172a;--card:rgba(30,41,59,0.82);--text:#f1f5f9;--muted:#94a3b8;--accent:#3b82f6;--border:rgba(255,255,255,0.1);}}}}
*{{box-sizing:border-box;}}
body{{margin:0;min-height:100vh;padding:24px 16px;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;background:radial-gradient(circle at top right,rgba(37,99,235,0.18),transparent 45%),var(--bg);color:var(--text);display:flex;justify-content:center;}}
.wrap{{width:100%;max-width:560px;display:flex;flex-direction:column;gap:16px;}}
.card{{background:var(--card);backdrop-filter:blur(18px);border:1px solid var(--border);border-radius:16px;padding:18px;box-shadow:0 12px 32px rgba(15,23,42,0.08);}}
h1{{margin:0 0 4px;font-size:20px;}} .sub{{font-size:13px;color:var(--muted);}}
.row{{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:10px 0;border-bottom:1px solid var(--border);}}
.row:last-child{{border-bottom:none;}}
.meta{{min-width:0;}} .name{{font-weight:600;word-break:break-all;}} .size{{font-size:12px;color:var(--muted);margin-top:2px;}}
.btn{{flex:none;background:var(--accent);color:#fff;text-decoration:none;border:none;border-radius:10px;padding:8px 14px;font-size:13px;font-weight:600;cursor:pointer;}}
.drop{{border:2px dashed var(--accent);border-radius:14px;padding:24px 16px;text-align:center;cursor:pointer;background:rgba(37,99,235,0.05);}}
.empty{{font-size:13px;color:var(--muted);padding:6px 0;}}
#log{{margin-top:10px;font-size:13px;color:var(--muted);display:flex;flex-direction:column;gap:6px;}}
</style>
</head>
<body>
<div class="wrap">
  <div class="card">
    <h1>FilesMate 局域网快传</h1>
    <div class="sub">已连接到 <b>{alias}</b> · 免装软件双向收发</div>
  </div>
  <div class="card">
    <div style="font-weight:600;margin-bottom:8px;">下载电脑分享的文件</div>
    {rows}
  </div>
  <div class="card">
    <div style="font-weight:600;margin-bottom:10px;">发送文件 / 照片到这台电脑</div>
    <label class="drop" for="picker">
      <div style="font-weight:600;margin-bottom:4px;">点击选择文件或拖拽到此处</div>
      <div class="sub">支持一次选择多个原图、视频或文档</div>
      <input id="picker" type="file" multiple style="display:none;"/>
    </label>
    <div id="log"></div>
  </div>
</div>
<script>
const picker = document.getElementById('picker');
const log = document.getElementById('log');
async function uploadFiles(files) {{
  for (const file of files) {{
    const row = document.createElement('div');
    row.textContent = '正在发送 ' + file.name + ' ...';
    log.prepend(row);
    try {{
      const res = await fetch('/s/{token}/upload?name=' + encodeURIComponent(file.name), {{
        method: 'POST',
        body: file
      }});
      row.textContent = res.ok ? ('✓ 已发送到电脑：' + file.name) : ('✗ 失败：' + await res.text());
    }} catch (err) {{
      row.textContent = '✗ 网络错误：' + err;
    }}
  }}
}}
picker.addEventListener('change', e => uploadFiles(e.target.files));
</script>
</body>
</html>"#
    )
}
