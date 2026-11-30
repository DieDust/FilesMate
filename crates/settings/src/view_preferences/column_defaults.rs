//! Main-directory defaults; explicit legacy/user column orders remain authoritative.
use crate::Column;

pub const LEGACY: &[Column] = &[
    Column::Name, Column::Location, Column::Type, Column::Size, Column::Modified, Column::Tags,
];
pub const DIRECTORY: &[Column] = &[
    Column::Name, Column::Type, Column::Size, Column::Modified, Column::Created, Column::Tags,
];
pub const RECURSIVE: &[Column] = &[
    Column::Location, Column::Name, Column::Type, Column::Size, Column::Modified, Column::Created, Column::Tags,
];

pub fn resolve(columns: &[Column], customized: bool, recursive: bool) -> &[Column] {
    if customized || columns != LEGACY {
        columns
    } else if recursive {
        RECURSIVE
    } else {
        DIRECTORY
    }
}

pub fn materialize(columns: &mut Vec<Column>, customized: &mut bool) {
    *columns = resolve(columns, *customized, false).to_vec();
    *customized = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_profile_has_view_specific_defaults() {
        assert!(!resolve(LEGACY, false, false).contains(&Column::Location));
        assert_eq!(&resolve(LEGACY, false, true)[..2], &[Column::Location, Column::Name]);
        assert!(resolve(LEGACY, false, false).contains(&Column::Created));
        assert!(resolve(LEGACY, false, true).contains(&Column::Created));
    }

    #[test]
    fn legacy_custom_visibility_and_order_are_never_rewritten() {
        for custom in [
            vec![Column::Name],
            vec![Column::Size, Column::Name, Column::Location],
            vec![Column::Name, Column::FullPath, Column::Modified],
        ] {
            for recursive in [false, true] {
                assert_eq!(resolve(&custom, false, recursive), custom.as_slice());
            }
        }
    }

    #[test]
    fn explicit_legacy_order_can_be_selected_again() {
        for recursive in [false, true] {
            assert_eq!(resolve(LEGACY, true, recursive), LEGACY);
        }
    }

    #[test]
    fn enabling_location_and_reordering_it_survives_the_legacy_default_shape() {
        let mut columns = LEGACY.to_vec();
        let mut customized = false;
        materialize(&mut columns, &mut customized);
        assert_eq!(columns, DIRECTORY);
        columns.retain(|column| *column != Column::Created);
        columns.insert(1, Column::Location);
        assert_eq!(columns, LEGACY);
        materialize(&mut columns, &mut customized);
        assert_eq!(resolve(&columns, customized, false), LEGACY);
        assert_eq!(resolve(&columns, customized, true), LEGACY);
    }
}
