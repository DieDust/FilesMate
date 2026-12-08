//! Bounded, inert text presentations. No paths, shell verbs, formulas or links run here.
use crate::model::markdown::{self, Block, BlockKind, Document, Span, SpanKind, InlineStyle, TableAlignment, TableCell};
use fm_contracts::Cancel;
use std::io::{self, Read};

pub(crate) fn read_source(reader: impl Read, cancel: &Cancel) -> io::Result<(Vec<u8>, bool)> {
    let mut reader = reader.take(crate::TEXT_BYTES + 1);
    let mut bytes = Vec::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        if cancel.is_cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        let len = reader.read(&mut buffer)?;
        if len == 0 { break; }
        bytes.extend_from_slice(&buffer[..len]);
    }
    let limited = bytes.len() as u64 > crate::TEXT_BYTES;
    bytes.truncate(crate::TEXT_BYTES as usize);
    Ok((bytes, limited))
}

pub(crate) fn readable(bytes: &[u8], limited: bool) -> Option<String> {
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let body = &bytes[2..];
        if body.len() % 2 != 0 && !limited { return None; }
        let mut units: Vec<_> = body.chunks_exact(2).map(|p| if little { u16::from_le_bytes([p[0],p[1]]) } else { u16::from_be_bytes([p[0],p[1]]) }).collect();
        if limited && units.last().is_some_and(|u| (0xd800..=0xdbff).contains(u)) { units.pop(); }
        String::from_utf16(&units).ok()?
    } else {
        let body = bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(bytes);
        match std::str::from_utf8(body) {
            Ok(text) => text.to_owned(),
            Err(error) if limited && error.error_len().is_none() => std::str::from_utf8(&body[..error.valid_up_to()]).ok()?.to_owned(),
            Err(_) => return None,
        }
    };
    // Inspect the entire bounded sample, not only the first 4 KiB. A NUL is never
    // silently removed, and arbitrary invalid bytes never become replacement text.
    if text.contains('\0') { return None; }
    let controls = text.chars().filter(|c| c.is_control() && !matches!(*c, '\n'|'\r'|'\t'|'\u{c}')).count();
    (controls.saturating_mul(100) <= text.chars().count().max(1)).then_some(text)
}

pub(crate) fn readable_unmarked_utf16(bytes: &[u8], limited: bool) -> Option<String> {
    let pairs = bytes.chunks_exact(2).take(256);
    let count = pairs.len();
    if count < 3 {
        return None;
    }
    let printable = |byte: u8| byte.is_ascii_graphic() || matches!(byte, b' ' | b'\t' | b'\r' | b'\n');
    let (mut little, mut big) = (0, 0);
    for pair in pairs {
        if pair[1] == 0 && printable(pair[0]) {
            little += 1;
        }
        if pair[0] == 0 && printable(pair[1]) {
            big += 1;
        }
    }
    // The alternating ASCII lane distinguishes unmarked UTF-16 INI files from arbitrary binary.
    let bom = if little * 2 >= count && big == 0 {
        [0xff, 0xfe]
    } else if big * 2 >= count && little == 0 {
        [0xfe, 0xff]
    } else {
        return None;
    };
    readable(&[&bom, bytes].concat(), limited)
}

pub(crate) fn document(text: &str, extension: &str, limited: bool, cancelled: impl Fn() -> bool) -> io::Result<Option<Document>> {
    match extension {
        // Batch files are readable code. Rendering keeps exact text and uses
        // the existing inert, monospace code surface; no shell is invoked.
        "cmd" | "bat" => markdown::code_document(text,text,"bat",limited,cancelled).map(Some),
        "json" | "jsonc" => {
            // Parsing is bounded by TEXT_BYTES and serde's recursion limit. Source
            // remains exact; only a complete valid JSON gets a pretty presentation.
            let formatted = if extension == "json" && !limited && text.len() <= markdown::MAX_RICH_SOURCE_BYTES {
                serde_json::from_str::<serde_json::Value>(text).ok().and_then(|_| pretty_json(text))
            } else { None };
            markdown::code_document(text, formatted.as_deref().unwrap_or(text), "json", limited, cancelled).map(Some)
        }
        "csv" | "tsv" => {
            match separated(text, if extension == "tsv" { '\t' } else { ',' }, &cancelled)? {
                Some((_, true)) => Ok(Some(markdown::source_document(text.into(), limited))),
                Some((rows, truncated)) => {
                    let mut blocks = Vec::with_capacity(rows.len());
                    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
                    let mut cell_id = 0;
                    for (index, mut cells) in rows.into_iter().enumerate() {
                        cells.resize(columns, String::new());
                        let cells = cells.into_iter().map(|text| {
                            // Stable display identities keep InteractiveText cells
                            // separate; these zero-length spans expose no source links.
                            let id = cell_id; cell_id += 1;
                            TableCell { range: id..id, spans: vec![Span {
                                range: id..id, text: text.into(), kind: SpanKind::Text, style: InlineStyle::default(),
                            }] }
                        }).collect::<Vec<_>>();
                        blocks.push(Block { range: 0..text.len(), kind: BlockKind::TableRow { header: index == 0, cells,
                            alignments: vec![TableAlignment::Left; columns] }, spans: Vec::new(), quote_depth: 0, indent: 0, anchor: None });
                    }
                    let document = Document { source: text.into(), blocks, images: Vec::new(), source_truncated: limited, render_truncated: truncated };
                    if document.retained_bytes() > markdown::MAX_MODEL_BYTES { return Err(io::ErrorKind::OutOfMemory.into()); }
                    Ok(Some(document))
                }
                None => markdown::code_document(text, text, extension, limited, cancelled).map(Some),
            }
        }
        _ => Ok(None),
    }
}

// RFC 4180-style quoting, including embedded separators/newlines and escaped
// quotes. Limits apply before publication; spreadsheet formulas remain strings.
fn separated(text: &str, delimiter: char, cancelled: &impl Fn() -> bool) -> io::Result<Option<(Vec<Vec<String>>, bool)>> {
    const ROWS: usize = 128; const COLUMNS: usize = 32;
    let mut rows = Vec::new(); let mut row = Vec::new(); let mut cell = String::new();
    let mut quoted = false; let mut closed = false; let mut at_start = true;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if cancelled() { return Err(io::ErrorKind::Interrupted.into()); }
        if quoted {
            if ch == '"' {
                if chars.peek() == Some(&'"') { chars.next(); cell.push('"'); }
                else { quoted = false; closed = true; }
            } else { cell.push(ch); }
            continue;
        }
        if ch == '"' && at_start { quoted = true; at_start = false; continue; }
        if ch == delimiter || ch == '\n' || ch == '\r' {
            row.push(std::mem::take(&mut cell)); at_start = true; closed = false;
            if row.len() > COLUMNS { return Ok(None); }
            if ch != delimiter {
                if ch == '\r' && chars.peek() == Some(&'\n') { chars.next(); }
                rows.push(std::mem::take(&mut row));
                if rows.len() == ROWS { return Ok(Some((rows, chars.peek().is_some()))); }
            }
        } else {
            if closed || ch == '"' { return Ok(None); }
            cell.push(ch); at_start = false;
        }
    }
    if quoted { return Ok(None); }
    if !cell.is_empty() || !row.is_empty() || !at_start {
        row.push(cell); if row.len() > COLUMNS { return Ok(None); } rows.push(row);
    }
    Ok((!rows.is_empty()).then_some((rows, false)))
}

// Validation above uses serde's bounded recursion. Reformat the original token
// stream so key order, duplicate keys and number spellings never change.
fn pretty_json(text: &str) -> Option<String> {
    let mut output = String::new(); let mut depth = 0usize; let mut string = false; let mut escaped = false;
    let mut previous = None; let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if string {
            output.push(ch);
            if escaped { escaped = false; } else if ch == '\\' { escaped = true; } else if ch == '"' { string = false; }
        } else if !ch.is_whitespace() {
            match ch {
                '"' => { string = true; output.push(ch); }
                '{' | '[' => {
                    output.push(ch); depth += 1;
                    let mut following = chars.clone(); let next = following.find(|c| !c.is_whitespace());
                    if next != Some(if ch == '{' { '}' } else { ']' }) { output.push('\n'); output.push_str(&"  ".repeat(depth)); }
                }
                '}' | ']' => {
                    depth = depth.saturating_sub(1);
                    if previous != Some(if ch == '}' { '{' } else { '[' }) { output.push('\n'); output.push_str(&"  ".repeat(depth)); }
                    output.push(ch);
                }
                ',' => { output.push_str(",\n"); output.push_str(&"  ".repeat(depth)); }
                ':' => output.push_str(": "),
                _ => output.push(ch),
            }
            previous = Some(ch);
        }
        if output.len() > markdown::MAX_RICH_SOURCE_BYTES { return None; }
    }
    Some(output)
}

pub(crate) fn binary_document(bytes: &[u8], file_bytes: u64, cancelled: impl Fn() -> bool) -> io::Result<Document> {
    let hex = hex(bytes);
    let mut document = markdown::code_document(&hex, &hex, "hex", false, cancelled)?;
    let summary = format!("二进制文件 · {file_bytes} 字节\n仅显示前 {} 字节；未解释或执行文件内容。", bytes.len().min(512));
    document.blocks.insert(0, Block { range: 0..0, kind: BlockKind::Paragraph, spans: vec![Span {
        range: 0..0, text: summary.into(), kind: SpanKind::Text, style: InlineStyle::default(),
    }], quote_depth: 0, indent: 0, anchor: None });
    Ok(document)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    for (line, chunk) in bytes[..bytes.len().min(512)].chunks(16).enumerate() {
        let _ = write!(text, "{:08X}  ", line * 16);
        for index in 0..16 { if let Some(byte) = chunk.get(index) { let _ = write!(text,"{byte:02X} "); } else { text.push_str("   "); } }
        text.push_str(" | ");
        for byte in chunk { text.push(if byte.is_ascii_graphic() || *byte == b' ' { *byte as char } else { '.' }); }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_source_stays_exact_in_an_inert_code_surface_with_unicode_and_cancel() {
        let source="@echo off\r\nrem \u{4e2d}\u{6587}\r\necho [text](file:///C:/example)\r\nset VALUE=%%PATH%%\r\n";
        for extension in ["cmd","bat"] {
            let doc=document(source,extension,true,||false).unwrap().unwrap();
            assert_eq!(&*doc.source,source);assert!(doc.source_truncated);assert!(doc.images.is_empty());
            assert_eq!(doc.blocks.len(),1);
            let BlockKind::Code{language,text,..}=&doc.blocks[0].kind else{panic!("batch must use the monospace code surface")};
            assert_eq!(&**language,"bat");assert_eq!(&**text,source);assert!(doc.blocks[0].spans.is_empty());
            assert!(document(source,extension,false,||true).is_err());
        }
    }
    #[test]
    fn sniff_entire_sample_without_replacement_or_execution() {
        assert_eq!(readable("普通 DAT 文本\nhello\t42".as_bytes(), false).as_deref(),Some("普通 DAT 文本\nhello\t42"));
        assert!(readable(&[1,2,3,4,5,6],false).is_none());
        assert!(readable(&[0xff,0x7f,0xa0],false).is_none());
        let mut late = vec![b'x';5000]; late.push(0); assert!(readable(&late,false).is_none());
        assert_eq!(readable(&[b'a',0xe4,0xb8],true).as_deref(),Some("a"));
        assert!(readable(&[b'a',0xe4,0xb8],false).is_none());
        assert_eq!(readable(&[0xff,0xfe,0x2d,0x4e],false).as_deref(),Some("中"));
        assert!(readable(&[0xff,0xfe,0x00,0xd8],false).is_none());
        let config = "[Settings]\r\nAlias=预览\r\n";
        let wide: Vec<u8> = config.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(crate::decode_text_sample("test.INI", &wide, false).as_deref(), Some(config));
        assert!(crate::decode_text_sample("opaque.bin", &wide, false).is_none());
        let dump=hex(&[0,0xff,b'<',b's',b'>']);
        assert!(dump.starts_with("00000000  00 FF 3C 73 3E ") && dump.ends_with(" | ..<s>\n"));
        assert_eq!(hex(&vec![0;4096]).lines().count(),32);
    }
    #[test]
    fn json_keeps_original_and_highlights_pretty_structure() {
        let source = "{\"enabled\":true,\"n\":2,\"text\":\"<script>\"}";
        let doc = document(source,"json",false,||false).unwrap().unwrap();
        assert_eq!(&*doc.source,source);
        let BlockKind::Code {text,tokens,..} = &doc.blocks[0].kind else {panic!()};
        assert!(text.contains('\n') && !tokens.is_empty() && text.contains("<script>"));
        assert_eq!(pretty_json("{\"b\":1e6,\"a\":1,\"a\":2}").unwrap(),"{\n  \"b\": 1e6,\n  \"a\": 1,\n  \"a\": 2\n}");
        let invalid = document("{oops", "json",false,||false).unwrap().unwrap();
        assert_eq!(&*invalid.source,"{oops");
        assert!(document(source,"json",false,||true).is_err());
    }
    #[test]
    fn csv_quotes_multiline_formula_and_limits_are_inert() {
        let source="a,b\r\n\"x,y\",\"line1\nline2\"\r\n=CMD(),\"a\"\"b\"\r\n";
        let (rows,limited)=separated(source,',',&||false).unwrap().unwrap();
        assert!(!limited); assert_eq!(rows,vec![vec!["a","b"],vec!["x,y","line1\nline2"],vec!["=CMD()","a\"b"]]);
        assert!(separated("\"broken",',',&||false).unwrap().is_none());
        assert!(separated("a,b",',',&||true).is_err());
        assert!(separated(&"a,b\n".repeat(129),',',&||false).unwrap().unwrap().1);
        let doc=document(source,"csv",false,||false).unwrap().unwrap(); assert_eq!(&*doc.source,source);
        assert!(matches!(doc.blocks[0].kind,BlockKind::TableRow { header:true,.. }));
    }
}
