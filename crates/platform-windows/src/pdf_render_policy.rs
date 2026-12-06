//! Shared, allocation-bounded PDF raster policy. No WinRT or display-DPI calls.
use std::io;

pub const DEFAULT_EDGE: u32 = 500;
pub const MAX_EDGE: u32 = 2800;
pub const MAX_PIXELS: u64 = 3_000_000;
pub const MAX_PNG_BYTES: usize = 12_100_000;
pub const MAX_PAGE_DIP: f32 = 1_000_000.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Standard,
    High,
}

impl Quality {
    pub const ALL: [Self; 2] = [Self::Standard, Self::High];

    pub fn limits(self) -> (u32, u64, f64) {
        match self {
            Self::Standard => (2000, 2_000_000, 1.0),
            Self::High => (MAX_EDGE, MAX_PIXELS, 1.4),
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn validate_edge(edge: u32) -> io::Result<()> {
    if (1..=MAX_EDGE).contains(&edge) { Ok(()) }
    else { Err(io::Error::new(io::ErrorKind::InvalidInput, "PDF target edge exceeds budget")) }
}

pub fn validate_page_size(width: f32, height: f32) -> io::Result<()> {
    if width.is_finite() && height.is_finite() && width > 0. && height > 0.
        && width <= MAX_PAGE_DIP && height <= MAX_PAGE_DIP {
        Ok(())
    } else { Err(invalid("invalid PDF page dimensions")) }
}

/// Aspect-preserving integer raster bounds, rounded down so neither the requested
/// edge nor the total-pixel budget can be exceeded by rounding.
pub fn fit_page(width_dip: f32, height_dip: f32, edge: u32) -> io::Result<(u32, u32)> {
    validate_edge(edge)?;
    validate_page_size(width_dip, height_dip)?;
    fit_ratio(f64::from(width_dip), f64::from(height_dip), edge)
}

fn fit_ratio(width: f64, height: f64, edge: u32) -> io::Result<(u32, u32)> {
    let scale = (f64::from(edge) / width.max(height))
        .min((MAX_PIXELS as f64 / (width * height)).sqrt());
    let width = (width * scale).floor().clamp(1., f64::from(edge)) as u32;
    let height = (height * scale).floor().clamp(1., f64::from(edge)) as u32;
    validate_raster(width, height, edge)?;
    Ok((width, height))
}

pub fn validate_raster(width: u32, height: u32, edge: u32) -> io::Result<()> {
    validate_edge(edge)?;
    if width == 0 || height == 0 || width > edge || height > edge
        || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(invalid("PDF raster dimensions exceed budget"));
    }
    Ok(())
}

/// WinRT documents DestinationWidth/Height as DIPs. If its actual encoded raster
/// is larger than requested, shrink the DIP destination using that observation,
/// not the DPI of an unrelated display. Caller permits only one such retry.
pub fn reduced_destination(destination: (u32, u32), actual: (u32, u32), edge: u32) -> io::Result<(u32, u32)> {
    validate_edge(edge)?;
    if actual.0 == 0 || actual.1 == 0 || destination.0 == 0 || destination.1 == 0 {
        return Err(invalid("invalid PDF raster dimensions"));
    }
    let (fit_width, fit_height) = fit_ratio(f64::from(actual.0), f64::from(actual.1), edge)?;
    let correction = (f64::from(fit_width) / f64::from(actual.0))
        .min(f64::from(fit_height) / f64::from(actual.1));
    let next = (
        (f64::from(destination.0) * correction).floor().max(1.) as u32,
        (f64::from(destination.1) * correction).floor().max(1.) as u32,
    );
    if next == destination || next.0 > destination.0 || next.1 > destination.1 {
        return Err(invalid("PDF raster cannot satisfy the requested bounds"));
    }
    Ok(next)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 { crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1))); }
    }
    !crc
}

/// Read only the PNG IHDR. Pixel decompression remains the bounded image
/// decoder's responsibility; this prevents dimensions being trusted from JSON.
pub fn png_dimensions(bytes: &[u8]) -> io::Result<(u32, u32)> {
    if bytes.len() < 33 || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
        || bytes[8..12] != 13u32.to_be_bytes() || &bytes[12..16] != b"IHDR"
        || crc32(&bytes[12..29]) != u32::from_be_bytes(bytes[29..33].try_into().unwrap()) {
        return Err(invalid("invalid PDF PNG header"));
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if width == 0 || height == 0 || bytes[26] != 0 || bytes[27] != 0 || bytes[28] > 1 {
        return Err(invalid("invalid PDF PNG dimensions or format"));
    }
    let legal_depth = match bytes[25] {
        0 => matches!(bytes[24], 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(bytes[24], 8 | 16),
        3 => matches!(bytes[24], 1 | 2 | 4 | 8),
        _ => false,
    };
    if !legal_depth { return Err(invalid("invalid PDF PNG color format")); }
    Ok((width, height))
}

pub fn validate_png(bytes: &[u8], edge: u32) -> io::Result<(u32, u32)> {
    if bytes.len() > MAX_PNG_BYTES { return Err(invalid("PDF PNG exceeds message budget")); }
    let dimensions = png_dimensions(bytes)?;
    validate_raster(dimensions.0, dimensions.1, edge)?;
    Ok(dimensions)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes()); bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.extend_from_slice(&crc32(&bytes[12..29]).to_be_bytes()); bytes
    }
    #[test]
    fn portrait_landscape_and_square_obey_both_independent_limits() {
        for (width, height) in [(595., 842.), (842., 595.), (1000., 1000.), (1., 10000.), (10000., 1.)] {
            for edge in [1, 499, 500, 1000, 1600, 2000] {
                let (w, h) = fit_page(width, height, edge).unwrap();
                assert!(w > 0 && h > 0 && w <= edge && h <= edge);
                assert!(u64::from(w) * u64::from(h) <= MAX_PIXELS);
                assert!((f64::from(w) / f64::from(h) - f64::from(width) / f64::from(height)).abs()
                    <= f64::from(width) / f64::from(height) / f64::from(h) + 1.);
            }
        }
        assert_eq!(fit_page(1000., 1000., MAX_EDGE).unwrap(), (1732, 1732));
    }
    #[test]
    fn invalid_request_and_non_finite_document_geometry_fail_before_rendering() {
        for edge in [0, MAX_EDGE + 1, u32::MAX] { assert!(fit_page(595., 842., edge).is_err()); }
        for (w, h) in [(0., 1.), (-1., 1.), (1., f32::NAN), (f32::INFINITY, 1.), (1., 1_000_001.)] {
            assert!(fit_page(w, h, 2000).is_err());
        }
    }
    #[test]
    fn a_small_edge_does_not_bypass_total_pixels_or_allow_zero_sized_rasters() {
        for dimensions in [(0, 1), (1, 0), (2000, 1501), (2001, 1), (u32::MAX, u32::MAX)] {
            assert!(validate_raster(dimensions.0, dimensions.1, 2000).is_err());
        }
        assert!(validate_raster(2000, 1000, 2000).is_ok());
    }
    #[test]
    fn output_is_checked_from_png_header_instead_of_claimed_request_geometry() {
        assert_eq!(validate_png(&header(1200, 1600), 2000).unwrap(), (1200, 1600));
        assert!(validate_png(&header(2000, 2000), 2000).is_err());
        assert!(validate_png(&header(2001, 10), 2000).is_err());
        assert!(validate_png(&header(500, 501), 500).is_err());
    }
    #[test]
    fn truncated_corrupt_or_non_png_headers_are_not_dimension_evidence() {
        let valid = header(100, 100);
        for length in 0..33 { assert!(png_dimensions(&valid[..length]).is_err()); }
        let mut corrupt = valid.clone(); corrupt[16] ^= 1;
        assert!(png_dimensions(&corrupt).is_err());
        let mut non_png = valid; non_png[0] = 0;
        assert!(png_dimensions(&non_png).is_err());
    }
    #[test]
    fn a_compressed_payload_budget_is_enforced_independently_of_dimensions() {
        let mut bytes = header(1, 1); bytes.resize(MAX_PNG_BYTES, 0);
        assert!(validate_png(&bytes, 2000).is_ok());
        bytes.push(0); assert!(validate_png(&bytes, 2000).is_err());
    }
    #[test]
    fn measured_scaling_correction_does_not_assume_the_system_or_owner_dpi() {
        for actual in [(2800, 3500), (3200, 4000), (4800, 6000)] {
            let next = reduced_destination((1280, 1600), actual, 2000).unwrap();
            assert!(next.0 < 1280 && next.1 < 1600);
            let actual_width = (f64::from(actual.0) * f64::from(next.0) / 1280.).ceil() as u32;
            let actual_height = (f64::from(actual.1) * f64::from(next.1) / 1600.).ceil() as u32;
            assert!(validate_raster(actual_width, actual_height, 2000).is_ok());
        }
        assert!(reduced_destination((1, 1), (4000, 4000), 1).is_err());
    }
}
