//! Separate, versioned text/outline/document-search protocol; PNG frames stay unchanged.
use crate::{decoder, model::pdf_text as model};
use fm_contracts::{Cancel, LocatedFile};
use crate::pdf_engine as pdfium;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

const MAGIC: &[u8; 8] = b"FMPDF002";
const LIMIT: usize = 1_044_000;
const REQUEST_LIMIT: usize = 128 * 1024;
pub const MAX_BODY_PAGES: u32 = 6;
pub const MAX_BODY_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Operation {
    Page(u32),
    Outline,
    Find { #[serde(with = "query_wire")] query: model::Query },
    Body { max_pages: u32 },
}
impl Operation {
    fn validate(&self) -> io::Result<()> {
        match self {
            Self::Page(page) if *page >= model::MAX_PAGES => Err(bad("invalid PDF page request")),
            Self::Find { query } => query.validate().map_err(|_| bad("invalid PDF search query")),
            Self::Body { max_pages } if !(1..=MAX_BODY_PAGES).contains(max_pages) =>
                Err(bad("invalid PDF body page budget")),
            _ => Ok(()),
        }
    }
}
// Keep the pure model std-only. The transport owns its explicit, strict query
// representation; an unknown case mode or an invalid literal is never defaulted.
mod query_wire {
    use super::*;
    #[derive(Clone, Copy, Serialize, Deserialize)]
    enum Case { Sensitive, AsciiInsensitive }
    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Wire { text: String, case: Case }
    pub fn serialize<S: serde::Serializer>(query: &model::Query, serializer: S) -> Result<S::Ok, S::Error> {
        Wire { text: query.text.clone(), case: match query.case {
            model::Case::Sensitive => Case::Sensitive,
            model::Case::AsciiInsensitive => Case::AsciiInsensitive,
        }}.serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<model::Query, D::Error> {
        let wire = Wire::deserialize(deserializer)?;
        model::Query::new(wire.text, match wire.case {
            Case::Sensitive => model::Case::Sensitive,
            Case::AsciiInsensitive => model::Case::AsciiInsensitive,
        }).map_err(serde::de::Error::custom)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: u32, nonce: u64, file: LocatedFile, revision: u64, size: u64,
    modified: Option<(u64, u32)>, operation: Operation,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    schema: u32, nonce: u64, file: LocatedFile, revision: u64, operation: Operation,
    page: Option<pdfium::PageText>, outline: Option<pdfium::Outline>,
    search: Option<pdfium::DocumentSearch>, error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<BodyText>,
}
#[derive(Clone, Debug)]
pub enum Content { Page(model::PageText), Outline(model::Outline), Search(model::DocumentSearch), Body(BodyText) }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyText {
    pub pages_read: u32,
    pub text: Result<String, String>,
}

pub(crate) fn body_character(c: char) -> bool {
    !c.is_control() || matches!(c, '\t' | '\r' | '\n')
}

fn bad(s: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, s) }
fn modified(meta: &std::fs::Metadata) -> Option<(u64, u32)> {
    meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|v| (v.as_secs(), v.subsec_nanos()))
}
fn cancelled(cancel: &Cancel) -> io::Result<()> {
    if cancel.is_cancelled() { Err(io::Error::new(io::ErrorKind::Interrupted, "PDF metadata cancelled")) } else { Ok(()) }
}
pub fn read(file: &LocatedFile, revision: u64, operation: Operation, cancel: &Cancel,
    observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Content> {
    cancelled(cancel)?;
    operation.validate()?;
    let lease = fm_platform_windows::source_lease(&file.path, false)?;
    if fm_platform_windows::identity(&lease)? != file.id { return Err(bad("PDF identity changed")) }
    let meta = lease.metadata()?;
    crate::pdf_source::file_length(meta.len())?;
    let request = Request { schema: 2,
        nonce: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64,
        file: file.clone(), revision, size: meta.len(), modified: modified(&meta), operation };
    let bytes = serde_json::to_vec(&request).map_err(io::Error::other)?;
    if bytes.len() > REQUEST_LIMIT { return Err(bad("PDF request exceeds budget")) }
    let label = match &request.operation {
        Operation::Find { .. } => "PDFium document search",
        Operation::Body { .. } => "PDFium body text",
        _ => "PDFium text/outline",
    };
    let (bytes, success) = decoder::exchange(bytes, (LIMIT + 12) as u64, false, label, cancel, observe)?;
    cancelled(cancel)?;
    let content = decode_response(&bytes, &request, success)?;
    cancelled(cancel)?;
    Ok(content)
}
fn decode_response(bytes: &[u8], request: &Request, success: bool) -> io::Result<Content> {
    if bytes.len() < 12 || bytes.len() > LIMIT + 12 || &bytes[..8] != MAGIC { return Err(bad("invalid PDF metadata frame")) }
    let len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if len > LIMIT || len != bytes.len() - 12 { return Err(bad("invalid PDF metadata length")) }
    let response: Response = serde_json::from_slice(&bytes[12..]).map_err(io::Error::other)?;
    if response.schema != 2 || response.nonce != request.nonce || response.file != request.file
        || response.revision != request.revision || response.operation != request.operation {
        return Err(bad("obsolete PDF metadata response"))
    }
    if let Some(error) = response.error {
        if response.page.is_some() || response.outline.is_some() || response.search.is_some()
            || response.body.is_some() || error.len() > 2048 {
            return Err(bad("invalid PDF metadata error"))
        }
        return Err(io::Error::other(error))
    }
    if !success { return Err(bad("PDF metadata child exited unsuccessfully")) }
    let document = model::Identity { volume: request.file.id.volume, object: request.file.id.object, revision: request.revision };
    match (&request.operation, response.page, response.outline, response.search, response.body) {
        (Operation::Page(index), Some(p), None, None, None) if *index == p.page => {
            let page = model::PageText { document, page: p.page, pages: p.pages, width_dip: p.width_dip,
                height_dip: p.height_dip, text: p.text, complete: p.complete,
                glyphs: p.glyphs.into_iter().map(|g| model::Glyph { native_index: g.native_index, start: g.start,
                    end: g.end, rect: g.rect.map(rect) }).collect() };
            page.validate().map_err(|_| bad("invalid extracted PDF text"))?;
            Ok(Content::Page(page))
        }
        (Operation::Outline, None, Some(o), None, None) => {
            let outline = model::Outline { document, pages: o.pages, complete: o.complete,
                nodes: o.nodes.into_iter().map(|n| model::OutlineNode { id: n.id, parent: n.parent, title: n.title,
                    destination: n.page.map(|page| model::Destination { page, x: None, y: None }) }).collect() };
            outline.validate().map_err(|_| bad("invalid PDF outline"))?;
            Ok(Content::Outline(outline))
        }
        (Operation::Find { query }, None, None, Some(s), None)
            if s.query == query.text && s.case_sensitive == (query.case == model::Case::Sensitive) => {
            let search = model::DocumentSearch { document, query: query.clone(), pages: s.pages,
                scanned_pages: s.scanned_pages, complete: s.complete, limited: s.limited, source_complete: s.source_complete,
                hits: s.hits.into_iter().map(|h| model::DocumentHit { page: h.page, start: h.start, end: h.end,
                    rectangles: h.rectangles.into_iter().map(rect).collect(), geometry_complete: h.geometry_complete,
                    snippet: h.snippet }).collect() };
            search.validate_for(document, query).map_err(|_| bad("invalid PDF document search"))?;
            Ok(Content::Search(search))
        }
        (Operation::Body { max_pages }, None, None, None, Some(body))
            if (1..=*max_pages).contains(&body.pages_read) && match &body.text {
                Ok(text) => text.len() <= MAX_BODY_BYTES && text.chars().all(body_character),
                Err(error) => error.len() <= 2048,
            } => Ok(Content::Body(body)),
        _ => Err(bad("incompatible PDF metadata payload")),
    }
}
fn rect([left, top, right, bottom]: [f32; 4]) -> model::Rect { model::Rect { left, top, right, bottom } }
fn response_for(request: &Request) -> Response {
    Response { schema: 2, nonce: request.nonce, file: request.file.clone(), revision: request.revision,
        operation: request.operation.clone(), page: None, outline: None, search: None, body: None, error: None }
}
fn encode_response(response: &mut Response) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(response).map_err(io::Error::other)?;
    // JSON escaping/float formatting can make a valid native DTO larger than its
    // in-memory cost. Bound the actual wire bytes, retaining a genuine hit prefix
    // and all real scan counters; never turn a truncated result into "no match".
    while bytes.len() > LIMIT {
        let Some(search) = response.search.as_mut().filter(|s| !s.hits.is_empty()) else { break };
        search.hits.truncate(search.hits.len() / 2);
        search.limited = true; search.complete = false;
        bytes = serde_json::to_vec(response).map_err(io::Error::other)?;
    }
    if bytes.len() > LIMIT {
        response.page = None; response.outline = None; response.search = None; response.body = None;
        response.error = Some("PDF metadata exceeds 1 MiB response budget".into());
        bytes = serde_json::to_vec(response).map_err(io::Error::other)?;
    }
    if bytes.len() > LIMIT { return Err(bad("PDF error response exceeds budget")) }
    Ok(bytes)
}
pub(crate) fn worker(input: &[u8]) -> i32 {
    if input.len() > REQUEST_LIMIT { return 2 }
    let request: Request = match serde_json::from_slice(input) { Ok(r) => r, Err(_) => return 2 };
    if request.schema != 2 || request.operation.validate().is_err() { return 2 }
    let mut response = response_for(&request);
    let result = (|| {
        let lease = fm_platform_windows::source_lease(&request.file.path, false)?;
        let meta = lease.metadata()?;
        if fm_platform_windows::identity(&lease)? != request.file.id || meta.len() != request.size || modified(&meta) != request.modified {
            return Err(bad("PDF source version changed"))
        }
        let doc = pdfium::Document::open(&request.file)?;
        match &request.operation {
            Operation::Page(page) => response.page = Some(doc.text(*page)?),
            Operation::Outline => response.outline = Some(doc.outline()?),
            // Cancellation of the real child is enforced by the unchanged
            // exchange Cancel/Job boundary. The engine additionally checks its
            // fixed soft deadline while streaming; no shared-memory fiction.
            Operation::Find { query } => response.search = Some(doc.find(&query.text, query.case == model::Case::Sensitive, || false)?),
            Operation::Body { max_pages } => response.body = Some(doc.body_text(*max_pages)),
        }
        Ok::<_, io::Error>(())
    })();
    if let Err(error) = result { response.error = Some(error.to_string().chars().take(512).collect()); }
    let bytes = match encode_response(&mut response) { Ok(v) => v, Err(_) => return 3 };
    let mut output = io::stdout();
    if output.write_all(MAGIC).and_then(|_| output.write_all(&(bytes.len() as u32).to_le_bytes()))
        .and_then(|_| output.write_all(&bytes)).and_then(|_| output.flush()).is_err() { return 4 }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Request {
        Request { schema: 2, nonce: 41,
            file: LocatedFile { id: fm_contracts::FileId { volume: 1, object: 2 }, path: r"C:\owned\sample.pdf".into() },
            revision: 17, size: 4000, modified: Some((100, 0)),
            operation: Operation::Find { query: model::Query::new("needle", model::Case::Sensitive).unwrap() } }
    }
    fn search_response(request: &Request) -> Response {
        let mut response = response_for(request);
        response.search = Some(pdfium::DocumentSearch { query: "needle".into(), case_sensitive: true,
            pages: 139, scanned_pages: 139, complete: true, limited: false, source_complete: true,
            hits: vec![pdfium::DocumentHit { page: 138, start: 12_000, end: 12_006,
                rectangles: vec![[0.1, 0.2, 0.4, 0.3]], geometry_complete: true,
                snippet: "late needle context".into() }] });
        response
    }
    fn frame(response: &Response) -> Vec<u8> {
        let bytes = serde_json::to_vec(response).unwrap();
        [MAGIC.as_slice(), &(bytes.len() as u32).to_le_bytes(), &bytes].concat()
    }
    #[test]
    fn document_query_wire_is_strict_and_does_not_require_serde_in_pure_model() {
        let request = request(); let raw = serde_json::to_vec(&request.operation).unwrap();
        let decoded: Operation = serde_json::from_slice(&raw).unwrap();
        assert_eq!(decoded, request.operation);
        for bad in [
            r#"{"Find":{"query":{"text":"","case":"Sensitive"}}}"#,
            r#"{"Find":{"query":{"text":"x","case":"UnicodeInsensitive"}}}"#,
            r#"{"Find":{"query":{"text":"x","case":"Sensitive","extra":1}}}"#,
            r#"{"Find":{"query":{"text":"x","case":"Sensitive"},"extra":1}}"#,
        ] { assert!(serde_json::from_str::<Operation>(bad).is_err()); }
    }
    #[test]
    fn document_response_binds_identity_revision_nonce_query_case_and_operation() {
        let request = request();
        for mutation in 0..6 {
            let mut response = search_response(&request);
            match mutation {
                0 => response.nonce += 1,
                1 => response.file.id.object += 1,
                2 => response.revision += 1,
                3 => response.operation = Operation::Outline,
                4 => response.search.as_mut().unwrap().query = "other".into(),
                _ => response.search.as_mut().unwrap().case_sensitive = false,
            }
            assert!(decode_response(&frame(&response), &request, true).is_err());
        }
        let response = search_response(&request);
        let Content::Search(search) = decode_response(&frame(&response), &request, true).unwrap() else { panic!("expected real search DTO") };
        assert_eq!(search.hits[0].page, 138); assert_eq!(search.hits[0].start, 12_000);
        assert_eq!(search.document.revision, 17); assert!(search.complete);
        assert!(decode_response(&frame(&response), &request, false).is_err());
    }
    #[test]
    fn document_frames_reject_trailing_bytes_incompatible_payload_and_false_completeness() {
        let request = request(); let mut response = search_response(&request);
        let mut bytes = frame(&response); bytes.push(0);
        assert!(decode_response(&bytes, &request, true).is_err());
        response.search.as_mut().unwrap().scanned_pages = 138;
        assert!(decode_response(&frame(&response), &request, true).is_err());
        response = search_response(&request); response.error = Some("failed".into());
        assert!(decode_response(&frame(&response), &request, true).is_err());
        response = search_response(&request);
        response.outline = Some(pdfium::Outline { pages: 139, nodes: Vec::new(), complete: true });
        assert!(decode_response(&frame(&response), &request, true).is_err());
    }
    #[test]
    fn actual_json_budget_trims_genuine_hit_prefix_and_keeps_scan_counts_honest() {
        let request = request(); let mut response = search_response(&request);
        let search = response.search.as_mut().unwrap(); search.hits.clear();
        // Intentionally oversized native payload exercises the final wire bound;
        // admission still separately enforces the tighter model rectangle cap.
        for i in 0..256 {
            search.hits.push(pdfium::DocumentHit { page: 0, start: i * 6, end: i * 6 + 6,
                rectangles: vec![[0.12345679, 0.2345679, 0.8765432, 0.9876543]; 64],
                geometry_complete: true, snippet: "\u{1}".repeat(256) });
        }
        assert!(serde_json::to_vec(&response).unwrap().len() > LIMIT);
        let bytes = encode_response(&mut response).unwrap(); assert!(bytes.len() <= LIMIT);
        let search = response.search.as_ref().unwrap();
        assert!(search.limited && !search.complete); assert_eq!(search.scanned_pages, 139);
        assert!(!search.hits.is_empty() && search.hits.len() < 256);
        assert_eq!(search.hits[0].start, 0);
    }
    #[test]
    fn pre_cancelled_read_never_opens_path_or_starts_worker() {
        let request = request(); let cancel = Cancel::default(); cancel.cancel();
        let mut observed = false;
        let error = read(&request.file, request.revision, request.operation, &cancel, &mut |_| observed = true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted); assert!(!observed);
    }
}
