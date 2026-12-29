//! Read-only, bounded OOXML/ODF text extraction. Never executes macros or external links.
use flate2::{Crc, read::DeflateDecoder};
use fm_contracts::Cancel;
use std::{collections::HashSet, io::{self, Read, Seek, SeekFrom}};
#[path = "office_content67.rs"]
pub(crate) mod content;
pub const PACKAGE_BYTES: u64 = 32 * 1024 * 1024;
const XML_BYTES: usize = 4 * 1024 * 1024;
const OUTPUT: usize = 64 * 1024;
fn invalid(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}
fn stopped(c: &Cancel) -> io::Result<()> {
    if c.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "preview cancelled",
        ))
    } else {
        Ok(())
    }
}
pub fn recognizes(ext: &str) -> bool {
    matches!(
        ext,
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "xlsx"
            | "xlsm"
            | "xltx"
            | "xltm"
            | "pptx"
            | "pptm"
            | "potx"
            | "potm"
            | "ppsx"
            | "ppsm"
            | "odt"
            | "ods"
            | "odp"
            | "doc"
            | "xls"
            | "ppt"
            | "rtf"
            | "wps"
            | "wpt"
            | "et"
            | "ett"
            | "dps"
            | "dpt"
    )
}
pub fn is_package(ext: &str) -> bool {
    recognizes(ext) && !matches!(ext, "doc" | "xls" | "ppt" | "rtf" | "wps" | "wpt" | "et" | "ett" | "dps" | "dpt")
}
struct Part {
    name: String,
    flags: u16,
    method: u16,
    crc: u32,
    packed: u32,
    size: u32,
    offset: u32,
}
fn u16le(b: &[u8], n: usize) -> u16 {
    u16::from_le_bytes(b[n..n + 2].try_into().unwrap())
}
fn u32le(b: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(b[n..n + 4].try_into().unwrap())
}
fn directory(input: &mut (impl Read + Seek), cancel: &Cancel) -> io::Result<Vec<Part>> {
    package_directory(input, PACKAGE_BYTES, cancel)
}
fn package_directory(input: &mut (impl Read + Seek), limit: u64, cancel: &Cancel) -> io::Result<Vec<Part>> {
    stopped(cancel)?;
    let size = input.seek(SeekFrom::End(0))?;
    if !(22..=limit).contains(&size) {
        return Err(invalid(
            "Office package exceeds the supported ZIP size or is incomplete",
        ));
    }
    let len = size.min(65557) as usize;
    input.seek(SeekFrom::End(-(len as i64)))?;
    let mut tail = vec![0; len];
    input.read_exact(&mut tail)?;
    let e = (0..=len - 22)
        .rev()
        .find(|&n| {
            tail[n..n + 4] == *b"PK\x05\x06" && n + 22 + u16le(&tail, n + 20) as usize == len
        })
        .ok_or_else(|| invalid("ZIP directory missing"))?;
    if u16le(&tail, e + 4) != 0
        || u16le(&tail, e + 6) != 0
        || u16le(&tail, e + 8) != u16le(&tail, e + 10)
    {
        return Err(invalid("Multi-disk packages unsupported"));
    }
    let count = u16le(&tail, e + 10) as usize;
    let bytes = u32le(&tail, e + 12) as u64;
    let offset = u32le(&tail, e + 16) as u64;
    if count > 4096
        || bytes > 2 * 1024 * 1024
        || offset.checked_add(bytes) != Some(size - len as u64 + e as u64)
    {
        return Err(invalid("ZIP64 or oversized directory unsupported"));
    }
    input.seek(SeekFrom::Start(offset))?;
    let mut data = vec![0; bytes as usize];
    input.read_exact(&mut data)?;
    let mut parts = Vec::with_capacity(count);
    let mut names = HashSet::with_capacity(count);
    let mut pos = 0;
    for _ in 0..count {
        stopped(cancel)?;
        if pos + 46 > data.len() || data[pos..pos + 4] != *b"PK\x01\x02" {
            return Err(invalid("Invalid ZIP directory"));
        }
        let nl = u16le(&data, pos + 28) as usize;
        let end = pos + 46 + nl + u16le(&data, pos + 30) as usize + u16le(&data, pos + 32) as usize;
        if end > data.len() || nl > 1024 || u16le(&data, pos + 34) != 0 {
            return Err(invalid("Invalid ZIP entry lengths"));
        }
        let name = std::str::from_utf8(&data[pos + 46..pos + 46 + nl])
            .map_err(|_| invalid("Non-UTF8 part name"))?
            .to_owned();
        if name.starts_with('/')
            || name.contains('\\')
            || name.split('/').any(|s| s == "..")
            || !names.insert(name.clone())
        {
            return Err(invalid("Unsafe or duplicate part name"));
        }
        parts.push(Part {
            name,
            flags: u16le(&data, pos + 8),
            method: u16le(&data, pos + 10),
            crc: u32le(&data, pos + 16),
            packed: u32le(&data, pos + 20),
            size: u32le(&data, pos + 24),
            offset: u32le(&data, pos + 42),
        });
        pos = end;
    }
    if pos != data.len() {
        return Err(invalid("Unexpected ZIP directory tail"));
    }
    Ok(parts)
}
fn raw_part(
    input: &mut (impl Read + Seek),
    p: &Part,
    budget: &mut usize,
    cancel: &Cancel,
) -> io::Result<Vec<u8>> {
    stopped(cancel)?;
    if p.flags & (1 | 64) != 0 {
        return Err(invalid("Encrypted Office parts unsupported"));
    }
    if !matches!(p.method, 0 | 8) || p.size as usize > *budget {
        return Err(invalid(
            "Office XML exceeds 4 MiB budget or uses unsupported compression",
        ));
    }
    input.seek(SeekFrom::Start(p.offset as u64))?;
    let mut h = [0; 30];
    input.read_exact(&mut h)?;
    if h[..4] != *b"PK\x03\x04"
        || u16le(&h, 8) != p.method
        || u16le(&h, 6) != p.flags
        || u16le(&h, 26) as usize != p.name.len()
    {
        return Err(invalid("ZIP local header mismatch"));
    }
    let mut name = vec![0; p.name.len()];
    input.read_exact(&mut name)?;
    if name != p.name.as_bytes() {
        return Err(invalid("ZIP local name mismatch"));
    }
    input.seek(SeekFrom::Current(u16le(&h, 28) as i64))?;
    let data = input.take(p.packed as u64);
    let mut reader: Box<dyn Read + '_> = if p.method == 8 {
        Box::new(DeflateDecoder::new(data))
    } else {
        Box::new(data)
    };
    let mut data = Vec::with_capacity((p.size as usize).min(65536));
    let mut chunk = [0; 8192];
    loop {
        stopped(cancel)?;
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        if data.len() + n > p.size as usize || data.len() + n > *budget {
            return Err(invalid("Office part inflated beyond budget"));
        }
        data.extend_from_slice(&chunk[..n]);
    }
    let mut crc = Crc::new();
    crc.update(&data);
    if data.len() != p.size as usize || crc.sum() != p.crc {
        return Err(invalid("Office XML length or CRC mismatch"));
    }
    *budget -= data.len();
    Ok(data)
}
fn xml_part(input: &mut (impl Read + Seek), p: &Part, budget: &mut usize, cancel: &Cancel) -> io::Result<String> {
    String::from_utf8(raw_part(input,p,budget,cancel)?).map_err(|_| invalid("Office XML must be UTF-8"))
}
enum Token<'a> {
    Start(&'a str, &'a str),
    End(&'a str),
    Text(String),
}
fn local(s: &str) -> &str {
    s.rsplit(':').next().unwrap_or(s)
}
fn unescape(mut s: &str) -> io::Result<String> {
    let mut out = String::new();
    while let Some(i) = s.find('&') {
        out.push_str(&s[..i]);
        let e = s[i..]
            .find(';')
            .filter(|n| *n <= 16)
            .ok_or_else(|| invalid("Invalid XML entity"))?
            + i;
        let entity = &s[i + 1..e];
        let ch = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let v = if let Some(h) = entity.strip_prefix("#x") {
                    u32::from_str_radix(h, 16).ok()
                } else {
                    entity.strip_prefix('#').and_then(|s| s.parse::<u32>().ok())
                };
                v.and_then(char::from_u32)
                    .filter(|c| *c >= ' ' || matches!(*c, '\n' | '\r' | '\t'))
                    .ok_or_else(|| invalid("Unsupported XML entity"))?
            }
        };
        out.push(ch);
        s = &s[e + 1..];
    }
    out.push_str(s);
    Ok(out)
}
fn tokens(
    xml: &str,
    cancel: &Cancel,
    mut emit: impl FnMut(Token<'_>) -> io::Result<()>,
) -> io::Result<()> {
    let mut s = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let mut stack = vec![];
    let mut count = 0;
    while !s.is_empty() {
        stopped(cancel)?;
        count += 1;
        if count > 250000 {
            return Err(invalid("XML token budget exceeded"));
        }
        if let Some(r) = s.strip_prefix("<!--") {
            let e = r
                .find("-->")
                .ok_or_else(|| invalid("Unterminated XML comment"))?;
            s = &r[e + 3..];
            continue;
        }
        if let Some(r) = s.strip_prefix("<![CDATA[") {
            let e = r.find("]]>").ok_or_else(|| invalid("Unterminated CDATA"))?;
            emit(Token::Text(r[..e].into()))?;
            s = &r[e + 3..];
            continue;
        }
        if let Some(r) = s.strip_prefix("<?") {
            let e = r
                .find("?>")
                .ok_or_else(|| invalid("Unterminated instruction"))?;
            s = &r[e + 2..];
            continue;
        }
        if s.starts_with("<!") {
            return Err(invalid("XML DTD/entity declarations unsupported"));
        }
        if let Some(r) = s.strip_prefix('<') {
            let mut quote = None;
            let e = r
                .char_indices()
                .find_map(|(i, c)| {
                    if let Some(q) = quote {
                        if c == q {
                            quote = None;
                        }
                    } else if c == '"' || c == '\'' {
                        quote = Some(c);
                    } else if c == '>' {
                        return Some(i);
                    }
                    None
                })
                .ok_or_else(|| invalid("Unterminated XML tag"))?;
            let tag = r[..e].trim();
            if let Some(name) = tag.strip_prefix('/') {
                let name = name.trim();
                if stack.pop() != Some(name) {
                    return Err(invalid("Mismatched XML tag"));
                }
                emit(Token::End(name))?;
            } else {
                let empty = tag.ends_with('/');
                let tag = tag.trim_end_matches('/').trim_end();
                let n = tag.find(char::is_whitespace).unwrap_or(tag.len());
                let name = &tag[..n];
                if name.is_empty() || stack.len() >= 64 {
                    return Err(invalid("XML nesting budget exceeded"));
                }
                emit(Token::Start(name, &tag[n..]))?;
                if empty {
                    emit(Token::End(name))?;
                } else {
                    stack.push(name);
                }
            }
            s = &r[e + 1..];
        } else {
            let n = s.find('<').unwrap_or(s.len());
            emit(Token::Text(unescape(&s[..n])?))?;
            s = &s[n..];
        }
    }
    if !stack.is_empty() {
        return Err(invalid("Incomplete XML"));
    }
    Ok(())
}
fn attribute<'a>(mut s: &'a str, key: &str) -> Option<&'a str> {
    s = s.trim_start();
    while !s.is_empty() {
        let n = s.find(|c: char| c == '=' || c.is_whitespace())?;
        let name = &s[..n];
        s = s[n..].trim_start().strip_prefix('=')?.trim_start();
        let q = s.chars().next()?;
        if !matches!(q, '\'' | '"') {
            return None;
        }
        s = &s[1..];
        let e = s.find(q)?;
        let v = &s[..e];
        s = s[e + 1..].trim_start();
        if name == key {
            return Some(v);
        }
    }
    None
}
struct Output {
    text: String,
    truncated: bool,
}
impl Output {
    fn push(&mut self, s: &str) {
        let mut n = s.len().min(OUTPUT - self.text.len());
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.text.push_str(&s[..n]);
        self.truncated |= n < s.len();
    }
}
fn document(xml: &str, odf: bool, out: &mut Output, cancel: &Cancel) -> io::Result<()> {
    let mut depth: usize = 0;
    tokens(xml, cancel, |t| {
        match t {
            Token::Start(n, _)
                if if odf {
                    matches!(n, "text:p" | "text:h")
                } else {
                    local(n) == "t"
                } =>
            {
                depth += 1
            }
            Token::End(n)
                if if odf {
                    matches!(n, "text:p" | "text:h")
                } else {
                    local(n) == "t"
                } =>
            {
                depth = depth.saturating_sub(1);
                if odf {
                    out.push("\n");
                }
            }
            Token::Text(s) if depth > 0 => out.push(&s),
            Token::Start(n, _) if !odf && local(n) == "tab" => out.push("\t"),
            Token::Start(n, _) if !odf && local(n) == "br" => out.push("\n"),
            Token::End(n) if !odf && matches!(local(n), "p" | "tr") => out.push("\n"),
            Token::End(n) if !odf && local(n) == "tc" => out.push("\t"),
            _ => {}
        }
        Ok(())
    })
}
fn shared_strings(xml: &str, cancel: &Cancel) -> io::Result<Vec<String>> {
    let mut values = vec![];
    let mut value = String::new();
    let mut text = false;
    let mut phonetic = false;
    tokens(xml, cancel, |t| {
        match t {
            Token::Start(n, _) if local(n) == "si" => value.clear(),
            Token::Start(n, _) if local(n) == "rPh" => phonetic = true,
            Token::End(n) if local(n) == "rPh" => phonetic = false,
            Token::Start(n, _) if local(n) == "t" && !phonetic => text = true,
            Token::End(n) if local(n) == "t" => text = false,
            Token::Text(s) if text => value.push_str(&s),
            Token::End(n) if local(n) == "si" => {
                if values.len() >= 65536 {
                    return Err(invalid("Shared string budget exceeded"));
                }
                values.push(std::mem::take(&mut value));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(values)
}
#[path="office_sheet.rs"] mod sheet_summary;
fn sheet(xml:&str,strings:&[String],out:&mut Output,cancel:&Cancel)->io::Result<()>{sheet_summary::render(xml,strings,out,cancel)}
// Values only, preserving a boundary between cells. Unreferenced shared strings
// and formula source must not become searchable body text.
fn search_sheet(xml: &str, strings: &[String], out: &mut Output, cancel: &Cancel) -> io::Result<()> {
    let mut cell: Option<String> = None;
    let mut value = String::new();
    let mut capture = false;
    let mut phonetic = false;
    tokens(xml, cancel, |token| {
        match token {
            Token::Start(n, attrs) if local(n) == "c" => {
                if cell.is_some() { return Err(invalid("Nested cell")); }
                cell = Some(attribute(attrs,"t").unwrap_or("n").to_owned());
                value.clear();
            }
            Token::Start(n, _) if local(n)=="rPh" => phonetic=true,
            Token::End(n) if local(n)=="rPh" => phonetic=false,
            Token::Start(n, _) if cell.is_some() && !phonetic && (local(n)=="v" ||
                (local(n)=="t" && cell.as_deref()==Some("inlineStr"))) => capture=true,
            Token::End(n) if matches!(local(n),"t"|"v") => capture=false,
            Token::Text(s) if capture => value.push_str(&s),
            Token::End(n) if local(n)=="c" => {
                let kind=cell.take().ok_or_else(||invalid("Missing cell"))?;
                let v=if kind=="s" {
                    let i=value.trim().parse::<usize>().map_err(|_|invalid("Invalid shared string reference"))?;
                    strings.get(i).ok_or_else(|| invalid("Missing shared string"))?
                } else { &value };
                if !v.is_empty() { out.push(v); out.push("\n"); }
                capture=false;
            }
            _ => {}
        }
        Ok(())
    })
}
fn numbered(name: &str, prefix: &str) -> Option<u32> {
    name.strip_prefix(prefix)?
        .strip_suffix(".xml")?
        .parse()
        .ok()
}
// Search indexes only stored document values: never UI copy, ZIP part names,
/// inferred coordinates or formulas. An over-budget document is not a complete hit source.
pub fn read_body_package(input: &mut (impl Read + Seek), ext: &str, cancel: &Cancel) -> io::Result<String> {
    if !matches!(ext, "docx" | "xlsx" | "pptx") { return Err(invalid("Unsupported body format")); }
    let out = package_text(input, ext, cancel, true)?;
    if out.truncated { return Err(invalid("Document body exceeds 64 KiB")); }
    Ok(out.text)
}
pub fn read_package(input: &mut (impl Read + Seek), ext: &str, cancel: &Cancel) -> io::Result<String> {
    let out = package_text(input, ext, cancel, false)?;
    Ok(format!(
        "Office 内容摘要 · {}\n仅文本/单元格缓存值；不保留版式，不执行宏、公式或外部链接。\n{}{}",
        ext.to_ascii_uppercase(), out.text, if out.truncated { "\n…内容上限为 64 KiB" } else { "" }
    ))
}
fn package_text(
    input: &mut (impl Read + Seek),
    ext: &str,
    cancel: &Cancel,
    body: bool,
) -> io::Result<Output> {
    if !is_package(ext) {
        return Err(invalid("Legacy Office content requires native rendering"));
    }
    let all = directory(input, cancel)?;
    let mut parts: Vec<_> = all
        .iter()
        .filter(|p| match ext {
            "docx" | "docm" | "dotx" | "dotm" => p.name == "word/document.xml",
            "xlsx" | "xlsm" | "xltx" | "xltm" => numbered(&p.name, "xl/worksheets/sheet").is_some(),
            "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" => numbered(&p.name, "ppt/slides/slide").is_some(),
            _ => p.name == "content.xml",
        })
        .collect();
    if parts.is_empty() || parts.len() > 128 {
        return Err(invalid("Office content missing or exceeds 128 part budget"));
    }
    parts.sort_by_key(|p| {
        numbered(&p.name, "ppt/slides/slide")
            .or_else(|| numbered(&p.name, "xl/worksheets/sheet"))
            .unwrap_or(0)
    });
    let mut budget = XML_BYTES;
    let strings = if ext.starts_with("xl") {
        if let Some(p) = all.iter().find(|p| p.name == "xl/sharedStrings.xml") {
            shared_strings(&xml_part(input, p, &mut budget, cancel)?, cancel)?
        } else {
            vec![]
        }
    } else {
        vec![]
    };
    let mut out = Output {
        text: String::new(),
        truncated: false,
    };
    for p in parts {
        stopped(cancel)?;
        if out.text.len() == OUTPUT {
            out.truncated = true;
            break;
        }
        if !body && (p.name.starts_with("xl/") || p.name.starts_with("ppt/")) {
            out.push(&format!("\n[{}]\n", p.name));
        }
        let xml = xml_part(input, p, &mut budget, cancel)?;
        if p.name.starts_with("xl/") {
            if body { search_sheet(&xml, &strings, &mut out, cancel)?; } else { sheet(&xml, &strings, &mut out, cancel)?; }
        } else {
            document(&xml, p.name == "content.xml", &mut out, cancel)?;
        }
    }
    stopped(cancel)?;
    Ok(out)
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn package(parts: &[(&str, &str)]) -> Vec<u8> {
        package_method(parts, false)
    }
    pub(crate) fn package_method(parts: &[(&str, &str)], compressed: bool) -> Vec<u8> {
        let mut b = vec![];
        let mut cd = vec![];
        for (name, xml) in parts {
            let offset = b.len() as u32;
            let mut crc = Crc::new();
            crc.update(xml.as_bytes());
            let packed = if compressed {
                use std::io::Write;
                let mut encoder =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(xml.as_bytes()).unwrap();
                encoder.finish().unwrap()
            } else {
                xml.as_bytes().to_vec()
            };
            let method = if compressed { 8u16 } else { 0 };
            b.extend(b"PK\x03\x04");
            b.extend(20u16.to_le_bytes());
            b.extend([0; 2]);
            b.extend(method.to_le_bytes());
            b.extend([0; 4]);
            b.extend(crc.sum().to_le_bytes());
            b.extend((packed.len() as u32).to_le_bytes());
            b.extend((xml.len() as u32).to_le_bytes());
            b.extend((name.len() as u16).to_le_bytes());
            b.extend([0; 2]);
            b.extend(name.as_bytes());
            b.extend(packed);
            cd.extend(b"PK\x01\x02");
            cd.extend(20u16.to_le_bytes());
            cd.extend(20u16.to_le_bytes());
            cd.extend([0; 2]);
            cd.extend(method.to_le_bytes());
            cd.extend([0; 4]);
            cd.extend(crc.sum().to_le_bytes());
            cd.extend(((b.len() as u32) - offset - 30 - name.len() as u32).to_le_bytes());
            cd.extend((xml.len() as u32).to_le_bytes());
            cd.extend((name.len() as u16).to_le_bytes());
            cd.extend([0; 12]);
            cd.extend(offset.to_le_bytes());
            cd.extend(name.as_bytes());
        }
        let offset = b.len() as u32;
        let size = cd.len() as u32;
        b.extend(cd);
        b.extend(b"PK\x05\x06");
        b.extend([0; 4]);
        b.extend((parts.len() as u16).to_le_bytes());
        b.extend((parts.len() as u16).to_le_bytes());
        b.extend(size.to_le_bytes());
        b.extend(offset.to_le_bytes());
        b.extend([0; 2]);
        b
    }
    fn read(p: &[(&str, &str)], e: &str) -> io::Result<String> {
        read_package(&mut io::Cursor::new(package(p)), e, &Cancel::default())
    }
    #[test]
    fn deflate_encryption_and_inflated_budget() {
        let b = package_method(
            &[("word/document.xml", "<p><t>compressed 中文</t></p>")],
            true,
        );
        assert!(
            read_package(&mut io::Cursor::new(b), "docx", &Cancel::default())
                .unwrap()
                .contains("compressed 中文")
        );
        let mut b = package(&[("word/document.xml", "<a/>")]);
        let cd = u32le(&b, b.len() - 22 + 16) as usize;
        b[6] = 1;
        b[cd + 8] = 1;
        assert!(
            read_package(&mut io::Cursor::new(b), "docx", &Cancel::default())
                .unwrap_err()
                .to_string()
                .contains("Encrypted")
        );
        let xml = format!("<p><t>{}</t></p>", "x".repeat(XML_BYTES + 1));
        let b = package_method(&[("word/document.xml", &xml)], true);
        assert!(
            read_package(&mut io::Cursor::new(b), "docx", &Cancel::default())
                .unwrap_err()
                .to_string()
                .contains("4 MiB")
        );
        let mut b = package(&[("word/document.xml", "<p><t>hello</t></p>")]);
        let cd = u32le(&b, b.len() - 22 + 16) as usize;
        b[cd + 24..cd + 28].copy_from_slice(&1u32.to_le_bytes());
        assert!(
            read_package(&mut io::Cursor::new(b), "docx", &Cancel::default())
                .unwrap_err()
                .to_string()
                .contains("inflated")
        );
    }
    #[test]
    fn rejects_invalid_shared_index_and_excessive_xml_depth() {
        assert!(
            read(
                &[(
                    "xl/worksheets/sheet1.xml",
                    "<row><c t=\"s\"><v>90</v></c></row>"
                )],
                "xlsx"
            )
            .is_err()
        );
        let xml = format!("{}{}", "<x>".repeat(65), "</x>".repeat(65));
        assert!(
            read(&[("word/document.xml", &xml)], "docx")
                .unwrap_err()
                .to_string()
                .contains("nesting")
        );
        assert!(read(&[("word/document.xml", "<p><t>&#0;</t></p>")], "docx").is_err());
    }
    #[test]
    fn word_unicode_and_macro_boundary() {
        let s = read(
            &[(
                "word/document.xml",
                "<w:p><w:t>中文 &amp; &#x1f600;</w:t></w:p>",
            )],
            "docm",
        )
        .unwrap();
        assert!(s.contains("中文 & 😀"));
        assert!(s.contains("不执行宏"));
    }
    #[test]
    fn spreadsheet_strings_and_slide_order() {
        let s = read(
            &[
                ("xl/sharedStrings.xml", "<sst><si><t>中文</t></si></sst>"),
                (
                    "xl/worksheets/sheet1.xml",
                    "<row><c t=\"s\"><v>0</v></c><c><v>42</v></c></row>",
                ),
            ],
            "xlsx",
        )
        .unwrap();
        assert!(s.contains("A1 = \"中文\"") && s.contains("B1 = \"42\""));
        let s = read(
            &[
                ("ppt/slides/slide10.xml", "<p><t>ten</t></p>"),
                ("ppt/slides/slide2.xml", "<p><t>two</t></p>"),
            ],
            "pptx",
        )
        .unwrap();
        assert!(s.find("two") < s.find("ten"));
    }
    #[test]
    fn malformed_dtd_crc_duplicate_and_cancel() {
        assert!(read(&[("word/document.xml", "<a><b></a>")], "docx").is_err());
        assert!(read(&[("word/document.xml", "<!DOCTYPE a><a/>")], "docx").is_err());
        assert!(read(&[("../word/document.xml", "<a/>")], "docx").is_err());
        assert!(
            read(
                &[("word/document.xml", "<a/>"), ("word/document.xml", "<b/>")],
                "docx"
            )
            .is_err()
        );
        let mut b = package(&[("word/document.xml", "<a/>")]);
        b[30 + "word/document.xml".len() + 1] = b'z';
        assert!(read_package(&mut io::Cursor::new(b), "docx", &Cancel::default()).is_err());
        let c = Cancel::default();
        c.cancel();
        assert!(read_package(&mut io::Cursor::new(vec![]), "docx", &c).is_err());
    }
    #[test]
    fn output_utf8_bound_and_odf() {
        let xml = format!("<p><t>{}</t></p>", "中".repeat(30000));
        let s = read(&[("word/document.xml", &xml)], "docx").unwrap();
        assert!(s.ends_with("64 KiB"));
        assert!(s.len() < OUTPUT + 512);
        assert!(
            read(&[("content.xml", "<text:p>正文</text:p>")], "odt")
                .unwrap()
                .contains("正文")
        );
    }
}
