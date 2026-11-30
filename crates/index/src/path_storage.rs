//! Reversible normalized UTF-16BE keys: same path_key units, half the hex bytes.
//! Raw native path, Entry JSON, identity and text/sort keys are intentionally unchanged.
use super::*;
use rusqlite::TransactionBehavior;

pub(super) fn pack(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 4 != 0 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("Invalid legacy index scope key; original database retained".into());
    }
    hex.as_bytes().chunks_exact(2).map(|pair| {
        let digit = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
        Ok((digit(pair[0]) << 4) | digit(pair[1]))
    }).collect()
}
pub(super) fn key(path: &Path) -> Vec<u8> {
    // path_key is the existing identity-safe normalization, including lone surrogates.
    pack(&path_key(path)).expect("path_key emits complete lowercase UTF-16 hex units")
}
pub(super) fn subtree(path: &Path) -> (Vec<u8>, Vec<u8>) {
    let mut low = key(path);
    low.extend_from_slice(&[0, 92]);
    let mut high = low.clone();
    // The delimiter is exactly 005c, so its exclusive successor always exists.
    *high.last_mut().expect("delimiter appended") = 93;
    (low, high)
}

const SETTINGS: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-8192; PRAGMA temp_store=FILE; PRAGMA temp.cache_size=-4096; PRAGMA temp.max_page_count=131072; PRAGMA busy_timeout=1000;";
const TEMP_SCHEMA: &str = "CREATE TEMP TABLE results(session INTEGER,ordinal INTEGER,id INTEGER,PRIMARY KEY(session,ordinal)); CREATE TEMP TABLE selected(session INTEGER,id INTEGER,PRIMARY KEY(session,id)); CREATE INDEX temp.results_identity ON results(session,id);";
const COLUMNS: &str = "SELECT id,path,parent,root,epoch,json,namekey,pathkey,scopepath,ext,dir,size,modified,identity,refresh,pathtext FROM entry LIMIT 0";

/// Read admission precedes all schema/PRAGMA writes. A failed migration is rolled
/// back by Transaction; neither the old file nor its rows are removed/recreated.
/// This frees reusable pages; it does NOT truncate an existing DB or VACUUM it.
pub(super) fn install(db: &mut Connection, disk: bool) -> Result<(), String> {
    let tables: i64 = db.query_row("SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'", [], |r| r.get(0)).map_err(error)?;
    let schema = if tables == 0 { None } else {
        let version: u32 = db.query_row("SELECT value FROM metadata WHERE key='schema'", [], |r| r.get(0)).map_err(error)?;
        if version != 4 && version != INDEX_SCHEMA {
            return Err(format!("Unsupported index version {version}; original database retained"));
        }
        db.prepare(COLUMNS).map_err(error)?;
        db.prepare("SELECT path,entry,epoch,state FROM roots LIMIT 0").map_err(error)?;
        db.prepare("SELECT root,volume,journal,next_usn FROM volume_cursor LIMIT 0").map_err(error)?;
        db.prepare("SELECT root,json FROM cursor_checkpoint LIMIT 0").map_err(error)?;
        db.prepare("SELECT root,mode,reason,volume FROM backend LIMIT 0").map_err(error)?;
        // Missing/corrupt FTS on an existing DB is not a fresh empty index.
        db.prepare("SELECT rowid,namekey FROM entry_fts LIMIT 0").map_err(error)?;
        Some(version)
    };
    db.create_scalar_function("fm_scope_pack", 1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| pack(&ctx.get::<String>(0)?).map_err(|e| rusqlite::Error::UserFunctionError(e.into()))
    ).map_err(error)?;
    // Same page count budget as before, never expanded to make migration succeed.
    let settings = if disk {
        if db.automatic_growth_ready(){SETTINGS.replace("PRAGMA temp.max_page_count=131072; ","")}else{SETTINGS.to_owned()}
    } else {
        SETTINGS.replace("PRAGMA journal_mode=WAL;", "PRAGMA journal_mode=MEMORY;")
            .replace("PRAGMA temp_store=FILE;", "PRAGMA temp_store=MEMORY;")
    };
    db.execute_batch(&settings).map_err(error)?;
    storage_budget::install(db).map_err(error)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(error)?;
    if schema == Some(4) {
        range_mutation::migrate_scope_keys(&tx).map_err(error)?;
    }
    if schema.is_some() {
        let invalid: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM entry WHERE typeof(parent)!='blob' OR length(parent)%2!=0 OR typeof(scopepath)!='blob' OR length(scopepath)%2!=0)", [], |r| r.get(0)).map_err(error)?;
        if invalid { return Err("Invalid compact index scope keys; original database retained".into()); }
    }
    tx.execute_batch(include_str!("storage_schema.sql")).map_err(error)?;
    tx.commit().map_err(error)?;
    db.execute_batch(TEMP_SCHEMA).map_err(error)
}

#[cfg(test)]
mod tests;
