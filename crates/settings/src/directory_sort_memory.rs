//! Presentation choices only: never restore an identity, operation, or search from this data.
use crate::Preferences;
use fm_contracts::{EntryGrouping, SortKey, ViewOptions};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const KEY: &str = "directory_sort_memory_v1";
const LIMIT: usize = 128;
const PATH_LIMIT: usize = 1024; // Keep the extension's disk budget bounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Scope { ThisFolder, AllFolders }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy { pub enabled: bool, pub scope: Scope }
impl Default for Policy {
    fn default() -> Self {
        Self { enabled: true, scope: Scope::ThisFolder }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sort { pub key: SortKey, pub descending: bool, pub grouping: EntryGrouping }
impl Sort {
    pub fn read(v:&ViewOptions)->Self {Self{key:v.sort,descending:v.descending,grouping:v.grouping}}
    pub fn apply(self,v:&mut ViewOptions){v.sort=self.key;v.descending=self.descending;v.grouping=self.grouping;}
    fn save_default(self,p:&mut Preferences){p.sort=self.key;p.descending=self.descending;p.view.grouping=self.grouping;}
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {path:PathBuf,sort:Sort}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {policy:Policy,folders:Vec<Record>}
fn good(path:&Path)->bool{path.is_absolute()&&path.to_str().is_some_and(|s|s.len()<=PATH_LIMIT)}
fn read(p:&Preferences)->Result<Option<State>,String>{
    let Some(value)=p.extensions.get(KEY)else{return Ok(None)};
    let state:State=serde_json::from_value(value.clone()).map_err(|err|err.to_string())?;
    if state.folders.len()>LIMIT||state.folders.iter().any(|r|!good(&r.path)) {
        return Err("Invalid bounded directory sort memory".into());
    }
    Ok(Some(state))
}
fn save(p:&mut Preferences,state:State)->Result<(),String>{
    let json=serde_json::to_value(state).map_err(|err|err.to_string())?;
    p.extensions.insert(KEY.into(),json);Ok(())
}
pub fn policy(p:&Preferences)->Result<Option<Policy>,String>{Ok(read(p)?.map(|s|s.policy))}
/// Absence preserves the pre-upgrade settings. Changing scope never deletes saved rules.
pub fn set_policy(p:&mut Preferences,policy:Policy)->Result<(),String>{
    let mut state=read(p)?.unwrap_or(State{policy,folders:Vec::new()});
    state.policy=policy;save(p,state)
}
pub fn default_sort(p:&Preferences)->Sort {
    Sort{key:p.sort,descending:p.descending,grouping:p.view.grouping}
}
pub fn folder_sort(p:&Preferences,path:&Path)->Sort{
    if let Ok(Some(s))=read(p) {
        if s.policy.enabled&&s.policy.scope==Scope::ThisFolder {
            if let Some(row)=s.folders.iter().rev().find(|r|r.path==path) {return row.sort;}
        }
    }
    default_sort(p)
}
pub fn options(p:&Preferences,path:Option<&Path>)->ViewOptions{
    let mut v=ViewOptions{show_hidden:p.view.show_hidden,..Default::default()};
    path.map_or_else(||default_sort(p),|path|folder_sort(p,path)).apply(&mut v);v
}
/// Record explicit directory sorts under the effective policy.
pub fn remember(p:&mut Preferences,path:&Path,sort:Sort)->Result<(),String>{
    let mut state = read(p)?.unwrap_or_else(|| State {
        policy: Policy::default(),
        folders: Vec::new(),
    });
    if !state.policy.enabled{return Ok(());}
    if state.policy.scope==Scope::AllFolders {sort.save_default(p);return Ok(());}
    if !good(path) {return Err("Directory path exceeds sort memory limits".into());}
    state.folders.retain(|r|r.path!=path);
    state.folders.push(Record{path:path.into(),sort});
    if state.folders.len()>LIMIT{state.folders.remove(0);}
    save(p,state)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn p(n:usize)->PathBuf{std::env::temp_dir().join(format!("owned-{n}"))}
    fn modified()->Sort{Sort{key:SortKey::Modified,descending:true,grouping:EntryGrouping::Mixed}}
    #[test]
    fn missing_policy_defaults_to_per_folder_without_changing_another_folder() {
        let mut prefs = Preferences::default();
        let initial = default_sort(&prefs);
        assert_eq!(policy(&prefs).unwrap(), None);
        remember(&mut prefs, &p(1), modified()).unwrap();
        let persisted: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(policy(&persisted).unwrap(), Some(Policy::default()));
        assert_eq!(folder_sort(&persisted, &p(1)), modified());
        assert_eq!(folder_sort(&persisted, &p(2)), initial);
    }

    #[test] fn explicitly_scoped_choices_round_trip_and_do_not_bleed(){
        let mut s=Preferences::default();let normal=default_sort(&s);
        assert_eq!(policy(&s).unwrap(),None);
        set_policy(&mut s,Policy{enabled:true,scope:Scope::ThisFolder}).unwrap();
        remember(&mut s,&p(1),modified()).unwrap();
        let restored:Preferences=serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(folder_sort(&restored,&p(1)),modified());assert_eq!(folder_sort(&restored,&p(2)),normal);
    }
    #[test] fn disabling_preserves_dormant_values_and_all_uses_only_one_default(){
        let mut s=Preferences::default();let initial=default_sort(&s);
        let set=|s:&mut Preferences,enabled,scope|set_policy(s,Policy{enabled,scope}).unwrap();
        set(&mut s,true,Scope::ThisFolder);remember(&mut s,&p(1),modified()).unwrap();
        set(&mut s,false,Scope::ThisFolder);remember(&mut s,&p(1),initial).unwrap();
        assert_eq!(folder_sort(&s,&p(1)),initial);
        set(&mut s,true,Scope::AllFolders);assert_eq!(folder_sort(&s,&p(1)),initial);
        let all=Sort{key:SortKey::Size,descending:true,..initial};
        remember(&mut s,&p(2),all).unwrap();
        assert_eq!(folder_sort(&s,&p(1)),all);assert_eq!(folder_sort(&s,&p(3)),all);
        set(&mut s,true,Scope::ThisFolder);assert_eq!(folder_sort(&s,&p(1)),modified());
        assert_eq!(folder_sort(&s,&p(2)),all);
    }
    #[test] fn unrecognized_extension_is_never_rewritten_on_read_or_user_sort(){
        let mut s=Preferences::default();
        let future=serde_json::json!({"policy":{"enabled":true,"scope":"other"},"folders":[]});
        s.extensions.insert(KEY.into(),future.clone());
        assert_eq!(folder_sort(&s,&p(1)),default_sort(&s));
        assert!(remember(&mut s,&p(1),modified()).is_err());assert_eq!(s.extensions[KEY],future);
    }
    #[test] fn memory_is_bounded_and_updates_recency(){
        let mut s=Preferences::default();
        set_policy(&mut s,Policy{enabled:true,scope:Scope::ThisFolder}).unwrap();
        for n in 0..LIMIT{remember(&mut s,&p(n),modified()).unwrap();}
        remember(&mut s,&p(0),modified()).unwrap();remember(&mut s,&p(LIMIT),modified()).unwrap();
        assert_eq!(read(&s).unwrap().unwrap().folders.len(),LIMIT);
        assert_eq!(folder_sort(&s,&p(0)),modified());assert_eq!(folder_sort(&s,&p(1)),default_sort(&s));
    }
}
