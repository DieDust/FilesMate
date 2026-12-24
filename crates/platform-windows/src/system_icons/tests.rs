use super::model::*;

#[test]
fn fixture_legacy_mask_and_antialias_preserve_transparency_without_white_frame() {
    // Transparent, opaque white, half-covered colored edge, opaque black.
    // Native bitmap alpha is deliberately zero: coverage comes from draw results.
    let black = [0, 0, 0, 0, 255, 255, 255, 0, 32, 64, 128, 0, 0, 0, 0, 0];
    let white = [255, 255, 255, 0, 255, 255, 255, 0, 159, 191, 255, 0, 0, 0, 0, 0];
    assert_eq!(
        recover_alpha(&black, &white).unwrap(),
        [0, 0, 0, 0, 255, 255, 255, 255, 64, 128, 255, 128, 0, 0, 0, 255]
    );
    assert!(recover_alpha(&[255, 0, 0, 0], &[0, 255, 255, 0]).is_err());
}

#[test]
fn fixtures_key_by_type_and_physical_size_without_accepting_paths() {
    assert_eq!(
        IconKey::for_name("A.PDF", false, 18., 2.),
        IconKey::for_name("B.pdf", false, 18., 2.)
    );
    assert_eq!(IconKey::for_name("A.pdf", false, 18., 2.).pixels, 48);
    assert_eq!(IconKey::for_name("A.pdf", false, 18., 1.).pixels, 24);
    assert_eq!(IconKey::for_name("anything.exe", true, 30., 1.).extension, "");
    assert_eq!(IconKey::for_name("file.foo bar", false, 30., 1.).extension, "");
    assert_eq!(IconKey::for_name("file.pdf", false, f32::NAN, 1.).pixels, 32);
    assert_eq!(IconKey::for_name("file.pdf", false, 300., 4.).pixels, MAX_EDGE);
}

#[test]
fn ico_prefers_an_exact_or_larger_frame_in_any_order() {
    let directory = |sizes: &[u8]| sizes.iter().flat_map(|size| {
        let mut row = [0u8; 16];
        row[..2].fill(*size);
        row
    }).collect::<Vec<_>>();
    let classic = directory(&[48, 32, 16]);
    for (edge, expected) in [(16, 16), (24, 32), (32, 32), (40, 48), (96, 96)] {
        assert_eq!(ico_load_edge(&classic, edge), expected);
    }
    assert_eq!(ico_load_edge(&directory(&[16, 0]), 96), 256);
    assert_eq!(ico_load_edge(&directory(&[0, 16, 128]), 96), 128);
}

#[test]
fn ico_is_keyed_by_source_version_and_display_size() {
    let id = fm_contracts::FileId { volume: 3, object: 45 };
    let key = |name: &str, stamp, scale| IconKey::for_icon_file(name.into(), id, stamp, 16., scale);
    let path = r"C:\Pictures\favicon.ICO";
    let icon = key(path, (15000, 1), 2.).unwrap();
    assert!(icon.is_resource());
    assert_eq!(icon.pixels, 32);
    assert_ne!(icon, IconKey::for_name("favicon.ico", false, 16., 2.));
    assert_ne!(icon, key(path, (15000, 1), 1.).unwrap());
    assert_ne!(icon, key(path, (15000, 2), 2.).unwrap());
    assert_ne!(icon, key(r"C:\Pictures\other.ico", (15000, 1), 2.).unwrap());
    for bad in [r"C:\Pictures\bad.exe", "relative.ico", r"\\host\share\a.ico"] {
        assert!(key(bad, (16, 1), 1.).is_none());
    }
    let mut missing_stamp = icon;
    missing_stamp.file.as_mut().unwrap().stamp = None;
    assert!(missing_stamp.validate().is_err());
}

#[test]
fn fixture_protocol_rejects_wrong_size_extra_bytes_and_transparent_mattes() {
    let key = IconKey::for_name("fixture.pdf", false, 16., 1.);
    let mut frame = MAGIC.to_vec();
    frame.extend_from_slice(&16u16.to_le_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.resize(HEADER + 16 * 16 * 4, 0);
    assert_eq!(decode(&frame, &key).unwrap().bgra.len(), 16 * 16 * 4);
    frame[HEADER] = 255;
    assert!(decode(&frame, &key).is_err());
    frame[HEADER] = 0;
    frame.push(0);
    assert!(decode(&frame, &key).is_err());
    assert!(decode(&frame[..10], &key).is_err());
}
#[test]
fn packaged_icon_key_rejects_paths_and_associations() {
    assert!(super::IconKey::for_packaged_app(r"C:\bad.exe", 24., 1.).is_none());
    let mut key = super::IconKey::for_packaged_app("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", 24., 1.).unwrap();
    assert!(key.is_resource());
    key.extension = "lnk".into();
    assert!(key.validate().is_err());
}

#[test]
#[ignore = "requires Windows Calculator"]
fn live_packaged_icon() {
    let key = super::IconKey::for_packaged_app("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", 24., 1.).unwrap();
    let pixels = super::native::extract(&key).unwrap();
    assert_eq!(pixels.edge, 24);
    assert!(pixels.bgra.chunks_exact(4).any(|p| p[3] > 100));
}

#[test]
fn shell_location_keys_are_typed_and_separate_from_file_associations() {
    use super::{IconKey, ShellLocation};
    let mut key = IconKey::for_location(ShellLocation::Downloads, 16., 1.5);
    assert!(key.is_resource());
    assert_eq!(key.pixels, 24);
    assert_ne!(key, IconKey::for_name("", true, 16., 1.5));
    assert_eq!(serde_json::from_slice::<IconKey>(&serde_json::to_vec(&key).unwrap()).unwrap(), key);
    assert!(key.validate().is_ok());
    key.extension = "exe".into();
    assert!(key.validate().is_err());
}

#[test]
fn only_jumbo_icons_confined_to_the_upper_left_need_a_smaller_source() {
    let mut frame = super::Pixels { edge: 64, bgra: vec![0; 64 * 64 * 4] };
    assert!(!frame.has_jumbo_padding());
    frame.bgra[(11 * 64 + 11) * 4 + 3] = 255;
    assert!(frame.has_jumbo_padding());
    frame.bgra[(32 * 64 + 32) * 4 + 3] = 255;
    assert!(!frame.has_jumbo_padding());
    let small = super::Pixels { edge: 24, bgra: vec![255; 24 * 24 * 4] };
    assert!(!small.has_jumbo_padding());
}
