//! Bounded metadata-only journal publication. These capabilities authorize store
//! writes, never source-volume reads. The integrator must independently verify
//! live root identity, volume ownership, continuity, policy and single link count.
use super::*;

pub const MAX_JOURNAL_REFRESHES:usize=128;
pub const MAX_JOURNAL_BYTES:usize=1024*1024;
pub const MAX_SOURCE_POLICY_BYTES:usize=65536;
pub const INSERT_JOURNAL_BINDING:&str="INSERT INTO generation_journal(root,volume_guid,filesystem,scan_start_usn,source_policy) VALUES(?,?,?,?,?)";
pub const UPDATE_JOURNAL_METADATA:&str="UPDATE objects SET size=?,modified=?,created=?,accessed=?,attributes=? WHERE root=? AND id=? AND file_id=? AND is_dir=0 AND is_link=0 AND (coalesce(attributes,0)&1040)=0";
pub const UPDATE_JOURNAL_PROVENANCE:&str="UPDATE locations SET verification=0,failure=NULL WHERE root=? AND id=? AND object=? AND parent=? AND name=?";
pub const ADVANCE_JOURNAL_CURSOR:&str="UPDATE roots SET usn=?,revision=revision+1 WHERE id=? AND epoch=? AND journal=? AND usn=? AND revision=?";
pub const SEAL_JOURNAL_REVISION:&str="UPDATE generations SET sealed_revision=? WHERE root=? AND logical_id=? AND epoch=? AND state IN (2,3) AND sealed_revision=?";
pub const DEFER_PUBLISHED_JOURNAL:&str="UPDATE logical_roots SET state=?,failure=?,issues=?,state_revision=state_revision+1 WHERE id=? AND active_root IS NULL AND published_root=? AND publication_revision=? AND state IN (2,3)";

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct NativeVolumeBinding {pub guid:String,pub serial:u64,pub filesystem:String}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct JournalSeed {
 pub volume:NativeVolumeBinding,pub journal_id:u64,pub next_usn:i64,
 /// Complete canonical source policy, including exclusions and owned cache.
 /// The integration defines its encoding. Core compares every byte exactly.
 pub source_policy:Vec<u8>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct PublishedJournalToken {
 pub published:PublishedToken,pub namespace:Namespace,pub volume:NativeVolumeBinding,
 pub scan_start_usn:i64,pub source_policy:Vec<u8>,
}
#[derive(Clone,Debug)]
pub struct JournalWriteToken {expected:PublishedJournalToken,owner:Weak<()>}
impl JournalWriteToken {pub fn expected(&self)->&PublishedJournalToken{&self.expected}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct JournalAdvance {pub journal_id:u64,pub from_usn:i64,pub next_usn:i64}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct MetadataRefresh {
 pub location:i64,pub parent:i64,pub file_id:[u8;16],pub parent_file_id:[u8;16],
 pub name:Vec<u16>,pub metadata:Metadata,pub verification:Verification,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct JournalLocation {pub entry:Entry,pub parent_file_id:Option<[u8;16]>}

fn valid_volume(volume:&NativeVolumeBinding)->Result<()> {
 let prefix=r"\\?\Volume{";
 let bytes=volume.guid.as_bytes();
 if volume.filesystem!="NTFS"||bytes.len()>1024||!volume.guid.starts_with(prefix)||!volume.guid.ends_with("}\\")||bytes.len()!=prefix.len()+38 {
  return Err(Error::Invalid("invalid canonical NTFS volume binding"));
 }
 let uuid=&bytes[prefix.len()..prefix.len()+36];
 for (i,c) in uuid.iter().copied().enumerate(){
  if if [8,13,18,23].contains(&i){c!=b'-'}else{!c.is_ascii_hexdigit()}{return Err(Error::Invalid("invalid volume GUID"));}
 }
 Ok(())
}
fn valid_seed(seed:&JournalSeed)->Result<()> {
 valid_volume(&seed.volume)?;
 if seed.journal_id==0||seed.next_usn<0||seed.source_policy.is_empty()||seed.source_policy.len()>MAX_SOURCE_POLICY_BYTES {
  return Err(Error::Invalid("invalid bounded journal seed"));
 }Ok(())
}
fn read_seed(db:&Connection,root:i64)->Result<Option<JournalSeed>> {
 let mut statement=db.prepare("SELECT j.volume_guid,j.filesystem,j.scan_start_usn,j.source_policy,r.volume,r.journal,length(CAST(j.volume_guid AS BLOB)),length(j.source_policy),length(CAST(j.filesystem AS BLOB)) FROM generation_journal j JOIN roots r ON r.id=j.root WHERE j.root=?")?;
 let mut rows=statement.query([root])?;
 let Some(r)=rows.next()? else{return Ok(None)};
 let guid_bytes:i64=r.get(6)?;let policy_bytes:i64=r.get(7)?;let filesystem_bytes:i64=r.get(8)?;
 if !(1..=1024).contains(&guid_bytes)||!(1..=MAX_SOURCE_POLICY_BYTES as i64).contains(&policy_bytes)||filesystem_bytes!=4{return Err(Error::Invalid("stored journal binding byte budget"));}
 let seed=JournalSeed{volume:NativeVolumeBinding{guid:r.get(0)?,filesystem:r.get(1)?,serial:number(r.get(4)?)?},journal_id:number(r.get(5)?)?,next_usn:r.get(2)?,source_policy:r.get(3)?};
 valid_seed(&seed)?;Ok(Some(seed))
}
fn check_root_namespace(db:&Connection,root:i64,ns:&Namespace)->Result<()> {
 let row=db.query_row("SELECT r.anchor,r.volume,o.file_id FROM roots r JOIN locations l ON l.root=r.id AND l.id=r.root_location JOIN objects o ON o.root=l.root AND o.id=l.object WHERE r.id=? AND l.parent IS NULL AND length(l.name)=0 AND o.is_dir=1 AND o.is_link=0 AND (coalesce(o.attributes,0)&1024)=0",[root],|r|Ok((r.get::<_,Vec<u8>>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?))).optional()?.ok_or(Error::Invalid("journal root identity missing"))?;
 if unpack(row.0)?!=ns.anchor||number(row.1)?!=ns.volume||row.2.as_slice()!=ns.file_id {
  return Err(Error::Conflict);
 }Ok(())
}
pub(super) fn validate_generation_binding(db:&Connection,cap:&GenerationToken,ns:&Namespace)->Result<()> {
 let stored=read_seed(db,cap.token.root)?;
 if stored!=cap.journal{return Err(Error::Conflict);}
 if let Some(seed)=&stored {
  if cap.journal_namespace.as_ref()!=Some(ns){return Err(Error::Conflict);}
  if seed.volume.serial!=ns.volume||seed.journal_id!=cap.token.journal||seed.next_usn!=cap.token.next_usn{return Err(Error::Conflict);}
  check_root_namespace(db,cap.token.root,ns)?;
 }else if cap.token.journal!=0||cap.token.next_usn!=0||cap.journal_namespace.is_some(){return Err(Error::Conflict);}
 Ok(())
}
fn published_journal_in_tx(db:&Connection,id:i64)->Result<Option<PublishedJournalToken>> {
 let l=logical(db,id)?;
 let Some(published)=published(db,id,&l)? else{return Ok(None)};
 let Some(seed)=read_seed(db,published.generation)? else{
  if published.token.journal!=0||published.token.next_usn!=0{return Err(Error::Invalid("published journal binding missing"));}
  return Ok(None);
 };
 check_root_namespace(db,published.generation,&l.ns)?;
 if seed.volume.serial!=l.ns.volume||seed.journal_id!=published.token.journal||seed.next_usn>published.token.next_usn{return Err(Error::Conflict);}
 Ok(Some(PublishedJournalToken{published,namespace:l.ns,volume:seed.volume,scan_start_usn:seed.next_usn,source_policy:seed.source_policy}))
}
fn current_journal(db:&Connection,expected:&PublishedJournalToken)->Result<()> {
 let l=logical(db,expected.published.logical_id)?;
 if !matches!(l.state,State::Complete|State::Empty)||l.active.is_some(){return Err(Error::Conflict);}
 if published_journal_in_tx(db,expected.published.logical_id)?.as_ref()!=Some(expected){return Err(Error::Conflict);}Ok(())
}
fn writer_owner(owner:&Arc<()>,cap:&JournalWriteToken)->Result<()> {
 if cap.owner.upgrade().is_none()||!Weak::ptr_eq(&cap.owner,&Arc::downgrade(owner)){return Err(Error::Invalid("journal capability belongs to another store session"));}Ok(())
}
fn validate_advance(token:&Token,a:&JournalAdvance,rows:usize)->Result<bool> {
 if a.journal_id!=token.journal||a.from_usn!=token.next_usn{return Err(Error::Conflict);}
 if a.from_usn<0||a.next_usn<a.from_usn{return Err(Error::Invalid("journal cursor moved backwards"));}
 if a.next_usn==a.from_usn {
  if rows!=0{return Err(Error::Invalid("metadata refresh requires cursor advance"));}return Ok(false);
 }
 if token.revision==i64::MAX{return Err(Error::Invalid("journal revision exhausted"));}Ok(true)
}
fn validate_refreshes(refreshes:&[MetadataRefresh])->Result<()> {
 if refreshes.len()>MAX_JOURNAL_REFRESHES{return Err(Error::Invalid("journal refresh row budget"));}
 let mut bytes=32usize;let mut ids=HashSet::new();let mut locations=HashSet::new();
 for r in refreshes {
  valid_name(&r.name)?;
  if r.location<=0||r.parent<=0||r.location==r.parent||!ids.insert(r.file_id)||!locations.insert(r.location){return Err(Error::Invalid("duplicate or invalid journal refresh identity"));}
  if r.metadata.is_dir||r.metadata.is_link||r.metadata.attributes.unwrap_or(0)&1040!=0||r.verification!=Verification::HandleVerified{return Err(Error::Invalid("journal refresh must be handle-verified ordinary file metadata"));}
  bytes=bytes.checked_add(128+r.name.len()*2).ok_or(Error::Invalid("journal refresh payload overflow"))?;
  if bytes>MAX_JOURNAL_BYTES{return Err(Error::Invalid("journal refresh byte budget"));}
 }Ok(())
}
fn locations_in_tx(db:&Connection,root:i64,fid:[u8;16])->Result<Vec<JournalLocation>> {
 let mut q=db.prepare("SELECT l.id FROM objects o JOIN locations l ON l.root=o.root AND l.object=o.id WHERE o.root=? AND o.file_id=? ORDER BY l.id LIMIT 2")?;
 let mut rows=q.query(params![root,fid.as_slice()])?;let mut ids=Vec::with_capacity(2);
 while let Some(row)=rows.next()?{ids.push(row.get::<_,i64>(0)?);}
 drop(rows);drop(q);
 ids.into_iter().map(|id|{
  let entry=project(db,root,id)?;
  let parent_file_id=if let Some(parent)=entry.parent {
   let bytes:Vec<u8>=db.query_row("SELECT o.file_id FROM locations l JOIN objects o ON o.root=l.root AND o.id=l.object WHERE l.root=? AND l.id=?",params![root,parent],|r|r.get(0))?;
   Some(bytes.try_into().map_err(|_|Error::Invalid("journal parent identity length"))?)
  }else{None};
  Ok(JournalLocation{entry,parent_file_id})
 }).collect()
}
fn prepare_refreshes(db:&Connection,root:i64,refreshes:&[MetadataRefresh])->Result<Vec<i64>> {
 let mut objects=Vec::with_capacity(refreshes.len());
 for r in refreshes {
  let locations=locations_in_tx(db,root,r.file_id)?;
  if locations.len()!=1{return Err(Error::Invalid("journal object must have exactly one stored location"));}
  let old=&locations[0];
  if old.entry.location!=r.location||old.entry.parent!=Some(r.parent)||old.entry.name!=r.name||old.parent_file_id!=Some(r.parent_file_id){return Err(Error::Conflict);}
  if old.entry.metadata.is_dir||old.entry.metadata.is_link||old.entry.metadata.attributes.unwrap_or(0)&1040!=0{return Err(Error::Invalid("journal object kind is not an ordinary file"));}
  require_parent(db,root,r.parent)?;
  let (object,metadata)=object(db,root,&r.file_id)?.ok_or(Error::NotFound)?;
  if metadata!=old.entry.metadata{return Err(Error::Conflict);}
  objects.push(object);
 }Ok(objects)
}
fn write_refreshes(db:&Connection,root:i64,refreshes:&[MetadataRefresh],objects:&[i64])->Result<()> {
 for (_index,(r,object)) in refreshes.iter().zip(objects).enumerate() {
  let m=&r.metadata;
  if db.execute(UPDATE_JOURNAL_METADATA,params![u64blob(m.size).as_slice(),u64blob(m.modified).as_slice(),m.created.map(u64blob).map(|v|v.to_vec()),m.accessed.map(u64blob).map(|v|v.to_vec()),m.attributes,root,object,r.file_id.as_slice()])?!=1{return Err(Error::Conflict);}
  #[cfg(feature="fault-injection")] if _index==0{fault_injection::fire(fault_injection::Point::JournalAfterMetadata);}
  if db.execute(UPDATE_JOURNAL_PROVENANCE,params![root,r.location,object,r.parent,pack(&r.name)])?!=1{return Err(Error::Conflict);}
  #[cfg(feature="fault-injection")] if _index==0{fault_injection::fire(fault_injection::Point::JournalAfterProvenance);}
 }Ok(())
}
fn advance_in_tx(db:&Connection,expected:&Token,a:&JournalAdvance)->Result<Token> {
 if db.execute(ADVANCE_JOURNAL_CURSOR,params![a.next_usn,expected.root,expected.epoch,u64blob(a.journal_id).as_slice(),a.from_usn,expected.revision])?!=1{return Err(Error::Conflict);}
 #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::JournalAfterCursor);
 token(db,expected.root)
}

impl Store {
 /// Bind C0 in the same transaction that creates the staging generation.
 pub fn begin_journal_generation(&mut self,id:i64,epoch:i64,metadata:Metadata,verification:Verification,start:Start,seed:JournalSeed)->Result<GenerationToken>{
  valid_seed(&seed)?;
  if epoch<=0||!metadata.traversable()||verification!=Verification::HandleVerified{return Err(Error::Invalid("journal root must be handle-verified traversable directory"));}
  let owner=Arc::downgrade(&self.session);
  let (token,namespace)=run(&mut self.db,true,|db|{
   let l=logical(db,id)?;
   let namespace=l.ns.clone();
   if seed.volume.serial!=l.ns.volume{return Err(Error::Conflict);}
   if epoch<=l.last_epoch{return Err(Error::Conflict);}
   if start==Start::Automatic&&matches!(l.state,State::Building|State::Failed){return Err(Error::Invalid("automatic rebuild refuses active or failed generation"));}
   if l.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"));}
   let count:i64=db.query_row("SELECT count(*) FROM generations WHERE logical_id=?",[id],|r|r.get(0))?;
   if count>=MAX_GENERATIONS_PER_LOGICAL{return Err(Error::Invalid("generation count budget; history retained"));}
   let max:i64=db.query_row("SELECT coalesce(max(id),0) FROM roots",[],|r|r.get(0))?;
   let root=max.checked_add(1).ok_or(Error::Invalid("root IDs exhausted"))?;
   let mut root_location=i64::MAX.checked_sub(root).ok_or(Error::Invalid("root location IDs exhausted"))?;
   loop {
    if root_location<=0{return Err(Error::Invalid("root location IDs exhausted"));}
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM locations WHERE id=?)",[root_location],|r|r.get(0))?;
    if !exists{break;}root_location-=1;
   }
   let r=Root{id:root,root_location,anchor:l.ns.anchor,volume:l.ns.volume,file_id:l.ns.file_id,epoch,journal:seed.journal_id,next_usn:seed.next_usn,metadata,verification};
   validate_root(&r)?;let token=create_root_in_tx(db,&r)?;
   db.execute(INSERT_GENERATION,params![root,id,epoch])?;
   db.execute(INSERT_JOURNAL_BINDING,params![root,seed.volume.guid,seed.volume.filesystem,seed.next_usn,seed.source_policy])?;
   if let Some(old)=l.active{if db.execute(SUPERSEDE_GENERATION,[old])?!=1{return Err(Error::Conflict);}}
   if db.execute(ACTIVATE_GENERATION,params![epoch,root,id])?!=1{return Err(Error::Conflict);}Ok((token,namespace))
  })?;
  Ok(GenerationToken{logical_id:id,token,owner,journal:Some(seed),journal_namespace:Some(namespace)})
 }
 pub fn journal_generation_locations(&mut self,cap:&GenerationToken,file_id:[u8;16])->Result<Vec<JournalLocation>> {
  check_owner(&self.session,cap)?;
  if cap.journal.is_none(){return Err(Error::Invalid("journal generation capability required"));}
  run(&mut self.db,false,|db|{active(db,cap)?;locations_in_tx(db,cap.token.root,file_id)})
 }
 pub fn published_journal_locations(&mut self,cap:&JournalWriteToken,file_id:[u8;16])->Result<Vec<JournalLocation>> {
  writer_owner(&self.session,cap)?;
  run(&mut self.db,false,|db|{current_journal(db,&cap.expected)?;locations_in_tx(db,cap.expected.published.generation,file_id)})
 }
 /// Diagnostic only. Possession does not prove live-volume authority.
 pub fn published_journal_token(&mut self,id:i64)->Result<Option<PublishedJournalToken>> {
  run(&mut self.db,false,|db|published_journal_in_tx(db,id))
 }
 /// The integration must freshly verify source authority and continuity first.
 /// This method issues only a store-session capability, never volume authority.
 pub fn resume_journal_writer(&mut self,expected:&PublishedJournalToken)->Result<JournalWriteToken> {
  run(&mut self.db,false,|db|current_journal(db,expected))?;
  Ok(JournalWriteToken{expected:expected.clone(),owner:Arc::downgrade(&self.session)})
 }
 /// Persist a rebuild requirement or failure without altering the readable
 /// snapshot. Partial permits an automatic full rebuild; Failed requires an
 /// explicit rebuild. Neither permits resuming metadata journal writes.
 pub fn defer_published_journal(&mut self,cap:&JournalWriteToken,terminal:Terminal,issues:usize)->Result<DurableState> {
  writer_owner(&self.session,cap)?;
  let (state,failure)=match terminal {
   Terminal::Partial(s)=>(State::Partial,Some(s)),Terminal::Failed(s)=>(State::Failed,Some(s)),Terminal::Cancelled=>(State::Cancelled,None),
   _=>return Err(Error::Invalid("published journal defer requires nonpublishing terminal")),
  };
  if failure.as_ref().is_some_and(|s|s.is_empty()||s.len()>MAX_FAILURE_BYTES){return Err(Error::Invalid("journal failure text budget"));}
  let issues=i64::try_from(issues).map_err(|_|Error::Invalid("issue count overflow"))?;
  let expected=&cap.expected;
  run(&mut self.db,true,|db|{
   current_journal(db,expected)?;
   if logical(db,expected.published.logical_id)?.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"));}
   if db.execute(DEFER_PUBLISHED_JOURNAL,params![state.number(),failure,issues,expected.published.logical_id,expected.published.generation,expected.published.publication_revision])?!=1{return Err(Error::Conflict);}
   state_in_tx(db,expected.published.logical_id)
  })
 }
 /// Refresh, actual next cursor, seal and publication pointer commit together.
 /// A non-publishing terminal accepts only the unchanged cursor and no refreshes.
 pub fn finish_journal_generation(&mut self,cap:&GenerationToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh],terminal:Terminal,issues:usize)->Result<(DurableState,Option<JournalWriteToken>)> {
  self.finish_journal_generation_with_selections(cap,advance,refreshes,terminal,issues,Vec::new(),crate::selection::SelectionBudget::none()).map(|(state,writer,_)|(state,writer))
 }
 /// Journal fence, seal, publication and selection rebase are one atomic change.
 #[allow(clippy::too_many_arguments)]
 pub fn finish_journal_generation_with_selections(&mut self,cap:&GenerationToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh],terminal:Terminal,issues:usize,plans:Vec<crate::selection::RebasePlan>,budget:crate::selection::SelectionBudget)->Result<(DurableState,Option<JournalWriteToken>,Vec<crate::selection::SelectionCap>)> {
  check_owner(&self.session,cap)?;
  if cap.journal.is_none(){return Err(Error::Invalid("journal generation capability required"));}
  validate_refreshes(refreshes)?;
  let changed=validate_advance(&cap.token,advance,refreshes.len())?;
  let issues=i64::try_from(issues).map_err(|_|Error::Invalid("issue count overflow"))?;
  let (state,failure)=match terminal {
   Terminal::Complete if issues==0=>(State::Complete,None),Terminal::Empty if issues==0=>(State::Empty,None),
   Terminal::Complete|Terminal::Empty=>(State::Partial,Some("Terminal had unresolved issues; previous snapshot retained".to_string())),
   Terminal::Failed(s)=>(State::Failed,Some(s)),Terminal::Partial(s)=>(State::Partial,Some(s)),Terminal::Cancelled=>(State::Cancelled,None),
  };
  if failure.as_ref().is_some_and(|s|s.len()>MAX_FAILURE_BYTES){return Err(Error::Invalid("durable failure text budget"));}
  let publish=matches!(state,State::Complete|State::Empty);
  if !publish&&(changed||!refreshes.is_empty()){return Err(Error::Invalid("unpublished journal terminal cannot advance cursor"));}
  let session=self.session.clone();
  let (state,expected,selections)=run(&mut self.db,true,|db|{
   let l=active(db,cap)?;
   if l.state_revision==i64::MAX{return Err(Error::Invalid("durable state revision exhausted"));}
   if publish&&l.publication_revision==i64::MAX{return Err(Error::Invalid("publication revision exhausted"));}
   if state==State::Empty {
    let count:i64=db.query_row("SELECT count(*) FROM locations WHERE root=? AND parent IS NOT NULL",[cap.token.root],|r|r.get(0))?;
    if count!=0{return Err(Error::Invalid("Empty terminal has staged entries"));}
   }
   let prepared=if publish{Some(crate::selection::prepare_rebase_in_tx(db,&session,cap.logical_id,plans,budget)?)}else{None};
   let objects=prepare_refreshes(db,cap.token.root,refreshes)?;
   write_refreshes(db,cap.token.root,refreshes,&objects)?;
   let next=if changed{advance_in_tx(db,&cap.token,advance)?}else{cap.token.clone()};
   if db.execute(FINISH_GENERATION,params![state.number(),failure,publish.then_some(next.revision),cap.token.root])?!=1{return Err(Error::Conflict);}
   let selections=match prepared{Some(p)=>crate::selection::rebase_in_tx(db,&session,&next,p)?,None=>Vec::new()};
   if publish {
    if db.execute(PUBLISH_GENERATION,params![cap.token.root,state.number(),cap.logical_id])?!=1{return Err(Error::Conflict);}
   }else if db.execute(DEFER_GENERATION,params![state.number(),failure,issues,cap.logical_id])?!=1{return Err(Error::Conflict);}
   let result=state_in_tx(db,cap.logical_id)?;
   let expected=if publish{Some(published_journal_in_tx(db,cap.logical_id)?.ok_or(Error::Invalid("journal publication missing"))?)}else{None};
   #[cfg(feature="fault-injection")] {
    fault_injection::fire(fault_injection::Point::JournalBeforeCommit);
    if publish{fault_injection::fire(fault_injection::Point::PublishBeforeCommit);}
   }
   Ok((result,expected,selections))
  })?;
  #[cfg(feature="fault-injection")] {
   fault_injection::fire(fault_injection::Point::JournalAfterCommit);
   if publish{fault_injection::fire(fault_injection::Point::PublishAfterCommit);}
  }
  Ok((state,expected.map(|expected|JournalWriteToken{expected,owner:cap.owner.clone()}),selections))
 }
 pub fn apply_published_journal(&mut self,cap:&JournalWriteToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh])->Result<JournalWriteToken> {
  self.apply_published_journal_with_selections(cap,advance,refreshes,Vec::new(),crate::selection::SelectionBudget::none()).map(|(writer,_)|writer)
 }
 /// Metadata refresh may prune old membership, never re-evaluate an old All as new All.
 pub fn apply_published_journal_with_selections(&mut self,cap:&JournalWriteToken,advance:&JournalAdvance,refreshes:&[MetadataRefresh],plans:Vec<crate::selection::RebasePlan>,budget:crate::selection::SelectionBudget)->Result<(JournalWriteToken,Vec<crate::selection::SelectionCap>)> {
  writer_owner(&self.session,cap)?;
  validate_refreshes(refreshes)?;
  let expected=&cap.expected;let old=&expected.published.token;
  let changed=validate_advance(old,advance,refreshes.len())?;
  let session=self.session.clone();
  let (expected,selections)=run(&mut self.db,true,|db|{
   current_journal(db,expected)?;
   let prepared=crate::selection::prepare_rebase_in_tx(db,&session,expected.published.logical_id,plans,budget)?;
   let objects=prepare_refreshes(db,old.root,refreshes)?;
   if !changed{return Ok((expected.clone(),Vec::new()));}
   write_refreshes(db,old.root,refreshes,&objects)?;
   let next=advance_in_tx(db,old,advance)?;
   if db.execute(SEAL_JOURNAL_REVISION,params![next.revision,old.root,expected.published.logical_id,old.epoch,old.revision])?!=1{return Err(Error::Conflict);}
   let selections=crate::selection::rebase_in_tx(db,&session,&next,prepared)?;
   let result=published_journal_in_tx(db,expected.published.logical_id)?.ok_or(Error::Invalid("journal publication missing"))?;
   #[cfg(feature="fault-injection")] fault_injection::fire(fault_injection::Point::JournalBeforeCommit);
   Ok((result,selections))
  })?;
  #[cfg(feature="fault-injection")] if changed{fault_injection::fire(fault_injection::Point::JournalAfterCommit);}
  Ok((JournalWriteToken{expected,owner:cap.owner.clone()},selections))
 }
}
#[cfg(test)]
#[path="durable_journal_tests.rs"]
mod tests;
