use super::{
    Cancel, Connection, FILE_LIMIT, FILE_TAG_LIMIT, Result, TAG_LIMIT, Transaction, cancelled,
    error, params,
};
use std::time::{SystemTime, UNIX_EPOCH};

const RETAINED: i64 = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagDeletion {
    pub id: i64,
    pub name: String,
    pub count: usize,
    pub at_ms: u64,
    pub restored: bool,
}

pub(super) fn ensure_schema(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS tag_deletion(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at_ms INTEGER NOT NULL,
            restored INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS tag_deletion_definition(
            event INTEGER NOT NULL REFERENCES tag_deletion(id) ON DELETE CASCADE,
            tag_id INTEGER NOT NULL,
            name TEXT NOT NULL, name_key TEXT NOT NULL, color INTEGER NOT NULL,
            position INTEGER NOT NULL, type_id INTEGER,
            PRIMARY KEY(event, tag_id)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS tag_deletion_file(
            event INTEGER NOT NULL REFERENCES tag_deletion(id) ON DELETE CASCADE,
            identity TEXT NOT NULL, located TEXT NOT NULL,
            PRIMARY KEY(event, identity)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS tag_deletion_assignment(
            event INTEGER NOT NULL,
            tag_id INTEGER NOT NULL,
            file_key TEXT NOT NULL,
            FOREIGN KEY(event, tag_id) REFERENCES tag_deletion_definition(event, tag_id) ON DELETE CASCADE,
            PRIMARY KEY(event, tag_id, file_key)) WITHOUT ROWID;",
    ).map_err(error)
}

pub(super) fn read(db: &Connection) -> Result<Vec<TagDeletion>> {
    db.prepare(
        "SELECT d.id, MIN(t.name), COUNT(*), d.at_ms, d.restored
         FROM tag_deletion d JOIN tag_deletion_definition t ON t.event=d.id
         GROUP BY d.id ORDER BY d.id DESC LIMIT ?1",
    )
    .map_err(error)?
    .query_map([RETAINED], |r| {
        Ok(TagDeletion {
            id: r.get(0)?,
            name: r.get(1)?,
            count: r.get(2)?,
            at_ms: r.get(3)?,
            restored: r.get(4)?,
        })
    })
    .map_err(error)?
    .collect::<rusqlite::Result<Vec<_>>>()
    .map_err(error)
}

pub(super) fn archive(tx: &Transaction<'_>, ids: &[i64], cancel: &Cancel) -> Result<bool> {
    let at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64);
    tx.execute("INSERT INTO tag_deletion(at_ms) VALUES(?1)", [at_ms])
        .map_err(error)?;
    let event = tx.last_insert_rowid();
    let mut deleted = 0;
    for id in ids {
        cancelled(cancel)?;
        deleted += tx
            .execute(
                "INSERT INTO tag_deletion_definition
             SELECT ?1,t.id,t.name,t.name_key,t.color,t.position,b.type_id
             FROM tag t LEFT JOIN tag_type_binding b ON t.id=b.tag_id WHERE t.id=?2",
                params![event, id],
            )
            .map_err(error)?;
    }
    if deleted == 0 {
        tx.execute("DELETE FROM tag_deletion WHERE id=?1", [event])
            .map_err(error)?;
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM tag_deletion WHERE id IN (SELECT id FROM tag_deletion ORDER BY id DESC LIMIT -1 OFFSET ?1)",
        [RETAINED],
    ).map_err(error)?;
    tx.execute(
        "INSERT INTO tag_deletion_assignment
         SELECT ?1,a.tag_id,a.file_key FROM tag_deletion_definition t
         JOIN assignment a ON a.tag_id=t.tag_id WHERE t.event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "INSERT INTO tag_deletion_file
         SELECT ?1,f.identity,f.located FROM file f
         WHERE f.identity IN (SELECT file_key FROM tag_deletion_assignment WHERE event=?1)",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "DELETE FROM tag WHERE id IN (SELECT tag_id FROM tag_deletion_definition WHERE event=?1)",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "DELETE FROM file WHERE NOT EXISTS(SELECT 1 FROM assignment WHERE file_key=file.identity)",
        [],
    )
    .map_err(error)?;
    Ok(true)
}

pub(super) fn restore(tx: &Transaction<'_>, event: i64) -> Result<()> {
    let available = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_deletion WHERE id=?1 AND restored=0)",
            [event],
            |row| row.get::<_, bool>(0),
        )
        .map_err(error)?;
    if !available {
        return Err("Tag deletion is no longer undoable".into());
    }
    let duplicate = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_deletion_definition t
         JOIN tag a ON a.name_key=t.name_key OR a.id=t.tag_id WHERE t.event=?1)",
            [event],
            |row| row.get::<_, bool>(0),
        )
        .map_err(error)?;
    if duplicate {
        return Err("A tag with the same name already exists".into());
    }
    let tags = tx.query_row(
        "SELECT (SELECT COUNT(*) FROM tag)+(SELECT COUNT(*) FROM tag_deletion_definition WHERE event=?1)",
        [event], |r| r.get::<_, usize>(0),
    ).map_err(error)?;
    let files = tx
        .query_row(
            "SELECT (SELECT COUNT(*) FROM file)+
         (SELECT COUNT(*) FROM tag_deletion_file f WHERE event=?1 AND NOT EXISTS
          (SELECT 1 FROM file WHERE identity=f.identity))",
            [event],
            |r| r.get::<_, i64>(0),
        )
        .map_err(error)?;
    let full_file = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM tag_deletion_assignment d
         WHERE d.event=?1 GROUP BY d.file_key
         HAVING COUNT(*)+(SELECT COUNT(*) FROM assignment a WHERE a.file_key=d.file_key)>?2)",
            params![event, FILE_TAG_LIMIT],
            |r| r.get::<_, bool>(0),
        )
        .map_err(error)?;
    if tags > TAG_LIMIT || files > FILE_LIMIT || full_file {
        return Err("Restoring these tags would exceed the tag limits".into());
    }
    tx.execute(
        "INSERT INTO tag(id,name,name_key,color,position)
         SELECT tag_id,name,name_key,color,position FROM tag_deletion_definition WHERE event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "INSERT INTO tag_type_binding(tag_id,type_id)
         SELECT t.tag_id,t.type_id FROM tag_deletion_definition t
         JOIN tag_type ty ON ty.id=t.type_id WHERE t.event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "INSERT OR IGNORE INTO file(identity,located)
         SELECT identity,located FROM tag_deletion_file WHERE event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute(
        "INSERT INTO assignment(file_key,tag_id)
         SELECT file_key,tag_id FROM tag_deletion_assignment WHERE event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute("UPDATE tag_deletion SET restored=1 WHERE id=?1", [event])
        .map_err(error)?;
    tx.execute(
        "DELETE FROM tag_deletion_assignment WHERE event=?1",
        [event],
    )
    .map_err(error)?;
    tx.execute("DELETE FROM tag_deletion_file WHERE event=?1", [event])
        .map_err(error)?;
    Ok(())
}
