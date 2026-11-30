// PROBE ONLY. Deliberately included only inside the isolated baseline module.
// Catalog's production Entry contract does not encode snapshot freshness, so
// this conversion must not be used by the desktop/service until that is fixed.
pub fn prepare_snapshot_probe(entry:Entry,file:PathBuf,cancel:&Cancel)->Result<(ScanStage,crate::native::Stats)> {
    let mut stage=ScanStage{entry,file,terminal:None,unknown:vec![],unknown_count:0,_lease:None};
    if cancel.is_cancelled(){return Err("snapshot probe cancelled".into());}
    stage._lease=Some(fm_platform_windows::directory_lease(&stage.entry.file.path).map_err(err)?);
    if fm_platform_windows::identity(stage._lease.as_ref().unwrap()).map_err(err)?!=stage.entry.file.id{return Err("root identity changed".into());}
    let mut reader=crate::native::Reader::open(&stage.entry,cancel).map_err(err)?;
    let mut db=Connection::open(&stage.file).map_err(err)?;
    db.execute_batch("PRAGMA page_size=4096; PRAGMA max_page_count=16384; PRAGMA cache_size=-1024; PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF; CREATE TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT); CREATE TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);").map_err(err)?;
    let tx=db.transaction().map_err(err)?;
    while let Some(e)=reader.next().map_err(err)? {
        let base=raw(Path::new(e.path.file_name().ok_or("missing native filename")?));
        let kind=if e.is_dir{String::new()}else{e.path.extension().map(|s|s.to_string_lossy().to_lowercase()).unwrap_or_default()};
        tx.execute("INSERT INTO stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",params![base,raw(&e.path),e.name,e.name.to_lowercase(),kind,e.id.volume as i64,e.id.object as i64,e.is_dir,e.is_link,e.size.min(i64::MAX as u64) as i64,e.modified_ms as i64,serde_json::to_string(&e.details).unwrap()]).map_err(err)?;
    }
    reader.verify_root().map_err(err)?;
    if cancel.is_cancelled(){return Err("snapshot probe cancelled before commit".into());}
    tx.commit().map_err(err)?;
    let stats=reader.stats;
    drop(reader);drop(db);
    Ok((stage,stats))
}
