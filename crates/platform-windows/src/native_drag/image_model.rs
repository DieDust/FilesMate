//! Original built-in fallback artwork. Straight-alpha BGRA, no file decoding.
pub(super) const MAX_ITEMS: usize = 1024;
pub(super) const MAX_EDGE: usize = 228;
pub(super) const MAX_BYTES: usize = MAX_EDGE * 198 * 4;

pub(super) struct Image {
    pub width: usize,
    pub height: usize,
    pub bgra: Vec<u8>,
    pub icons: usize,
    pub total: usize,
    pub hotspot: (i32, i32),
}
struct Canvas { width: usize, height: usize, scale: f32, pixels: Vec<u8> }
impl Canvas {
    fn rectangle(&mut self, x: f32, y: f32, width: f32, height: f32, color: [u8; 4]) {
        let x0 = (x * self.scale).floor().max(0.) as usize;
        let y0 = (y * self.scale).floor().max(0.) as usize;
        let x1 = ((x + width) * self.scale).ceil().max(0.) as usize;
        let y1 = ((y + height) * self.scale).ceil().max(0.) as usize;
        for py in y0.min(self.height)..y1.min(self.height) {
            for px in x0.min(self.width)..x1.min(self.width) {
                let at = (py * self.width + px) * 4;
                let dst = &mut self.pixels[at..at + 4];
                let sa = color[3] as u32; let da = dst[3] as u32;
                let a = sa + (da * (255 - sa) + 127) / 255;
                for c in 0..3 {
                    let sum = color[c] as u32 * sa + (dst[c] as u32 * da * (255 - sa) + 127) / 255;
                    dst[c] = if a == 0 { 0 } else { ((sum + a / 2) / a).min(255) as u8 };
                }
                dst[3] = a as u8;
            }
        }
    }
    fn icon(&mut self, directory: bool, offset: f32) {
        self.rectangle(offset + 5., offset + 8., 46., 44., [96, 76, 64, 64]);
        if directory {
            self.rectangle(offset + 3., offset + 7., 22., 9., [56, 171, 239, 255]);
            self.rectangle(offset + 2., offset + 13., 44., 31., [46, 155, 223, 255]);
            self.rectangle(offset + 3., offset + 18., 42., 25., [77, 191, 249, 255]);
        } else {
            self.rectangle(offset + 6., offset + 3., 31., 43., [170, 158, 145, 255]);
            self.rectangle(offset + 7., offset + 4., 29., 41., [246, 245, 242, 255]);
            self.rectangle(offset + 27., offset + 4., 9., 10., [225, 220, 210, 255]);
            for y in [21., 27., 33.] { self.rectangle(offset + 12., offset + y, 18., 2., [160, 151, 140, 255]); }
        }
    }
    fn number(&mut self, text: &str) {
        const DIGITS: [[u8; 7]; 10] = [
            [14,17,19,21,25,17,14], [4,12,4,4,4,4,14], [14,17,1,2,4,8,31],
            [30,1,1,14,1,1,30], [2,6,10,18,31,2,2], [31,16,16,30,1,1,30],
            [14,16,16,30,17,17,14], [31,1,2,4,8,8,8], [14,17,17,14,17,17,14],
            [14,17,17,15,1,1,14],
        ];
        let width = (text.len() as f32 * 9. + 10.).max(24.);
        let left = 76. - width;
        self.rectangle(left, 44., width, 22., [190, 103, 38, 255]);
        let start = left + (width - (text.len() as f32 * 9. - 1.5)) / 2.;
        for (index, digit) in text.bytes().enumerate() {
            for (row, bits) in DIGITS[(digit - b'0') as usize].into_iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        self.rectangle(start + index as f32 * 9. + col as f32 * 1.5,
                            49.5 + row as f32 * 1.5, 1.5, 1.5, [255, 255, 255, 255]);
                    }
                }
            }
        }
    }
}
pub(super) fn compose(directory: &[bool], total: usize, dpi: u32) -> Result<Image, &'static str> {
    if total == 0 || total > MAX_ITEMS || directory.len() != total.min(3) {
        return Err("Invalid drag image item count");
    }
    let scale = dpi.clamp(96, 288) as f32 / 96.;
    let width = (76. * scale).ceil() as usize;
    let height = (66. * scale).ceil() as usize;
    let bytes = width.checked_mul(height).and_then(|n| n.checked_mul(4)).ok_or("Drag image overflow")?;
    if width > MAX_EDGE || bytes > MAX_BYTES { return Err("Drag image exceeds pixel budget"); }
    let mut canvas = Canvas { width, height, scale, pixels: vec![0; bytes] };
    for (index, &folder) in directory.iter().enumerate().rev() { canvas.icon(folder, index as f32 * 7.); }
    canvas.number(&total.to_string());
    Ok(Image { width, height, bgra: canvas.pixels, icons: directory.len(), total,
        hotspot: ((12. * scale).round() as i32, (10. * scale).round() as i32) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn count_is_full_captured_total_and_never_more_than_three_icons() {
        for count in [1, 2, 3, 42, 1024] {
            let image = compose(&vec![false; count.min(3)], count, 96).unwrap();
            assert_eq!(image.icons, count.min(3)); assert_eq!(image.total, count);
        }
        assert!(compose(&[], 0, 96).is_err());
        assert!(compose(&[false; 3], 1025, 96).is_err());
        assert!(compose(&[false; 4], 4, 96).is_err());
        assert!(compose(&[false], 42, 96).is_err());
    }
    #[test]
    fn physical_scale_is_applied_once_and_bounded() {
        for (dpi, width, height) in [(96,76,66),(120,95,83),(144,114,99),(192,152,132),(288,228,198),(960,228,198)] {
            let image=compose(&[true,false,true],3,dpi).unwrap();
            assert_eq!((image.width,image.height),(width,height));
            assert_eq!(image.bgra.len(),width*height*4); assert!(image.bgra.len()<=MAX_BYTES);
            assert!(image.hotspot.0>=0 && image.hotspot.0<width as i32);
            assert!(image.hotspot.1>=0 && image.hotspot.1<height as i32);
        }
    }
    #[test]
    fn first_captured_item_is_frontmost_and_alpha_remains_straight() {
        let front_folder=compose(&[true,false,false],3,96).unwrap();
        let front_file=compose(&[false,true,true],3,96).unwrap();
        let at=(20*76+10)*4;
        assert_ne!(&front_folder.bgra[at..at+4],&front_file.bgra[at..at+4]);
        assert!(front_folder.bgra.chunks_exact(4).any(|p|p[3]>0&&p[3]<255&&p[0]>p[3]));
        assert!(front_folder.bgra.chunks_exact(4).all(|p|p[3]!=0||p[..3]==[0,0,0]));
        assert_eq!(&front_folder.bgra[..4],&[0,0,0,0]);
    }
    #[test]
    fn badge_changes_with_total_not_only_icon_sample() {
        let three=compose(&[true,false,true],3,96).unwrap();
        let many=compose(&[true,false,true],1024,96).unwrap();
        assert_eq!(&three.bgra[..44*76*4],&many.bgra[..44*76*4]);
        assert_ne!(&three.bgra[44*76*4..],&many.bgra[44*76*4..]);
    }
}
