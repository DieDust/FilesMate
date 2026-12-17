//! In-place capability updates; no window or dispatch authority lives here.
use super::{Item, Kind, Model, Navigation};

pub(super) fn reconcile_items(old: &[Item], fresh: Vec<Item>) -> Vec<Item> {
    let mut incoming=std::collections::BTreeSet::new();
    collect_ids(&fresh,&mut incoming);
    reconcile_level(old,fresh,&incoming)
}
fn collect_ids(items:&[Item],ids:&mut std::collections::BTreeSet<u64>) {
    for item in items {
        if item.id!=0 {ids.insert(item.id);}
        if let Kind::Submenu(children)=&item.kind {collect_ids(children,ids);}
    }
}
fn reconcile_level(old:&[Item],fresh:Vec<Item>,incoming:&std::collections::BTreeSet<u64>)->Vec<Item> {
    let mut fresh=fresh.into_iter().map(Some).collect::<Vec<_>>();
    let mut out=Vec::new();
    for previous in old {
        if previous.kind==Kind::Separator {out.push(previous.clone());continue;}
        if let Some(index)=fresh.iter().position(|row|row.as_ref().is_some_and(|row|row.id==previous.id)) {
            let mut row=fresh[index].take().unwrap();
            if let (Kind::Submenu(before),Kind::Submenu(after))=(&previous.kind,&mut row.kind) {
                *after=reconcile_level(before,std::mem::take(after),incoming);
            }
            out.push(row);
        } else {
            // A command relocated into/out of a submenu is represented by its
            // fresh node. Do not retain a disabled duplicate at the old path.
            // Truly absent predictions still fail closed below.
            if previous.id!=0 && incoming.contains(&previous.id) {continue;}
            let mut row=previous.clone();row.enabled=false;
            // A disappeared submenu must not leave executable cached children.
            if let Kind::Submenu(children)=&mut row.kind {
                *children=reconcile_level(children,Vec::new(),incoming);
            }
            out.push(row);
        }
    }
    let mut appended=false;
    for row in fresh.into_iter().flatten() {
        if row.kind==Kind::Separator {continue;}
        if !appended && !out.is_empty() && out.last().is_some_and(|row|row.kind!=Kind::Separator) {
            out.push(Item::separator());
        }
        appended=true;out.push(row);
    }
    out
}

pub(super) fn retain_navigation(before:&Model,after:&Model,nav:&Navigation)->Navigation {
    let mut ids=Vec::new();let mut path=Vec::new();
    for &index in &nav.branch {
        if let Some(item)=before.at(&path).get(index) {ids.push(item.id);} else {break;}
        path.push(index);
    }
    let cursor=nav.cursor.and_then(|index|before.at(&path).get(index)).map(|item|item.id);
    let quick=nav.quick_cursor.and_then(|index|before.quick.as_ref().and_then(|q|q.get(index))).map(|item|item.id);
    let mut branch=Vec::new();
    for id in ids {
        let Some(index)=after.at(&branch).iter().position(|i|i.id==id && i.focusable() && matches!(i.kind,Kind::Submenu(_))) else {break;};
        branch.push(index);
    }
    Navigation {
        cursor:cursor.and_then(|id|after.at(&branch).iter().position(|i|i.id==id && i.focusable()))
            .or_else(||after.at(&branch).iter().position(Item::focusable)),
        quick_cursor:quick.and_then(|id|after.quick.as_ref()?.iter().position(|i|i.id==id && i.focusable())),
        branch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id:u64)->Item{Item::command(id,format!("command-{id}"))}
    #[test]fn late_items_append_without_moving_known_commands(){
        let old=vec![row(1),Item::separator(),row(2),row(3)];
        let fresh=vec![row(1),row(9),row(2).enabled(false),row(3)];
        let next=reconcile_items(&old,fresh);
        assert_eq!(next.iter().filter(|i|i.id!=0).map(|i|i.id).collect::<Vec<_>>(),vec![1,2,3,9]);
        assert!(!next.iter().find(|i|i.id==2).unwrap().enabled);
        assert_eq!(next[1].kind,Kind::Separator);
    }
    #[test]fn missing_predictions_and_all_their_children_are_disabled(){
        let next=reconcile_items(&[Item::submenu(1,"native",vec![row(2),Item::submenu(3,"nested",vec![row(4)])])],vec![]);
        assert!(!next[0].enabled);
        let Kind::Submenu(children)=&next[0].kind else{panic!()};
        assert!(!children[0].enabled&&!children[1].enabled);
        let Kind::Submenu(grandchildren)=&children[1].kind else{panic!()};
        assert!(!grandchildren[0].enabled);
    }
    #[test]fn open_submenu_and_keyboard_target_survive_a_capability_update(){
        let before=Model::plain(vec![row(1),Item::submenu(2,"native",vec![row(3),row(4)])]);
        let after=Model::plain(reconcile_items(&before.items,vec![row(1),Item::submenu(2,"native",vec![row(9),row(3),row(4)])]));
        let nav=retain_navigation(&before,&after,&Navigation{branch:vec![1],cursor:Some(1),quick_cursor:None});
        assert_eq!(nav.branch,vec![1]);assert_eq!(nav.cursor,Some(1));
        assert_eq!(after.at(&nav.branch)[nav.cursor.unwrap()].id,4);
    }
    #[test]fn a_removed_or_disabled_branch_cannot_keep_a_stale_invocation_target(){
        let before=Model::plain(vec![row(1),Item::submenu(2,"native",vec![row(3)])]);
        let after=Model::plain(reconcile_items(&before.items,vec![row(1)]));
        let nav=retain_navigation(&before,&after,&Navigation{branch:vec![1],cursor:Some(0),quick_cursor:None});
        assert!(nav.branch.is_empty());assert_eq!(nav.cursor,Some(0));
        assert_eq!(after.items[nav.cursor.unwrap()].id,1);
    }
    fn occurrences<'a>(items:&'a [Item],id:u64,out:&mut Vec<&'a Item>){
        for item in items {if item.id==id{out.push(item);}if let Kind::Submenu(children)=&item.kind{occurrences(children,id,out);}}
    }
    #[test]fn native_pending_to_ready_has_one_enabled_relocated_entry(){
        let native=55019;let old=vec![row(1),row(native).enabled(false)];
        let fresh=vec![row(1),Item::shell_options(55100,"Windows extensions",vec![row(73000)],row(native))];
        let next=reconcile_items(&old,fresh);let mut found=vec![];occurrences(&next,native,&mut found);
        assert_eq!(found.len(),1);assert!(found[0].enabled);
        assert!(!next.iter().any(|item|item.id==native));
    }
    #[test]fn native_ready_to_failure_is_unique_disabled_and_explained(){
        let native=55019;let old=vec![Item::shell_options(55100,"Windows extensions",vec![row(73000)],row(native))];
        let failed=row(native).enabled(false).disabled_reason(Some("Native menu failed".into()));
        let next=reconcile_items(&old,vec![failed]);let mut found=vec![];occurrences(&next,native,&mut found);
        assert_eq!(found.len(),1);assert!(!found[0].enabled);assert_eq!(found[0].disabled_reason.as_deref(),Some("Native menu failed"));
        if let Kind::Submenu(children)=&next[0].kind{assert!(children.iter().all(|item|!item.enabled||item.kind==Kind::Separator));}
    }
    #[test]fn moves_between_nested_branches_do_not_duplicate_dispatch_ids(){
        let old=vec![Item::submenu(10,"old",vec![Item::submenu(11,"nested",vec![row(99)])]),Item::submenu(20,"new",vec![row(21)])];
        let fresh=vec![Item::submenu(10,"old",vec![]),Item::submenu(20,"new",vec![row(21),row(99)])];
        let next=reconcile_items(&old,fresh);let mut found=vec![];occurrences(&next,99,&mut found);assert_eq!(found.len(),1);assert!(found[0].enabled);
    }
    #[test]fn relocated_native_does_not_leave_old_index_as_native_target(){
        let before=Model::plain(vec![row(1),row(55019).enabled(false)]);
        let after=Model::plain(reconcile_items(&before.items,vec![row(1),Item::shell_options(55100,"Windows",vec![row(73000)],row(55019))]));
        let nav=retain_navigation(&before,&after,&Navigation{branch:vec![],cursor:Some(1),quick_cursor:None});
        assert!(nav.branch.is_empty());assert_eq!(after.at(&nav.branch)[nav.cursor.unwrap()].id,1);
    }

}


/// A large menu may have been pushed to the very top of the window.
/// A short replacement (e.g. an expired provider + Retry) belongs next
/// to its trigger, not at the previous content's clamped origin.
pub(super) fn first_collapsed_panel(
    before: &Model,
    after: &Model,
    old: &[usize],
    new: &[usize],
) -> Option<usize> {
    (0..old.len().min(new.len())).find(|&depth| {
        let prior = before.at(&old[..=depth]);
        let fresh = after.at(&new[..=depth]);
        fresh.len() < prior.len()
            && fresh
                .first()
                .is_some_and(|first| first.kind == Kind::Heading)
    })
}

// The extension flyout can gain a full Shell inventory while the pointer
// is already over one of the package commands. Only handle a strict
// superset of uniform rows. Never keep a removed or stale capability.
pub(super) struct ExtensionAnchor {
    pub owner: u64,
    pub canonical_order: Vec<u64>,
}

/// Return the amount by which the upper edge moves. New rows fill the
/// space below the old list first. Insert whole rows above it if necessary.
pub(super) fn place_new_extensions(
    old: &[Item],
    fresh: &mut [Item],
    panel: crate::chrome_ui::layout::Rect,
    viewport_height: f32,
    row_height: f32,
    inset: f32,
) -> Option<(f32, Vec<u64>)> {
    use std::collections::BTreeMap;
    if old.is_empty()
        || fresh.len() < old.len()
        || row_height <= 0.
        || !row_height.is_finite()
        || !viewport_height.is_finite()
        || panel.height <= 0.
        || !panel.y.is_finite()
    {
        return None;
    }
    let row = |item: &Item| item.id != 0 && matches!(item.kind, Kind::Command | Kind::Submenu(_));
    if !old.iter().all(row) || !fresh.iter().all(row) {
        return None;
    }
    let by_id: BTreeMap<_, _> = old
        .iter()
        .enumerate()
        .map(|(index, item)| (item.id, (index, item)))
        .collect();
    let canonical_order: Vec<_> = fresh.iter().map(|item| item.id).collect();
    let count = fresh.len() - old.len();
    let free_below = (viewport_height - inset - panel.y - panel.height).max(0.);
    let below = ((free_below + 0.01) / row_height).floor() as usize;
    let above = (((panel.y - inset).max(0.) + 0.01) / row_height).floor() as usize;
    let prepend = count.saturating_sub(below).min(above);
    let mut ordinal = BTreeMap::new();
    let mut added = 0;
    for item in fresh.iter() {
        let index = match by_id.get(&item.id) {
            Some((i, before))
                if item.label == before.label
                    && std::mem::discriminant(&item.kind)
                        == std::mem::discriminant(&before.kind) =>
            {
                prepend + i
            }
            Some(_) => return None,
            None => {
                let i = added;
                added += 1;
                if i < prepend { i } else { old.len() + i }
            }
        };
        if ordinal.insert(item.id, index).is_some() {
            return None;
        }
    }
    if by_id.len() != old.len() || added != count {
        return None;
    }
    fresh.sort_by_key(|item| ordinal[&item.id]);
    Some((row_height * prepend as f32, canonical_order))
}

impl ExtensionAnchor {
    pub(super) fn restore(self, model: &mut Model) {
        let Some(Item {
            kind: Kind::Submenu(items),
            ..
        }) = model.items.iter_mut().find(|item| item.id == self.owner)
        else {
            return;
        };
        let order = self
            .canonical_order
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect::<std::collections::BTreeMap<_, _>>();
        items.sort_by_key(|item| order.get(&item.id).copied().unwrap_or(usize::MAX));
    }
}

impl super::MenuView {
    pub(super) fn restore_extension_order(&mut self) {
        if let Some(anchor) = self.extension_anchor.take() {
            anchor.restore(&mut self.model);
            self.rows.borrow_mut().clear();
        }
    }

    pub(super) fn anchor_extension_refresh(
        &mut self,
        model: &mut Model,
    ) -> Option<ExtensionAnchor> {
        if self.context_filter || !self.stable_root_position {
            return None;
        }
        let owner = self.progressive_owner?;
        let &index = self.navigation.branch.first()?;
        if self.model.items.get(index)?.id != owner {
            return None;
        }
        let (_, viewport, _) = self.stable_root?;
        let panel = *self.panel_regions.get(1)?;
        let (id, initial, _) = self.stable_children.first_mut()?;
        if *id != owner {
            return None;
        }
        let fresh = model.items.iter_mut().find(|item| item.id == owner)?;
        let Kind::Submenu(fresh) = &mut fresh.kind else {
            return None;
        };
        let row_height = crate::chrome_ui::metrics(&self.theme).menu_height;
        let (rise, canonical_order) = place_new_extensions(
            self.model.at(&[index]),
            fresh,
            panel,
            viewport.1,
            row_height,
            8.,
        )?;
        *initial = panel;
        initial.y -= rise;
        Some(ExtensionAnchor {
            owner,
            canonical_order,
        })
    }
}

#[cfg(test)]
mod progressive_tests {
    use super::*;
    use crate::chrome_ui::layout::Rect;
    fn row(id: u64) -> Item {
        Item::command(id, format!("cmd {id}"))
    }
    fn panel(y: f32) -> Rect {
        Rect {
            x: 32.,
            y,
            width: 220.,
            height: 180.,
        }
    }
    fn ids(rows: &[Item]) -> Vec<u64> {
        rows.iter().map(|x| x.id).collect()
    }
    #[test]
    fn expired_menu_and_pending_retry_return_to_their_trigger_even_under_custom_groups() {
        let model = |commands: Vec<Item>| Model {
            items: vec![Item::submenu(
                12,
                "group",
                vec![row(2), Item::submenu(20, "menu", commands)],
            )],
            quick: None,
        };
        let full = model((30..45).map(row).collect());
        let loading = model(vec![Item::heading("Loading")]);
        let expired = model(vec![Item::heading("Expired"), row(90)]);
        let smaller = model(vec![row(45)]);
        let level = |old, new| first_collapsed_panel(old, new, &[0, 1], &[0, 1]);
        assert_eq!(level(&full, &expired), Some(1));
        assert_eq!(level(&expired, &loading), Some(1));
        assert_eq!(level(&loading, &full), None);
        assert_eq!(level(&full, &smaller), None);
        assert_eq!(first_collapsed_panel(&full, &expired, &[0, 1], &[0]), None);
    }

    #[test]
    fn growth_holds_previous_rows_and_uses_scroll_at_both_edges() {
        for (start, count, above) in [
            (512., 25, 18),
            (512., 10, 4),
            (8., 25, 0),
            (250., 10, 0),
            (250., 18, 3),
        ] {
            let old = (1..=6).map(row).collect::<Vec<_>>();
            let mut fresh = (1..=count).rev().map(row).collect::<Vec<_>>();
            let (rise, order) =
                place_new_extensions(&old, &mut fresh, panel(start), 700., 27., 8.).unwrap();
            assert_eq!(rise, above as f32 * 27.);
            assert_eq!(ids(&fresh[above..above + old.len()]), ids(&old));
            assert_eq!(order, (1..=count).rev().collect::<Vec<_>>());
            let initial = panel(start - rise);
            let h = (count as f32 * 27. + 18.).min(700. - 8. - initial.y);
            let fitted = crate::chrome_ui::layout::fit_open_submenu(
                initial,
                false,
                (250., h),
                (900., 700.),
                8.,
            );
            assert_eq!(fitted.y + above as f32 * 27., start);
            assert!(fitted.y >= 8. && fitted.y + fitted.height <= 692.);
        }
    }

    #[test]
    fn restoration_preserves_new_contents_and_focus_follows_command_id() {
        let before = Model::plain(vec![Item::submenu(
            90,
            "pkg",
            vec![row(1), Item::submenu(2, "zip", vec![row(10)])],
        )]);
        let mut fresh = vec![
            row(1).enabled(false),
            row(3),
            Item::submenu(2, "zip", vec![row(11), row(10)]),
        ];
        let (_, canonical_order) =
            place_new_extensions(before.at(&[0]), &mut fresh, panel(512.), 700., 27., 8.).unwrap();
        let mut after = Model::plain(vec![Item::submenu(90, "pkg", fresh)]);
        let nav = retain_navigation(
            &before,
            &after,
            &Navigation {
                branch: vec![0, 1],
                cursor: Some(0),
                quick_cursor: None,
            },
        );
        assert_eq!(nav.branch, vec![0, 2]);
        assert_eq!(nav.cursor, Some(1));
        ExtensionAnchor {
            owner: 90,
            canonical_order,
        }
        .restore(&mut after);
        assert_eq!(ids(after.at(&[0])), vec![1, 3, 2]);
        assert!(!after.at(&[0])[0].enabled);
        assert_eq!(ids(after.at(&[0, 2])), vec![11, 10]);
    }

    #[test]
    fn ambiguous_or_removed_commands_never_resurrect() {
        let old = [row(1), row(2)];
        for mut fresh in [
            vec![row(2)],
            vec![row(3), row(2)],
            vec![row(1), row(2), row(2)],
            vec![row(1), Item::command(2, "other")],
            vec![row(1), Item::submenu(2, "cmd 2", vec![row(8)])],
            vec![row(1), Item::separator(), row(2)],
        ] {
            let expected = fresh.clone();
            assert_eq!(
                place_new_extensions(&old, &mut fresh, panel(500.), 700., 27., 8.),
                None
            );
            assert_eq!(fresh, expected);
        }
    }
}
