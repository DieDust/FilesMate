//! Settings supply display order; each result source supplies its executable columns.
use crate::ordering::SortColumn;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Projection {
    pub fields: Vec<SortColumn>,
    pub unknown_ids: Vec<String>,
    pub duplicate_ids: Vec<String>,
}
/// Consumes Management.visible_sort_order without defining another persistence format.
pub fn project(visible_sort_order: &[String]) -> Projection {
    let mut out = Projection {
        fields: vec![],
        unknown_ids: vec![],
        duplicate_ids: vec![],
    };
    let mut seen = Vec::new();
    for id in visible_sort_order {
        if seen.contains(id) {
            out.duplicate_ids.push(id.clone());
            continue;
        }
        seen.push(id.clone());
        match SortColumn::from_id(id).filter(|column| SortColumn::AVAILABLE.contains(column)) {
            Some(column) => out.fields.push(column),
            None => out.unknown_ids.push(id.clone()),
        }
    }
    out
}
/// Configuration visibility cannot manufacture backend support.
pub fn supported(column: SortColumn, source_columns: &[SortColumn]) -> bool {
    SortColumn::AVAILABLE.contains(&column) && source_columns.contains(&column)
}
/// A hidden active field remains active; keyboard entry focuses a visible choice.
pub fn focus_column(active: SortColumn, visible: &[SortColumn]) -> Option<SortColumn> {
    visible
        .iter()
        .copied()
        .find(|column| *column == active)
        .or_else(|| visible.first().copied())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).into()).collect()
    }
    #[test]
    fn settings_default_six_preserve_exact_order() {
        let input = ids(&["name", "modified", "type", "size", "created", "tags"]);
        assert_eq!(
            project(&input)
                .fields
                .iter()
                .map(|column| column.id())
                .collect::<Vec<_>>(),
            input
        );
    }
    #[test]
    fn hidden_fields_stay_absent_and_configured_order_survives() {
        assert_eq!(
            project(&ids(&["path", "name"])).fields,
            vec![SortColumn::FullPath, SortColumn::Name]
        );
        assert!(project(&[]).fields.is_empty());
    }
    #[test]
    fn unknown_duplicate_and_priority_values_never_become_fake_commands() {
        let out = project(&ids(&["future-field", "tags", "tags", "priority"]));
        assert_eq!(out.fields, vec![SortColumn::Tags]);
        assert_eq!(out.unknown_ids, vec!["future-field", "priority"]);
        assert_eq!(out.duplicate_ids, vec!["tags"]);
    }
    #[test]
    fn displaying_a_field_requires_source_capability() {
        assert!(!supported(SortColumn::Created, &[SortColumn::Name]));
        assert!(supported(SortColumn::Tags, &SortColumn::AVAILABLE));
        assert!(!supported(SortColumn::Priority, &[SortColumn::Priority]));
    }
    #[test]
    fn hiding_active_sort_changes_only_entry_focus() {
        assert_eq!(
            focus_column(SortColumn::Tags, &[SortColumn::Name, SortColumn::Created]),
            Some(SortColumn::Name)
        );
        assert_eq!(
            focus_column(SortColumn::Tags, &[SortColumn::Name, SortColumn::Tags]),
            Some(SortColumn::Tags)
        );
        assert_eq!(focus_column(SortColumn::Tags, &[]), None);
    }
}
