//! Minimal, zero-extra-dependency streaming HTTP/1.1 server helper over tokio AsyncRead/AsyncWrite + httparse.
//! Supports Content-Length, Transfer-Encoding: chunked, and constant-memory file upload streaming.

use http::StatusCode;
use std::collections::BTreeMap;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub struct ParsedRequestHead {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub leftover: Vec<u8>,
}

impl ParsedRequestHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length")
            .and_then(|v| v.trim().parse::<u64>().ok())
    }

    pub fn is_chunked(&self) -> bool {
        self.header("transfer-encoding")
            .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    }
}

pub async fn read_request_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<Option<ParsedRequestHead>, String> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        if let Some(pos) = find_crlf2(&buf) {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 64 * 1024 {
            return Err("HTTP header too large".into());
        }
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| format!("Read HTTP head failed: {e}"))?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err("Unexpected EOF reading HTTP headers".into());
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    let mut hdrs = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut hdrs);
    match req.parse(&buf[..header_end]) {
        Ok(httparse::Status::Complete(_)) => {}
        Ok(httparse::Status::Partial) => return Err("Incomplete HTTP request".into()),
        Err(e) => return Err(format!("Malformed HTTP request: {e}")),
    }

    let method = req.method.unwrap_or("GET").to_owned();
    let raw_target = req.path.unwrap_or("/");
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (raw_target.to_owned(), String::new()),
    };

    let mut headers = BTreeMap::new();
    for h in req.headers.iter() {
        let k = h.name.to_ascii_lowercase();
        let v = String::from_utf8_lossy(h.value).trim().to_owned();
        headers.insert(k, v);
    }

    let leftover = buf[header_end..].to_vec();
    Ok(Some(ParsedRequestHead {
        method,
        path,
        query,
        headers,
        leftover,
    }))
}

/// Read the entire request body into memory up to `max_bytes`.
pub async fn read_body_bytes<S: AsyncRead + Unpin>(
    stream: &mut S,
    head: &ParsedRequestHead,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    stream_body(stream, head, |chunk| {
        if out.len() + chunk.len() > max_bytes {
            return Err("Request body exceeds size limit".into());
        }
        out.extend_from_slice(chunk);
        Ok(())
    })
    .await?;
    Ok(out)
}

/// Stream the request body in chunks directly to `on_chunk` with constant RAM overhead.
pub async fn stream_body<S, F>(
    stream: &mut S,
    head: &ParsedRequestHead,
    mut on_chunk: F,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
    F: FnMut(&[u8]) -> Result<(), String>,
{
    if head.is_chunked() {
        return stream_chunked_body(stream, &head.leftover, &mut on_chunk).await;
    }
    let Some(total) = head.content_length() else {
        if !head.leftover.is_empty() {
            on_chunk(&head.leftover)?;
        }
        return Ok(());
    };
    let mut remaining = total;
    if !head.leftover.is_empty() && remaining > 0 {
        let take = (remaining as usize).min(head.leftover.len());
        on_chunk(&head.leftover[..take])?;
        remaining -= take as u64;
    }
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = stream
            .read(&mut buf[..want])
            .await
            .map_err(|e| format!("Read body error: {e}"))?;
        if n == 0 {
            return Err("Unexpected EOF while reading HTTP body".into());
        }
        on_chunk(&buf[..n])?;
        remaining -= n as u64;
    }
    Ok(())
}

/// Async streaming body callback version for async disk writes.
pub async fn stream_body_async<S, F, Fut>(
    stream: &mut S,
    head: &ParsedRequestHead,
    mut on_chunk: F,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
    F: FnMut(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    if head.is_chunked() {
        let mut collected = Vec::new();
        stream_chunked_body(stream, &head.leftover, &mut |chunk| {
            collected.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        if !collected.is_empty() {
            on_chunk(collected).await?;
        }
        return Ok(());
    }
    let Some(total) = head.content_length() else {
        if !head.leftover.is_empty() {
            on_chunk(head.leftover.clone()).await?;
        }
        return Ok(());
    };
    let mut remaining = total;
    if !head.leftover.is_empty() && remaining > 0 {
        let take = (remaining as usize).min(head.leftover.len());
        on_chunk(head.leftover[..take].to_vec()).await?;
        remaining -= take as u64;
    }
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = stream
            .read(&mut buf[..want])
            .await
            .map_err(|e| format!("Read body error: {e}"))?;
        if n == 0 {
            return Err("Unexpected EOF while reading HTTP body".into());
        }
        on_chunk(buf[..n].to_vec()).await?;
        remaining -= n as u64;
    }
    Ok(())
}

async fn stream_chunked_body<S, F>(
    stream: &mut S,
    leftover: &[u8],
    on_chunk: &mut F,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
    F: FnMut(&[u8]) -> Result<(), String>,
{
    let mut buf = leftover.to_vec();
    let mut tmp = vec![0u8; 64 * 1024];
    loop {
        let crlf = loop {
            if let Some(pos) = find_crlf(&buf) {
                break pos;
            }
            let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("Unexpected EOF in chunked header".into());
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let line = String::from_utf8_lossy(&buf[..crlf]);
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("Invalid chunk length '{size_hex}'"))?;
        buf.drain(..crlf + 2);
        if chunk_len == 0 {
            return Ok(());
        }
        let need = chunk_len + 2;
        while buf.len() < need {
            let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("Unexpected EOF in chunked body".into());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        on_chunk(&buf[..chunk_len])?;
        buf.drain(..need);
    }
}

pub async fn write_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<(), String> {
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        status.as_u16(),
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if !body.is_empty() {
        stream.write_all(body).await.map_err(|e| e.to_string())?;
    }
    stream.flush().await.map_err(|e| e.to_string())?;
    Ok(())
}

fn find_crlf2(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}
