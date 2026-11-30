//! Same-owner disk membership. Persisted nonces are diagnostics/reclamation keys,
//! never authority to resurrect a capability after Store close or Unknown.
use super::*;
use std::sync::{Arc,Weak};
use sorted_query::{Plan,SymbolicSelection,ResolveBudget,ResolvedSelection,ResolvedEntry,Cancellation};
pub const MAX_SETS:usize=32;
pub const NEW_OWNER:&str="SELECT randomblob(16)";
pub const INSERT_SET:&str="INSERT INTO selection_sets(owner,panel,incarnation,logical_id,generation,epoch,root_revision,revision,count,active) VALUES(?,?,randomblob(16),?,?,?,?,?,?,0)";
pub const ACTIVATE_SET:&str="UPDATE selection_sets SET active=1 WHERE id=? AND active=0";
pub const DELETE_MEMBERS:&str="DELETE FROM selection_members WHERE set_id=?1 AND location IN (SELECT location FROM selection_members WHERE set_id=?1 ORDER BY location LIMIT ?2)";
pub const INSERT_REF:&str="INSERT INTO selection_roots(set_id,generation,epoch,root_revision) VALUES(?,?,?,?)";
pub const DELETE_REFS:&str="DELETE FROM selection_roots WHERE set_id=?1 AND generation IN (SELECT generation FROM selection_roots WHERE set_id=?1 ORDER BY generation LIMIT ?2)";
pub const DELETE_SET:&str="DELETE FROM selection_sets WHERE id=? AND incarnation=?";
pub const DELETE_ORPHAN_MEMBERS:&str="DELETE FROM selection_members WHERE set_id=?1 AND location IN (SELECT location FROM selection_members WHERE set_id=?1 ORDER BY location LIMIT ?2)";
pub const UPDATE_ORPHAN_COUNT:&str="UPDATE selection_sets SET count=count-? WHERE id=? AND incarnation=? AND count>=?";
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct SelectionBudget{pub max_new_members:u64,pub max_old_members:u64,pub max_sets:usize,pub max_aux_bytes:u64}
impl SelectionBudget{
 pub fn none()->Self{Self{max_new_members:0,max_old_members:0,max_sets:0,max_aux_bytes:0}}
 fn validate(self)->Result<()>{if self.max_sets>MAX_SETS||self.max_new_members>=i64::MAX as u64||self.max_old_members>i64::MAX as u64||self.max_aux_bytes>i64::MAX as u64{return Err(budget())}Ok(())}
}
fn budget()->Error{Error::Invalid(sorted_query::RESOLVE_BUDGET_EXCEEDED)}
fn check_cancel(cancel:&Option<Cancellation>)->Result<()>{if cancel.as_ref().is_some_and(|f|f()){Err(Error::Cancelled(None))}else{Ok(())}}
#[derive(Clone,Debug)]pub struct Owner{session:Weak<()>,nonce:[u8;16]}
#[derive(Clone,Debug,PartialEq,Eq)]
struct Header{id:i64,owner:[u8;16],panel:[u8;16],incarnation:[u8;16],logical_id:i64,generation:i64,epoch:i64,root_revision:i64,revision:i64,count:u64,active:bool}
#[derive(Clone,Debug)]pub struct SelectionCap{session:Weak<()>,header:Header,roots:Vec<Token>}
impl SelectionCap{
 pub fn panel(&self)->[u8;16]{self.header.panel}pub fn logical_id(&self)->i64{self.header.logical_id}pub fn generation(&self)->i64{self.header.generation}pub fn revision(&self)->i64{self.header.revision}pub fn count(&self)->u64{self.header.count}
}
pub struct RebasePlan{pub cap:SelectionCap,pub plan:Plan}
pub(crate) struct PreparedRebase{plans:Vec<RebasePlan>,logical_id:i64,budget:SelectionBudget,cancellations:Vec<Option<Cancellation>>}
#[derive(Clone,Debug)]pub struct Orphan{header:Header,roots:Vec<Token>,session:Weak<()>,current_owner:[u8;16]}
#[derive(Clone,Copy,Debug)]pub struct OrphanProgress{pub removed:usize,pub done:bool}
#[derive(Clone,Copy,Debug)]pub struct Footprint{pub sets:usize,pub members:u64}
fn bytes16(value:Vec<u8>)->Result<[u8;16]>{value.try_into().map_err(|_|Error::Invalid("selection identity width"))}
fn header(db:&Connection,id:i64)->Result<Header>{
 let row=db.query_row("SELECT owner,panel,incarnation,logical_id,generation,epoch,root_revision,revision,count,active FROM selection_sets WHERE id=?",[id],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?,r.get::<_,i64>(5)?,r.get::<_,i64>(6)?,r.get::<_,i64>(7)?,r.get::<_,i64>(8)?,r.get::<_,i64>(9)?))).optional()?.ok_or(Error::NotFound)?;
 if row.8<0||row.7<=0||row.5<=0||row.6<0||!matches!(row.9,0|1){return Err(Error::Invalid("selection header fields"))}
 Ok(Header{id,owner:bytes16(row.0)?,panel:bytes16(row.1)?,incarnation:bytes16(row.2)?,logical_id:row.3,generation:row.4,epoch:row.5,root_revision:row.6,revision:row.7,count:row.8 as u64,active:row.9==1})
}
fn owner_check(session:&Arc<()>,owner:&Owner)->Result<()>{if !Weak::ptr_eq(&owner.session,&Arc::downgrade(session))||owner.session.upgrade().is_none(){return Err(Error::Invalid("selection owner belongs to another Store session"))}Ok(())}
fn rows_check(db:&Connection,h:&Header)->Result<()>{
 let (count,foreign):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(CASE WHEN l.root<>m.generation OR l.parent IS NULL THEN 1 ELSE 0 END),0) FROM selection_members m JOIN locations l ON l.id=m.location WHERE m.set_id=?1",[h.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
 if count<0||count as u64!=h.count||foreign!=0{return Err(Error::Invalid("selection membership/header mismatch"))}Ok(())
}
fn cap_check(db:&Connection,session:&Arc<()>,cap:&SelectionCap)->Result<()>{
 if cap.session.upgrade().is_none()||!Weak::ptr_eq(&cap.session,&Arc::downgrade(session)){return Err(Error::Invalid("selection capability belongs to another Store session"))}
 let h=header(db,cap.header.id)?;let roots=read_refs(db,h.id)?;let primary=roots.iter().find(|t|t.root==h.generation).ok_or(Error::Conflict)?;
 if h!=cap.header||!h.active||roots!=cap.roots||h.epoch!=primary.epoch||h.root_revision!=primary.revision{return Err(Error::Conflict)}
 refs_check(db,&h,&roots)?;
 rows_check(db,&h)
}
fn refs_check(db:&Connection,h:&Header,roots:&[Token])->Result<()>{
 let primary=roots.iter().find(|t|t.root==h.generation).ok_or(Error::Conflict)?;
 if h.epoch!=primary.epoch||h.root_revision!=primary.revision{return Err(Error::Conflict)}
 for t in roots{
  root_scope(db,h.logical_id,t.root)?;
  let (logical,epoch,state,sealed):(i64,i64,i64,Option<i64>)=db.query_row("SELECT logical_id,epoch,state,sealed_revision FROM generations WHERE root=?",[t.root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
  if logical!=h.logical_id||epoch!=t.epoch||!matches!(state,2|3|6)||sealed!=Some(t.revision){return Err(Error::Invalid("selection generation is not sealed"))}
 }
 Ok(())
}
pub(crate) fn validate_format(db:&Connection)->Result<()>{
 db.prepare("SELECT id,owner,panel,incarnation,logical_id,generation,epoch,root_revision,revision,count,active FROM selection_sets LIMIT 0")?;
 db.prepare("SELECT set_id,generation,location FROM selection_members LIMIT 0")?;
 db.prepare("SELECT set_id,generation,epoch,root_revision FROM selection_roots LIMIT 0")?;
 let (count,staged):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(CASE WHEN active<>1 THEN 1 ELSE 0 END),0) FROM selection_sets",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
 if count>64||staged!=0{return Err(Error::Invalid("persisted selection header budget/stage"))}Ok(())
}
fn footprint(db:&Connection,nonce:&[u8;16])->Result<Footprint>{let(n,c):(i64,i64)=db.query_row("SELECT count(*),coalesce(sum(count),0) FROM selection_sets WHERE owner=? AND active=1",[nonce.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;if n<0||n>MAX_SETS as i64||c<0{return Err(Error::Invalid("selection footprint"))}Ok(Footprint{sets:n as usize,members:c as u64})}
fn remove(db:&Connection,h:&Header)->Result<()>{rows_check(db,h)?;if h.count>0&&db.execute(DELETE_MEMBERS,params![h.id,h.count as i64])? as u64!=h.count{return Err(Error::Conflict)}delete_refs(db,h.id)?;if db.execute(DELETE_SET,params![h.id,h.incarnation.as_slice()])?!=1{return Err(Error::Conflict)}Ok(())}
fn new_header(db:&Connection,owner:[u8;16],panel:[u8;16],logical:i64,target:&Token,revision:i64,count:u64)->Result<Header>{
 let all:i64=db.query_row("SELECT count(*) FROM selection_sets",[],|r|r.get(0))?;if all>=64{return Err(budget())}
 db.execute(INSERT_SET,params![owner.as_slice(),panel.as_slice(),logical,target.root,target.epoch,target.revision,revision,count as i64])?;
 let id:i64=db.query_row("SELECT id FROM selection_sets WHERE owner=? AND panel=? AND active=0",params![owner.as_slice(),panel.as_slice()],|r|r.get(0))?;header(db,id)
}
fn activate(db:&Connection,session:&Arc<()>,mut h:Header,target:&Token)->Result<SelectionCap>{rows_check(db,&h)?;if db.execute(ACTIVATE_SET,[h.id])?!=1{return Err(Error::Conflict)}h.active=true;let roots=read_refs(db,h.id)?;Ok(SelectionCap{session:Arc::downgrade(session),header:h,roots})}

fn read_refs(db:&Connection,set:i64)->Result<Vec<Token>>{
 let rows={let mut q=db.prepare("SELECT generation,epoch,root_revision FROM selection_roots WHERE set_id=? ORDER BY generation LIMIT 17")?;let r=q.query_map([set],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?)))?;r.collect::<std::result::Result<Vec<_>,_>>()?};
 if rows.is_empty()||rows.len()>16{return Err(Error::Invalid("selection reference budget"))}
 let mut result=Vec::with_capacity(rows.len());for(root,epoch,revision)in rows{let t=token(db,root)?;if t.epoch!=epoch||t.revision!=revision{return Err(Error::Conflict)}result.push(t)}Ok(result)
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]pub enum MaterializeKind{Replace,Rebase,Preserve,Union,Toggle,Remove}
#[derive(Clone,Copy,Debug)]pub enum SelectionAction{Replace,Union,Toggle,Remove}
impl MaterializeKind{fn keeps_old(self)->bool{matches!(self,Self::Preserve|Self::Union|Self::Toggle|Self::Remove)}}
fn mutation_kind(action:SelectionAction)->MaterializeKind{match action{SelectionAction::Replace=>MaterializeKind::Replace,SelectionAction::Union=>MaterializeKind::Union,SelectionAction::Toggle=>MaterializeKind::Toggle,SelectionAction::Remove=>MaterializeKind::Remove}}
const OLD_PREFIX:&str=r"old_tree(id,root,cursor,path,depth,file_id) AS (
 SELECT l.id,l.root,l.parent,l.name,0,o.file_id FROM selection_members sm CROSS JOIN locations l ON l.id=sm.location AND l.root=sm.generation JOIN objects o ON o.id=l.object AND o.root=l.root WHERE sm.set_id=?2
 UNION ALL
 SELECT b.id,b.root,p.parent,cq_join(CASE WHEN p.parent IS NULL THEN r.anchor ELSE p.name END,b.path,b.depth+1),b.depth+1,b.file_id FROM old_tree b CROSS JOIN locations p ON p.root=b.root AND p.id=b.cursor JOIN roots r ON r.id=p.root
), old_complete AS MATERIALIZED (SELECT id,root,path,file_id FROM old_tree WHERE cursor IS NULL),
 old_files AS MATERIALIZED (SELECT DISTINCT file_id FROM old_complete), ";
fn cte(kind:MaterializeKind)->String{
 let mut c=sorted_query::CTE.to_string();
 c=c.replacen("WITH RECURSIVE",if kind==MaterializeKind::Replace{"WITH RECURSIVE binding AS (SELECT ?2 AS old_set),"}else{"WITH RECURSIVE"},1);
 if kind!=MaterializeKind::Replace{
  c=c.replacen("WITH RECURSIVE",&format!("WITH RECURSIVE {OLD_PREFIX}"),1);
  c=c.replace("l.display_name,o.is_dir","l.display_name,o.file_id,o.is_dir");

 }
 c=c.replace("c.display_name,c.is_dir","c.display_name,c.file_id,c.is_dir");
 if kind==MaterializeKind::Replace{c=c.replace("l.display_name,o.is_dir","l.display_name,o.file_id,o.is_dir");}
 if kind==MaterializeKind::Rebase{
  c=c.replace("FROM locations l JOIN objects o ON o.id=l.object AND o.root=l.root","FROM old_files f CROSS JOIN objects o INDEXED BY sqlite_autoindex_objects_1 ON o.root=?1 AND o.file_id=f.file_id CROSS JOIN locations l INDEXED BY location_object ON l.object=o.id AND l.root=o.root");
  c=c.replace("AND cq_blocks_any(p.path)=0","AND cq_blocks_any(p.path)=0 AND EXISTS(SELECT 1 FROM old_complete oc WHERE oc.file_id=c.file_id AND oc.path=p.path)");
 }
 c
}
fn ranked(program:&sorted_query::QueryProgram)->String{format!("{}, ranked AS MATERIALIZED (SELECT id,path,file_id,row_number() OVER(ORDER BY {})-1 AS ordinal FROM matched) ",program.cte,program.order)}
fn action_cte(program:&sorted_query::QueryProgram,kind:MaterializeKind)->String{
 // Rebase preserves a fixed identity/path set, never ordinal intent. Its only
 // caller supplies All, checked at materialize's boundary. Ranking all matches
 // cannot affect membership and needlessly reconstructs/sorts every row twice.
 if kind==MaterializeKind::Rebase{return format!("{}, action_new AS MATERIALIZED (SELECT id,path,file_id FROM matched) ",program.cte)}
 let new_filter=match kind{MaterializeKind::Toggle=>"WHERE NOT EXISTS(SELECT 1 FROM old_complete oc WHERE oc.file_id=c.file_id AND oc.path=c.path)",MaterializeKind::Remove=>"WHERE 0",_=>""};
 let mut sql=format!("{}, chosen AS MATERIALIZED (SELECT id,path,file_id FROM ranked WHERE cq_selected(ordinal,id)), action_new AS MATERIALIZED (SELECT c.id,c.path,c.file_id FROM chosen c {new_filter}) ",ranked(program));
 if kind.keeps_old(){let from=if kind==MaterializeKind::Preserve{"matched"}else{"chosen"};sql.push_str(&format!(", action_old AS MATERIALIZED (SELECT oc.id,oc.root,oc.path,oc.file_id FROM old_complete oc WHERE NOT EXISTS(SELECT 1 FROM {from} m WHERE m.file_id=oc.file_id AND m.path=oc.path)) "));}sql
}
fn missing(program:&sorted_query::QueryProgram,kind:MaterializeKind)->String{format!("{} SELECT id,root,path FROM action_old",action_cte(program,kind))}
pub fn materialize_sql(order:&str,kind:MaterializeKind,old_missing:bool)->String{
 let program=sorted_query::QueryProgram{cte:cte(kind),order:order.into(),count:String::new()};
 if old_missing{return format!("{} INSERT INTO selection_members(set_id,generation,location) SELECT ?3,root,id FROM action_old LIMIT ?4",action_cte(&program,kind))}
 format!("{} INSERT INTO selection_members(set_id,generation,location) SELECT ?3,?1,id FROM action_new LIMIT ?4",action_cte(&program,kind))
}
/// Exact finite SQL family, not a prefix/CTE permission grant.
pub fn is_materialize_sql(sql:&str)->bool{
 for rank in ["","cq_rank(display_name,is_dir,file_id) ASC,"]{for group in ["","is_dir DESC,","is_dir ASC,"]{for (primary,nullable) in [("cq_lower(display_name) COLLATE CQ_NATURAL",false),("cq_number(size)",false),("cq_number(modified)",false),("cq_optional_number(created)",true),("cq_optional_number(accessed)",true),("attributes",true),("cq_sort_text(path,display_name) COLLATE CQ_NATURAL",false)]{for direction in ["ASC","DESC"]{
  let nulls=if nullable{format!("{primary} IS NULL ASC,")}else{String::new()};
  let order=format!("{rank}{group}{nulls}{primary} {direction},cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id");
  for kind in [MaterializeKind::Replace,MaterializeKind::Rebase,MaterializeKind::Preserve,MaterializeKind::Union,MaterializeKind::Toggle,MaterializeKind::Remove]{if sql==materialize_sql(&order,kind,false){return true}if kind.keeps_old()&&sql==materialize_sql(&order,kind,true){return true}}
 }}}}false
}
fn auxiliary(db:&Connection,generation:i64,old:i64,kind:MaterializeKind)->Result<u64>{
 // Count structural path expansion independently of user predicates. A callback
 // changing its mind cannot increase the pre-admitted candidate/path universe.
 let c=cte(kind).replace("cq_match(l.display_name,l.name,o.file_id,o.is_dir,o.size,o.modified,o.attributes)","1").replace("cq_path(p.path,p.depth,-1)","1").replace("cq_blocks_any(p.path)=0","1");
 let extra=if kind==MaterializeKind::Replace{"0"}else{"(SELECT coalesce(sum(length(path)+128),0) FROM old_tree)"};
 let sql=format!("{c} SELECT (SELECT coalesce(sum(length(path)+128),0) FROM paths)+(SELECT coalesce(sum(length(name)+length(display_name)+256),0) FROM candidates)+{extra}");
 let bytes:i64=db.query_row(&sql,params![generation,old],|r|r.get(0))?;
 u64::try_from(bytes).ok().and_then(|b|b.checked_mul(16)).ok_or_else(budget)
}
struct Used{new_rows:u64,aux:u64}
#[allow(clippy::too_many_arguments)]
fn materialize(db:&Connection,session:&Arc<()>,owner:[u8;16],panel:[u8;16],logical:i64,target:&Token,old:Option<&SelectionCap>,plan:Plan,selector:SymbolicSelection,limits:SelectionBudget,kind:MaterializeKind)->Result<(SelectionCap,Used)>{
 if kind==MaterializeKind::Rebase&&(!selector.default_selected||!selector.ranges.is_empty()||!selector.overrides.is_empty()){return Err(Error::Invalid("rebase requires fixed identity selection"))}
 limits.validate()?;if limits.max_sets==0{return Err(budget())}root_scope(db,logical,target.root)?;
 let old_count=old.map_or(0,SelectionCap::count);if old_count>limits.max_old_members{return Err(budget())}
 let revision=old.map_or(Ok(1),|c|c.header.revision.checked_add(1).ok_or(Error::Invalid("selection revision exhausted")))?;
 let old_id=old.map_or(0,|c|c.header.id);
 sorted_query::install_selection_predicate(db,selector)?;
 sorted_query::with_query_in_tx(db,target.root,plan,Some(cte(kind)),|_|Ok(()),|db,program,cancel|{
  let aux=auxiliary(db,target.root,old_id,kind)?;if aux>limits.max_aux_bytes{return Err(budget())}check_cancel(cancel)?;
  let count_sql=format!("{} SELECT count(id) FROM action_new",action_cte(program,kind));
  let selected:i64=db.query_row(&count_sql,params![target.root,old_id],|r|r.get(0))?;
  let preserved=if kind.keeps_old(){let sql=format!("SELECT count(id) FROM ({})",missing(program,kind));db.query_row(&sql,params![target.root,old_id],|r|r.get::<_,i64>(0))?}else{0};
  let total=u64::try_from(selected).ok().and_then(|n|u64::try_from(preserved).ok().and_then(|m|n.checked_add(m))).ok_or_else(budget)?;
  if total>limits.max_new_members{return Err(budget())}
  let h=new_header(db,owner,panel,logical,target,revision,total)?;
  db.execute(INSERT_REF,params![h.id,target.root,target.epoch,target.revision])?;
  if kind.keeps_old(){if let Some(old)=old{
   let sql=format!("SELECT root,count(id) FROM ({}) GROUP BY root ORDER BY root LIMIT 17",missing(program,kind));
   let refs={let mut q=db.prepare(&sql)?;let rows=q.query_map(params![target.root,old_id],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?)))?;rows.collect::<std::result::Result<Vec<_>,_>>()?};
   if refs.len()>16||refs.iter().map(|(_,n)|*n).sum::<i64>()!=preserved{return Err(Error::Conflict)}
   if refs.iter().filter(|(r,_)|*r!=target.root).count()+1>16{return Err(Error::Invalid("selection generation retention limit"))}
   for (root,_) in refs{if root==target.root{continue}let t=old.roots.iter().find(|t|t.root==root).ok_or(Error::Conflict)?;db.execute(INSERT_REF,params![h.id,t.root,t.epoch,t.revision])?;}
  }}
  let sql=materialize_sql(&program.order,kind,false);
  let inserted=db.execute(&sql,params![target.root,old_id,h.id,selected.checked_add(1).ok_or_else(budget)?])?;
  if inserted as i64!=selected{return Err(Error::Invalid("selection predicate/count changed during materialization"))}
  if kind.keeps_old(){
   let sql=materialize_sql(&program.order,kind,true);let inserted=db.execute(&sql,params![target.root,old_id,h.id,preserved.checked_add(1).ok_or_else(budget)?])?;
   if inserted as i64!=preserved{return Err(Error::Invalid("selection preserve/count changed during materialization"))}
  }
  // Structural data is stable in this transaction; this is also a receipt that
  // no path-producing mutation sneaked into the fixed statements above.
  if auxiliary(db,target.root,old_id,kind)?!=aux{return Err(Error::Conflict)}check_cancel(cancel)?;
  if let Some(old)=old{remove(db,&old.header)?;}
  let cap=activate(db,session,h,target)?;Ok((cap,Used{new_rows:total,aux}))
 })
}

impl Store{
 pub fn new_selection_owner(&mut self)->Result<Owner>{
  if let Some((weak,nonce))=&self.selection_owner{if Weak::ptr_eq(weak,&Arc::downgrade(&self.session)){return Ok(Owner{session:weak.clone(),nonce:*nonce})}}
  let nonce=run(&mut self.db,false,|db|bytes16(db.query_row(NEW_OWNER,[],|r|r.get(0))?))?;
  let session=Arc::downgrade(&self.session);self.selection_owner=Some((session.clone(),nonce));Ok(Owner{session,nonce})
 }
 pub fn selection_footprint(&mut self,owner:&Owner)->Result<Footprint>{owner_check(&self.session,owner)?;run(&mut self.db,false,|db|footprint(db,&owner.nonce))}
 #[allow(clippy::too_many_arguments)]
 pub fn replace_published_selection(&mut self,owner:&Owner,panel:[u8;16],expected:Option<&SelectionCap>,published:&durable::PublishedToken,plan:Plan,selector:SymbolicSelection,limits:SelectionBudget)->Result<SelectionCap>{
  owner_check(&self.session,owner)?;let session=self.session.clone();
  run(&mut self.db,true,|db|{durable::current(db,published)?;validate_replace(db,&session,owner,panel,expected,limits)?;if expected.is_some_and(|c|c.logical_id()!=published.logical_id){return Err(Error::Conflict)}
   materialize(db,&session,owner.nonce,panel,published.logical_id,&published.token,expected,plan,selector,limits,MaterializeKind::Replace).map(|(cap,_)|cap)
  })
 }
 #[allow(clippy::too_many_arguments)]
 pub fn replace_observed_selection(&mut self,owner:&Owner,panel:[u8;16],expected:Option<&SelectionCap>,observed:&durable::observed::ObservedToken,plan:Plan,selector:SymbolicSelection,limits:SelectionBudget)->Result<SelectionCap>{
  owner_check(&self.session,owner)?;let session=self.session.clone();
  run(&mut self.db,true,|db|{durable::observed::current_observed(db,observed,&session)?;validate_replace(db,&session,owner,panel,expected,limits)?;if expected.is_some_and(|c|c.logical_id()!=observed.logical_id()){return Err(Error::Conflict)}
   let kind=MaterializeKind::Replace;
   materialize(db,&session,owner.nonce,panel,observed.logical_id(),observed.token(),expected,plan,selector,limits,kind).map(|(cap,_)|cap)
  })
 }
 pub fn drop_selection(&mut self,cap:&SelectionCap,limits:SelectionBudget)->Result<()>{let session=self.session.clone();limits.validate()?;run(&mut self.db,true,|db|{cap_check(db,&session,cap)?;if limits.max_sets<1||cap.count()>limits.max_old_members{return Err(budget())}remove(db,&cap.header)})}
 /// This is inert old-set data, not current-query or native file authorization.
 /// Capture for actual operations must intersect a current query token and re-open
 /// physical identities under the existing operation gates in the integration layer.
 pub fn selection_capture(&mut self,cap:&SelectionCap,_plan:Plan,limits:ResolveBudget)->Result<ResolvedSelection>{
  let cancel=_plan.cancellation.clone();let session=self.session.clone();
  if limits.max_entries==0||limits.max_entries>sorted_query::MAX_RESOLVE_ENTRIES||limits.max_bytes==0||limits.max_bytes>sorted_query::MAX_RESOLVE_BYTES{return Err(budget())}
  run(&mut self.db,false,|db|sorted_query::cancellable_in_tx(db,cancel.clone(),||{
   cap_check(db,&session,cap)?;check_cancel(&cancel)?;if cap.count()>limits.max_entries as u64{return Err(budget())}
   let rows={let mut q=db.prepare("SELECT generation,location FROM selection_members WHERE set_id=? ORDER BY location")?;let mut rs=q.query([cap.header.id])?;let mut rows=Vec::new();while let Some(r)=rs.next()?{check_cancel(&cancel)?;rows.push((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?));}rows};
   let mut entries=Vec::new();let mut bytes=0usize;
   for (root,id) in rows{let e=project_checked(db,root,id,&||check_cancel(&cancel))?;bytes=bytes.checked_add(e.path.len()*2+e.name.len()*2+e.display_name.len()+match &e.verification{Verification::Failed(s)=>s.len(),_=>0}+std::mem::size_of::<ResolvedEntry>()).ok_or_else(budget)?;if bytes>limits.max_bytes{return Err(budget())}entries.push(ResolvedEntry{ordinal:entries.len(),entry:e});}
   check_cancel(&cancel)?;Ok(ResolvedSelection{total:entries.len(),selected:entries.len(),entries})
  }))
 }
 pub fn selection_orphan(&mut self,owner:&Owner)->Result<Option<Orphan>>{
  owner_check(&self.session,owner)?;let session=self.session.clone();
  run(&mut self.db,false,|db|{let id:Option<i64>=db.query_row("SELECT id FROM selection_sets WHERE owner<>? ORDER BY id LIMIT 1",[owner.nonce.as_slice()],|r|r.get(0)).optional()?;let Some(id)=id else{return Ok(None)};let h=header(db,id)?;let roots=read_refs(db,h.id)?;refs_check(db,&h,&roots)?;Ok(Some(Orphan{roots,header:h,session:Arc::downgrade(&session),current_owner:owner.nonce}))})
 }
 pub fn reclaim_selection_orphan(&mut self,owner:&Owner,orphan:&Orphan,limit:usize)->Result<OrphanProgress>{
  owner_check(&self.session,owner)?;if limit==0||limit>128{return Err(budget())}let session=self.session.clone();
  run(&mut self.db,true,|db|{
   if !Weak::ptr_eq(&orphan.session,&Arc::downgrade(&session))||orphan.current_owner!=owner.nonce||orphan.header.owner==owner.nonce{return Err(Error::Conflict)}
   let h=header(db,orphan.header.id)?;if h!=orphan.header||read_refs(db,h.id)?!=orphan.roots{return Err(Error::Conflict)}refs_check(db,&h,&orphan.roots)?;
   // Composite FKs bind every member to its exact location/root and retained ref.
   // Do not recount the remaining million-row set for every 128-row reclaim TX.
   // One sentinel catches understated counts; indexed existence catches an
   // overstated/empty count before any header/reference release can commit.
   let bound=(limit as u64).min(h.count.saturating_add(1)) as usize;
   let removed=db.execute(DELETE_ORPHAN_MEMBERS,params![h.id,bound as i64])?;
   if removed>limit||removed as u64>h.count||removed==0&&h.count!=0{return Err(Error::Conflict)}
   if removed>0&&db.execute(UPDATE_ORPHAN_COUNT,params![removed as i64,h.id,h.incarnation.as_slice(),removed as i64])?!=1{return Err(Error::Conflict)}
   let remaining=h.count-removed as u64;
   let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM selection_members WHERE set_id=? LIMIT 1)",[h.id],|r|r.get(0))?;
   if exists!=(remaining!=0){return Err(Error::Conflict)}
   let done=remaining==0;if done{delete_refs(db,h.id)?;if db.execute(DELETE_SET,params![h.id,h.incarnation.as_slice()])?!=1{return Err(Error::Conflict)}}
   Ok(OrphanProgress{removed,done})
  })
 }
}
fn validate_replace(db:&Connection,session:&Arc<()>,owner:&Owner,panel:[u8;16],expected:Option<&SelectionCap>,limits:SelectionBudget)->Result<()>{
 limits.validate()?;if limits.max_sets<1{return Err(budget())}
 let id:Option<i64>=db.query_row("SELECT id FROM selection_sets WHERE owner=? AND panel=? AND active=1",params![owner.nonce.as_slice(),panel.as_slice()],|r|r.get(0)).optional()?;
 match (id,expected){(None,None)=>{if footprint(db,&owner.nonce)?.sets>=MAX_SETS{return Err(budget())}},(Some(id),Some(cap))=>{if cap.header.id!=id||cap.header.owner!=owner.nonce||cap.panel()!=panel{return Err(Error::Conflict)}cap_check(db,session,cap)?;},_=>return Err(Error::Conflict)}Ok(())
}
pub(crate) fn prepare_rebase_in_tx(db:&Connection,session:&Arc<()>,logical_id:i64,plans:Vec<RebasePlan>,limits:SelectionBudget)->Result<PreparedRebase>{
 limits.validate()?;if plans.len()>limits.max_sets||plans.len()>MAX_SETS{return Err(budget())}
 let actual={let mut q=db.prepare("SELECT id FROM selection_sets WHERE logical_id=? AND active=1 ORDER BY id LIMIT 33")?;let rows=q.query_map([logical_id],|r|r.get::<_,i64>(0))?;rows.collect::<std::result::Result<Vec<_>,_>>()?};
 let mut expected=plans.iter().map(|p|p.cap.header.id).collect::<Vec<_>>();expected.sort_unstable();if actual!=expected{return Err(Error::Invalid("publication requires every live selection plan exactly once"))}
 let mut old=0u64;for plan in &plans{check_cancel(&plan.plan.cancellation)?;if plan.cap.logical_id()!=logical_id{return Err(Error::Conflict)}cap_check(db,session,&plan.cap)?;old=old.checked_add(plan.cap.count()).ok_or_else(budget)?;}
 if old>limits.max_old_members{return Err(budget())}
 let cancellations=plans.iter().map(|p|p.plan.cancellation.clone()).collect();Ok(PreparedRebase{plans,logical_id,budget:limits,cancellations})
}
pub(crate) fn rebase_in_tx(db:&Connection,session:&Arc<()>,target:&Token,prepared:PreparedRebase)->Result<Vec<SelectionCap>>{
 let mut limits=prepared.budget;let mut caps=Vec::with_capacity(prepared.plans.len());
 for item in prepared.plans{
  check_cancel(&item.plan.cancellation)?;
  // prepare validated the old complete refs before any same-generation metadata
  // mutation. Header membership itself must still be byte-identical in this TX.
  if header(db,item.cap.header.id)?!=item.cap.header{return Err(Error::Conflict)}
  let (cap,used)=materialize(db,session,item.cap.header.owner,item.cap.header.panel,prepared.logical_id,target,Some(&item.cap),item.plan,SymbolicSelection{default_selected:true,..Default::default()},limits,MaterializeKind::Rebase)?;
  limits.max_new_members=limits.max_new_members.checked_sub(used.new_rows).ok_or_else(budget)?;limits.max_old_members=limits.max_old_members.checked_sub(item.cap.count()).ok_or_else(budget)?;limits.max_aux_bytes=limits.max_aux_bytes.checked_sub(used.aux).ok_or_else(budget)?;limits.max_sets-=1;caps.push(cap);
 }
 for cancel in &prepared.cancellations{check_cancel(cancel)?}Ok(caps)
}

fn estimate(db:&Connection,target:&Token,old:Option<&SelectionCap>,plan:Plan,selector:SymbolicSelection,kind:MaterializeKind)->Result<SelectionBudget>{
 let old_id=old.map_or(0,|c|c.header.id);sorted_query::install_selection_predicate(db,selector)?;
 sorted_query::with_query_in_tx(db,target.root,plan,Some(cte(kind)),|db|{if token(db,target.root)?!=*target{return Err(Error::Conflict)}Ok(())},|db,program,_|{
  let aux=auxiliary(db,target.root,old_id,kind)?;
  let count_sql=format!("{} SELECT count(id) FROM action_new",action_cte(program,kind));
  let selected:i64=db.query_row(&count_sql,params![target.root,old_id],|r|r.get(0))?;
  let kept=if kind.keeps_old(){let sql=format!("SELECT count(id) FROM ({})",missing(program,kind));db.query_row(&sql,params![target.root,old_id],|r|r.get::<_,i64>(0))?}else{0};
  let new=u64::try_from(selected).ok().and_then(|a|u64::try_from(kept).ok().and_then(|b|a.checked_add(b))).ok_or_else(budget)?;
  Ok(SelectionBudget{max_new_members:new,max_old_members:old.map_or(0,SelectionCap::count),max_sets:1,max_aux_bytes:aux})
 })
}

// Rebase reserves the complete old identity intent, not an observed match count.
// The write transaction still computes/checks exact membership and auxiliary use.
fn estimate_rebase_auxiliary(db:&Connection,target:&Token,old:&SelectionCap,plan:Plan)->Result<u64>{
 sorted_query::install_selection_predicate(db,SymbolicSelection{default_selected:true,..Default::default()})?;
 sorted_query::with_query_in_tx(db,target.root,plan,Some(cte(MaterializeKind::Rebase)),
  |db|{if token(db,target.root)?!=*target{return Err(Error::Conflict)}Ok(())},
  |db,_,cancel|{check_cancel(cancel)?;let bytes=auxiliary(db,target.root,old.header.id,MaterializeKind::Rebase)?;check_cancel(cancel)?;Ok(bytes)})
}
impl Store{
 pub fn estimate_published_selection(&mut self,owner:&Owner,panel:[u8;16],old:Option<&SelectionCap>,published:&durable::PublishedToken,plan:Plan,selector:SymbolicSelection)->Result<SelectionBudget>{
  owner_check(&self.session,owner)?;let session=self.session.clone();run(&mut self.db,false,|db|{
   durable::current(db,published)?;validate_replace(db,&session,owner,panel,old,SelectionBudget{max_new_members:i64::MAX as u64-1,max_old_members:i64::MAX as u64-1,max_sets:1,max_aux_bytes:i64::MAX as u64})?;
   if old.is_some_and(|c|c.logical_id()!=published.logical_id){return Err(Error::Conflict)}
   estimate(db,&published.token,old,plan,selector,MaterializeKind::Replace)
  })
 }
 pub fn estimate_observed_selection(&mut self,owner:&Owner,panel:[u8;16],old:Option<&SelectionCap>,observed:&durable::observed::ObservedToken,plan:Plan,selector:SymbolicSelection)->Result<SelectionBudget>{
  owner_check(&self.session,owner)?;let session=self.session.clone();run(&mut self.db,false,|db|{
   durable::observed::current_observed(db,observed,&session)?;validate_replace(db,&session,owner,panel,old,SelectionBudget{max_new_members:i64::MAX as u64-1,max_old_members:i64::MAX as u64-1,max_sets:1,max_aux_bytes:i64::MAX as u64})?;
   if old.is_some_and(|c|c.logical_id()!=observed.logical_id()){return Err(Error::Conflict)}
   estimate(db,observed.token(),old,plan,selector,MaterializeKind::Replace)
  })
 }
 /// Read-only preflight. The publication method still validates its write
 /// capability and all member/root revisions again in its own write transaction.
 pub fn estimate_selection_rebase(&mut self,logical_id:i64,target:&Token,plans:Vec<RebasePlan>)->Result<SelectionBudget>{
  let session=self.session.clone();run(&mut self.db,false,|db|{
   root_scope(db,logical_id,target.root)?;let prepared=prepare_rebase_in_tx(db,&session,logical_id,plans,SelectionBudget{max_new_members:i64::MAX as u64-1,max_old_members:i64::MAX as u64-1,max_sets:MAX_SETS,max_aux_bytes:i64::MAX as u64})?;
   let mut result=SelectionBudget::none();
   for item in prepared.plans{
    let auxiliary_bytes=estimate_rebase_auxiliary(db,target,&item.cap,item.plan)?;
    // Metadata refresh can change filter membership, but it may never expand
    // the old fixed identity intent. Admit that whole bound, not a stale count.
    result.max_new_members=result.max_new_members.checked_add(item.cap.count()).ok_or_else(budget)?;
    result.max_old_members=result.max_old_members.checked_add(item.cap.count()).ok_or_else(budget)?;
    result.max_aux_bytes=result.max_aux_bytes.checked_add(auxiliary_bytes).ok_or_else(budget)?;result.max_sets+=1;
   }result.validate()?;Ok(result)
  })
 }
}

pub const CURRENT_SELECTION_INCOMPLETE:&str="selected identities are absent from current query; no partial capture";
fn capture_current(db:&Connection,session:&Arc<()>,cap:&SelectionCap,target:&Token,plan:Plan,limits:ResolveBudget)->Result<ResolvedSelection>{
 cap_check(db,session,cap)?;
 if limits.max_entries==0||limits.max_entries>sorted_query::MAX_RESOLVE_ENTRIES||limits.max_bytes==0||limits.max_bytes>sorted_query::MAX_RESOLVE_BYTES||cap.count()>limits.max_entries as u64{return Err(budget())}
 sorted_query::with_query_in_tx(db,target.root,plan,Some(cte(MaterializeKind::Rebase)),|_|Ok(()),|db,program,cancel|{
  let count:i64=db.query_row(&program.count,params![target.root,cap.header.id],|r|r.get(0))?;
  if count<0||count as u64!=cap.count(){return Err(Error::Invalid(CURRENT_SELECTION_INCOMPLETE))}
  let sql=format!("{} SELECT id FROM matched ORDER BY {} LIMIT ?3",program.cte,program.order);
  let ids={let mut q=db.prepare(&sql)?;let mut rows=q.query(params![target.root,cap.header.id,count+1])?;let mut ids=Vec::new();while let Some(r)=rows.next()?{check_cancel(cancel)?;ids.push(r.get::<_,i64>(0)?);}ids};
  if ids.len()as u64!=cap.count(){return Err(Error::Conflict)}
  let mut entries=Vec::with_capacity(ids.len());let mut bytes=0usize;
  for id in ids{let e=project_checked(db,target.root,id,&||check_cancel(cancel))?;bytes=bytes.checked_add(e.path.len()*2+e.name.len()*2+e.display_name.len()+match &e.verification{Verification::Failed(s)=>s.len(),_=>0}+std::mem::size_of::<ResolvedEntry>()).ok_or_else(budget)?;if bytes>limits.max_bytes{return Err(budget())}entries.push(ResolvedEntry{ordinal:entries.len(),entry:e});}
  Ok(ResolvedSelection{total:count as usize,selected:count as usize,entries})
 })
}
impl Store{
 /// Entries are current-query members; ordinal is within the selected subsequence.
 /// Native operation authorization remains a separate integration-layer obligation.
 pub fn capture_current_published_selection(&mut self,cap:&SelectionCap,current:&durable::PublishedToken,plan:Plan,limits:ResolveBudget)->Result<ResolvedSelection>{
  let session=self.session.clone();run(&mut self.db,false,|db|{durable::current(db,current)?;if cap.logical_id()!=current.logical_id{return Err(Error::Conflict)}capture_current(db,&session,cap,&current.token,plan,limits)})
 }
 pub fn capture_current_observed_selection(&mut self,cap:&SelectionCap,current:&durable::observed::ObservedToken,plan:Plan,limits:ResolveBudget)->Result<ResolvedSelection>{
  let session=self.session.clone();run(&mut self.db,false,|db|{durable::observed::current_observed(db,current,&session)?;if cap.logical_id()!=current.logical_id(){return Err(Error::Conflict)}capture_current(db,&session,cap,current.token(),plan,limits)})
 }
}

pub(crate) fn check_prepared_cancel(prepared:&PreparedRebase)->Result<()>{for cancel in &prepared.cancellations{check_cancel(cancel)?}Ok(())}
fn root_scope(db:&Connection,logical:i64,root:i64)->Result<()>{
 let valid:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM generations g JOIN roots r ON r.id=g.root JOIN logical_roots n ON n.id=g.logical_id JOIN locations a ON a.id=r.root_location AND a.root=r.id JOIN objects o ON o.id=a.object AND o.root=r.id WHERE g.root=?1 AND g.logical_id=?2 AND r.anchor=n.anchor AND r.volume=n.volume AND o.file_id=n.file_id AND a.parent IS NULL AND length(a.name)=0 AND o.is_dir=1 AND o.is_link=0 AND (coalesce(o.attributes,0)&1024)=0)",params![root,logical],|r|r.get(0))?;
 if !valid{return Err(Error::Invalid("selection generation namespace mismatch"))}Ok(())
}

impl Store{
 pub fn mutate_published_selection(&mut self,owner:&Owner,panel:[u8;16],expected:Option<&SelectionCap>,published:&durable::PublishedToken,plan:Plan,selector:SymbolicSelection,action:SelectionAction,limits:SelectionBudget)->Result<SelectionCap>{
  owner_check(&self.session,owner)?;let session=self.session.clone();
  run(&mut self.db,true,|db|{durable::current(db,published)?;validate_replace(db,&session,owner,panel,expected,limits)?;if expected.is_some_and(|c|c.logical_id()!=published.logical_id){return Err(Error::Conflict)}
   materialize(db,&session,owner.nonce,panel,published.logical_id,&published.token,expected,plan,selector,limits,mutation_kind(action)).map(|(cap,_)|cap)
  })
 }
 pub fn mutate_observed_selection(&mut self,owner:&Owner,panel:[u8;16],expected:Option<&SelectionCap>,observed:&durable::observed::ObservedToken,plan:Plan,selector:SymbolicSelection,action:SelectionAction,limits:SelectionBudget)->Result<SelectionCap>{
  owner_check(&self.session,owner)?;let session=self.session.clone();
  run(&mut self.db,true,|db|{durable::observed::current_observed(db,observed,&session)?;validate_replace(db,&session,owner,panel,expected,limits)?;if expected.is_some_and(|c|c.logical_id()!=observed.logical_id()){return Err(Error::Conflict)}
   let kind=mutation_kind(action);
   materialize(db,&session,owner.nonce,panel,observed.logical_id(),observed.token(),expected,plan,selector,limits,kind).map(|(cap,_)|cap)
  })
 }
 pub fn estimate_mutation_published_selection(&mut self,owner:&Owner,panel:[u8;16],old:Option<&SelectionCap>,published:&durable::PublishedToken,plan:Plan,selector:SymbolicSelection,action:SelectionAction)->Result<SelectionBudget>{
  owner_check(&self.session,owner)?;let session=self.session.clone();run(&mut self.db,false,|db|{
   durable::current(db,published)?;validate_replace(db,&session,owner,panel,old,SelectionBudget{max_new_members:i64::MAX as u64-1,max_old_members:i64::MAX as u64-1,max_sets:1,max_aux_bytes:i64::MAX as u64})?;
   if old.is_some_and(|c|c.logical_id()!=published.logical_id){return Err(Error::Conflict)}
   estimate(db,&published.token,old,plan,selector,mutation_kind(action))
  })
 }
 pub fn estimate_mutation_observed_selection(&mut self,owner:&Owner,panel:[u8;16],old:Option<&SelectionCap>,observed:&durable::observed::ObservedToken,plan:Plan,selector:SymbolicSelection,action:SelectionAction)->Result<SelectionBudget>{
  owner_check(&self.session,owner)?;let session=self.session.clone();run(&mut self.db,false,|db|{
   durable::observed::current_observed(db,observed,&session)?;validate_replace(db,&session,owner,panel,old,SelectionBudget{max_new_members:i64::MAX as u64-1,max_old_members:i64::MAX as u64-1,max_sets:1,max_aux_bytes:i64::MAX as u64})?;
   if old.is_some_and(|c|c.logical_id()!=observed.logical_id()){return Err(Error::Conflict)}
   estimate(db,observed.token(),old,plan,selector,mutation_kind(action))
  })
 }
}

#[derive(Clone,Debug,Default)]pub struct Summary{pub files:u64,pub folders:u64,pub bytes:u64,pub folder_ids:Vec<(u64,[u8;16])>,pub overflow:bool}
impl Store{
 /// Full fixed-set metadata, including retained Partial identities. No Entry or
 /// path allocation and no claim that retained metadata authorizes an operation.
 pub fn selection_summary(&mut self,cap:&SelectionCap,cancel:Option<Cancellation>)->Result<Summary>{
  let session=self.session.clone();run(&mut self.db,false,|db|sorted_query::cancellable_in_tx(db,cancel.clone(),||{
   cap_check(db,&session,cap)?;let mut summary=Summary::default();
   let mut q=db.prepare("SELECT o.is_dir,o.size,r.volume,o.file_id FROM selection_members m CROSS JOIN locations l ON l.root=m.generation AND l.id=m.location JOIN objects o ON o.root=l.root AND o.id=l.object JOIN roots r ON r.id=l.root WHERE m.set_id=? ORDER BY m.location")?;
   let mut rows=q.query([cap.header.id])?;while let Some(row)=rows.next()?{check_cancel(&cancel)?;let dir:bool=row.get(0)?;
    if dir{summary.folders=summary.folders.checked_add(1).ok_or_else(budget)?;if summary.folder_ids.len()<64{summary.folder_ids.push((number(row.get(2)?)?,bytes16(row.get(3)?)?))}else{summary.overflow=true}}
    else{summary.files=summary.files.checked_add(1).ok_or_else(budget)?;match summary.bytes.checked_add(number(row.get(1)?)?){Some(n)=>summary.bytes=n,None=>{summary.bytes=u64::MAX;summary.overflow=true}}}
   }
   if summary.files.checked_add(summary.folders)!=Some(cap.count()){return Err(Error::Conflict)}Ok(summary)
  }))
 }
 pub fn selection_membership_published(&mut self,cap:&SelectionCap,current:&durable::PublishedToken,plan:Plan,ids:Vec<i64>)->Result<Vec<i64>>{
  let session=self.session.clone();run(&mut self.db,false,|db|{durable::current(db,current)?;if cap.logical_id()!=current.logical_id{return Err(Error::Conflict)}membership_current(db,&session,cap,&current.token,plan,ids)})
 }
 pub fn selection_membership_observed(&mut self,cap:&SelectionCap,current:&durable::observed::ObservedToken,plan:Plan,ids:Vec<i64>)->Result<Vec<i64>>{
  let session=self.session.clone();run(&mut self.db,false,|db|{durable::observed::current_observed(db,current,&session)?;if cap.logical_id()!=current.logical_id(){return Err(Error::Conflict)}membership_current(db,&session,cap,current.token(),plan,ids)})
 }
}
// Bound the current candidates and old path reconstruction to this requested page.
// The old-to-new match STILL requires both file identity and complete path in Rebase.
// Same-name replacement, renamed entries, and new hardlinks do not gain selection.
fn page_membership_cte(placeholders:&str)->String{
 let page=format!("page_objects AS MATERIALIZED (SELECT o.file_id FROM locations l JOIN objects o ON o.root=l.root AND o.id=l.object WHERE l.root=?1 AND l.id IN ({placeholders})), ");
 cte(MaterializeKind::Rebase)
  .replacen("WITH RECURSIVE ",&format!("WITH RECURSIVE {page}"),1)
  .replacen("WHERE sm.set_id=?2","WHERE sm.set_id=?2 AND o.file_id IN (SELECT file_id FROM page_objects)",1)
  .replacen("WHERE l.root=?1 AND l.parent IS NOT NULL",&format!("WHERE l.root=?1 AND l.parent IS NOT NULL AND l.id IN ({placeholders})"),1)
}
fn membership_current(db:&Connection,session:&Arc<()>,cap:&SelectionCap,target:&Token,plan:Plan,ids:Vec<i64>)->Result<Vec<i64>>{
 if ids.len()>256||ids.iter().any(|id|*id<=0){return Err(budget())}let unique:HashSet<_>=ids.iter().copied().collect();if unique.len()!=ids.len(){return Err(Error::Invalid("duplicate page membership ID"))}
 let placeholders=(3..ids.len()+3).map(|i|format!("?{i}")).collect::<Vec<_>>().join(",");
 let query=if ids.is_empty(){cte(MaterializeKind::Rebase)}else{page_membership_cte(&placeholders)};
 sorted_query::with_query_in_tx(db,target.root,plan,Some(query),|db|cap_check(db,session,cap),|db,program,cancel|{
  if ids.is_empty(){return Ok(Vec::new())}
  let sql=format!("{} SELECT id FROM matched WHERE id IN ({placeholders}) ORDER BY id",program.cte);
  let values=std::iter::once(target.root).chain(std::iter::once(cap.header.id)).chain(ids.iter().copied()).collect::<Vec<_>>();
  let mut q=db.prepare(&sql)?;let mut rows=q.query(rusqlite::params_from_iter(values))?;let mut found=Vec::new();while let Some(r)=rows.next()?{check_cancel(cancel)?;if found.len()>=ids.len(){return Err(Error::Conflict)}found.push(r.get(0)?);}Ok(found)
 })
}

fn delete_refs(db:&Connection,set:i64)->Result<()>{
 let count:i64=db.query_row("SELECT count(*) FROM selection_roots WHERE set_id=?",[set],|r|r.get(0))?;
 if !(1..=16).contains(&count){return Err(Error::Invalid("selection reference delete bound"))}
 if db.execute(DELETE_REFS,params![set,count])? as i64!=count{return Err(Error::Conflict)}Ok(())
}

#[cfg(test)]
#[path="persistent_selection_tests.rs"]
mod tests;

/// Process-local, move-only evidence of a successful physical Store close.
/// Contains no Entries, native handles, guards, or writable capability. The
/// owning layer must additionally prove same child/profile/source and recovery
/// receipt before consuming it; persisted nonce/header values alone cannot mint it.
#[derive(Debug)]
pub struct SelectionTransfer{identity:[u8;16],old_session:Weak<()>,old_owner:[u8;16],sets:Vec<(Header,Vec<Token>)>}
impl SelectionTransfer{pub fn set_count(&self)->usize{self.sets.len()}}
#[cfg(test)] thread_local!{static TRANSFER_UPDATES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
pub const UPDATE_OWNER:&str="UPDATE selection_sets SET owner=?1,revision=revision+1 WHERE id=?2 AND owner=?3 AND incarnation=?4 AND revision=?5 AND active=1";
fn owned_headers(db:&Connection,owner:&[u8;16])->Result<Vec<i64>>{
 let mut q=db.prepare("SELECT id FROM selection_sets WHERE owner=? ORDER BY id LIMIT 33")?;let rows=q.query_map([owner.as_slice()],|r|r.get(0))?;let ids=rows.collect::<std::result::Result<Vec<i64>,_>>()?;if ids.len()>MAX_SETS{return Err(budget())}Ok(ids)
}
impl Store{
 /// No transfer is returned after admission/commit/close failure or Unknown.
 pub fn close_with_selection_transfer(mut self,owner:&Owner)->Result<SelectionTransfer>{
  owner_check(&self.session,owner)?;let identity=self.identity()?;let session=self.session.clone();
  let sets=run(&mut self.db,false,|db|{
   let ids=owned_headers(db,&owner.nonce)?;let mut sets=Vec::with_capacity(ids.len());
   for id in ids{let h=header(db,id)?;let roots=read_refs(db,id)?;let cap=SelectionCap{session:Arc::downgrade(&session),header:h.clone(),roots:roots.clone()};cap_check(db,&session,&cap)?;sets.push((h,roots));}Ok(sets)
  })?;
  let transfer=SelectionTransfer{identity,old_session:Arc::downgrade(&session),old_owner:owner.nonce,sets};
  drop(session);self.close()?;Ok(transfer)
 }
 pub fn consume_selection_transfer(&mut self,transfer:SelectionTransfer,new_owner:&Owner)->Result<Vec<SelectionCap>>{
  self.consume_selection_transfer_cancellable(transfer,new_owner,None)
 }
 /// Cancellation consumes the one-shot transfer but rolls back every owner
 /// change. No retry token is returned, including an Unknown outcome.
 pub fn consume_selection_transfer_cancellable(&mut self,transfer:SelectionTransfer,new_owner:&Owner,cancel:Option<Cancellation>)->Result<Vec<SelectionCap>>{
  owner_check(&self.session,new_owner)?;
  if transfer.old_session.upgrade().is_some()||transfer.old_owner==new_owner.nonce||transfer.sets.len()>MAX_SETS{return Err(Error::Conflict)}
  let session=self.session.clone();
  run(&mut self.db,true,|db|sorted_query::cancellable_in_tx(db,cancel.clone(),||{
   let identity=bytes16(db.query_row("SELECT identity FROM store_identity",[],|r|r.get(0))?)?;if identity!=transfer.identity{return Err(Error::Conflict)}
   if !owned_headers(db,&new_owner.nonce)?.is_empty(){return Err(Error::Conflict)}
   let ids=owned_headers(db,&transfer.old_owner)?;if ids!=transfer.sets.iter().map(|(h,_)|h.id).collect::<Vec<_>>(){return Err(Error::Conflict)}
   for (h,roots) in &transfer.sets{check_cancel(&cancel)?;if header(db,h.id)?!=*h||read_refs(db,h.id)?!=*roots||!h.active||h.owner!=transfer.old_owner||h.revision==i64::MAX{return Err(Error::Conflict)}refs_check(db,h,roots)?;rows_check(db,h)?;}
   let mut caps=Vec::with_capacity(transfer.sets.len());
   for (mut h,roots) in transfer.sets{check_cancel(&cancel)?;if db.execute(UPDATE_OWNER,params![new_owner.nonce.as_slice(),h.id,transfer.old_owner.as_slice(),h.incarnation.as_slice(),h.revision])?!=1{return Err(Error::Conflict)}#[cfg(test)] TRANSFER_UPDATES.with(|n|n.set(n.get()+1));h.owner=new_owner.nonce;h.revision+=1;caps.push(SelectionCap{session:Arc::downgrade(&session),header:h,roots});}
   check_cancel(&cancel)?;Ok(caps)
  }))
 }
}

/// Fixed, bounded fault-test audit only. Never grants write/recovery authority.
#[cfg(feature="fault-injection")]
impl Store{
 pub fn selection_tuple_for_test(&mut self)->Result<Vec<Vec<String>>>{
  run(&mut self.db,false,|db|{
   let mut out=Vec::new();let mut bytes=0usize;
   for(table,sql)in [
    ("store_identity","SELECT * FROM store_identity ORDER BY identity"),
    ("logical_roots","SELECT * FROM logical_roots ORDER BY id"),
    ("generations","SELECT * FROM generations ORDER BY root"),
    ("generation_journal","SELECT * FROM generation_journal ORDER BY root"),
    ("roots","SELECT * FROM roots ORDER BY id"),
    ("objects","SELECT * FROM objects ORDER BY id"),
    ("locations","SELECT * FROM locations ORDER BY id"),
    ("selection_sets","SELECT * FROM selection_sets ORDER BY id"),
    ("selection_roots","SELECT * FROM selection_roots ORDER BY set_id,generation"),
    ("selection_members","SELECT * FROM selection_members ORDER BY set_id,location"),
   ]{
    let mut q=db.prepare(sql)?;let mut rows=q.query([])?;
    while let Some(row)=rows.next()?{
     if out.len()>=100000{return Err(Error::Invalid("fault audit row budget"))}
     let mut cells=vec![table.to_owned()];
     for i in 0..row.as_ref().column_count(){use rusqlite::types::ValueRef;let cell=match row.get_ref(i)?{ValueRef::Null=>"N".into(),ValueRef::Integer(n)=>format!("I{n}"),ValueRef::Real(n)=>format!("R{:016x}",n.to_bits()),ValueRef::Text(b)|ValueRef::Blob(b)=>{let tag=if matches!(row.get_ref(i)?,ValueRef::Text(_)){"T"}else{"B"};let mut text=String::from(tag);for b in b{use std::fmt::Write;write!(&mut text,"{b:02x}").unwrap();}text}};bytes=bytes.checked_add(cell.len()).ok_or_else(budget)?;if bytes>64*1024*1024{return Err(Error::Invalid("fault audit byte budget"))}cells.push(cell);}
     out.push(cells);
    }
   }Ok(out)
  })
 }
}

#[cfg(test)]mod smart_materialize_policy_tests {
 use super::*;
 #[test]fn ranked_materialization_accepts_only_exact_bounded_order_shape(){
  let base="is_dir DESC,cq_lower(display_name) COLLATE CQ_NATURAL ASC,cq_lower(display_name) COLLATE CQ_NATURAL,cq_key(path),id";
  for prefix in ["","cq_rank(display_name,is_dir,file_id) ASC,"]{
   for kind in [MaterializeKind::Replace,MaterializeKind::Rebase,MaterializeKind::Preserve,MaterializeKind::Union,MaterializeKind::Toggle,MaterializeKind::Remove]{
    let order=format!("{prefix}{base}");assert!(is_materialize_sql(&materialize_sql(&order,kind,false)));
    if kind.keeps_old(){assert!(is_materialize_sql(&materialize_sql(&order,kind,true)));}
   }
  }
  for prefix in ["cq_rank(display_name,is_dir,file_id) DESC,","cq_rank_extra(display_name,is_dir,file_id) ASC,","randomblob(16),"]{
   assert!(!is_materialize_sql(&materialize_sql(&format!("{prefix}{base}"),MaterializeKind::Replace,false)));
  }
  let valid=materialize_sql(&format!("cq_rank(display_name,is_dir,file_id) ASC,{base}"),MaterializeKind::Replace,false);
  assert!(!is_materialize_sql(&(valid+"; DELETE FROM objects")));
 }
}

#[cfg(test)]mod rebase_auxiliary_estimate_tests{
 use super::*;
 use crate::durable::{Namespace,Start,Terminal,GenerationToken};
 use crate::sorted_query::{Column,Grouping};
 fn plan()->Plan{Plan{cancellation:None,located_candidate:None,candidate:Arc::new(|_|Ok(true)),path:Arc::new(|_,_,_|true),hidden_ancestor:None,path_key:Arc::new(|p|pack(p)),natural:Arc::new(|a,b|a.cmp(b)),column:Column::Name,grouping:Grouping::Mixed,descending:false,offset:0,limit:32}}
 fn meta(dir:bool)->Metadata{Metadata{is_dir:dir,is_link:false,size:7,modified:9,created:None,accessed:None,attributes:None}}
 fn row(name:&str,id:u8)->SnapshotEntry{SnapshotEntry{components:vec![name.encode_utf16().collect()],display_name:name.into(),file_id:[id;16],metadata:meta(false),verification:Verification::DirectorySnapshot}}
 fn limits()->SelectionBudget{SelectionBudget{max_new_members:128,max_old_members:128,max_sets:4,max_aux_bytes:16*1024*1024}}
 fn fixture()->(Store,SelectionCap,GenerationToken){
  let mut s=Store::memory().unwrap();s.register_namespace(1,Namespace{anchor:r"C:\rebase-aux".encode_utf16().collect(),volume:7,file_id:[1;16]}).unwrap();
  let a=s.begin_generation(1,1,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let a=s.append_generation(&a,&[row("a",2),row("b",3)]).unwrap();let p=s.finish_generation(&a,Terminal::Complete,0).unwrap().published.unwrap();
  let owner=s.new_selection_owner().unwrap();let cap=s.replace_published_selection(&owner,[4;16],None,&p,plan(),SymbolicSelection{default_selected:true,..Default::default()},limits()).unwrap();
  let next=s.begin_generation(1,2,meta(true),Verification::HandleVerified,Start::ExplicitRebuild).unwrap();let next=s.append_generation(&next,&[row("b",3),row("new",5)]).unwrap();(s,cap,next)
 }
 fn rp(c:&SelectionCap,p:Plan)->RebasePlan{RebasePlan{cap:c.clone(),plan:p}}
 #[test]fn auxiliary_estimate_matches_old_budget_and_keeps_fixed_identity_bound(){
  let(mut s,cap,next)=fixture();
  let legacy=run(&mut s.db,false,|db|estimate(db,next.token(),Some(&cap),plan(),SymbolicSelection{default_selected:true,..Default::default()},MaterializeKind::Rebase)).unwrap();
  assert_eq!(legacy.max_new_members,1);
  let new=s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,plan())]).unwrap();
  assert_eq!(new.max_aux_bytes,legacy.max_aux_bytes);assert_eq!(new.max_new_members,cap.count());assert_eq!(new.max_old_members,cap.count());assert_eq!(new.max_sets,1);
  let(_,caps)=s.finish_generation_with_selections(&next,Terminal::Complete,0,vec![rp(&cap,plan())],new).unwrap();assert_eq!(caps[0].count(),1);
 }
 #[test]fn underestimated_auxiliary_still_rolls_back_publication_and_selection(){
  let(mut s,cap,next)=fixture();let before=s.durable_state(1).unwrap();let mut b=s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,plan())]).unwrap();assert!(b.max_aux_bytes>0);b.max_aux_bytes-=1;
  assert!(s.finish_generation_with_selections(&next,Terminal::Complete,0,vec![rp(&cap,plan())],b).is_err());assert_eq!(s.durable_state(1).unwrap(),before);
  let fresh=s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,plan())]).unwrap();assert!(s.finish_generation_with_selections(&next,Terminal::Complete,0,vec![rp(&cap,plan())],fresh).is_ok());
 }
 #[test]fn auxiliary_estimate_retains_cancel_token_and_complete_cap_validation(){
  let(mut s,cap,next)=fixture();let before=s.durable_state(1).unwrap();let mut cancelled=plan();cancelled.cancellation=Some(Arc::new(||true));
  assert!(s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,cancelled)]).is_err());
  assert!(s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,plan()),rp(&cap,plan())]).is_err());
  let mut stale=next.token().clone();stale.revision+=1;assert!(s.estimate_selection_rebase(1,&stale,vec![rp(&cap,plan())]).is_err());
  assert!(s.estimate_selection_rebase(2,next.token(),vec![rp(&cap,plan())]).is_err());assert_eq!(s.durable_state(1).unwrap(),before);
 }
 #[test]fn deferred_matcher_error_cannot_publish_or_replace_old_selection(){
  let(mut s,cap,next)=fixture();let before=s.durable_state(1).unwrap();let bad=||{let mut p=plan();p.candidate=Arc::new(|_|Err("owned matcher refusal".into()));p};
  let budget=s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,bad())]).unwrap();
  assert!(s.finish_generation_with_selections(&next,Terminal::Complete,0,vec![rp(&cap,bad())],budget).is_err());
  assert_eq!(s.durable_state(1).unwrap(),before);
  let good=s.estimate_selection_rebase(1,next.token(),vec![rp(&cap,plan())]).unwrap();assert!(s.finish_generation_with_selections(&next,Terminal::Complete,0,vec![rp(&cap,plan())],good).is_ok());
 }

}
