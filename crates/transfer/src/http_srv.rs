//! Minimal, zero-extra-dependency streaming HTTP/1.1 server helper over tokio AsyncRead/AsyncWrite + httparse.
//! Supports Content-Length, Transfer-Encoding: chunked, and constant-memory file upload streaming.

use bytes::{Buf, BytesMut};
use http::StatusCode;
use std::collections::BTreeMap;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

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
        return stream_chunked_body(stream, &head.leftover,
            &mut |chunk: Vec<u8>| std::future::ready(on_chunk(&chunk))).await;
    }
    let Some(total) = head.content_length() else {
        if !head.leftover.is_empty() {
            on_chunk(&head.leftover)?;
        }
        return Ok(());
    };
    let mut remaining = total;
    if !head.leftover.is_empty() && remaining > 0 {
        let take = remaining.min(head.leftover.len() as u64) as usize;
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
        return stream_chunked_body(stream, &head.leftover, &mut on_chunk).await;
    }
    let Some(total) = head.content_length() else {
        if !head.leftover.is_empty() {
            on_chunk(head.leftover.clone()).await?;
        }
        return Ok(());
    };
    let mut remaining = total;
    if !head.leftover.is_empty() && remaining > 0 {
        let take = remaining.min(head.leftover.len() as u64) as usize;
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

async fn stream_chunked_body<S, F, Fut>(
    stream: &mut S,
    leftover: &[u8],
    on_chunk: &mut F,
) -> Result<(), String>
where
    S: AsyncRead + Unpin,
    F: FnMut(Vec<u8>) -> Fut,
    Fut: std::future::Future<Output = Result<(), String>>,
{
    let mut buf = BytesMut::from(leftover);
    let mut scratch = vec![0u8; 64 * 1024];
    loop {
        let crlf = chunk_line_end(stream, &mut buf, &mut scratch).await?;
        let line = buf.split_to(crlf + 2);
        let line = std::str::from_utf8(&line[..crlf]).map_err(|_| "Invalid HTTP chunk header")?;
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let mut remaining = u64::from_str_radix(size_hex, 16)
            .map_err(|_| format!("Invalid HTTP chunk length '{size_hex}'"))?;
        if remaining == 0 {
            for _ in 0..64 {
                let end = chunk_line_end(stream, &mut buf, &mut scratch).await?;
                buf.advance(end + 2);
                if end == 0 { return Ok(()); }
            }
            return Err("Too many HTTP chunk trailers".into());
        }
        while remaining > 0 {
            if buf.is_empty() {
                read_chunk_bytes(stream, &mut buf, &mut scratch).await?;
            }
            let take = remaining.min(buf.len() as u64) as usize;
            on_chunk(buf.split_to(take).to_vec()).await?;
            remaining -= take as u64;
        }
        while buf.len() < 2 {
            read_chunk_bytes(stream, &mut buf, &mut scratch).await?;
        }
        if !buf.starts_with(b"\r\n") {
            return Err("Missing HTTP chunk terminator".into());
        }
        buf.advance(2);
    }
}

async fn chunk_line_end<S: AsyncRead + Unpin>(
    stream: &mut S, buf: &mut BytesMut, scratch: &mut [u8],
) -> Result<usize, String> {
    loop {
        if let Some(end) = find_crlf(buf).filter(|end| *end <= 4096) { return Ok(end); }
        if buf.len() > 4096 {
            return Err("HTTP chunk header is too long".into());
        }
        read_chunk_bytes(stream, buf, scratch).await?;
    }
}

async fn read_chunk_bytes<S: AsyncRead + Unpin>(
    stream: &mut S, buf: &mut BytesMut, scratch: &mut [u8],
) -> Result<(), String> {
    let read = stream.read(scratch).await.map_err(|error| error.to_string())?;
    if read == 0 { return Err("Unexpected EOF in HTTP chunk".into()); }
    buf.extend_from_slice(&scratch[..read]);
    Ok(())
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

/// Stream a local file over HTTP/1.1 with constant RAM overhead and optional single-range support
/// (`Range: bytes=start-end` / `bytes=start-` / `bytes=-suffix`) plus `HEAD` support.
pub async fn write_stream_file_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    file: &mut tokio::fs::File,
    total_len: u64,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    range_header: Option<&str>,
    head_only: bool,
    mut on_bytes: impl FnMut(u64),
) -> Result<(), String> {
    let parsed_range = range_header.and_then(|h| parse_single_byte_range(h, total_len));
    if range_header.is_some() && parsed_range.is_none() && total_len > 0 {
        let cr = format!("bytes */{total_len}");
        return write_response(
            stream,
            StatusCode::RANGE_NOT_SATISFIABLE,
            "text/plain; charset=utf-8",
            &[("Content-Range", &cr)],
            b"Requested Range Not Satisfiable",
        )
        .await;
    }

    let (status, start, end) = match parsed_range {
        Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
        None => (StatusCode::OK, 0, total_len.saturating_sub(1)),
    };
    let send_len = if total_len == 0 {
        0
    } else {
        end.saturating_sub(start).saturating_add(1)
    };
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {send_len}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
        status.as_u16()
    );
    if status == StatusCode::PARTIAL_CONTENT {
        head.push_str(&format!("Content-Range: bytes {start}-{end}/{total_len}\r\n"));
    }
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

    if head_only || send_len == 0 {
        stream.flush().await.map_err(|e| e.to_string())?;
        return Ok(());
    }

    if start > 0 {
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|e| e.to_string())?;
    }
    let mut remaining = send_len;
    let mut buf = vec![0u8; 256 * 1024];
    while remaining > 0 {
        let want = (remaining as usize).min(buf.len());
        let n = file
            .read(&mut buf[..want])
            .await
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("File ended before the advertised download length".into());
        }
        stream
            .write_all(&buf[..n])
            .await
            .map_err(|e| e.to_string())?;
        remaining -= n as u64;
        on_bytes(n as u64);
    }
    stream.flush().await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Begin an HTTP/1.1 `Transfer-Encoding: chunked` streaming response.
pub async fn write_chunked_head<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    content_type: &str,
    extra_headers: &[(&str, &str)],
) -> Result<(), String> {
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n",
        status.as_u16()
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
        .map_err(|e| e.to_string())
}

pub async fn write_chunk<S: AsyncWrite + Unpin>(stream: &mut S, data: &[u8]) -> Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    let prefix = format!("{:X}\r\n", data.len());
    stream
        .write_all(prefix.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    stream.write_all(data).await.map_err(|e| e.to_string())?;
    stream.write_all(b"\r\n").await.map_err(|e| e.to_string())
}

pub async fn finish_chunked<S: AsyncWrite + Unpin>(stream: &mut S) -> Result<(), String> {
    stream
        .write_all(b"0\r\n\r\n")
        .await
        .map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())
}

pub(crate) fn parse_single_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let spec = header.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (a, b) = first.split_once('-')?;
    if a.is_empty() {
        let suffix: u64 = b.trim().parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = a.trim().parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if b.trim().is_empty() {
        total - 1
    } else {
        b.trim().parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn find_crlf2(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}
