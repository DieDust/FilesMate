//! Absolute, bounded ordinal window for a product global merge. Unlike Options,
//! this keeps the exact query token and rejects any changed publication.
use super::*;
impl Actor {
    pub(super) fn global_page(&mut self,ticket:Ticket,revision:u64,start:usize){
        let Some(mut p)=self.panels.remove(&ticket.session) else{return};
        let result=(||{
            if p.ticket!=ticket||p.revision!=revision||p.cancel.is_cancelled(){return Err(QueryFailure::Failure("Global child query revision expired".into()));}
            let end=start.checked_add(DIRECTORY_PAGE).ok_or_else(||QueryFailure::Failure("Global page overflow".into()))?.min(p.total);
            if start>=end{return Ok(vec![])}
            self.resolve_members(&p,filesmate_compact_index_slice::sorted_query::Selector::Ordinals{start,end},DIRECTORY_PAGE,false)
                .and_then(|resolved|framed_rows(CandidatePage{total:resolved.total,ids:resolved.entries.iter().map(|m|m.id.0).collect(),entries:resolved.entries.into_iter().map(|m|m.entry).collect()}).map_err(QueryFailure::Failure))
        })();
        if result.is_err(){p.total_binding=None;}
        let event=match result{Ok(rows)=>DirectoryUpdate::Page{ticket,revision,query_generation:p.query_generation,start,rows},Err(QueryFailure::Paused)=>DirectoryUpdate::Error{ticket,message:"Global child query paused; refresh required".into()},Err(QueryFailure::Failure(message))=>DirectoryUpdate::Error{ticket,message}};
        emit(&p.reply,event,&mut self.pending);self.panels.insert(ticket.session,p);
    }
}
/// Exact ordering used by the compact query's sort-before-page contract.
/// Final source tie-break is supplied by the global owner after row identity.
pub fn compare_global_entries(a:&Entry,b:&Entry,options:&ViewOptions)->Result<std::cmp::Ordering,String>{
    let sort=if let Some(s)=&options.search{SearchSort{column:SortColumn::from_id(&s.sort).ok_or("Unsupported sort")?,descending:s.descending}}else{SearchSort{column:SortColumn::from_id(options.sort.id()).ok_or("Unsupported sort")?,descending:options.descending}};
    if matches!(sort.column,SortColumn::Tags|SortColumn::Priority){return Err("Global sort requires an unavailable tag/program projection".into())}
    let group=match options.grouping{EntryGrouping::FoldersFirst=>b.is_dir.cmp(&a.is_dir),EntryGrouping::FilesFirst=>a.is_dir.cmp(&b.is_dir),EntryGrouping::Mixed=>std::cmp::Ordering::Equal};
    let query=fm_query::conditions::SearchQuery{text:options.query.clone().unwrap_or_default(),flags:query_flags(options),conditions:Default::default()};
    let rank=options.search.as_ref().and_then(|s|crate::compact_contract_adapter::SmartRank::new(&query,s));
    Ok(rank.as_ref().map_or(std::cmp::Ordering::Equal,|rank|rank.compare(a,b)).then(group).then(crate::compact_contract_adapter::compare_primary(a,b,sort))
        .then_with(||fm_directory::catalog::natural(&a.name.to_lowercase(),&b.name.to_lowercase()))
        .then_with(||key(&a.file.path).cmp(&key(&b.file.path))))
}
