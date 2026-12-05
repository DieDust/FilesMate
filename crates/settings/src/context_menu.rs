//! App-only menu presentation. This setting never changes Windows Shell registration.
pub use fm_contracts::context_menu::ThirdPartyMode;
use serde::{Deserialize, Serialize};
#[path="context_menu_layout.rs"] mod layout;
pub use layout::{Placement, MenuLevel};
#[path="context_menu_tree.rs"] pub mod tree;
#[path="context_menu_document.rs"] mod document;
pub use document::TreeDocument;
#[path="context_menu_quick.rs"] pub mod quick;

pub const SEARCH_COMMANDS: &str = "context-command-search";
pub const COMPRESS_COPY: &str = "file-compress-copy";
pub const WINDOWS_EXTENSIONS: &str = "windows-extensions";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContextMenuPreferences {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub windows_native_menu: bool,
    pub third_party: ThirdPartyMode,
    pub hidden_entries: Vec<String>,
    pub known_entries: Vec<String>,
    #[serde(skip_serializing_if="Vec::is_empty")]
    pub layout: Vec<Placement>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub tree: Option<TreeDocument>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub quick_commands: Option<Vec<String>>,
}

#[cfg(test)]
#[test]
fn windows_native_menu_is_opt_in_and_persists() {
    let legacy: ContextMenuPreferences = serde_json::from_str("{}").unwrap();
    assert!(!legacy.windows_native_menu);
    assert!(serde_json::to_value(&legacy).unwrap().get("windows_native_menu").is_none());
    let native = ContextMenuPreferences { windows_native_menu: true, ..legacy };
    let reloaded: ContextMenuPreferences = serde_json::from_value(serde_json::to_value(&native).unwrap()).unwrap();
    assert_eq!(reloaded, native);
}

impl ContextMenuPreferences {
    /// Project the generated group label while preserving names in saved layouts.
    pub fn group_caption<'a>(&self, name: &'a str) -> &'a str {
        if self.tree.is_none() && self.layout.is_empty() && name == "更多操作" {
            crate::localization::tr("更多操作")
        } else {
            name
        }
    }

    pub fn quick_keys(&self)->Vec<String>{self.quick_commands.clone().unwrap_or_else(||quick::DEFAULT.map(str::to_owned).to_vec())}
    pub fn validate(&self)->Result<(),String>{
        layout::validate(&self.layout)?;
        if self.quick_commands.as_ref().is_some_and(|k|!quick::valid(k)){return Err("顶栏仅允许最多五个不重复的普通命令".into());}
        if let Some(tree)=&self.tree {tree.read(&self.command_catalog())?;}
        for entries in [&self.hidden_entries,&self.known_entries] {
            if entries.len()>128||entries.iter().enumerate().any(|(i,k)|k.trim().is_empty()||k.len()>8192||entries[..i].contains(k)) {
                return Err("Invalid Shell menu entry preferences".into())
            }
        }Ok(())
    }
    /// Only catalog keys are data. They never grant a command capability.
    pub fn command_catalog(&self)->std::collections::BTreeSet<String>{
        let mut keys=fm_contracts::context_menu::MENU_COMMANDS.iter().filter(|s|matches!(s.key,"clipboard-cut"|"clipboard-copy"|"clipboard-paste"|"recycle"|"rename"|"system-open"|"system-open-with"|"system-copy-path"|"manage-tags"|"bookmark-selection"|"collect-selection"|"move-target"|"system-terminal"|"lock-owners"|"system-properties"|"shell-more-options")).map(|s|s.key.to_owned()).collect::<std::collections::BTreeSet<_>>();
        keys.extend(["system-reveal","system-preview",SEARCH_COMMANDS,COMPRESS_COPY,WINDOWS_EXTENSIONS].map(str::to_owned));
        keys.extend(self.known_entries.iter().map(|s|format!("shell:{s}")));
        keys
    }
    pub fn effective_tree(&self)->Result<tree::MenuTree,String>{
        let catalog=self.command_catalog();
        if let Some(document)=&self.tree {return self.complete_tree(document.read(&catalog)?);}
        if !self.layout.is_empty(){
            let entries=self.layout.iter().map(|p|(p.key.clone(),match p.level{MenuLevel::Root=>0,MenuLevel::Secondary=>1,MenuLevel::Tertiary=>2,MenuLevel::Hidden=>3})).collect::<Vec<_>>();
            return self.complete_tree(tree::MenuTree::from_legacy(&entries,&catalog).map_err(|e|format!("Menu migration: {e:?}"))?);
        }
        let mut result=tree::default_tree(&catalog).map_err(|e|format!("Menu defaults: {e:?}"))?;
        for n in &mut result.nodes {if let tree::Kind::Command(key)=&n.kind {if let Some(label)=key.strip_prefix("shell:"){n.hidden=!self.visible(label);}}}
        keep_windows_last(&mut result);
        Ok(result)
    }
    fn complete_tree(&self,mut t:tree::MenuTree)->Result<tree::MenuTree,String>{
        let catalog=self.command_catalog();
        let extensions = match t.nodes.iter().find(|node|
            matches!(&node.kind, tree::Kind::Command(key) if key == WINDOWS_EXTENSIONS))
        {
            Some(node) => node.id,
            None => t.add(tree::Kind::Command(WINDOWS_EXTENSIONS.into()), None, &catalog)
                .map_err(|e| format!("{e:?}"))?,
        };
        let missing=catalog.iter().filter(|key|!t.nodes.iter().any(|n|matches!(&n.kind,tree::Kind::Command(k)if k==*key))).cloned().collect::<Vec<_>>();
        if missing.is_empty(){keep_windows_last(&mut t);return Ok(t);}
        let mut more=t.nodes.iter().find(|n|n.parent.is_none()&&!n.hidden&&matches!(n.kind,tree::Kind::Group(_))).map(|n|n.id);
        for key in missing {
            let parent = if key.starts_with("shell:") {
                Some(extensions)
            } else if matches!(key.as_str(), tree::NATIVE_ESCAPE|"system-reveal"|"system-preview") {
                None
            } else {
                if more.is_none() {
                    more = Some(t.add(tree::Kind::Group("更多操作".into()), None, &catalog)
                        .map_err(|e| format!("{e:?}"))?);
                }
                more
            };
            let id=t.add(tree::Kind::Command(key.clone()),parent,&catalog).map_err(|e|format!("{e:?}"))?;
            if key == SEARCH_COMMANDS || key.strip_prefix("shell:").is_some_and(|s|!self.visible(s)){
                t.hide(id,&catalog).map_err(|e|format!("{e:?}"))?;
            }
        }
        keep_windows_last(&mut t);
        Ok(t)
    }
    pub fn save_tree(&mut self,mut tree:tree::MenuTree)->Result<(),String>{
        tree.validate(&self.command_catalog()).map_err(|e|format!("Invalid menu tree: {e:?}"))?;
        keep_windows_last(&mut tree);
        self.tree=Some(TreeDocument::from_tree(&tree));
        // Hidden state is owned by the tree; host filters use tree projection.
        self.hidden_entries.clear();
        Ok(())
    }
    pub fn visible(&self,label:&str)->bool{!self.hidden_entries.iter().any(|k|k==label)}
    pub fn remember(&mut self,labels:Vec<String>){for label in labels {if self.known_entries.len()<128&&!label.trim().is_empty()&&label.len()<=8192&&!self.known_entries.contains(&label){self.known_entries.push(label);}}}
    pub fn set_visible(&mut self,label:&str,visible:bool){
        self.hidden_entries.retain(|k|k!=label);
        if !visible&&self.hidden_entries.len()<128{self.hidden_entries.push(label.to_owned());}
    }
}
/// Keep the protected root entry at the same position in the editor and the popup.
fn keep_windows_last(tree: &mut tree::MenuTree) {
    let Some(index) = tree.nodes.iter().position(|node| {
        matches!(&node.kind, tree::Kind::Command(key) if key == tree::NATIVE_ESCAPE)
    }) else { return; };
    if tree.nodes[index + 1..].iter().any(|node| node.parent.is_none() && !node.hidden) {
        let escape = tree.nodes.remove(index);
        tree.nodes.push(escape);
    }
}

#[cfg(test)]
#[test]
fn old_layout_gets_editable_extensions_without_moving_its_existing_commands() {
    use tree::{Kind, MenuTree};
    let mut preferences = ContextMenuPreferences::default();
    preferences.remember(vec!["Pinned".into(), "Other".into()]);
    let mut legacy_catalog = preferences.command_catalog();
    legacy_catalog.remove(WINDOWS_EXTENSIONS);
    let mut legacy = MenuTree::default();
    let pinned = legacy.add(Kind::Command("shell:Pinned".into()), None, &legacy_catalog).unwrap();
    legacy.add(Kind::Command(tree::NATIVE_ESCAPE.into()), None, &legacy_catalog).unwrap();
    preferences.tree = Some(TreeDocument::from_tree(&legacy));
    let mut tree = preferences.effective_tree().unwrap();
    let extensions = tree.children(None).into_iter().find(|node|
        matches!(&node.kind, Kind::Command(key) if key == WINDOWS_EXTENSIONS)).unwrap().id;
    assert_eq!(tree.children(None)[0].id, pinned);
    assert!(tree.children(Some(extensions)).iter().any(|node|
        matches!(&node.kind, Kind::Command(key) if key == "shell:Other")));

    tree.hide(extensions, &preferences.command_catalog()).unwrap();
    preferences.save_tree(tree).unwrap();
    let reloaded = serde_json::from_str::<ContextMenuPreferences>(
        &serde_json::to_string(&preferences).unwrap()).unwrap().effective_tree().unwrap();
    assert!(reloaded.hidden_roots().iter().any(|node| node.id == extensions));
    assert_eq!(reloaded.children(None)[0].id, pinned);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SCHEMA, Store};
    #[test]
    fn root_commands_added_after_the_windows_entry_are_saved_above_it() {
        let mut prefs = ContextMenuPreferences::default();
        let mut tree = prefs.effective_tree().unwrap();
        let catalog = prefs.command_catalog();
        let group = tree.add(tree::Kind::Group("自定义".into()), None, &catalog).unwrap();
        prefs.save_tree(tree).unwrap();
        let saved = prefs.tree.as_ref().unwrap().read(&catalog).unwrap();
        let roots = saved.children(None);
        assert_eq!(roots[roots.len() - 2].id, group);
        assert!(matches!(&roots.last().unwrap().kind,
            tree::Kind::Command(key) if key == tree::NATIVE_ESCAPE));
    }
    #[test]
    fn native_entry_visibility_is_bounded_persistent_and_defaults_visible() {
        let mut p=ContextMenuPreferences::default();
        p.remember(vec!["Extension".into(),"Extension".into(),"Other".into()]);
        assert_eq!(p.known_entries.len(),2);assert!(p.visible("Extension"));
        p.set_visible("Extension",false);p.set_visible("Extension",false);
        assert_eq!(p.hidden_entries.len(),1);assert!(!p.visible("Extension"));assert!(p.visible("Other"));
        let restored:ContextMenuPreferences=serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(restored,p);p.validate().unwrap();
        p.set_visible("Extension",true);assert!(p.visible("Extension"));
        p.hidden_entries=vec!["x".into();129];assert!(p.validate().is_err());
    }
    #[test]
    fn context_mode_migrates_schema7_and_keeps_exact_rollback_source() {
        let root = std::env::temp_dir().join(format!(
            "fm-context-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let original = br#"{"schema":7,"revision":3,"preferences":{"bookmark_bar_visible":false}}"#;
        std::fs::write(root.join("settings.json"), original).unwrap();
        let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
        assert!(loaded.writable, "{}", loaded.notice);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(
            loaded.snapshot.preferences.context_menu.third_party,
            ThirdPartyMode::MoreOptions
        );
        assert!(!loaded.snapshot.preferences.bookmark_bar_visible);
        let mut snapshot = loaded.snapshot;
        snapshot.preferences.context_menu.third_party = ThirdPartyMode::Direct;
        snapshot.revision += 1;
        store.save(&snapshot).unwrap();
        drop(store);
        let (store, loaded) = Store::open(root.clone(), None).unwrap();
        assert_eq!(
            loaded.snapshot.preferences.context_menu.third_party,
            ThirdPartyMode::Direct
        );
        assert_eq!(
            std::fs::read(root.join("schema7-original.json")).unwrap(),
            original
        );
        drop(store);
        // Keep the small private fixture as inspectable migration evidence.
    }
    #[test]
    fn context_mode_unknown_fields_remain_read_only() {
        let root = std::env::temp_dir().join(format!("fm-context-unknown-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir(&root).unwrap();
        let original = br#"{"schema":7,"revision":3,"preferences":{"bookmark_bar_visible":false},"unknown":"retain"}"#;
        std::fs::write(root.join("settings.json"), original).unwrap();
        let (_store, loaded) = Store::open(root.clone(), None).unwrap();
        assert!(!loaded.writable);
        assert_eq!(std::fs::read(root.join("settings.json")).unwrap(), original);
        assert_eq!(std::fs::read(root.join("schema7-original.json")).unwrap(), original);
    }
    #[test]
    fn context_mode_rejects_unknown_settings_instead_of_resetting_them() {
        assert!(
            serde_json::from_str::<ContextMenuPreferences>(r#"{"third_party":"FutureMode"}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<ContextMenuPreferences>(r#"{"disable_shell_extensions":true}"#)
                .is_err()
        );
    }
}

#[cfg(test)]mod quick_persistence_tests{use super::*;
 #[test]fn default_five_and_explicit_empty_are_distinct(){let p:ContextMenuPreferences=serde_json::from_str("{}").unwrap();assert_eq!(p.quick_keys().len(),5);let mut p=p;p.quick_commands=Some(vec![]);let saved=serde_json::to_string(&p).unwrap();let loaded:ContextMenuPreferences=serde_json::from_str(&saved).unwrap();assert!(loaded.quick_keys().is_empty());loaded.validate().unwrap();}
 #[test]fn topbar_order_persists_and_rejects_cascades(){let mut p=ContextMenuPreferences::default();p.quick_commands=Some(vec!["rename".into(),"clipboard-copy".into()]);let saved=serde_json::to_string(&p).unwrap();assert_eq!(serde_json::from_str::<ContextMenuPreferences>(&saved).unwrap(),p);p.quick_commands=Some(vec!["system-open-with".into()]);assert!(p.validate().is_err());}
}
