use super::*;
use crate::compact_generation_projection::ProjectionBudgets;
#[test]fn shadow_actual_actor_ordinals_and_selected_page_ids_match_sql_return(){
 let(_f,mut a,rx,v)=ready("s10-actor",7);let v=select(&mut a,&rx,&v,SelectionCommand::All);
 let p=a.panels.remove(&ticket().session).unwrap();
 let actual=a.resolve_members(&p,filesmate_compact_index_slice::sorted_query::Selector::Ordinals{start:0,end:7},MAX_PAGE,false).unwrap();
 let ids:Vec<_>=actual.entries.iter().map(|m|m.id.0).collect();let selected=a.selected_page_ids(&p,ids.clone()).unwrap();assert_eq!(selected.len(),7);
 let cap=a.session.capability().unwrap();let request=p.request.clone();let panel=p.ticket.session;
 let c=a.session.with_source(&cap,|s,cancel|{
  let x=cancel.clone();let y=s.cache_guard.cancel.clone();let z=p.cancel.clone();let cancelled:filesmate_compact_index_slice::sorted_query::Cancellation=Arc::new(move||x.is_cancelled()||y.is_cancelled()||z.is_cancelled());
  let t=s.publisher.token().unwrap();let mut shadow=s.publisher.export_shadow(&t,ProjectionBudgets::default(),cancelled.clone()).unwrap();
  Ok(s.publisher.compare_shadow(&mut shadow,&request,panel,cancelled).unwrap())
 }).unwrap();
 assert_eq!(c.sql.ids,ids);assert_eq!(c.sql.total,actual.total);assert_eq!(c.sql.entries,actual.entries.into_iter().map(|m|m.entry).collect::<Vec<_>>());assert_eq!(c.selected_ids,selected);
 a.panels.insert(ticket().session,p);let live=rows(&mut a,&rx,&v);assert_eq!(live.len(),7);assert!(live.iter().all(|r|r.selected));
}
