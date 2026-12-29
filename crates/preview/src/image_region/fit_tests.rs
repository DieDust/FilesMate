use super::*;

fn sample() -> View {
    let file = LocatedFile {
        id: fm_contracts::FileId {
            volume: 1,
            object: 2,
        },
        path: r"C:\test.jpg".into(),
    };
    View {
        source: Source {
            file,
            width: 6,
            height: 4,
            bytes: 100,
            modified: 1,
            changed: 2,
        },
        region: Region {
            x: 0,
            y: 0,
            width: 6,
            height: 4,
        },
        width: 3,
        height: 2,
    }
}

#[test]
fn fit_satisfies_the_inspector_but_never_a_crop_or_higher_density() {
    let mut view = sample();
    assert!(view.covered_by_fit(3, 2));
    assert!(view.covered_by_fit(6, 4));
    assert!(!view.covered_by_fit(3, 1));
    assert!(!view.covered_by_fit(2, 3));
    view.region.width = 4;
    assert!(!view.covered_by_fit(6, 4));
    view.region.x = 1;
    assert!(!view.covered_by_fit(6, 4));
}

#[test]
fn validated_fit_reuses_the_pipe_buffer_and_rejects_partial_or_stale_frames() {
    let view = sample();
    let file = view.source.file.clone();
    let mut request = Request {
        schema: 4,
        nonce: 29,
        file: file.clone(),
        operation: Operation::Fit { edge: 3 },
    };
    let meta = Response {
        schema: 4,
        nonce: 29,
        file,
        source: Some(view.source),
        region: Some(view.region),
        width: 3,
        height: 2,
        length: 24,
        error: None,
        raw_os_error: None,
        source_changed: false,
        process_read_bytes: 99,
    };
    let pixels: Vec<u8> = (0..24).collect();
    let buf = decoder::pixel_frame(MAGIC, &meta, HEADER, Some(&pixels)).unwrap();
    let ptr = buf.as_ptr();
    let mut short = buf.clone();
    short.pop();
    assert!(response(short, &request, true).is_err());
    let mut long = buf.clone();
    long.push(0);
    assert!(response(long, &request, true).is_err());
    let stale = buf.clone();
    let frame = response(buf, &request, true).unwrap();
    assert_eq!(frame.pixels.bgra.as_ptr(), ptr);
    assert_eq!(frame.pixels.bgra, pixels);
    request.nonce += 1;
    assert!(response(stale, &request, true).is_err());
}
