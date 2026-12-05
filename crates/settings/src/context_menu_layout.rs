//! Bounded, presentation-only layout. Stable command keys, never executable strings.
use serde::{Deserialize, Serialize};
use super::ContextMenuPreferences;
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
pub enum MenuLevel { Root, Secondary, Tertiary, Hidden }
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {pub key:String,pub level:MenuLevel}
pub fn valid_key(key:&str)->bool {
    fm_contracts::context_menu::MENU_COMMANDS.iter().any(|s|s.key==key)
        || key.strip_prefix("shell:").is_some_and(|s|!s.trim().is_empty()&&s.len()<=8192)
        || matches!(key, super::WINDOWS_EXTENSIONS | super::SEARCH_COMMANDS | super::COMPRESS_COPY)
}
pub fn validate(layout:&[Placement])->Result<(),String>{
    if layout.len()>160 || layout.iter().enumerate().any(|(i,p)|!valid_key(&p.key)||layout[..i].iter().any(|x|x.key==p.key)
        || (p.key=="shell-more-options"&&p.level!=MenuLevel::Root)) {
        return Err("Invalid context menu layout".into());
    } Ok(())
}
impl ContextMenuPreferences {
    pub fn menu_level(&self,key:&str,default:MenuLevel)->MenuLevel {
        self.layout.iter().find(|p|p.key==key).map(|p|p.level).unwrap_or(default)
    }
    pub fn menu_order(&self,key:&str)->usize {self.layout.iter().position(|p|p.key==key).unwrap_or(usize::MAX)}
    /// Move within a complete current catalog. A stale target or forged key does not save anything.
    pub fn move_menu_entry(&mut self,key:&str,level:MenuLevel,before:Option<&str>,catalog:&[(String,MenuLevel)])->bool {
        if key=="shell-more-options"||!catalog.iter().any(|(k,_)|k==key)||before==Some(key){return false;}
        let mut next=self.layout.clone();
        for (key,default) in catalog {if !next.iter().any(|p|&p.key==key){next.push(Placement{key:key.clone(),level:*default});}}
        next.retain(|p|p.key!=key);
        let index=match before {Some(target)=>match next.iter().position(|p|p.key==target&&p.level==level){Some(i)=>i,None=>return false},None=>next.iter().rposition(|p|p.level==level).map(|i|i+1).unwrap_or(next.len())};
        next.insert(index,Placement{key:key.into(),level});
        if validate(&next).is_err(){return false;}
        self.layout=next;true
    }
}
#[cfg(test)]mod tests{
 use super::*;
 fn catalog()->Vec<(String,MenuLevel)>{vec![("system-open".into(),MenuLevel::Root),("system-copy-path".into(),MenuLevel::Root),("manage-tags".into(),MenuLevel::Secondary),("shell-more-options".into(),MenuLevel::Root)]}
 #[test]fn reorder_nest_hide_restore_and_roundtrip(){let mut p=ContextMenuPreferences::default();let c=catalog();assert!(p.move_menu_entry("manage-tags",MenuLevel::Root,Some("system-open"),&c));assert!(p.menu_order("manage-tags")<p.menu_order("system-open"));assert!(p.move_menu_entry("manage-tags",MenuLevel::Tertiary,None,&c));assert_eq!(p.menu_level("manage-tags",MenuLevel::Root),MenuLevel::Tertiary);assert!(p.move_menu_entry("manage-tags",MenuLevel::Hidden,None,&c));assert!(p.move_menu_entry("manage-tags",MenuLevel::Secondary,None,&c));assert_eq!(p,serde_json::from_str::<ContextMenuPreferences>(&serde_json::to_string(&p).unwrap()).unwrap());p.validate().unwrap();}
 #[test]fn native_escape_cannot_be_hidden_and_invalid_drop_is_atomic(){let mut p=ContextMenuPreferences::default();let c=catalog();assert!(!p.move_menu_entry("shell-more-options",MenuLevel::Hidden,None,&c));assert!(!p.move_menu_entry("system-open",MenuLevel::Root,Some("missing"),&c));assert!(!p.move_menu_entry("evil",MenuLevel::Root,None,&c));assert!(p.layout.is_empty());}
 #[test]fn old_settings_keep_default_and_corrupt_layout_rejected(){let p:ContextMenuPreferences=serde_json::from_str("{}").unwrap();assert!(p.layout.is_empty());let bad=vec![Placement{key:"system-open".into(),level:MenuLevel::Root};2];assert!(validate(&bad).is_err());assert!(validate(&[Placement{key:"shell-more-options".into(),level:MenuLevel::Hidden}]).is_err());}
}
