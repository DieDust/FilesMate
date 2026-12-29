//! The UI addresses the oriented image. Clip in encoded coordinates first,
//! then apply the EXIF transform to only the scaled visible pixels.
use super::model::{self, Plan, Rect};
use image::metadata::Orientation;
use std::io;

pub(super) fn dimensions((w, h): (u32, u32), rotation: Option<Orientation>) -> (u32, u32) {
    if rotation.is_some_and(|d| d.to_exif() >= 5) {
        (h, w)
    } else {
        (w, h)
    }
}

pub(super) fn source_plan(
    display: Plan,
    original: (u32, u32),
    rotation: Option<Orientation>,
) -> io::Result<Plan> {
    let (width, height) = dimensions(original, rotation);
    let r = display.rect;
    model::region(r, width, height)?;
    let kind = rotation.map_or(1, Orientation::to_exif);
    let x = if matches!(kind, 2 | 3 | 6 | 7) {
        width - r.x - r.width
    } else {
        r.x
    };
    let y = if matches!(kind, 3 | 4 | 7 | 8) {
        height - r.y - r.height
    } else {
        r.y
    };
    let rect = if kind >= 5 {
        Rect {
            x: y,
            y: x,
            width: r.height,
            height: r.width,
        }
    } else {
        Rect { x, y, ..r }
    };
    model::region(rect, original.0, original.1)?;
    let (width, height) = dimensions((display.width, display.height), rotation);
    Ok(Plan {
        rect,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_oriented_zoom_region_matches_the_full_image() {
        let raw = image::RgbaImage::from_fn(9, 7, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
        for tag in 1..=8 {
            let dir = Orientation::from_exif(tag).unwrap();
            let mut whole = image::DynamicImage::ImageRgba8(raw.clone());
            whole.apply_orientation(dir);
            let rect = Rect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            };
            let plan = source_plan(
                Plan {
                    rect,
                    width: 3,
                    height: 4,
                },
                (9, 7),
                Some(dir),
            )
            .unwrap();
            let r = plan.rect;
            assert_eq!((r.width, r.height), (plan.width, plan.height));
            let mut crop = image::DynamicImage::ImageRgba8(
                image::imageops::crop_imm(&raw, r.x, r.y, r.width, r.height).to_image(),
            );
            crop.apply_orientation(dir);
            assert_eq!(crop, whole.crop_imm(1, 2, 3, 4), "orientation {tag}");
        }
    }
}
