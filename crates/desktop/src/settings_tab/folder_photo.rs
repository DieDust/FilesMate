//! Bounded presentation of decoded BGRA: center-cover, rounded photo edge and a
//! slight physical rotation. No filesystem, decoder, timer or persistent cache.
#[derive(Clone, Copy, Debug)]
pub struct Card {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub degrees: f32,
    pub pad: f32,
}
impl Card {
    pub fn bounds(self) -> (f32, f32, f32, f32) {
        let (s, c) = self.degrees.to_radians().sin_cos();
        let width = self.width * c.abs() + self.height * s.abs() + self.pad * 2.;
        let height = self.height * c.abs() + self.width * s.abs() + self.pad * 2.;
        (
            self.x + (self.width - width) / 2.,
            self.y + (self.height - height) / 2.,
            width,
            height,
        )
    }
}
/// Index zero is the frontmost real image. Paint the back image first.
pub fn card(edge: f32, count: usize, index: usize) -> Card {
    let count = count.clamp(1, 3);
    let i = index.min(count - 1);
    let (x, y, w, h, degrees) = match (count, i) {
        (1, _) => (22., 39., 84., 62., 0.),
        (2, 0) => (20., 43., 62., 60., -4.),
        (2, _) => (60., 28., 52., 70., 6.),
        (3, 0) => (20., 45., 57., 58., -4.),
        (3, 1) => (40., 31., 56., 69., 6.),
        _ => (67., 19., 46., 77., 8.),
    };
    let scale = edge / 128.;
    Card {
        x: x * scale,
        y: y * scale,
        width: w * scale,
        height: h * scale,
        degrees,
        pad: 2. * scale,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub card: Card,
    pub radius: f32,
    pub border: f32,
    pub frame: u32,
    pub scale: f32,
}
/// Physical print edges stay pale in both themes, using existing theme colors.
pub fn frame_color(raised: u32, text: u32) -> u32 {
    let lightness =
        |color: u32| ((color >> 16) & 255) * 2 + ((color >> 8) & 255) * 3 + (color & 255);
    if lightness(text) > lightness(raised) {
        text
    } else {
        raised
    }
}
/// One parameter source for the production presenter and offline pixel checks.
pub fn spec(
    edge: f32,
    count: usize,
    index: usize,
    control_radius: f32,
    frame: u32,
    scale: f32,
) -> Spec {
    let card = card(edge, count, index);
    Spec {
        card,
        radius: control_radius.max(0.).min(edge * 6. / 128.),
        border: (edge * 1.65 / 128.).max(0.75).min(card.width * 0.08),
        frame,
        scale,
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key([u32; 9]);
impl Spec {
    pub fn key(self) -> Key {
        Key([
            self.card.width.to_bits(),
            self.card.height.to_bits(),
            self.card.degrees.to_bits(),
            self.card.pad.to_bits(),
            self.radius.to_bits(),
            self.border.to_bits(),
            self.frame,
            self.scale.to_bits(),
            2,
        ])
    }
}

fn rounded_distance(x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let radius = radius.max(0.).min(w / 2.).min(h / 2.);
    let qx = x.abs() - w / 2. + radius;
    let qy = y.abs() - h / 2. + radius;
    qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius
}
fn over(dst: &mut [f32; 4], src: [f32; 4]) {
    for i in 0..3 {
        dst[i] = src[i] + dst[i] * (1. - src[3] / 255.);
    }
    dst[3] = src[3] + dst[3] * (1. - src[3] / 255.);
}
fn sample(width: u32, height: u32, bytes: &[u8], x: f32, y: f32) -> [f32; 4] {
    let x = x.clamp(0., width.saturating_sub(1) as f32);
    let y = y.clamp(0., height.saturating_sub(1) as f32);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(width - 1), (y0 + 1).min(height - 1));
    let mut pixel = [0.; 4];
    let mut opaque = true;
    for (xx, yy, weight) in [
        (x0, y0, (1. - x.fract()) * (1. - y.fract())),
        (x1, y0, x.fract() * (1. - y.fract())),
        (x0, y1, (1. - x.fract()) * y.fract()),
        (x1, y1, x.fract() * y.fract()),
    ] {
        let start = ((yy * width + xx) * 4) as usize;
        opaque &= bytes[start + 3] == 255;
        let alpha=bytes[start+3] as f32;
        // Decoders supply straight BGRA. Interpolate premultiplied colors so
        // RGB hidden under zero alpha cannot bleed into the photo edge.
        for c in 0..3 {
            pixel[c] += bytes[start + c] as f32 * (alpha/255.) * weight;
        }
        pixel[3] += alpha * weight;
    }
    if opaque {
        pixel[3] = 255.;
    }
    pixel
}

/// At most one source-sized derived buffer, with each output edge <= 500px.
/// The producer's existing raw+one-presentation byte reservation remains valid.
pub fn raster(width: u32, height: u32, bgra: &[u8], spec: Spec) -> Option<(u32, u32, Vec<u8>)> {
    let c = spec.card;
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || bgra.len() != width as usize * height as usize * 4
        || ![
            c.width,
            c.height,
            c.pad,
            c.degrees,
            spec.radius,
            spec.border,
            spec.scale,
        ]
        .iter()
        .all(|v| v.is_finite())
        || c.width <= 0.
        || c.height <= 0.
        || c.pad < 0.
        || spec.scale <= 0.
        || spec.border < 0.
        || spec.border * 2. >= c.width.min(c.height)
    {
        return None;
    }
    let (_, _, bw, bh) = c.bounds();
    let scale = spec
        .scale
        .min(500. / bw.max(bh))
        .min(((width as f64 * height as f64) / (bw as f64 * bh as f64)).sqrt() as f32);
    let ow = (bw * scale).floor().max(1.) as u32;
    let oh = (bh * scale).floor().max(1.) as u32;
    if ow > 500 || oh > 500 || ow as usize * oh as usize > width as usize * height as usize {
        return None;
    }
    let (s, cos) = c.degrees.to_radians().sin_cos();
    let inner_w = c.width - spec.border * 2.;
    let inner_h = c.height - spec.border * 2.;
    let cover = (width as f32 / inner_w).min(height as f32 / inner_h);
    let aa = (bw / ow as f32).max(bh / oh as f32);
    let frame = [
        (spec.frame & 255) as f32,
        ((spec.frame >> 8) & 255) as f32,
        ((spec.frame >> 16) & 255) as f32,
    ];
    let mut result = Vec::with_capacity(ow as usize * oh as usize * 4);
    let safe_inset = (spec.radius - spec.border).max(aa);
    for y in 0..oh {
        for x in 0..ow {
            let dx = (x as f32 + 0.5) * bw / ow as f32 - bw / 2.;
            let dy = (y as f32 + 0.5) * bh / oh as f32 - bh / 2.;
            let (lx, ly) = (dx * cos + dy * s, -dx * s + dy * cos);
            // Opaque photo interiors cover the frame and shadow completely.
            // Skip three distance calculations and two compositing passes there.
            if lx.abs() <= inner_w / 2. - safe_inset && ly.abs() <= inner_h / 2. - safe_inset {
                let pixel = sample(
                    width,
                    height,
                    bgra,
                    width as f32 / 2. + lx * cover - 0.5,
                    height as f32 / 2. + ly * cover - 0.5,
                );
                if pixel[3] == 255. {
                    result.extend(pixel.map(|v| v.round().clamp(0., 255.) as u8));
                    continue;
                }
            }
            let outer = rounded_distance(lx, ly, c.width, c.height, spec.radius);
            let shadow = rounded_distance(lx, ly - c.pad * 0.35, c.width, c.height, spec.radius);
            let fade = ((c.pad - shadow) / c.pad.max(aa)).clamp(0., 1.);
            let shadow_alpha = fade * fade * (3. - 2. * fade) * 18.;
            let mut p = [0., 0., 0., shadow_alpha];
            let coverage = (0.5 - outer / aa).clamp(0., 1.);
            over(
                &mut p,
                [
                    frame[0] * coverage,
                    frame[1] * coverage,
                    frame[2] * coverage,
                    255. * coverage,
                ],
            );
            let inner = rounded_distance(
                lx,
                ly,
                inner_w,
                inner_h,
                (spec.radius - spec.border).max(0.),
            );
            let coverage = (0.5 - inner / aa).clamp(0., 1.) * coverage;
            if coverage > 0. {
                let mut pixel = sample(
                    width,
                    height,
                    bgra,
                    width as f32 / 2. + lx * cover - 0.5,
                    height as f32 / 2. + ly * cover - 0.5,
                );
                for value in &mut pixel {
                    *value *= coverage;
                }
                over(&mut p, pixel);
            }
            // GPUI's texture blend consumes straight BGRA, not our temporary
            // premultiplied composition. Preserve edge RGB before GPU blending.
            if p[3]>0. {for c in 0..3 {p[c]=(p[c]*255./p[3]).clamp(0.,255.);}}
            else {p[..3].fill(0.);}
            result.extend(p.map(|v| v.round().clamp(0., 255.) as u8));
        }
    }
    Some((ow, oh, result))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn spec(edge: f32, count: usize, i: usize) -> Spec {
        Spec {
            card: card(edge, count, i),
            radius: edge * 4. / 128.,
            border: edge * 1.35 / 128.,
            frame: 0xf4f4f4,
            scale: 2.,
        }
    }
    #[test]
    fn approved_cards_overlap_and_each_rear_photo_rises_and_moves_right() {
        for edge in [48., 72., 80., 96., 128., 192., 256.] {
            for count in 1..=3 {
                let cards: Vec<_> = (0..count).map(|i| card(edge, count, i)).collect();
                for (i, c) in cards.iter().enumerate() {
                    let (x, y, w, h) = c.bounds();
                    assert!(x >= 0. && y >= 0. && x + w <= edge && y + h <= edge);
                    if i > 0 {
                        let front = cards[i - 1];
                        assert!(c.y < front.y && c.x > front.x);
                        assert!(
                            c.x < front.x + front.width && c.x + c.width > front.x + front.width
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn presentation_fits_existing_two_buffer_budget_at_every_size_and_dpi() {
        let bytes = vec![127; 80 * 50 * 4];
        for edge in [48., 72., 80., 96., 128., 192., 256.] {
            for count in 1..=3 {
                for i in 0..count {
                    for dpi in [1., 1.25, 1.5, 2., 3.] {
                        let mut s = spec(edge, count, i);
                        s.scale = dpi;
                        let (w, h, b) = raster(80, 50, &bytes, s).unwrap();
                        assert!(w <= 500 && h <= 500 && b.len() <= bytes.len());
                    }
                }
            }
        }
    }
    #[test]
    fn cover_preserves_bgra_channels_and_center_without_stretching() {
        let bytes: Vec<u8> = (0..50)
            .flat_map(|y| (0..100).flat_map(move |x| [x as u8, y as u8, 173, 255]))
            .collect();
        let s = spec(128., 1, 0);
        let (w, h, b) = raster(100, 50, &bytes, s).unwrap();
        let p = ((h / 2 * w + w / 2) * 4) as usize;
        assert!((b[p] as i32 - 50).abs() <= 2 && (b[p + 1] as i32 - 25).abs() <= 2);
        assert_eq!(b[p + 2], 173);
        assert_eq!(b[p + 3], 255);
        assert!(b.chunks_exact(4).any(|p| p[3] == 0));
    }
    #[test]
    fn presentation_key_changes_for_theme_dpi_and_photo_geometry() {
        let s = spec(80., 3, 0);
        let mut next = s;
        next.frame = 0x112233;
        assert_ne!(s.key(), next.key());
        next = s;
        next.scale = 1.5;
        assert_ne!(s.key(), next.key());
        assert_ne!(s.key(), spec(80., 3, 1).key());
        assert_ne!(s.key(), spec(48., 3, 0).key());
    }
    #[test]
    fn rejects_bad_buffers_and_nonfinite_geometry_before_allocation() {
        let s = spec(48., 1, 0);
        assert!(raster(0, 1, &[], s).is_none());
        assert!(raster(2, 2, &[0; 3], s).is_none());
        for value in [f32::NAN, f32::INFINITY, -1.] {
            let mut next = s;
            next.scale = value;
            assert!(raster(1, 1, &[0; 4], next).is_none());
        }
    }
}

#[cfg(test)] mod straight_alpha_regression {
 use super::*;
 #[test] fn transparent_and_translucent_source_colors_compose_over_frame_in_straight_bgra() {
  let spec=Spec {card:card(128.,1,0),radius:4.,border:1.35,frame:0x406080,scale:1.};
  for (pixel,expected) in [([220u8,50,10,0],[128i32,96,64]),([180,40,10,128],[154,68,37])] {
   let bytes=pixel.repeat(64*64);let (w,h,b)=raster(64,64,&bytes,spec).unwrap();let at=((h/2*w+w/2)*4) as usize;
   for channel in 0..3 {assert!((b[at+channel] as i32-expected[channel]).abs()<=1,"pixel {pixel:?}, channel {channel}: {:?}",&b[at..at+4]);}
   assert_eq!(b[at+3],255);
  }
  let white=[255u8;4].repeat(64*64);let (_,_,b)=raster(64,64,&white,Spec {frame:0xffffff,..spec}).unwrap();
  assert!(b.chunks_exact(4).any(|p|p[3]>40&&p[3]<230&&p[0] as u16>p[3] as u16+10&&p[0]==p[1]&&p[1]==p[2]),"antialias pixels must retain straight RGB rather than premultiplied RGB");
 }
}
