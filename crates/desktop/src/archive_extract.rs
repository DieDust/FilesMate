//! Safe, streaming one-click ZIP archive extractor (Stored + Deflate, CRC-32 verified).
//! Enforces strict Zip-Slip protection, entry budget, and total extracted byte limit.
use flate2::{Crc, read::DeflateDecoder};
use fm_contracts::Cancel;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

const MAX_ENTRIES: usize = 50_000;
const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB safety cap

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExtractMode {
    IntoSubfolder,
    IntoCurrent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExtractSummary {
    pub destination: PathBuf,
    pub files_extracted: usize,
    pub dirs_created: usize,
    pub total_bytes: u64,
}

pub(crate) fn is_zip(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

/// Validate a ZIP internal entry path against Zip-Slip traversal, drive prefixes, and NUL bytes.
pub(crate) fn safe_relative_entry_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err(fm_settings::localization::tr("压缩包包含空路径或非法字符").into());
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(fm_settings::localization::format("拒绝提取越界绝对路径：{raw}", &[("raw", raw.to_string())]));
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(fm_settings::localization::format("拒绝提取越界相对路径：{raw}", &[("raw", raw.to_string())]));
        }
        if segment.chars().any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*')) {
            return Err(fm_settings::localization::format("拒绝提取含非法 Windows 字符的路径：{raw}", &[("raw", raw.to_string())]));
        }
        out.push(segment);
    }
    if out.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(fm_settings::localization::format("拒绝提取不安全路径：{raw}", &[("raw", raw.to_string())]));
    }
    Ok(out)
}

fn unique_directory(parent: &Path, stem: &str) -> PathBuf {
    let base = if stem.trim().is_empty() { fm_settings::localization::tr("解压结果") } else { stem.trim() };
    let candidate = parent.join(base);
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..=9999 {
        let next = parent.join(format!("{base} ({n})"));
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!("{base}-extracted"))
}

fn unique_file(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 2..=9999 {
        let next = parent.join(format!("{stem} ({n}){ext}"));
        if !next.exists() {
            return next;
        }
    }
    path.to_path_buf()
}

struct CdEntry {
    name: String,
    method: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    local_offset: u64,
    is_dir: bool,
}

fn read_u16_le(slice: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([slice[off], slice[off + 1]])
}
fn read_u32_le(slice: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]])
}

fn parse_central_directory(file: &mut File) -> Result<Vec<CdEntry>, String> {
    let file_len = file.metadata().map_err(|e| fm_settings::localization::format("无法读取压缩包大小：{e}", &[("e", e.to_string())]))?.len();
    if file_len < 22 {
        return Err(fm_settings::localization::tr("无效的 ZIP 文件（文件过小）").into());
    }
    let tail_len = file_len.min(65_535 + 22) as usize;
    file.seek(SeekFrom::Start(file_len - tail_len as u64))
        .map_err(|e| e.to_string())?;
    let mut tail = vec![0u8; tail_len];
    file.read_exact(&mut tail).map_err(|e| e.to_string())?;

    let mut eocd_pos = None;
    for i in (0..=tail_len - 22).rev() {
        if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            let comment_len = read_u16_le(&tail, i + 20) as usize;
            if i + 22 + comment_len == tail_len {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| fm_settings::localization::tr("未找到 ZIP 目录结束标记，文件可能已损坏").to_owned())?;
    let total_entries = read_u16_le(&tail, eocd + 10) as usize;
    let cd_size = read_u32_le(&tail, eocd + 12) as u64;
    let cd_offset = read_u32_le(&tail, eocd + 16) as u64;
    if total_entries == 0xFFFF || cd_offset == 0xFFFF_FFFF || cd_size == 0xFFFF_FFFF {
        return Err(fm_settings::localization::tr("暂不支持 ZIP64 超大归档的内置一键解压").into());
    }
    if total_entries > MAX_ENTRIES {
        return Err(fm_settings::localization::format("压缩包内条目超过安全上限（{MAX_ENTRIES}）", &[("MAX_ENTRIES", MAX_ENTRIES.to_string())]));
    }
    if cd_offset + cd_size > file_len || cd_size > 64 * 1024 * 1024 {
        return Err(fm_settings::localization::tr("ZIP 中央目录偏移越界").into());
    }

    file.seek(SeekFrom::Start(cd_offset)).map_err(|e| e.to_string())?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd).map_err(|e| e.to_string())?;

    let mut pos = 0usize;
    let mut entries = Vec::with_capacity(total_entries);
    for _ in 0..total_entries {
        if pos + 46 > cd.len() || cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(fm_settings::localization::tr("ZIP 中央目录记录损坏").into());
        }
        let flags = read_u16_le(&cd, pos + 8);
        if flags & 0x0001 != 0 {
            return Err(fm_settings::localization::tr("暂不支持加密 ZIP 的内置解压，请使用密码解压工具").into());
        }
        let method = read_u16_le(&cd, pos + 10);
        let crc32 = read_u32_le(&cd, pos + 16);
        let comp_size = read_u32_le(&cd, pos + 20) as u64;
        let uncomp_size = read_u32_le(&cd, pos + 24) as u64;
        let name_len = read_u16_le(&cd, pos + 28) as usize;
        let extra_len = read_u16_le(&cd, pos + 30) as usize;
        let comment_len = read_u16_le(&cd, pos + 32) as usize;
        let local_offset = read_u32_le(&cd, pos + 42) as u64;
        let end = pos + 46 + name_len + extra_len + comment_len;
        if end > cd.len() {
            return Err(fm_settings::localization::tr("ZIP 条目头部截断").into());
        }
        let raw_name = &cd[pos + 46..pos + 46 + name_len];
        let extra_field = &cd[pos + 46 + name_len..pos + 46 + name_len + extra_len];
        let name = fm_preview::catalog::decode_zip_entry_name(raw_name, flags, extra_field)
            .unwrap_or_else(|_| String::from_utf8_lossy(raw_name).into_owned());
        let is_dir = name.ends_with('/') || name.ends_with('\\');
        entries.push(CdEntry {
            name,
            method,
            crc32,
            comp_size,
            uncomp_size,
            local_offset,
            is_dir,
        });
        pos = end;
    }
    Ok(entries)
}

/// Extract a `.zip` archive safely into either a sibling subfolder or its current parent folder.
pub(crate) fn extract_zip(
    zip_path: &Path,
    mode: ExtractMode,
    cancel: &Cancel,
) -> Result<ExtractSummary, String> {
    if !is_zip(zip_path) {
        return Err(fm_settings::localization::tr("仅支持 .zip 格式的内置一键解压").into());
    }
    let parent = zip_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| fm_settings::localization::tr("无法确定解压目标父目录").to_owned())?;
    let mut file = File::open(zip_path).map_err(|e| fm_settings::localization::format("无法打开压缩包：{e}", &[("e", e.to_string())]))?;
    let entries = parse_central_directory(&mut file)?;

    let destination = match mode {
        ExtractMode::IntoSubfolder => {
            let stem = zip_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| fm_settings::localization::tr("解压结果").into());
            let dir = unique_directory(parent, &stem);
            fs::create_dir_all(&dir).map_err(|e| fm_settings::localization::format("无法创建目标目录：{e}", &[("e", e.to_string())]))?;
            dir
        }
        ExtractMode::IntoCurrent => parent.to_path_buf(),
    };

    let mut files_extracted = 0usize;
    let mut dirs_created = 0usize;
    let mut total_bytes = 0u64;
    let mut copy_buf = vec![0u8; 64 * 1024];

    for entry in &entries {
        if cancel.is_cancelled() {
            return Err(fm_settings::localization::tr("解压已取消").into());
        }
        let rel = safe_relative_entry_path(&entry.name)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target_raw = destination.join(&rel);
        if entry.is_dir {
            if !target_raw.exists() {
                fs::create_dir_all(&target_raw).map_err(|e| fm_settings::localization::format("创建目录失败：{e}", &[("e", e.to_string())]))?;
                dirs_created += 1;
            }
            continue;
        }

        if let Some(dir_parent) = target_raw.parent() {
            if !dir_parent.exists() {
                fs::create_dir_all(dir_parent).map_err(|e| fm_settings::localization::format("创建目录失败：{e}", &[("e", e.to_string())]))?;
                dirs_created += 1;
            }
        }
        let target = if mode == ExtractMode::IntoCurrent {
            unique_file(&target_raw)
        } else {
            target_raw
        };

        // Read Local File Header to locate exact compressed payload start.
        file.seek(SeekFrom::Start(entry.local_offset))
            .map_err(|e| e.to_string())?;
        let mut lfh = [0u8; 30];
        file.read_exact(&mut lfh).map_err(|e| e.to_string())?;
        if lfh[0..4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err(fm_settings::localization::format("压缩包本地头损坏：{}", &[("0", (entry.name).to_string())]));
        }
        let lfh_name_len = read_u16_le(&lfh, 26) as u64;
        let lfh_extra_len = read_u16_le(&lfh, 28) as u64;
        let data_offset = entry.local_offset + 30 + lfh_name_len + lfh_extra_len;
        file.seek(SeekFrom::Start(data_offset))
            .map_err(|e| e.to_string())?;

        let mut out_file = File::create(&target).map_err(|e| fm_settings::localization::format("创建文件失败：{e}", &[("e", e.to_string())]))?;
        let mut crc = Crc::new();
        let mut written_for_entry = 0u64;

        let limited = (&mut file).take(entry.comp_size);
        let mut reader: Box<dyn Read> = match entry.method {
            0 => Box::new(limited),
            8 => Box::new(DeflateDecoder::new(limited)),
            other => {
                drop(out_file);
                let _ = fs::remove_file(&target);
                return Err(fm_settings::localization::format("压缩包条目 {} 使用了不支持的压缩算法 ({other})", &[("0", (entry.name).to_string()), ("other", other.to_string())]));
            }
        };

        loop {
            if cancel.is_cancelled() {
                drop(out_file);
                let _ = fs::remove_file(&target);
                return Err(fm_settings::localization::tr("解压已取消").into());
            }
            let n = reader
                .read(&mut copy_buf)
                .map_err(|e| fm_settings::localization::format("解压条目 {} 失败：{e}", &[("0", (entry.name).to_string()), ("e", e.to_string())]))?;
            if n == 0 {
                break;
            }
            written_for_entry += n as u64;
            total_bytes += n as u64;
            if total_bytes > MAX_TOTAL_BYTES {
                drop(out_file);
                let _ = fs::remove_file(&target);
                return Err(fm_settings::localization::tr("解压总大小超出安全上限（4 GiB）").into());
            }
            crc.update(&copy_buf[..n]);
            out_file
                .write_all(&copy_buf[..n])
                .map_err(|e| fm_settings::localization::format("写入文件失败：{e}", &[("e", e.to_string())]))?;
        }

        if crc.sum() != entry.crc32 || written_for_entry != entry.uncomp_size {
            drop(out_file);
            let _ = fs::remove_file(&target);
            return Err(fm_settings::localization::format("条目 {} CRC-32 校验失败，压缩包可能损坏", &[("0", (entry.name).to_string())]));
        }
        files_extracted += 1;
    }

    Ok(ExtractSummary {
        destination,
        files_extracted,
        dirs_created,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::DeflateEncoder};

    fn build_test_zip(items: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for &(name, data, deflate) in items {
            let offset = out.len() as u32;
            let mut crc = Crc::new();
            crc.update(data);
            let crc32 = crc.sum();
            let (method, payload): (u16, Vec<u8>) = if deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data).unwrap();
                (8, enc.finish().unwrap())
            } else {
                (0, data.to_vec())
            };
            let name_bytes = name.as_bytes();
            // Local file header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&crc32.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&payload);

            // Central directory header
            cd.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&crc32.to_le_bytes());
            cd.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);
        // EOCD
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&(items.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[::core::prelude::v1::test]
    fn extracts_stored_and_deflated_entries_into_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("demo.zip");
        let bytes = build_test_zip(&[
            ("hello.txt", b"hello stored!", false),
            ("nested/world.txt", b"hello deflated world repeated repeated repeated!", true),
        ]);
        fs::write(&zip_path, bytes).unwrap();
        let summary = extract_zip(&zip_path, ExtractMode::IntoSubfolder, &Cancel::default()).unwrap();
        assert_eq!(summary.files_extracted, 2);
        assert_eq!(fs::read_to_string(summary.destination.join("hello.txt")).unwrap(), "hello stored!");
        assert_eq!(
            fs::read_to_string(summary.destination.join("nested/world.txt")).unwrap(),
            "hello deflated world repeated repeated repeated!"
        );
    }

    #[::core::prelude::v1::test]
    fn rejects_zip_slip_traversal_entries() {
        assert!(safe_relative_entry_path("../evil.txt").is_err());
        assert!(safe_relative_entry_path("a/../../evil.txt").is_err());
        assert!(safe_relative_entry_path("C:\\evil.txt").is_err());
        assert!(safe_relative_entry_path("/etc/passwd").is_err());
        assert_eq!(
            safe_relative_entry_path("docs/readme.md").unwrap(),
            PathBuf::from("docs/readme.md")
        );
    }
}
