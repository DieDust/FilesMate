//! Exercises production content metrics against actual preferences and main-view geometry.
#[path = "../../desktop/src/ui_style/content_metrics.rs"]
mod content_metrics;
#[allow(dead_code)]
#[path = "../../desktop/src/search_ui/result_layout.rs"]
mod result_layout;
#[allow(dead_code)]
#[path = "../../desktop/src/views/geometry.rs"]
mod geometry;

use content_metrics::ContentMetrics;
use fm_contracts::{Skin, ThemeSnapshot};
use fm_settings::Preferences;
use geometry::{Geometry, LayoutKind};

fn main_name_size(theme: &ThemeSnapshot) -> f32 {
    Geometry::new(
        LayoutKind::Details,
        800.,
        theme.row_height,
        theme.font_size,
        theme.gap,
        48.,
        100,
    )
    .name_size
}

#[test]
fn search_theme_sizes_follow_main_preferences_at_min_max_and_fractional_values() {
    for (name, details) in [(10., 10.), (13., 12.), (24., 20.), (12.5, 10.25)] {
        let prefs = Preferences {
            name_size: name,
            details_size: details,
            ..Default::default()
        };
        prefs.validate().unwrap();
        let theme = prefs.theme(1);
        let content = ContentMetrics::new(&theme);
        assert_eq!(content.name_size, main_name_size(&theme));
        assert_eq!(content.name_size, name);
        assert_eq!(content.details_size, details);
        assert!(content.input_height >= content.name_size * 1.5 + 4.);
    }
}

#[test]
fn search_theme_two_line_rows_fit_text_icon_and_existing_padding_across_supported_sizes() {
    for name in [10., 13., 18., 24.] {
        for details in [10., 12., 16., 20.] {
            for gap in [0., 4., 8., 16., 32.] {
                let prefs = Preferences {
                    name_size: name,
                    details_size: details,
                    ..Default::default()
                };
                let mut theme = prefs.theme(2);
                theme.gap = gap;
                let content = ContentMetrics::new(&theme);
                let padding = gap.max(4.) / 4.;
                let text_height = (name * 1.5).ceil() + (details * 1.5).ceil();
                assert!(content.quick_result_height >= text_height + padding);
                let row = result_layout::measure(480., name, details, content.input_height,
                    content.quick_result_height, 32., gap);
                let lines = (name * 1.25).ceil() + (details * 1.25).ceil().max(18.) + 4.;
                assert!(row.height >= lines + padding);
                assert!(row.height >= 32. + 4. && row.height >= content.input_height);
            }
        }
    }
}

#[test]
fn search_theme_existing_profile_roundtrip_has_no_search_font_override() {
    let mut original = serde_json::to_value(Preferences::default()).unwrap();
    original["font"] = "Microsoft YaHei UI".into();
    original["name_size"] = 17.5.into();
    original["details_size"] = 14.25.into();
    let prefs: Preferences = serde_json::from_value(original.clone()).unwrap();
    prefs.validate().unwrap();
    for skin in [Skin::Light, Skin::Dark, Skin::Forest] {
        let mut themed = prefs.clone();
        themed.skin = skin;
        let snapshot = themed.theme(9);
        assert_eq!(snapshot.font, "Microsoft YaHei UI");
        let content = ContentMetrics::new(&snapshot);
        assert_eq!(content.name_size, 17.5);
        assert_eq!(content.details_size, 14.25);
    }
    assert_eq!(serde_json::to_value(prefs).unwrap(), original);
}

#[test]
fn search_theme_refresh_uses_new_snapshot_without_a_sticky_19_dip_query_floor() {
    let mut prefs = Preferences::default();
    prefs.name_size = 24.;
    prefs.details_size = 20.;
    let large = ContentMetrics::new(&prefs.theme(1));
    prefs.name_size = 10.;
    prefs.details_size = 10.;
    let small = ContentMetrics::new(&prefs.theme(2));
    assert_eq!(small.name_size, 10.);
    assert!(small.name_size < 19.);
    assert!(small.input_height < large.input_height);
    assert!(small.quick_result_height < large.quick_result_height);
    assert_eq!(large.name_size, 24.); // The old render snapshot remains immutable.
}
