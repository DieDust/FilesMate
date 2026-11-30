//! Only explicit radio groups share a moving background; commands and toggles do not.
use super::super::model::{Item, Kind};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Group {
    pub key: u64,
    pub members: Vec<u64>,
    pub selected: Option<u64>,
}
pub(super) fn groups(items: &[Item]) -> Vec<Group> {
    let mut declared: BTreeMap<u64, Vec<&Item>> = BTreeMap::new();
    for item in items {
        if item.kind == Kind::Command {
            if let Some(group) = item.selection_group {
                declared.entry(group).or_default().push(item);
            }
        }
    }
    declared.into_iter().filter_map(|(key, items)| {
        let members: Vec<_> = items.iter().map(|item| item.id).collect();
        let selected: Vec<_> = items.iter().filter(|item| item.enabled && item.selected).map(|item| item.id).collect();
        // Invalid/multiselect declarations fall back to ordinary row paint.
        (members.len() >= 2 && members.iter().copied().collect::<BTreeSet<_>>().len() == members.len() && selected.len() <= 1)
            .then(|| Group { key, members, selected: selected.first().copied() })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_directions_and_order_are_independent_even_without_separators() {
        let rows = [Item::command(1,"name").selected(true).radio(1),Item::command(2,"type").selected(false).radio(1),
            Item::command(3,"up").selected(false).radio(3),Item::command(4,"down").selected(true).radio(3)];
        let groups=groups(&rows);
        assert_eq!(groups.len(),2);assert_eq!(groups[0].members,vec![1,2]);
        assert_eq!(groups[0].selected,Some(1));assert_eq!(groups[1].selected,Some(4));
    }
    #[test]
    fn independent_checkboxes_and_commands_never_enter_a_radio_group() {
        let rows=[Item::command(1,"hidden").selected(true),Item::command(2,"extensions").selected(false),Item::command(3,"apply")];
        assert!(groups(&rows).is_empty());
    }
    #[test]
    fn disabled_and_removed_selection_leave_no_stale_background() {
        let mut rows=[Item::command(1,"one").selected(true).radio(1),Item::command(2,"two").selected(false).radio(1)];
        rows[0].enabled=false;assert_eq!(groups(&rows)[0].selected,None);
        rows[1].selected=true;assert_eq!(groups(&rows)[0].selected,Some(2));
        assert!(groups(&rows[..1]).is_empty());
    }
    #[test]
    fn malformed_radio_declarations_cannot_animate_multiple_selections() {
        let rows=[Item::command(1,"one").selected(true).radio(1),Item::command(2,"two").selected(true).radio(1)];
        assert!(groups(&rows).is_empty());
        let duplicate=[Item::command(1,"one").radio(1),Item::command(1,"two").radio(1)];
        assert!(groups(&duplicate).is_empty());
    }
}
