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
