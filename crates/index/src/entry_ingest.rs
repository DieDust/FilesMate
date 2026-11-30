//! Streams native entries while retaining stable identities across occupied-path exchanges.
use super::*;
pub(super) fn entry_sql(
    tx: &crate::guarded_sql::Transaction<'_>,
    e: &Entry,
    root: &Path,
    epoch: i64,
) -> rusqlite::Result<()> {
    let identity = format!("{}:{}", e.file.id.volume, e.file.id.object);
    // Keep the old identity while both sides of a native name exchange stream in.
    // A full baseline removes unseen marked rows at End; no filesystem mutation occurs.
    tx.execute("UPDATE entry SET path=CAST(X'00464D31342D454E54525900' || CAST(id AS TEXT) AS BLOB),refresh=CASE WHEN refresh=0 THEN -1 ELSE refresh END WHERE path=? AND identity!=?",
                                params![raw(&e.file.path),identity])?;
    // A unique marked location can follow a native rename by stable FileId.
    // Hard links retain distinct location rows; ambiguous identities are not merged.
    tx.execute("UPDATE entry SET path=? WHERE identity=? AND refresh!=0 AND (SELECT count(*) FROM entry WHERE identity=?)=1 AND NOT EXISTS(SELECT 1 FROM entry WHERE path=?)",params![raw(&e.file.path),identity,identity,raw(&e.file.path)])?;
    let ext = e
        .file
        .path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    tx.execute("INSERT INTO entry(path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,pathtext) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(path) DO UPDATE SET parent=excluded.parent,root=excluded.root,epoch=excluded.epoch,json=excluded.json,namekey=excluded.namekey,pathkey=excluded.pathkey,scopepath=excluded.scopepath,ext=excluded.ext,dir=excluded.dir,size=excluded.size,modified=excluded.modified,identity=excluded.identity,pathtext=excluded.pathtext,refresh=0 WHERE entry.parent IS NOT excluded.parent OR entry.root IS NOT excluded.root OR entry.epoch IS NOT excluded.epoch OR entry.json IS NOT excluded.json OR entry.namekey IS NOT excluded.namekey OR entry.pathkey IS NOT excluded.pathkey OR entry.scopepath IS NOT excluded.scopepath OR entry.ext IS NOT excluded.ext OR entry.dir IS NOT excluded.dir OR entry.size IS NOT excluded.size OR entry.modified IS NOT excluded.modified OR entry.identity IS NOT excluded.identity OR entry.pathtext IS NOT excluded.pathtext OR entry.refresh!=0",params![raw(&e.file.path),scope_key(e.file.path.parent().unwrap_or(Path::new(""))),raw(&root),epoch,serde_json::to_string(&e).map_err(|e|rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,e.name.to_lowercase(),key(&e.file.path),scope_key(&e.file.path),ext,e.is_dir,e.size.min(i64::MAX as u64) as i64,e.modified_ms.min(i64::MAX as u64) as i64,identity,e.file.path.to_string_lossy()])?;
    Ok(())
}

pub(super) fn entry(tx:&crate::guarded_sql::Transaction<'_>,e:&Entry,root:&Path,epoch:i64)->Result<(),String>{
    entry_sql(tx,e,root,epoch).map_err(error)
}
