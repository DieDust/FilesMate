//! Shared full-snapshot preflight. Never sends an actor or filesystem command.
use crate::{Browser,TabKind};
use gpui::{App,Context};
use std::path::{Path,PathBuf};
impl Browser {
 pub(crate) fn prospective_tab_record(&self,path:&Path,kind:TabKind,saved:Option<&fm_settings::SavedTab>,cx:&App)->Option<fm_settings::SavedTab>{
  prospective_record(path,kind,saved,self.is_primary,&self.preferences.read(cx).prefs)
 }
 pub(crate) fn preflight_tab_record(&self,path:&Path,kind:TabKind,saved:Option<&fm_settings::SavedTab>,cx:&App)->Result<(),String>{
  if self.tabs.len()>=fm_settings::TAB_LIMIT{return Err(format!("Tab limit reached ({})",fm_settings::TAB_LIMIT));}
  let Some(record)=self.prospective_tab_record(path,kind,saved,cx)else{return Ok(());};
  let mut records=self.admission_records();
  records.push(record);self.preflight_tab_snapshot(records,cx)
 }
 pub(crate) fn preflight_tab_snapshot(&self,records:Vec<fm_settings::SavedTab>,cx:&App)->Result<(),String>{
  let closed=self.saved_closed_tabs();
  let active=records.len().saturating_sub(1);
  self.fitted_navigation(records,closed,active,cx).map(|_| ())
 }
 pub(super) fn fitted_navigation(&self, records:Vec<fm_settings::SavedTab>, closed:Vec<fm_settings::SavedClosedTab>, active:usize, cx:&App)->Result<fm_settings::Navigation,String>{
  let p=self.preferences.read(cx);
  let mut snapshot=fm_settings::Snapshot{schema:fm_settings::SCHEMA,revision:p.revision.saturating_add(1),preferences:p.prefs.clone()};
  prepare_navigation(&mut snapshot,self.is_primary,records,closed,active)?;
  Ok(if self.is_primary {snapshot.preferences.navigation} else {snapshot.preferences.search_navigation})
 }
 /// Only recovery may temporarily add a nonpersistent Home beyond the cap.
 pub(crate) fn ensure_recovery_home(&mut self,cx:&mut Context<Self>)->Result<usize,String>{
  if let Some(i)=self.tabs.iter().position(|t|t.kind==TabKind::Home){return Ok(i);}
  self.tabs.try_reserve(1).map_err(|_|"Not enough memory for recovery Home")?;
  Ok(self.insert_tab_saved_record(PathBuf::new(),TabKind::Home,None,true,cx))
 }
}

// This is a budget-only record, never installed into a live Tab. An unresolved
// path must keep its reason without inventing FileId or bypassing actor admission.
fn prospective_record(path:&Path,kind:TabKind,saved:Option<&fm_settings::SavedTab>,primary:bool,p:&fm_settings::Preferences)->Option<fm_settings::SavedTab>{
  if !matches!(kind,TabKind::Directory|TabKind::Search){return None;}
  if let Some(saved)=saved{return Some(saved.clone());}
  Some(fm_settings::SavedTab{page_kind:if kind==TabKind::Search{fm_settings::SavedPageKind::Search}else{fm_settings::SavedPageKind::Directory},pinned:false,panes:None,
   directory:fm_contracts::SavedRoot{id:None,path:path.to_owned()},
   options:crate::folder_view_memory::options(p,(primary && kind==TabKind::Directory).then_some(path)),
   scope:p.search_scope,depth:p.recursive_depth,recursive:Some(primary&&kind==TabKind::Directory&&p.view.default_recursive),
   sleeping:false,view:None,unavailable:Some(fm_settings::localization::tr("目录身份尚未确认，待重试").into()),back:vec![],forward:vec![]})
}

fn prepare_navigation(snapshot:&mut fm_settings::Snapshot,primary:bool,records:Vec<fm_settings::SavedTab>,closed:Vec<fm_settings::SavedClosedTab>,active:usize)->Result<(),String>{
 let nav=if primary{&mut snapshot.preferences.navigation}else{&mut snapshot.preferences.search_navigation};
 if primary {nav.preserve_legacy_pane_folder_pins();}
 nav.initialized=true;nav.tabs=records;nav.active=active;nav.closed=closed;
 fm_settings::fit_navigation_history(snapshot,primary)
}
#[cfg(test)]mod tests{
 use super::*;
 fn preflight_snapshot(s:&mut fm_settings::Snapshot,primary:bool,records:Vec<fm_settings::SavedTab>,closed:Vec<fm_settings::SavedClosedTab>)->Result<(),String>{
  prepare_navigation(s,primary,records,closed,0)
 }
 fn snapshot()->fm_settings::Snapshot{fm_settings::Snapshot{schema:fm_settings::SCHEMA,revision:1,preferences:Default::default()}}
 fn tab(n:u64)->fm_settings::SavedTab{fm_settings::SavedTab::from_point(fm_settings::NavigationPoint{
  directory:fm_contracts::SavedRoot{id:Some(fm_contracts::FileId{volume:1,object:n}),path:std::env::temp_dir().join(format!("owned-budget-{n}"))},options:Default::default(),scope:fm_settings::SearchScope::Directory,depth:1,recursive:Some(false),sleeping:false,view:None,unavailable:None})}
 #[test]fn actual_preflight_accepts_32_and_rejects_33_without_truncation(){let mut s=snapshot();assert!(preflight_snapshot(&mut s,true,(1..=32).map(tab).collect(),vec![]).is_ok());assert!(preflight_snapshot(&mut s,true,(1..=33).map(tab).collect(),vec![]).is_err());assert_eq!(s.preferences.navigation.tabs.len(),33);}
 #[test]fn actual_preflight_checks_whole_profile_not_just_new_record(){let mut s=snapshot();s.preferences.extensions.insert("retained".into(),serde_json::json!("x".repeat(fm_settings::LIMIT as usize)));assert!(preflight_snapshot(&mut s,true,vec![tab(1)],vec![]).is_err());assert!(s.preferences.extensions.contains_key("retained"));}
 #[test]fn actual_preflight_retains_other_navigation_history_and_views(){let mut s=snapshot();let mut t=tab(1);t.back.push(tab(2).point());t.forward.push(tab(3).point());s.preferences.search_navigation.tabs=vec![tab(9)];let other=s.preferences.search_navigation.clone();assert!(preflight_snapshot(&mut s,true,vec![t.clone()],vec![fm_settings::SavedClosedTab{tab:tab(4),closed_at_ms:None}]).is_ok());assert_eq!(s.preferences.navigation.tabs[0],t);assert_eq!(s.preferences.search_navigation,other);assert_eq!(s.preferences.navigation.closed.len(),1);}
 #[test]fn path_only_directory_builder_passes_whole_snapshot_with_unconfirmed_identity(){
  let mut s=snapshot();let path=std::env::temp_dir().join("owned-path-only-new-tab");
  let record=prospective_record(&path,TabKind::Directory,None,true,&s.preferences).unwrap();
  assert_eq!(record.directory.path,path);assert!(record.directory.id.is_none());
  assert!(record.unavailable.as_ref().is_some_and(|reason|!reason.is_empty()));
  assert!(preflight_snapshot(&mut s,true,vec![record.clone()],vec![]).is_ok());
  assert_eq!(s.preferences.navigation.tabs,vec![record]);
 }
 #[test]fn supplied_unknown_record_without_reason_is_still_rejected_unchanged(){
  let mut s=snapshot();let mut saved=tab(1);saved.directory.id=None;
  let result=prospective_record(&saved.directory.path,TabKind::Directory,Some(&saved),true,&s.preferences).unwrap();
  assert_eq!(result,saved);assert!(result.unavailable.is_none());
  assert!(preflight_snapshot(&mut s,true,vec![result],vec![]).is_err());
 }
 #[test]fn saved_identity_history_and_invalid_search_keep_original_validation(){
  let mut s=snapshot();let mut saved=tab(1);saved.back.push(tab(2).point());saved.forward.push(tab(3).point());
  let record=prospective_record(&saved.directory.path,TabKind::Directory,Some(&saved),true,&s.preferences).unwrap();
  assert_eq!(record,saved);assert!(preflight_snapshot(&mut s,true,vec![record],vec![]).is_ok());
  let search=prospective_record(&std::env::temp_dir(),TabKind::Search,None,true,&s.preferences).unwrap();
  assert!(search.options.query.is_none()&&search.options.search.is_none());
  assert!(preflight_snapshot(&mut s,true,vec![search],vec![]).is_err());
 }
 #[test]fn path_only_preflight_still_enforces_whole_profile_budget_and_path_validity(){
  let mut s=snapshot();let relative=prospective_record(Path::new("relative"),TabKind::Directory,None,true,&s.preferences).unwrap();
  // SavedRoot explicitly preserves failed raw paths without inventing identity.
  assert!(relative.directory.located().is_none());assert!(relative.unavailable.is_some());
  assert!(preflight_snapshot(&mut s,true,vec![relative.clone()],vec![]).is_ok());
  assert_eq!(s.preferences.navigation.tabs[0],relative);
  // Unknown raw input still rejects empty and embedded-NUL paths.
  for invalid in [Path::new(""),Path::new("bad\0path")] {
   let record=prospective_record(invalid,TabKind::Directory,None,true,&s.preferences).unwrap();
   assert!(preflight_snapshot(&mut s,true,vec![record],vec![]).is_err());
  }
  let too_long=PathBuf::from("x".repeat(32768));
  let record=prospective_record(&too_long,TabKind::Directory,None,true,&s.preferences).unwrap();
  assert!(preflight_snapshot(&mut s,true,vec![record],vec![]).is_err());
  let mut claimed=relative;claimed.directory.id=Some(fm_contracts::FileId {volume:1,object:2});
  assert!(fm_contracts::valid_saved_location(&claimed.directory.located().unwrap()).is_err());
  assert!(preflight_snapshot(&mut s,true,vec![claimed],vec![]).is_err());
  let record=prospective_record(&std::env::temp_dir(),TabKind::Directory,None,true,&s.preferences).unwrap();
  s.preferences.extensions.insert("retained".into(),serde_json::json!("x".repeat(fm_settings::LIMIT as usize)));
  assert!(preflight_snapshot(&mut s,true,vec![record],vec![]).is_err());
 }

}
