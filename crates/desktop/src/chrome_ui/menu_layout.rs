//! Common directory/index result presentation. Values remain the host's captured Items.
use std::collections::BTreeMap;
use super::model::{Item,Model};
use fm_settings::context_menu::{ContextMenuPreferences,tree::{Kind,MenuTree,NATIVE_ESCAPE}};
#[cfg(test)]
fn model_from_capture(preferences: &ContextMenuPreferences, captured: impl IntoIterator<Item = (String, Item)>) -> Model {
    let captured = captured.into_iter().collect::<Vec<_>>();
    let mut observed = preferences.clone();
    observed.remember(captured.iter().filter_map(|(key, _)| key.strip_prefix("shell:").map(str::to_owned)).collect());
    model_from_tree(&observed, observed.effective_tree().as_ref(), captured, None)
}

pub fn model_from_tree(
    preferences: &ContextMenuPreferences,
    tree: Result<&MenuTree, &String>,
    captured: impl IntoIterator<Item = (String, Item)>,
    extension_status: Option<&Item>,
) -> Model {
    let mut items: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for (key, item) in captured {
        items.entry(key).or_default().push(item);
    }
    let tree = match tree {
        Ok(tree) => tree,
        Err(error) => {
            let mut rows = vec![Item::heading(error.clone())];
            if let Some(item) = items.get(NATIVE_ESCAPE) {
                rows.extend(item.clone());
            }
            return Model::plain(rows);
        }
    };
    fn children(
        tree: &MenuTree,
        parent: Option<u64>,
        items: &BTreeMap<String, Vec<Item>>,
        depth: usize,
        preferences: &ContextMenuPreferences,
        extension_status: Option<&Item>,
    ) -> Vec<Item> {
        if depth > fm_settings::context_menu::tree::MAX_DEPTH { return Vec::new(); }
        let mut out = Vec::new();
        let mut show_extension_status = false;
        for node in tree.children(parent) {
            match &node.kind {
                Kind::Command(key) if key != NATIVE_ESCAPE => {
                    if let Some(rows) = items.get(key) {
                        out.extend(rows.iter().cloned());
                    } else if extension_status.is_some() && parent.is_some()
                        && key.strip_prefix("shell:").is_some_and(|label| preferences.visible(label))
                    {
                        show_extension_status = true;
                    }
                }
                Kind::Group(label) => {
                    let nested = children(tree, Some(node.id), items, depth + 1, preferences, extension_status);
                    if !nested.is_empty() {
                        out.push(Item::submenu(8_100_000 + node.id, preferences.group_caption(label), nested));
                    }
                }
                Kind::Separator if out.last().is_some_and(|item| item.kind != super::model::Kind::Separator) => {
                    out.push(Item::separator());
                }
                _ => {}
            }
        }
        while out.last().is_some_and(|item| item.kind == super::model::Kind::Separator) { out.pop(); }
        if show_extension_status {
            out.extend(extension_status.cloned());
        }
        out
    }
    let mut out = children(tree, None, &items, 1, preferences, extension_status);
    if let Some(item)=items.get(NATIVE_ESCAPE){if !out.is_empty(){out.push(Item::separator());}out.extend(item.clone());}
    Model::plain(out)
}

#[cfg(test)] mod tests {
 use super::*;
 #[test] fn default_projection_orders_captured_targets_and_combines_native_actions(){
  let mut prefs=ContextMenuPreferences::default();prefs.remember(vec!["Vendor".into()]);prefs.save_tree(fm_settings::context_menu::tree::indexed_default_tree(&prefs.command_catalog()).unwrap()).unwrap();
  let source=vec![("system-preview".into(),Item::command(4,"Preview")),("system-open".into(),Item::command(1,"Open")),("system-reveal".into(),Item::command(3,"Reveal")),("system-copy-path".into(),Item::command(2,"Path")),("shell:Vendor".into(),Item::command(5,"Vendor")),(NATIVE_ESCAPE.into(),Item::command(6,"Windows"))];
  let m=model_from_capture(&prefs,source);assert_eq!(m.items[..4].iter().map(|i|i.id).collect::<Vec<_>>(),vec![1,2,3,4]);
  let super::super::model::Kind::Submenu(items)=&m.items[4].kind else{panic!()};assert_eq!(items[0].id,5);assert_eq!(m.items.last().unwrap().id,6);
 }
 #[test] fn equal_native_labels_preserve_both_opaque_dispatches(){
  let m=model_from_capture(&ContextMenuPreferences::default(),[("shell:Vendor".into(),Item::command(100,"Vendor")),("shell:Vendor".into(),Item::command(101,"Vendor"))]);
  let super::super::model::Kind::Submenu(items)=&m.items[0].kind else{panic!()};assert_eq!(items.iter().map(|i|i.id).collect::<Vec<_>>(),vec![100,101]);
 }
 #[test]
 fn a_group_with_only_saved_extensions_stays_open_for_loading() {
    let mut prefs = ContextMenuPreferences::default();
    prefs.remember(vec!["Vendor".into()]);
    let tree = prefs.effective_tree().unwrap();
    let status = Item::heading("Loading");
    let pending = model_from_tree(&prefs, Ok(&tree), [], Some(&status));
    let super::super::model::Kind::Submenu(children) = &pending.items[0].kind else { panic!("Expected a submenu"); };
    assert_eq!(children, &[status]);
    let available = model_from_tree(&prefs, Ok(&tree), [("shell:Vendor".into(), Item::command(42, "Vendor"))], None);
    assert_eq!(pending.items[0].id, available.items[0].id);
    let super::super::model::Kind::Submenu(children) = &available.items[0].kind else { panic!("Expected a submenu"); };
    assert_eq!(children, &[Item::command(42, "Vendor")]);
 }
 #[test] fn disabled_reason_and_native_submenu_are_not_reconstructed(){
  let native=Item::submenu(100,"Native",vec![Item::command(102,"Child")]).enabled(false).disabled_reason(Some("Denied".into()));
  let m=model_from_capture(&ContextMenuPreferences::default(),[("shell:Native".into(),native.clone())]);
  let super::super::model::Kind::Submenu(items)=&m.items[0].kind else{panic!()};assert_eq!(items,&vec![native]);
 }
 #[test] fn hidden_command_never_appears_but_native_escape_remains(){
  let mut p=ContextMenuPreferences::default();let mut tree=p.effective_tree().unwrap();let id=tree.nodes.iter().find(|n|matches!(&n.kind,Kind::Command(k) if k=="system-open")).unwrap().id;tree.hide(id,&p.command_catalog()).unwrap();p.save_tree(tree).unwrap();
  let m=model_from_capture(&p,[("system-open".into(),Item::command(1,"Open")),(NATIVE_ESCAPE.into(),Item::command(2,"Windows"))]);assert_eq!(m.items,vec![Item::command(2,"Windows")]);
 }
}
