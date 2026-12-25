//! Native Rust WebDAV Client (HTTP / HTTPS) for NAS, Nextcloud, Alist, Synology, Dufs, etc.
//! Zero extra crate dependencies: built directly on hyper 1.x + tokio-rustls + DPAPI secrets.

use crate::{
    cert::DeviceIdentity,
    cred::unprotect_secret,
    sanitize::{unique_destination_path, validate_single_name},
    types::{RemoteEntry, WebDavEndpoint},
};
use base64::Engine as _;
use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use fm_settings::localization::tr;
use hyper_util::rt::TokioIo;
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    fs::File,
    io::AsyncWriteExt,
    net::TcpStream,
};
use tokio_rustls::TlsConnector;
use url::Url;

const PATH_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'%');

fn endpoint_url(endpoint: &WebDavEndpoint, rel_path: &str) -> Result<Url, String> {
    let base_raw = endpoint.url.trim();
    let mut base = Url::parse(base_raw).map_err(|e| format!("无效的 WebDAV 地址: {e}"))?;
    if base.scheme() == "http" && !endpoint.allow_insecure_http {
        return Err("安全提醒：当前 WebDAV 为明文 HTTP，请确认并在连接配置中允许明文 HTTP".into());
    }
    if !matches!(base.scheme(), "http" | "https") {
        return Err("WebDAV 地址必须以 https:// 或 http:// 开头".into());
    }
    let trimmed = rel_path.trim().trim_matches('/');
    if !trimmed.is_empty() {
        let mut base_path = base.path().trim_end_matches('/').to_owned();
        for seg in trimmed.split('/') {
            if seg.is_empty() || seg == "." || seg == ".." {
                continue;
            }
            base_path.push('/');
            base_path.push_str(&utf8_percent_encode(seg, PATH_ENCODE_SET).to_string());
        }
        if rel_path.ends_with('/') { base_path.push('/'); }
        base.set_path(&base_path);
    }
    Ok(base)
}

/// Build the same URL as a request, without connection credentials or tokens.
pub(crate) fn display_url(endpoint: &WebDavEndpoint, rel: &str) -> Option<String> {
    display_child(endpoint_url(endpoint, "").ok()?.as_str(), rel.trim_matches('/'))
}

pub fn display_child(base: &str, relative: &str) -> Option<String> {
    let mut url = Url::parse(base).ok()?;
    if !matches!(url.scheme(), "http" | "https") { return None; }
    url.set_password(None).ok()?;
    url.set_username("").ok()?;
    url.set_query(None);
    url.set_fragment(None);
    if !relative.is_empty() {
        url.path_segments_mut().ok()?.pop_if_empty().extend(relative.split('/'));
    }
    Some(url.into())
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn copy_includes_webdav_base_without_login_query_or_fragment() {
        let path = display_child("https://user:pass@example.org:8443/dav/My%20Files/?key=test#private", "sub/a #%.txt");
        assert_eq!(path.as_deref(), Some("https://example.org:8443/dav/My%20Files/sub/a%20%23%25.txt"));
    }
}

fn auth_header(endpoint: &WebDavEndpoint) -> Result<Option<String>, String> {
    if endpoint.username.is_empty() && endpoint.encrypted_password.is_empty() {
        return Ok(None);
    }
    let password = unprotect_secret(&endpoint.encrypted_password)?;
    let raw = format!("{}:{}", endpoint.username, password);
    Ok(Some(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
    )))
}

async fn webdav_request(
    endpoint: &WebDavEndpoint,
    method: Method,
    url: &Url,
    extra_headers: &[(&str, &str)],
    body: Bytes,
    identity: &DeviceIdentity,
) -> Result<(StatusCode, Bytes), String> {
    send_request(endpoint,method,url,extra_headers,Full::new(body),identity).await
}

async fn send_request<B>(
    endpoint: &WebDavEndpoint,
    method: Method,
    url: &Url,
    extra_headers: &[(&str, &str)],
    body: B,
    identity: &DeviceIdentity,
) -> Result<(StatusCode, Bytes), String>
where
    B: http_body::Body<Data = Bytes> + Send + Unpin + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let timeout = if method == Method::PUT {
        60 + body.size_hint().exact().ok_or("Content-Length")? / 65536
    } else {
        20
    };
    tokio::time::timeout(Duration::from_secs(timeout), async {
        let resp = open_response(endpoint, method, url, extra_headers, body, identity).await?;
        let status = resp.status();
        let bytes = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| e.to_string())?
            .to_bytes();
        Ok((status, bytes))
    })
    .await
    .map_err(|_| tr("目标响应超时，请重试").to_owned())?
}

async fn open_response<B>(
    endpoint: &WebDavEndpoint,
    method: Method,
    url: &Url,
    extra_headers: &[(&str, &str)],
    body: B,
    identity: &DeviceIdentity,
) -> Result<http::Response<hyper::body::Incoming>, String>
where
    B: http_body::Body<Data = Bytes> + Send + Unpin + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let length = body.size_hint().exact().ok_or("Content-Length")?;
    let host = url
        .host_str()
        .ok_or_else(|| "WebDAV URL 缺少主机名".to_owned())?
        .to_owned();
    let https = url.scheme() == "https";
    let port = url.port().unwrap_or(if https { 443 } else { 80 });
    let path_and_query = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let host_header = if (https && port == 443) || (!https && port == 80) {
        host.clone()
    } else {
        format!("{host}:{port}")
    };

    let mut req_b = Request::builder()
        .method(method)
        .uri(&path_and_query)
        .header(header::HOST, &host_header)
        .header(header::USER_AGENT, "FilesMate-WebDAV/1.0")
        .header(header::CONTENT_LENGTH, length);
    if let Some(auth) = auth_header(endpoint)? {
        req_b = req_b.header(header::AUTHORIZATION, auth);
    }
    for (k, v) in extra_headers {
        req_b = req_b.header(*k, *v);
    }
    let req = req_b.body(body).map_err(|e| e.to_string())?;

    let tcp = TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| format!("连接 WebDAV {host}:{port} 失败: {e}"))?;
    let _ = tcp.set_nodelay(true);

    if https {
        let tls_cfg = if endpoint.allow_self_signed_tls {
            identity.rustls_client_config_capturing(vec![b"http/1.1".to_vec()], None, None)?
        } else {
            standard_tls_client_config()?
        };
        let connector = TlsConnector::from(Arc::new(tls_cfg));
        let sni = rustls_pki_types::ServerName::try_from(host.clone())
            .map_err(|e| format!("无效 TLS 主机名: {e}"))?;
        let tls = connector
            .connect(sni, tcp)
            .await
            .map_err(|e| format!("WebDAV TLS 握手失败: {e}"))?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender.send_request(req).await.map_err(|e| e.to_string())
    } else {
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        sender.send_request(req).await.map_err(|e| e.to_string())
    }
}

fn standard_tls_client_config() -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(cfg)
}

pub async fn list_dir(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    identity: &DeviceIdentity,
) -> Result<Vec<RemoteEntry>, String> {
    let mut url = endpoint_url(endpoint, rel_path)?;
    if !url.path().ends_with('/') {
        let p = format!("{}/", url.path());
        url.set_path(&p);
    }
    let method = Method::from_bytes(b"PROPFIND").unwrap();
    let propfind_body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop>
    <d:displayname/>
    <d:getcontentlength/>
    <d:getlastmodified/>
    <d:resourcetype/>
  </d:prop>
</d:propfind>"#;
    let (status, bytes) = webdav_request(
        endpoint,
        method,
        &url,
        &[
            ("Depth", "1"),
            ("Content-Type", "application/xml; charset=utf-8"),
        ],
        Bytes::from_static(propfind_body.as_bytes()),
        identity,
    )
    .await?;

    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err("WebDAV 认证失败，请检查用户名与密码".into());
    }
    if !(status.as_u16() == 207 || status.is_success()) {
        return Err(format!("WebDAV PROPFIND 失败 (HTTP {status})"));
    }

    let xml = String::from_utf8_lossy(&bytes);
    let base_root_path = Url::parse(endpoint.url.trim())
        .map(|u| u.path().trim_end_matches('/').to_owned())
        .unwrap_or_default();
    let current_norm = url.path().trim_end_matches('/');
    let mut entries = parse_propfind_xml(&xml, &base_root_path, current_norm);
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

pub async fn mkdir(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    name: &str,
    identity: &DeviceIdentity,
) -> Result<(), String> {
    let clean = validate_single_name(name)?;
    let target_rel = if rel_path.trim().is_empty() {
        clean
    } else {
        format!("{}/{clean}", rel_path.trim().trim_matches('/'))
    };
    let url = endpoint_url(endpoint, &target_rel)?;
    let method = Method::from_bytes(b"MKCOL").unwrap();
    let (status, _) = webdav_request(endpoint, method, &url, &[], Bytes::new(), identity).await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("WebDAV 新建目录失败 (HTTP {status})"))
    }
}

pub async fn rename(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    new_name: &str,
    identity: &DeviceIdentity,
) -> Result<(), String> {
    let clean = validate_single_name(new_name)?;
    let src_url = endpoint_url(endpoint, rel_path)?;
    let parent_rel = rel_path
        .trim()
        .trim_matches('/')
        .rsplit_once('/')
        .map_or("", |(p, _)| p);
    let dst_rel = if parent_rel.is_empty() {
        clean
    } else {
        format!("{parent_rel}/{clean}")
    };
    let dst_url = endpoint_url(endpoint, &dst_rel)?;
    let method = Method::from_bytes(b"MOVE").unwrap();
    let (status, _) = webdav_request(
        endpoint,
        method,
        &src_url,
        &[("Destination", dst_url.as_str()), ("Overwrite", "F")],
        Bytes::new(),
        identity,
    )
    .await?;
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("WebDAV 重命名失败 (HTTP {status})"))
    }
}

pub async fn delete(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    identity: &DeviceIdentity,
) -> Result<(), String> {
    let url = endpoint_url(endpoint, rel_path)?;
    let (status, _) =
        webdav_request(endpoint, Method::DELETE, &url, &[], Bytes::new(), identity).await?;
    if status.is_success() || status == StatusCode::NO_CONTENT {
        Ok(())
    } else {
        Err(format!("WebDAV 删除失败 (HTTP {status})"))
    }
}

pub async fn download_file<F>(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    dest_dir: &Path,
    identity: &DeviceIdentity,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, u64),
{
    let url = endpoint_url(endpoint, rel_path)?;
    // Waiting for headers and waiting for the next block have separate budgets.
    // A healthy stream can run for hours. Disk writes do not spend network time.
    let response = tokio::time::timeout(
        DOWNLOAD_IDLE,
        open_response(
            endpoint,
            Method::GET,
            &url,
            &[],
            Full::new(Bytes::new()),
            identity,
        ),
    )
    .await
    .map_err(|_| tr("目标响应超时，请重试").to_owned())??;
    if response.status() != StatusCode::OK {
        return Err(format!(
            "{} (HTTP {})",
            tr("下载中断，请重试"),
            response.status()
        ));
    }
    let name = rel_path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("download");
    let clean = validate_single_name(name)?;
    save_download(
        response.into_body(),
        dest_dir,
        &clean,
        DOWNLOAD_IDLE,
        &mut on_progress,
    )
    .await
}

const DOWNLOAD_IDLE: Duration = Duration::from_secs(60);

async fn save_download<B: http_body::Body<Data = Bytes> + Unpin>(
    mut body: B,
    dest_dir: &Path,
    name: &str,
    idle: Duration,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    tokio::fs::create_dir_all(dest_dir)
        .await
        .map_err(|e| e.to_string())?;
    // Publish only complete files. An interrupted request drops its own staging
    // path and a concurrent file with the same name cannot be overwritten.
    let (file, staged) = tempfile::Builder::new()
        .prefix(".filesmate-")
        .suffix(".part")
        .tempfile_in(dest_dir)
        .map_err(|e| e.to_string())?
        .into_parts();
    let mut file = tokio::io::BufWriter::with_capacity(256 * 1024, File::from_std(file));
    let expected = body.size_hint().exact();
    let mut received = 0u64;
    let mut reported = 0u64;
    let mut last = std::time::Instant::now();
    let interrupted = || tr("下载中断，请重试").to_owned();
    while let Some(frame) = tokio::time::timeout(idle, body.frame())
        .await
        .map_err(|_| tr("目标响应超时，请重试").to_owned())?
    {
        let Ok(data) = frame.map_err(|_| interrupted())?.into_data() else {
            continue;
        };
        file.write_all(&data).await.map_err(|e| e.to_string())?;
        received += data.len() as u64;
        if last.elapsed() >= Duration::from_millis(200) {
            on_progress(received - reported, expected.unwrap_or(0));
            reported = received;
            last = std::time::Instant::now();
        }
    }
    if expected.is_some_and(|size| size != received) {
        return Err(interrupted());
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    let path = unique_destination_path(dest_dir, Path::new(name))?;
    staged
        .persist_noclobber(&path)
        .map_err(|e| e.error.to_string())?;
    on_progress(received - reported, received);
    Ok(path)
}

pub async fn read_preview_bytes(
    endpoint: &WebDavEndpoint,
    rel_path: &str,
    max_bytes: usize,
    identity: &DeviceIdentity,
) -> Result<Vec<u8>, String> {
    let url = endpoint_url(endpoint, rel_path)?;
    let range = format!("bytes=0-{}", max_bytes.saturating_sub(1));
    let (status, bytes) = webdav_request(
        endpoint,
        Method::GET,
        &url,
        &[("Range", &range)],
        Bytes::new(),
        identity,
    )
    .await?;
    if !status.is_success() {
        return Err(format!("WebDAV 预览拉取失败 (HTTP {status})"));
    }
    Ok(bytes[..bytes.len().min(max_bytes)].to_vec())
}

#[path = "webdav_upload.rs"]
mod upload;
pub(crate) use upload::{ensure_upload_dir, upload_file};

/// Lightweight namespace-agnostic DAV XML PROPFIND parser (`<D:response>`, `<d:response>`, `<response>`).
pub fn parse_propfind_xml(xml: &str, base_root_path: &str, current_norm: &str) -> Vec<RemoteEntry> {
    let mut entries = Vec::new();
    let lower = xml.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(resp_start) = find_open_tag(&lower, cursor, "response") {
        let Some(resp_end) = find_close_tag(&lower, resp_start, "response") else {
            break;
        };
        let block = &xml[resp_start..resp_end];
        let block_lower = &lower[resp_start..resp_end];
        cursor = resp_end;

        let Some(href_raw) = extract_tag_text(block, block_lower, "href") else {
            continue;
        };
        let href_path = if let Ok(parsed) = Url::parse(href_raw.trim()) {
            parsed.path().to_owned()
        } else {
            href_raw.trim().to_owned()
        };
        let norm_href = href_path.trim_end_matches('/');
        if norm_href.eq_ignore_ascii_case(current_norm) {
            continue;
        }
        let decoded = percent_decode_str(norm_href)
            .decode_utf8_lossy()
            .into_owned();
        let rel = decoded
            .strip_prefix(base_root_path)
            .unwrap_or(&decoded)
            .trim_start_matches('/')
            .to_owned();
        let name = extract_tag_text(block, block_lower, "displayname")
            .map(|s| decode_xml_entities(s.trim()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                rel.rsplit('/')
                    .next()
                    .unwrap_or(&rel)
                    .to_owned()
            });
        if name.is_empty() {
            continue;
        }
        let is_dir = href_path.ends_with('/')
            || find_open_tag(block_lower, 0, "collection").is_some();
        let size = extract_tag_text(block, block_lower, "getcontentlength")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        entries.push(RemoteEntry {
            name,
            rel_path: rel,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified_ms: 0,
        });
    }
    entries
}

fn find_open_tag(lower: &str, from: usize, local_name: &str) -> Option<usize> {
    let bytes = lower.as_bytes();
    let mut i = from;
    while let Some(rel) = lower[i..].find('<') {
        let pos = i + rel;
        let rest = &lower[pos + 1..];
        if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('!') {
            i = pos + 1;
            continue;
        }
        let end = rest.find(['>', ' ', '\t', '\r', '\n', '/']).unwrap_or(rest.len());
        let tag_full = &rest[..end];
        let tag_local = tag_full.rsplit(':').next().unwrap_or(tag_full);
        if tag_local == local_name {
            return Some(pos);
        }
        i = pos + 1;
        if i >= bytes.len() {
            break;
        }
    }
    None
}

fn find_close_tag(lower: &str, from: usize, local_name: &str) -> Option<usize> {
    let mut i = from;
    while let Some(rel) = lower[i..].find("</") {
        let pos = i + rel;
        let rest = &lower[pos + 2..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        let tag_full = rest[..gt].trim();
        let tag_local = tag_full.rsplit(':').next().unwrap_or(tag_full);
        if tag_local == local_name {
            return Some(pos + 2 + gt + 1);
        }
        i = pos + 2;
    }
    None
}

fn extract_tag_text<'a>(xml: &'a str, lower: &str, local_name: &str) -> Option<&'a str> {
    let open = find_open_tag(lower, 0, local_name)?;
    let open_end = lower[open..].find('>')? + open + 1;
    if xml[open..open_end].ends_with("/>") {
        return None;
    }
    let close_after = find_close_tag(lower, open_end, local_name)?;
    let close_start = lower[open_end..close_after].rfind("</")? + open_end;
    Some(&xml[open_end..close_start])
}

fn decode_xml_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn download_continues_while_chunks_arrive_and_preserves_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("report.txt");
        std::fs::write(&original, b"original").unwrap();
        let stream = futures_util::stream::unfold(0, |i| async move {
            if i == 8 {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            Some((
                Ok::<_, ()>(http_body::Frame::data(Bytes::from(vec![i]))),
                i + 1,
            ))
        });
        let mut progress = Vec::new();
        let path = save_download(
            http_body_util::StreamBody::new(Box::pin(stream)),
            dir.path(),
            "report.txt",
            Duration::from_millis(300),
            &mut |delta, total| progress.push((delta, total)),
        )
        .await
        .unwrap();
        assert_eq!(path, dir.path().join("report (1).txt"));
        assert_eq!(std::fs::read(original).unwrap(), b"original");
        assert_eq!(std::fs::read(path).unwrap(), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(progress.iter().map(|p| p.0).sum::<u64>(), 8);
        assert_eq!(progress.last().unwrap().1, 8);
        assert!(progress.len() >= 2);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn interrupted_and_stalled_downloads_remove_only_their_partial_files() {
        use futures_util::{StreamExt, stream};
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("existing.part");
        std::fs::write(&original, b"keep").unwrap();
        for stall in [false, true] {
            let start = stream::iter([Ok(http_body::Frame::data(Bytes::from_static(b"partial")))]);
            let tail = if stall {
                stream::pending().boxed()
            } else {
                stream::iter([Err(())]).boxed()
            };
            let body = http_body_util::StreamBody::new(start.chain(tail));
            let result = save_download(
                body,
                dir.path(),
                "report.txt",
                Duration::from_millis(50),
                &mut |_, _| {},
            )
            .await;
            assert_eq!(
                result.unwrap_err(),
                tr(if stall {
                    "目标响应超时，请重试"
                } else {
                    "下载中断，请重试"
                })
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            assert_eq!(std::fs::read(&original).unwrap(), b"keep");
        }
    }

    #[tokio::test]
    async fn download_keeps_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = save_download(
            Full::new(Bytes::new()),
            dir.path(),
            "empty",
            DOWNLOAD_IDLE,
            &mut |delta, total| assert_eq!((delta, total), (0, 0)),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
    }

    #[test]
    fn parses_standard_dav_propfind_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <D:multistatus xmlns:D="DAV:">
          <D:response>
            <D:href>/dav/docs/</D:href>
            <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
          </D:response>
          <D:response>
            <D:href>/dav/docs/Sub%20Folder/</D:href>
            <D:propstat><D:prop><D:displayname>Sub Folder</D:displayname><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
          </D:response>
          <D:response>
            <D:href>/dav/docs/report%201.pdf</D:href>
            <D:propstat><D:prop><D:displayname>report 1.pdf</D:displayname><D:getcontentlength>4096</D:getcontentlength><D:resourcetype/></D:prop></D:propstat>
          </D:response>
        </D:multistatus>"#;
        let list = parse_propfind_xml(xml, "/dav", "/dav/docs");
        assert_eq!(list.len(), 2);
        assert!(list[0].is_dir);
        assert_eq!(list[0].name, "Sub Folder");
        assert_eq!(list[0].rel_path, "docs/Sub Folder");
        assert!(!list[1].is_dir);
        assert_eq!(list[1].size, 4096);
    }
}
