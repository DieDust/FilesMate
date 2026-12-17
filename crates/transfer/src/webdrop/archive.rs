//! Streaming stored ZIP. Only keep offsets and CRCs in memory. A failed read
//! aborts the HTTP body instead of sending an apparently complete archive.
use super::*;
use bytes::BufMut;

const LIMIT: u64 = u32::MAX as u64;
fn short(value: u64) -> u32 {
    value.min(LIMIT) as u32
}

fn header(out: &mut Vec<u8>, name: &[u8], size: u64, central: Option<(u32, u64)>) {
    let large = size >= LIMIT;
    let (crc, offset) = central.unwrap_or_default();
    let extra = if large { 16 } else { 0 } + if offset >= LIMIT { 8 } else { 0 };
    let version = if extra > 0 { 45 } else { 20 };
    if central.is_some() {
        out.put_u32_le(0x02014b50);
        out.put_u16_le(version);
    } else {
        out.put_u32_le(0x04034b50);
    }
    out.put_u16_le(version);
    out.put_u16_le(0x0808); // UTF-8 + descriptor
    out.put_u16_le(0);
    out.put_u16_le(0);
    out.put_u16_le(0x5821);
    out.put_u32_le(crc);
    out.put_u32_le(short(size));
    out.put_u32_le(short(size));
    out.put_u16_le(name.len() as u16); // checked before advertising a share
    out.put_u16_le(if extra == 0 { 0 } else { extra + 4 });
    if central.is_some() {
        out.extend_from_slice(&[0; 10]);
        out.put_u32_le(short(offset));
    }
    out.extend_from_slice(name);
    if extra > 0 {
        out.put_u16_le(1);
        out.put_u16_le(extra);
        if large {
            out.put_u64_le(size);
            out.put_u64_le(size);
        }
        if offset >= LIMIT {
            out.put_u64_le(offset);
        }
    }
}

fn trailer(out: &mut Vec<u8>, count: usize, start: u64, size: u64) {
    if count >= u16::MAX as usize || start >= LIMIT || size >= LIMIT {
        out.put_u32_le(0x06064b50);
        out.put_u64_le(44);
        out.put_u16_le(45);
        out.put_u16_le(45);
        out.put_u64_le(0);
        out.put_u64_le(count as u64);
        out.put_u64_le(count as u64);
        out.put_u64_le(size);
        out.put_u64_le(start);
        out.put_u32_le(0x07064b50);
        out.put_u32_le(0);
        out.put_u64_le(start + size);
        out.put_u32_le(1);
    }
    let count = count.min(u16::MAX as usize) as u16;
    out.put_u32_le(0x06054b50);
    out.put_u32_le(0);
    out.put_u16_le(count);
    out.put_u16_le(count);
    out.put_u32_le(short(size));
    out.put_u32_le(short(start));
    out.put_u16_le(0);
}

pub(super) async fn stream_download_zip<S: AsyncWrite + Unpin>(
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
    let mut offset = 0;
    let mut entries = Vec::with_capacity(items.len());
    let mut buf = vec![0u8; 256 * 1024];
    let mut record = Vec::new();
    let mut tick = Instant::now();
    let mut pending = 0;
    for item in items {
        let mut file = item.open_verified().await?;
        let start = offset;
        header(&mut record, item.name.as_bytes(), item.size, None);
        http_srv::write_chunk(stream, &record).await?;
        offset += record.len() as u64;
        record.clear();
        let mut written = 0;
        let mut crc = !0u32;
        loop {
            let n = file.read(&mut buf).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > item.size {
                return Err(fm_settings::localization::tr("分享文件已变更，请重新添加").into());
            }
            crc = crc32_update(crc, &buf[..n]);
            http_srv::write_chunk(stream, &buf[..n]).await?;
            pending += n as u64;
            if tick.elapsed() >= Duration::from_millis(90) {
                progress.advance(std::mem::take(&mut pending), entries.len());
                tick = Instant::now();
            }
        }
        if written != item.size
            || file.metadata().await.and_then(|m| m.modified()).ok() != item.modified
        {
            return Err(fm_settings::localization::tr("分享文件已变更，请重新添加").into());
        }
        record.put_u32_le(0x08074b50);
        record.put_u32_le(!crc);
        for _ in 0..2 {
            if written >= LIMIT {
                record.put_u64_le(written)
            } else {
                record.put_u32_le(written as u32)
            }
        }
        http_srv::write_chunk(stream, &record).await?;
        offset += written + record.len() as u64;
        record.clear();
        entries.push((!crc, start));
    }
    progress.advance(pending, entries.len());
    let mut size = 0;
    for (item, entry) in items.iter().zip(entries) {
        header(&mut record, item.name.as_bytes(), item.size, Some(entry));
        if record.len() >= 128 * 1024 {
            http_srv::write_chunk(stream, &record).await?;
            size += record.len() as u64;
            record.clear();
        }
    }
    let cd_size = size + record.len() as u64;
    trailer(&mut record, items.len(), offset, cd_size);
    http_srv::write_chunk(stream, &record).await?;
    http_srv::finish_chunked(stream).await?;
    Ok((offset + size + record.len() as u64, items.len()))
}

#[test]
fn zip64_markers_cover_count_offset_and_size() {
    let mut b = Vec::new();
    trailer(&mut b, 70_000, 123, 456);
    assert_eq!(&b[..4], b"PK\x06\x06");
    assert_eq!(&b[32..40], &70000u64.to_le_bytes());
    assert_eq!(&b[56..60], b"PK\x06\x07");
    assert_eq!(&b[64..72], &579u64.to_le_bytes());
    assert_eq!(&b[84..88], &[255; 4]);
    b.clear();
    header(&mut b, b"x", LIMIT + 1, Some((1, LIMIT + 2)));
    assert_eq!(&b[30..32], &28u16.to_le_bytes());
    assert_eq!(&b[51..59], &(LIMIT + 1).to_le_bytes());
    assert_eq!(&b[67..75], &(LIMIT + 2).to_le_bytes());
}
