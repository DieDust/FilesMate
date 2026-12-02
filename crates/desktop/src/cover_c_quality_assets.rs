//! Target-size C shells for GPUI Img's vendored fixed factor of two.
//! No stock ZIP, file icon, global SVG loader, logo or layout changes.
const REAR: &str = include_str!("../assets/file-icons/format/cover-c-rear.svg");
const CLOSED: &str = include_str!("../assets/file-icons/format/cover-c-closed.svg");
const DEEP_REAR: &str = include_str!("../assets/file-icons/format/cover-c-deep-rear.svg");
const EXTENTS: [u16; 12] = [48, 64, 80, 96, 120, 144, 192, 240, 288, 384, 480, 512];
pub(crate) fn resource(layer: &str, edge: f32, dpi: f32) -> Option<String> {
    if !matches!(layer, "empty" | "back" | "front" | "rear" | "closed" | "deep-rear" | "child") || !edge.is_finite()
        || !dpi.is_finite() || dpi <= 0.0 || !(16.0..=256.0).contains(&edge)
    {
        return None;
    }
    let target = (edge*dpi).ceil().clamp(1.0,512.0) as u16;
    let bucket = EXTENTS.iter().copied().find(|n| *n >= target).unwrap_or(512);
    Some(format!("filesmate/cover-c-shell/{layer}/{bucket}.svg"))
}
pub(crate) fn load(path: &str) -> Option<Vec<u8>> {
    if path == "filesmate/cover-c-closed.svg" {
        return Some(CLOSED.as_bytes().to_vec());
    }
    if path == "filesmate/cover-c-deep-rear.svg" {
        return Some(DEEP_REAR.as_bytes().to_vec());
    }
    if path == "filesmate/cover-c-rear.svg" {
        return Some(REAR.as_bytes().to_vec());
    }
    let path = path.strip_prefix("filesmate/cover-c-shell/")?.strip_suffix(".svg")?;
    let (layer, size) = path.split_once('/')?;
    let physical = size.parse::<u16>().ok()?;
    if !EXTENTS.contains(&physical) || size != physical.to_string() {
        return None;
    }
    let old = match layer {
        "empty" => include_str!("../assets/file-icons/format/cover-c-empty.svg"),
        "back" => include_str!("../assets/file-icons/format/cover-c-back.svg"),
        "rear" => REAR,
        "closed" => CLOSED,
        "deep-rear" => DEEP_REAR,
        "front" => include_str!("../assets/file-icons/format/cover-c-front.svg"),
        "child" => include_str!("../assets/file-icons/format/cover-c-child-folder.svg"),
        _ => return None,
    };
    // Retain exact paths/positions and 0 0 64 64 viewBox; change only
    // the native SVG viewport the fixed 2x color rasterizer consumes.
    let half=physical/2;
    if !old.contains("width=\"64\" height=\"64\"") { return None; }
    Some(old.replacen("width=\"64\" height=\"64\"",
        &format!("width=\"{half}\" height=\"{half}\""),1).into_bytes())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_sizes_and_resource_bounds() {
        for (dip,dpi,expected) in [(16.,1.,48),(32.,1.5,48),(48.,1.,48),(48.,2.,96),(96.,1.,96),(96.,2.,192)] {
            for layer in ["empty","back","front","rear","closed","deep-rear","child"] {
                let name=resource(layer,dip,dpi).unwrap();
                assert_eq!(name,format!("filesmate/cover-c-shell/{layer}/{expected}.svg"));
                let svg=String::from_utf8(load(&name).unwrap()).unwrap();
                assert!(svg.contains("viewBox=\"0 0 64 64\""));
                assert!(svg.contains(&format!("width=\"{}\" height=\"{}\"",expected/2,expected/2)));
            }
        }
        assert!(load("filesmate/cover-c-shell/empty/00192.svg").is_none());
        assert!(load("filesmate/cover-c-shell/front/2048.svg").is_none());
        assert!(load("filesmate/zip.svg").is_none());
        assert!(load("filesmate/cover-c-inner-lip.svg").is_none());
        assert!(resource("inner-lip",96.,2.).is_none());
    }
}
