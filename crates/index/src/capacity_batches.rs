//! Batch estimates use actual encoded rows, never the configured maximum pages.
//! These are admission estimates; mandatory VFS guards actual allocations too.
use super::*;
/// Exact existing encoded-column estimate shared with the scanner's soft work slices.
/// json_bytes must be the actual serialized Entry length; this function performs no I/O.
/// This is an input-work estimate, not a database quota or physical-allocation bound.
pub(crate) fn encoded_entry_bytes(e:&Entry,root:&Path,json_bytes:usize)->Result<u64,String>{
    let identity=format!("{}:{}",e.file.id.volume,e.file.id.object);
    let mut bytes=0u64;
    for n in [json_bytes,raw(&e.file.path).len(),raw(root).len(),scope_key(e.file.path.parent().unwrap_or(Path::new(""))).len(),scope_key(&e.file.path).len(),key(&e.file.path).len(),e.name.to_lowercase().len(),identity.len(),e.file.path.to_string_lossy().len(),e.file.path.extension().unwrap_or_default().to_string_lossy().to_lowercase().len(),64]{
        bytes=bytes.checked_add(n as u64).ok_or("索引批次大小溢出")?;
    }
    Ok(bytes)
}
pub(super) fn entries(policy:Option<&Arc<capacity_runtime::Policy>>,db:&Connection,entries:&[Entry],root:&Path)->Result<Option<capacity_runtime::WorkScope>,String>{
    let Some(policy)=policy else{return Ok(None)};
    if entries.is_empty(){return Ok(None)}
    if entries.len()>128{return Err("索引批次超过128项；未截断".into())}
    let mut new_bytes=0u64;let mut old_bytes=0u64;
    let add=|a:&mut u64,n:u64|->Result<(),String>{*a=a.checked_add(n).ok_or("索引批次大小溢出")?;Ok(())};
    for e in entries{
        let identity=format!("{}:{}",e.file.id.volume,e.file.id.object);
        let path=raw(&e.file.path);
        let json_bytes=serde_json::to_vec(e).map_err(error)?.len();
        add(&mut new_bytes,encoded_entry_bytes(e,root,json_bytes)?)?;
        let old:u64=db.query_row("SELECT COALESCE(sum(length(CAST(json AS BLOB))+length(path)+length(parent)+length(root)+length(scopepath)+length(CAST(namekey AS BLOB))+length(CAST(pathkey AS BLOB))+length(CAST(pathtext AS BLOB))+length(CAST(identity AS BLOB))+length(CAST(ext AS BLOB))+64),0) FROM entry WHERE path=? OR identity=?",params![path,identity],|r|r.get(0)).map_err(error)?;
        // Overlapping identities may be counted twice: conservative estimate,
        // never credit unrelated allocations against a live reservation.
        add(&mut old_bytes,old)?;
    }
    policy.scope_work(capacity_runtime::Work::Entries{encoded:capacity_space::known_schema::EncodedWork{rows:entries.len() as u64,new_bytes,old_bytes},fts_pages:0}).map(Some).map_err(error)
}

#[cfg(test)]
mod tests{
    use super::*;
    // Pure synthetic values only: no filesystem identities are asserted or inspected.
    fn sample(path:PathBuf)->Entry{
        Entry{details:EntryDetails{verification:EntryVerification::DirectorySnapshot,..Default::default()},
            file:LocatedFile{id:FileId{volume:17,object:12345},path:path.clone()},
            name:path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            is_dir:false,is_link:false,size:3,modified_ms:7}
    }
    fn previous_columns(e:&Entry,root:&Path,json_bytes:usize)->Vec<usize>{
        let identity=format!("{}:{}",e.file.id.volume,e.file.id.object);
        vec![json_bytes,raw(&e.file.path).len(),raw(root).len(),
            scope_key(e.file.path.parent().unwrap_or(Path::new(""))).len(),scope_key(&e.file.path).len(),
            key(&e.file.path).len(),e.name.to_lowercase().len(),identity.len(),
            e.file.path.to_string_lossy().len(),e.file.path.extension().unwrap_or_default().to_string_lossy().to_lowercase().len(),64]
    }
    #[test]
    fn encoded_entry_bytes_matches_existing_columns(){
        let root=PathBuf::from("owned-fixture");
        let mut deep=root.clone();for i in 0..80{deep.push(format!("d{i:03}{}","x".repeat(196)));}deep.push("marker.dat");
        let mut paths=vec![root.join("a.TXT"),root.join("İ-中文-🦀.DAT"),deep];
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let name=std::ffi::OsString::from_wide(&[b'a' as u16,0xd800,b'.' as u16,b'T' as u16,b'X' as u16,b'T' as u16]);
            paths.push(root.join(name));
        }
        for path in paths{
            let e=sample(path);let json=serde_json::to_vec(&e).unwrap().len();
            let columns=previous_columns(&e,&root,json);assert_eq!(columns.len(),11);
            let expected=columns.into_iter().try_fold(0u64,|n,v|n.checked_add(v as u64)).unwrap();
            assert_eq!(encoded_entry_bytes(&e,&root,json).unwrap(),expected);
            assert!(expected>json as u64);
        }
    }
    #[test]
    fn encoded_entry_bytes_tracks_json_and_root_lengths(){
        let root=PathBuf::from("owned-fixture");let e=sample(root.join("same.txt"));
        let json=serde_json::to_vec(&e).unwrap().len();let n=encoded_entry_bytes(&e,&root,json).unwrap();
        assert_eq!(encoded_entry_bytes(&e,&root,json+37).unwrap(),n+37);
        let longer=root.join("more");let growth=raw(&longer).len()-raw(&root).len();
        assert_eq!(encoded_entry_bytes(&e,&longer,json).unwrap(),n+growth as u64);
    }
    #[cfg(target_pointer_width="64")]
    #[test]
    fn encoded_entry_bytes_checked_overflow(){
        let root=Path::new("owned-fixture");let e=sample(root.join("x.txt"));
        assert_eq!(encoded_entry_bytes(&e,root,usize::MAX).unwrap_err(),"索引批次大小溢出");
    }
}
