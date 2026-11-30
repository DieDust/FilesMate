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
}
