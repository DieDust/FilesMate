//! Persisted hidden visibility reprojects the existing directory catalog.
use crate::*;
impl Browser {
 pub(crate) fn toggle_hidden_files(&mut self,cx:&mut Context<Self>){
  if !self.chrome_action_enabled("show-hidden-files",cx){return;}
  let show=!self.preferences.read(cx).prefs.view.show_hidden;
  record(serde_json::json!({"event":"hidden_files_visibility_committed","show_hidden":show}));
  self.preferences.update(cx,|state,cx|state.change(|p|p.view.show_hidden=show,cx));
 }
 pub(super) fn sync_hidden_file_visibility(&mut self,show:bool,cx:&mut Context<Self>){
  // Send the actual last painted anchor before Options remaps the projection.
  // The old same-root rows remain painted, but cannot author stale actions.
  self.flush_memory_anchors(cx);
  let mut reload=Vec::new();
  for(i,tab)in self.tabs.iter_mut().enumerate(){
   if !matches!(tab.kind,TabKind::Directory|TabKind::Search)||tab.options.show_hidden==show{continue;}
   #[cfg(feature="experimental-compact-index")]
   if compact_owner::is_present(cx){
    // Keep the accepted projection/ticket/cache intact until OptionsCommitted.
    // This branch must precede the legacy eager query/hidden-state mutations.
    let old_options=tab.options.clone();tab.options.show_hidden=show;
    if let Err(error)=tab.submit_experimental_options(cx){tab.options=old_options;tab.index_notice=error;}
    continue;
   }
   let before_query=tab.query_generation;
   let(query,_)=tab.session.begin(Lane::Query);tab.query_generation=query.generation;
   tab.options.show_hidden=show;
   let stable_anchor=tab.hidden_visibility.retain_anchor(tab.directory_ticket,tab.root_file.as_ref().map(|file|file.id),before_query,tab.query_generation,tab.top_row,tab.top);
   tab.revoke_memory_restore(false,"hidden-visibility");
   tab.hidden_visibility.request(tab.directory_ticket,tab.query_generation,tab.root_file.as_ref().map(|file|file.id),show);
   // Old-generation Page replies are rejected; retaining page payloads avoids
   // painting placeholder/empty bands while the new projection is in flight.
   tab.pending_pages.clear();
   record(serde_json::json!({"event":"hidden_projection_retained","session":tab.session.id,
    "ticket":tab.directory_ticket,"from_query":before_query,"query_generation":tab.query_generation,
    "show_hidden":show,"rows":tab.view.as_ref().map(|view|view.rows),"cache_rows":tab.cache.len(),
    "top":tab.top,"top_row":tab.top_row,"primary":tab.primary.as_ref().map(|(row,_)|row),
    "offset_y":f32::from(tab.scroll.0.borrow().base_handle.offset().y),"sleeping":tab.sleeping}));
   if let Some(ticket)=tab.directory_ticket{
    if let Some((row,index))=stable_anchor {
     // Serialized after the live flush and before Options. Actor resolves row
     // against its current catalog; index is only its bounded fallback.
     if let Err(error)=tab.send_directory_command(&self.directories.client,DirectoryCommand::Anchor{ticket,row:Some(row),index},cx){tab.index_notice=error;}
     record(serde_json::json!({"event":"hidden_projection_stable_anchor","ticket":ticket,"query_generation":tab.query_generation,"row":row,"index":index}));
    }
    if let Err(error)=tab.send_directory_command(&self.directories.client,DirectoryCommand::Options{ticket,query_generation:tab.query_generation,options:tab.options.clone()},cx){
     tab.index_notice=error;tab.directory_ticket=None;
     if !tab.sleeping&&!tab.unavailable{reload.push(i);}
    }
   }else if !tab.sleeping&&!tab.unavailable{reload.push(i);}
  }
  // A missing/failed actor may need a real read; reload_mode already retains
  // established rows and verifies its root. Never wake a sleeping directory.
  for i in reload{self.reload_mode(i,false,cx);}
  self.accessibility_epoch+=1;cx.notify();
 }
}
