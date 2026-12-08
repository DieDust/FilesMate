//! Protocol replays: no child, file, WinRT or GUI is started by these tests.
use super::*;

fn request() -> Request {
    Request { schema: 1, nonce: 918273, file: LocatedFile {
        id: FileId { volume: 1, object: 2 }, path: "owned-protocol-fixture.pdf".into(),
    }, page: 0, poster: false, office: false, thumbnail_edge: None, pdf_edge: Some(2000), pdf_tile: None }
}
fn raster(width: u32, height: u32) -> Vec<u8> {
    [15, 90, 200, 255].repeat(width as usize * height as usize)
}
fn header(request: &Request, body: &[u8]) -> Header {
    Header { schema: 1, nonce: request.nonce, pages: 3, page: request.page,
        length: body.len(), error: None, text: None, pdf_edge: request.pdf_edge,
        page_size: Some((595., 842.)), raster_size: None, pdf_tile: request.pdf_tile }
}
fn raster_header(request: &Request, body: &[u8], width: u32, height: u32) -> Header {
    Header { raster_size: Some((width, height)), ..header(request, body) }
}
fn packet(header: &Header, body: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(header).unwrap();
    let mut bytes = MAGIC.to_vec(); bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&json); bytes.extend_from_slice(body); bytes
}

#[test]
fn pdf_response_carries_original_dip_geometry_and_real_raster() {
    let request = request(); let body = raster(1000, 1400); let header = raster_header(&request, &body, 1000, 1400);
    let frame = decode_response(packet(&header, &body), &request, true).unwrap();
    assert_eq!(frame.page_size, Some((595., 842.)));
    assert_eq!((frame.page, frame.pages), (0, 3));
    let pixels = frame.pdf_pixels.unwrap();
    assert_eq!((pixels.width, pixels.height), (1000, 1400));
    assert_eq!(pixels.bgra, body);
}

#[test]
fn pdf_tile_replies_must_match_the_requested_section() {
    let mut request = request();
    request.pdf_tile = Some(PdfTile { tile: crate::model::pdf::Tile { column: 1, row: 3, columns: 2, rows: 8, column_span: 1, row_span: 3 }, rotation: 90 });
    let body = raster(80, 110);
    let mut reply = raster_header(&request, &body, 80, 110);
    assert!(decode_response(packet(&reply, &body), &request, true).is_ok());
    reply.pdf_tile.as_mut().unwrap().tile.row = 2;
    assert!(decode_response(packet(&reply, &body), &request, true).is_err());
    request.pdf_tile.as_mut().unwrap().tile.column_span = u16::MAX;
    assert!(request_kind(&request).is_err());
    request.pdf_tile.as_mut().unwrap().tile.columns = 0;
    assert!(request_kind(&request).is_err());
}

#[test]
fn stale_nonce_page_edge_and_schema_cannot_be_accepted_as_a_current_pdf() {
    let request = request(); let body = raster(1, 1);
    for change in 0..4 {
        let mut h = raster_header(&request, &body, 1, 1);
        match change { 0 => h.nonce += 1, 1 => h.page += 1, 2 => h.pdf_edge = Some(500), _ => h.schema += 1 }
        assert!(decode_response(packet(&h, &body), &request, true).is_err());
    }
}

#[test]
fn missing_non_finite_or_unreasonable_pdf_metadata_is_rejected() {
    let request = request(); let body = raster(1, 1);
    for size in [None, Some((0., 842.)), Some((595., -1.)), Some((f32::NAN, 842.)), Some((595., f32::INFINITY)), Some((1_000_001., 842.))] {
        let mut h = raster_header(&request, &body, 1, 1); h.page_size = size;
        assert!(decode_response(packet(&h, &body), &request, true).is_err());
    }
    for (pages, page) in [(0, 0), (1, 1)] {
        let mut r = self::request(); r.page = page; let mut h = raster_header(&r, &body, 1, 1); h.pages = pages;
        assert!(decode_response(packet(&h, &body), &r, true).is_err());
    }
}

#[test]
fn raster_dimensions_and_length_are_checked_even_with_valid_page_geometry() {
    let request = request();
    for (width, height) in [(2001, 1), (1733, 1733)] {
        let body = raster(width, height); let h = raster_header(&request, &body, width, height);
        assert!(decode_response(packet(&h, &body), &request, true).is_err());
    }
    let mut small = self::request(); small.pdf_edge = Some(500);
    let body = raster(500, 501); let h = raster_header(&small, &body, 500, 501);
    assert!(decode_response(packet(&h, &body), &small, true).is_err());
    let truncated = raster(1, 1); let h = raster_header(&small, &truncated, 2, 1);
    assert!(decode_response(packet(&h, &truncated), &small, true).is_err());
}

#[test]
fn non_pdf_images_keep_their_one_megabyte_limit_and_cannot_receive_pdf_metadata() {
    let mut r = request(); r.pdf_edge = None; r.poster = true;
    let body = vec![0; 1_000_000]; let mut h = header(&r, &body); h.pages = 0; h.page_size = None;
    assert!(decode_response(packet(&h, &body), &r, true).is_ok());
    let larger = vec![0; 1_000_001]; h.length = larger.len();
    assert!(decode_response(packet(&h, &larger), &r, true).is_err());
    let body = raster(1, 1); h.length = body.len(); h.page_size = Some((1., 1.));
    assert!(decode_response(packet(&h, &body), &r, true).is_err());
    h.page_size = None; h.raster_size = Some((1, 1));
    assert!(decode_response(packet(&h, &body), &r, true).is_err());
}

#[test]
fn pdf_mode_does_not_widen_limits_for_conflicting_or_invalid_requests() {
    for edge in [0, fm_platform_windows::pdf_preview::MAX_EDGE + 1, u32::MAX] {
        let mut r = request(); r.pdf_edge = Some(edge); assert!(request_kind(&r).is_err());
    }
    for kind in 0..3 {
        let mut r = request();
        match kind { 0 => r.poster = true, 1 => r.office = true, _ => r.thumbnail_edge = Some(500) }
        assert!(request_kind(&r).is_err());
    }
    let mut legacy = request(); legacy.pdf_edge = None;
    assert!(matches!(request_kind(&legacy).unwrap(), DecodeKind::Pdf(500)));
}

#[test]
fn truncated_overlong_and_malicious_header_frames_are_rejected_without_large_allocation() {
    let r = request(); let body = raster(1, 1); let h = raster_header(&r, &body, 1, 1); let good = packet(&h, &body);
    for length in [0, 7, 8, 11, good.len() - 1] {
        assert!(decode_response(good[..length].to_vec(), &r, true).is_err());
    }
    let mut tail = good.clone(); tail.push(0);
    assert!(decode_response(tail, &r, true).is_err());
    let mut oversized_header = MAGIC.to_vec(); oversized_header.extend_from_slice(&4097u32.to_le_bytes());
    assert!(decode_response(oversized_header, &r, true).is_err());
    let mut h = h; h.length = usize::MAX;
    assert!(decode_response(packet(&h, &[]), &r, true).is_err());
    assert!(decode_response(vec![0; PDF_FRAME_BYTES as usize + 1], &r, true).is_err());
}

#[test]
fn decoder_failure_cannot_publish_pixels_or_fabricated_page_metadata() {
    let r = request(); let body = raster(1, 1); let mut h = raster_header(&r, &body, 1, 1);
    assert!(decode_response(packet(&h, &body), &r, false).is_err());
    h.error = Some("owned failure".into());
    assert!(decode_response(packet(&h, &body), &r, true).is_err());
    h.length = 0; h.pages = 0; h.page_size = None; h.raster_size = None;
    let error = decode_response(packet(&h, &[]), &r, true).err().unwrap();
    assert_eq!(error.to_string(), "owned failure");
}

#[test]
fn office_text_protocol_stays_separate_and_needs_no_pdf_geometry() {
    let mut r = request(); r.pdf_edge = None; r.office = true;
    let mut h = header(&r, &[]); h.pages = 0; h.page_size = None; h.text = Some("bounded office content".into());
    let frame = decode_response(packet(&h, &[]), &r, true).unwrap();
    assert_eq!(frame.text.as_deref(), Some("bounded office content")); assert!(frame.page_size.is_none());
    let content_limit = crate::office::content::WIRE;
    h.text = Some("x".repeat(content_limit));
    assert_eq!(decode_response(packet(&h, &[]), &r, true).unwrap().text.unwrap().len(), content_limit);
    h.text = Some("x".repeat(content_limit + 1));
    assert!(decode_response(packet(&h, &[]), &r, true).is_err());
    h.text = None; assert!(decode_response(packet(&h, &[]), &r, true).is_err());
}
