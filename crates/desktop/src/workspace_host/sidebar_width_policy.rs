//! Persisted intent and temporary viewport fitting are separate measurements.
use fm_settings::sidebar::{MIN_WIDTH,MAX_WIDTH};
pub fn preferred(width:f32)->u16 {
    if !width.is_finite(){return MIN_WIDTH;}
    width.round().clamp(f32::from(MIN_WIDTH),f32::from(MAX_WIDTH)) as u16
}
pub fn displayed(preferred:f32,viewport:f32)->f32 {
    let viewport=if viewport.is_finite(){viewport.max(0.)}else{0.};
    let preferred=if preferred.is_finite(){preferred.clamp(28.,f32::from(MAX_WIDTH))}else{f32::from(MIN_WIDTH)};
    preferred.min((viewport-160.).max(28.))
}
#[cfg(test)]mod tests {use super::{preferred,displayed};
 #[test]fn narrow_fitting_does_not_change_the_normal_width_intent(){let saved=preferred(360.);assert_eq!(saved,360);assert_eq!(displayed(f32::from(saved),440.),280.);assert_eq!(displayed(f32::from(saved),1200.),360.);assert_eq!(saved,360);}
 #[test]fn bounds_are_finite_and_legacy_compact_default_is_preserved(){assert_eq!(preferred(1.),176);assert_eq!(preferred(9999.),480);assert_eq!(preferred(f32::NAN),176);assert_eq!(displayed(52.,600.),52.);for width in [0.,160.,440.,900.,f32::NAN]{assert!(displayed(400.,width).is_finite());}}
}
