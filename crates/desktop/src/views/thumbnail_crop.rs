//! Presentation-only center crop of already decoded BGRA. No IO, decode or resampling.
pub fn center(width: u32, height: u32, bgra: &[u8], ratio: f32) -> Option<(u32, u32, Vec<u8>)> {
    if width == 0
        || height == 0
        || width > 500
        || height > 500
        || !ratio.is_finite()
        || ratio <= 0.
        || bgra.len() != width as usize * height as usize * 4
    {
        return None;
    }
    let (w, h) = if width as f32 / height as f32 > ratio {
        (
            ((height as f32 * ratio).round() as u32).clamp(1, width),
            height,
        )
    } else {
        (
            width,
            ((width as f32 / ratio).round() as u32).clamp(1, height),
        )
    };
    let x = (width - w) / 2;
    let y = (height - h) / 2;
    let mut bytes = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = (row as usize * width as usize + x as usize) * 4;
        bytes.extend_from_slice(&bgra[start..start + w as usize * 4]);
    }
    Some((w, h, bytes))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pixels(w: u32, h: u32) -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, 7, 255]))
            .collect()
    }
    #[test]
    fn thumbnail_cover_crop_preserves_center_pixels_without_stretching() {
        let (w, h, b) = center(20, 10, &pixels(20, 10), 1.).unwrap();
        assert_eq!((w, h), (10, 10));
        assert_eq!(&b[..4], &[5, 0, 7, 255]);
        let (w, h, b) = center(10, 20, &pixels(10, 20), 1.).unwrap();
        assert_eq!((w, h), (10, 10));
        assert_eq!(&b[..4], &[0, 5, 7, 255]);
    }
    #[test]
    fn thumbnail_slot_aspects_remain_inside_original_buffers() {
        for edge in [48., 72., 128., 256.] {
            for count in 1..=3 {
                for slot in super::super::folder_cover::layout(edge, count)
                    .into_iter()
                    .flatten()
                {
                    let ratio = (slot.width - 2.).max(1.) / (slot.height - 2.).max(1.);
                    let (w, h, bytes) = center(320, 180, &pixels(320, 180), ratio).unwrap();
                    assert!(w <= 320 && h <= 180);
                    assert_eq!(bytes.len(), w as usize * h as usize * 4);
                    assert!((w as f32 / h as f32 - ratio).abs() < 0.02);
                }
            }
        }
    }
    #[test]
    fn thumbnail_invalid_buffers_or_dimensions_are_rejected_before_copy() {
        for (w, h, b, ratio) in [
            (0, 1, vec![], 1.),
            (501, 1, vec![], 1.),
            (2, 2, vec![0; 3], 1.),
            (1, 1, vec![0; 4], f32::NAN),
            (1, 1, vec![0; 4], 0.),
        ] {
            assert!(center(w, h, &b, ratio).is_none());
        }
    }
}
