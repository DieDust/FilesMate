//! Stable view column ids for the host's existing complete Search query dispatcher.
use fm_settings::Column;
pub fn id(column: Column) -> Option<&'static str> {
    Some(column.id())
}
pub fn from_id(id: &str) -> Option<Column> {
    Column::from_id(id)
}
/// Toggle the displayed direction, keeping a new column in the current direction.
pub fn descending_for_click(current: Option<Column>, descending: bool, next: Column) -> bool {
    if current == Some(next) {
        !descending
    } else {
        descending
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_click_uses_displayed_order_even_when_the_panel_has_another_draft() {
        assert!(descending_for_click(
            Some(Column::Name),
            false,
            Column::Name
        ));
        assert!(!descending_for_click(
            Some(Column::Name),
            true,
            Column::Name
        ));
        assert!(descending_for_click(Some(Column::Name), true, Column::Size));
        assert!(!descending_for_click(None, false, Column::Size));
    }
    #[test]
    fn eleven_native_ids_round_trip_with_tags_and_reject_priority() {
        for column in Column::ALL {
            assert_eq!(from_id(id(column).unwrap()), Some(column));
        }
        assert_eq!(id(Column::Tags), Some("tags"));
        assert_eq!(from_id("tags"), Some(Column::Tags));
        assert_eq!(from_id("priority"), None);
        assert_eq!(id(Column::FullPath), Some("path"));
    }
}
