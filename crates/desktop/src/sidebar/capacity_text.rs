//! Compact the healthy reading while preserving qualifications and failure notices.
pub(crate) fn compact(label: &str, used_marker: &str) -> String {
    let Some((numbers, qualification)) = label.split_once(used_marker) else {
        return label.to_owned();
    };
    let Some((used, total)) = numbers.split_once(" / ") else {
        return format!("{numbers}{qualification}");
    };
    let Some((amount, unit)) = used.rsplit_once(' ') else {
        return format!("{numbers}{qualification}");
    };
    let Some((_, total_unit)) = total.rsplit_once(' ') else {
        return format!("{numbers}{qualification}");
    };
    if unit == total_unit {
        format!("{amount} / {total}{qualification}")
    } else {
        format!("{numbers}{qualification}")
    }
}
/// Keep the two amounts intact. Never elide digits or infer a reading from an
/// error message. The row tooltip and accessibility name retain the full text.
pub(super) fn fit_reading(
    reading: &str,
    fraction: f32,
    mut fits: impl FnMut(&str) -> bool,
) -> String {
    if fits(reading) {
        return reading.to_owned();
    }
    let tight = reading.replace(" / ", "/");
    if fits(&tight) {
        return tight;
    }
    let tight = tight.replace(' ', "");
    if fits(&tight) {
        return tight;
    }
    let percent = format!("{:.0}%", fraction * 100.);
    if fits(&percent) { percent } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_unit_is_shown_once_without_changing_the_reading() {
        assert_eq!(
            compact("259.3 GiB / 300 GiB | used 86%", " | used"),
            "259.3 / 300 GiB 86%"
        );
    }
    #[test]
    fn different_units_are_preserved() {
        assert_eq!(
            compact("900 GiB / 1.9 TiB | used 46%", " | used"),
            "900 GiB / 1.9 TiB 46%"
        );
    }
    #[test]
    fn unreadable_or_pending_capacity_is_never_presented_as_zero() {
        for label in ["Pending", "Reading failed", "Unavailable"] {
            assert_eq!(compact(label, " | used"), label);
        }
    }
    #[test]
    fn quota_qualification_survives_compaction() {
        assert_eq!(compact("250 GiB / 300 GiB | used (user quota)", " | used"),
            "250 / 300 GiB (user quota)");
    }

    #[test]
    fn narrow_rows_tighten_the_separator_before_switching_to_a_percentage() {
        let reading = "484.4 / 599.7 GiB";
        let fit = |width: usize| fit_reading(reading, 0.808, |s| s.len() <= width);
        assert_eq!(fit(17), reading);
        assert_eq!(fit(15), "484.4/599.7 GiB");
        assert_eq!(fit(14), "484.4/599.7GiB");
        assert_eq!(fit(13), "81%");
        assert_eq!(fit(2), "");
        assert_eq!(fit_reading("900 GiB / 1.9 TiB", 0.46, |s| s.len() <= 13), "900GiB/1.9TiB");
    }
}
