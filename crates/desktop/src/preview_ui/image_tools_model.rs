//! Presentation arithmetic only; no clock, media ownership or decoder state.

pub(super) fn zoom_label(zoom: f32) -> String {
    if zoom.is_finite() && zoom > 0. {
        let percent=f64::from(zoom)*100.;
        if percent>=10. {format!("{percent:.0}%")}else if percent>=1. {format!("{percent:.1}%")}else if percent>=0.01 {format!("{percent:.3}%")}else{format!("{percent:.2e}%")}
    } else {
        "\u{2014}".into()
    }
}

pub(super) fn time_label(milliseconds: u64) -> String {
    // Preserve actual subsecond animation time; five characters at most, like mm:ss.
    if milliseconds < 1000 { return format!("{milliseconds}ms"); }
    let seconds = milliseconds / 1000;
    let hours = seconds / 3600;
    let minutes = seconds / 60 % 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(super) fn progress(elapsed: u64, duration: Option<u64>) -> Option<f32> {
    let duration = duration.filter(|duration| *duration > 0)?;
    Some((elapsed as f64 / duration as f64).clamp(0., 1.) as f32)
}

/// Pointer coordinates and the painted track use the same logical-pixel span.
pub(super) fn seek_fraction(pointer: f32, left: f32, width: f32, inset: f32) -> Option<f32> {
    if ![pointer, left, width, inset].iter().all(|v| v.is_finite())
        || inset < 0. || width <= inset * 2.
    {
        return None;
    }
    Some(((pointer - left - inset) / (width - inset * 2.)).clamp(0., 1.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_zoom_and_elapsed_labels_keep_their_units() {
        assert_eq!(zoom_label(1.), "100%");
        assert_eq!(zoom_label(0.035), "3.5%");
        assert_eq!(zoom_label(0.0005), "0.050%");
        assert_eq!(zoom_label(1.42), "142%");
        assert_eq!(zoom_label(f32::NAN), "\u{2014}");
        assert_eq!(time_label(0), "0ms");
        assert_eq!(time_label(540), "540ms");
        assert_eq!(time_label(999), "999ms");
        assert_eq!(time_label(1000), "00:01");
        assert_eq!(time_label(2_999), "00:02");
        assert_eq!(time_label(3_662_000), "1:01:02");
    }

    #[test]
    fn only_an_actual_positive_duration_admits_a_seekable_timeline() {
        assert_eq!(progress(1000, None), None);
        assert_eq!(progress(1000, Some(0)), None);
        assert_eq!(progress(1000, Some(4000)), Some(0.25));
        assert_eq!(progress(5000, Some(4000)), Some(1.));
    }

    #[test]
    fn seek_maps_the_painted_track_and_clamps_outside_drag_positions() {
        assert_eq!(seek_fraction(106., 100., 112., 6.), Some(0.));
        assert_eq!(seek_fraction(156., 100., 112., 6.), Some(0.5));
        assert_eq!(seek_fraction(206., 100., 112., 6.), Some(1.));
        assert_eq!(seek_fraction(-100., 100., 112., 6.), Some(0.));
        assert_eq!(seek_fraction(999., 100., 112., 6.), Some(1.));
        assert_eq!(seek_fraction(0., 0., 12., 6.), None);
        assert_eq!(seek_fraction(f32::NAN, 0., 112., 6.), None);
    }
}

pub(super)fn reset_action(native_pixels:bool,language:&str,legacy:&str)->String{
 if !native_pixels{return legacy.to_owned();}
 match language{"en-US"=>"Reset to 100%","ja-JP"=>"100%に戻す","zh-TW"=>"還原至 100%",_=>"恢复至 100%"}.to_owned()
}
pub(super)fn zoom_accessible(zoom:f32,action:&str)->String{format!("{} · {action}",zoom_label(zoom))}
#[cfg(test)]mod accessible_tests{
 use super::*;
 #[test]fn actual_value_changes_and_native_reset_action_agrees(){let action=reset_action(true,"zh-CN","old fit");assert_eq!(zoom_accessible(0.035,&action),"3.5% · 恢复至 100%");assert_eq!(zoom_accessible(1.,&action),"100% · 恢复至 100%");assert_eq!(zoom_accessible(1.25,&action),"125% · 恢复至 100%");}
 #[test]fn native_reset_is_localized_without_changing_legacy_fit_policy(){assert_eq!(reset_action(true,"en-US","old"),"Reset to 100%");assert_eq!(reset_action(true,"zh-TW","old"),"還原至 100%");assert_eq!(reset_action(true,"ja-JP","old"),"100%に戻す");assert_eq!(reset_action(false,"zh-CN","适合窗口"),"适合窗口");}
}
