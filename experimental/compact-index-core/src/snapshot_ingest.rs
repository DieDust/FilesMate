//! Atomic full-snapshot ingestion. No filesystem reads or native journal publication.
use super::*;

#[derive(Clone, Debug)]
pub struct SnapshotEntry {
    pub components: Vec<Vec<u16>>,
    pub display_name: String,
    pub file_id: [u8; 16],
    pub metadata: Metadata,
    pub verification: Verification,
}
fn resolve(db: &Connection, root: i64, parts: &[Vec<u16>]) -> Result<Option<i64>> {
    let mut id = root_location(db, root)?;
    for part in parts {
        valid_name(part)?;
        require_parent(db, root, id)?;
        let child = db.query_row("SELECT id FROM locations WHERE root=? AND parent=? AND name=?",params![root,id,pack(part)],|r|r.get::<_,i64>(0)).optional()?;
        let Some(child) = child else { return Ok(None); };
        id = child;
    }
    Ok(Some(id))
}
fn check_parts(parts: &[Vec<u16>]) -> Result<()> {
    if parts.is_empty() || parts.len() > MAX_DEPTH { return Err(Error::Invalid("snapshot path depth")); }
    let mut units = 0usize;
    for part in parts {
        valid_name(part)?;
        units = units.checked_add(part.len()+1).ok_or(Error::Invalid("snapshot path overflow"))?;
    }
    if units > MAX_PATH_UNITS { return Err(Error::Invalid("snapshot relative path length")); }
    Ok(())
}
impl Store {
    /// Parent-before-child input, atomic for the whole batch. Existing object
    /// metadata must match exactly so a second hardlink cannot silently change
    /// fields that carry another location's HandleVerified provenance.
    /// No caller should publish this mutable staging store before its scan ends.
    pub fn append_snapshot(&mut self, expected: &Token, entries: &[SnapshotEntry]) -> Result<Token> {
        validate_snapshot_entries(entries)?;
        run(&mut self.db,true,|tx|{
            durable::reject_durable_root(tx,expected.root)?;
            append_snapshot_in_tx(tx,expected,entries)
        })
    }
    /// Only removes from the caller-owned staging generation. Missing paths beneath traversable parents are
    /// idempotent; paths through files are rejected. The root anchor itself cannot be removed by this API.
    pub fn remove_snapshot_paths(&mut self,expected:&Token,paths:&[Vec<Vec<u16>>])->Result<Token>{
        if paths.len()>8192{return Err(Error::Invalid("snapshot remove batch budget"));}
        for p in paths {check_parts(p)?;}
        run(&mut self.db,true,|tx| {
        durable::reject_durable_root(tx,expected.root)?;
        if token(&tx,expected.root)?!=*expected{return Err(Error::Conflict);}
        for p in paths {if let Some(id)=resolve(&tx,expected.root,p)?{remove_entry(&tx,expected.root,id)?;}}
        tx.execute("UPDATE roots SET revision=revision+1 WHERE id=?",[expected.root])?;
        let next=token(&tx,expected.root)?;Ok(next)
        })
    }
}
pub(super) fn validate_snapshot_entries(entries:&[SnapshotEntry])->Result<()> {
        if entries.len()>8192 { return Err(Error::Invalid("snapshot batch row budget")); }
        for e in entries { check_parts(&e.components)?; valid_payload(&e.display_name,&e.verification)?; }
    Ok(())
}

pub(super) fn append_snapshot_in_tx(tx:&Connection,expected:&Token,entries:&[SnapshotEntry])->Result<Token> {
        if token(&tx,expected.root)?!=*expected {return Err(Error::Conflict);}
        let mut next:i64=tx.query_row("SELECT coalesce(max(id),0) FROM locations WHERE id NOT IN (SELECT root_location FROM roots)",[],|r|r.get(0))?;
        for e in entries {
            let name=e.components.last().expect("checked nonempty");
            let parent=resolve(&tx,expected.root,&e.components[..e.components.len()-1])?.ok_or(Error::Invalid("snapshot parent missing"))?;
            let existing:Option<i64>=tx.query_row("SELECT id FROM locations WHERE root=? AND parent=? AND name=?",params![expected.root,parent,pack(name)],|r|r.get(0)).optional()?;
            if let Some((_,old))=object(&tx,expected.root,&e.file_id)? {
                if old!=e.metadata { return Err(Error::Invalid("conflicting hardlink metadata/provenance")); }
            }
            let location=if let Some(id)=existing {id} else {
                loop {
                    next=next.checked_add(1).ok_or(Error::Invalid("location IDs exhausted"))?;
                    let occupied:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM locations WHERE id=?)",[next],|r|r.get(0))?;
                    if !occupied {break next;}
                }
            };
            put_entry(&tx,expected.root,&EntryInput{location,parent,name:name.clone(),display_name:e.display_name.clone(),file_id:e.file_id,metadata:e.metadata.clone(),verification:e.verification.clone()})?;
        }
        tx.execute("UPDATE roots SET revision=revision+1 WHERE id=?",[expected.root])?;
        let next=token(&tx,expected.root)?;Ok(next)

}
