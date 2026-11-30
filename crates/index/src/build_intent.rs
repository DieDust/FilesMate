//! Durable user stop intent, independent of transient scan state.
use super::*;
pub(super) fn install(db: &Connection) -> Result<(), String> {
    // Additive v4 migration: retain the four-column roots layout used by older stores.
    // Backfill once per root; subsequent state/reason updates must not overwrite intent.
    db.execute_batch("CREATE TABLE IF NOT EXISTS root_build_intent(path BLOB PRIMARY KEY,stopped INTEGER NOT NULL CHECK(stopped IN (0,1)));
        INSERT OR IGNORE INTO root_build_intent SELECT path,CASE WHEN state IN ('Cancelled','\"Cancelled\"') THEN 1 ELSE 0 END FROM roots;").map_err(error)
}
pub(super) fn paused(db: &Connection, path: &Path) -> Result<bool, String> {
    db.query_row("SELECT COALESCE((SELECT stopped FROM root_build_intent WHERE path=?),0)", [raw(path)], |r| r.get(0)).map_err(error)
}
pub(super) fn set(db: &Connection, path: &Path, stopped: bool) -> Result<(), String> {
    db.execute("INSERT INTO root_build_intent VALUES(?,?) ON CONFLICT(path) DO UPDATE SET stopped=excluded.stopped", params![raw(path),stopped]).map_err(error)?;
    Ok(())
}
pub(super) fn remove(db: &Connection, path: &Path) -> Result<(), String> {
    db.execute("DELETE FROM root_build_intent WHERE path=?", [raw(path)]).map_err(error)?;
    Ok(())
}
