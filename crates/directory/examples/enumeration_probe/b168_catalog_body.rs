use fm_contracts::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;
#[cfg(test)]
use std::fs;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn state_text(s: &LoadState) -> String {
    serde_json::to_string(s).unwrap()
}
fn state_read(s: String) -> LoadState {
    serde_json::from_str(&s).unwrap_or(LoadState::Failed("cache state invalid".into()))
}
#[cfg(windows)]
fn raw(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}
#[cfg(windows)]
fn path(bytes: Vec<u8>) -> PathBuf {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    PathBuf::from(OsString::from_wide(
        &bytes
            .chunks_exact(2)
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .collect::<Vec<_>>(),
    ))
}
#[cfg(not(windows))]
fn raw(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}
#[cfg(not(windows))]
fn path(bytes: Vec<u8>) -> PathBuf {
    String::from_utf8_lossy(&bytes).into_owned().into()
}
/// Natural ordering without integer parsing/overflow, including arbitrarily long digit runs.
pub fn natural(a: &str, b: &str) -> Ordering {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (sa, sb) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let mut za = sa;
            let mut zb = sb;
            while za < i && a[za] == b'0' {
                za += 1;
            }
            while zb < j && b[zb] == b'0' {
                zb += 1;
            }
            let c = (i - za)
                .cmp(&(j - zb))
                .then_with(|| a[za..i].cmp(&b[zb..j]))
                .then_with(|| (i - sa).cmp(&(j - sb)));
            if c != Ordering::Equal {
                return c;
            }
        } else {
            let c = a[i].cmp(&b[j]);
            if c != Ordering::Equal {
                return c;
            }
            i += 1;
            j += 1;
        }
    }
    a.len().cmp(&b.len())
}
/// Each read owns a disk stage (64 MiB), never a full in-memory entry vector.
pub struct ScanStage {
    pub entry: Entry,
    file: PathBuf,
    terminal: Option<LoadState>,
    unknown: Vec<String>,
    unknown_count: usize,
    // Prevent removal/rename of the directory itself until the stage is consumed.
    _lease: Option<std::fs::File>,
}
impl Drop for ScanStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(self.file.with_extension("sqlite-journal"));
    }
}
pub fn prepare_scan(
    entry: Entry,
    file: PathBuf,
    cancel: &Cancel,
    mut observed: impl FnMut(),
) -> Result<ScanStage> {
    let _timing=fm_contracts::directory_timing::Span::new("scan",&entry.file.path);
    let mut stage = ScanStage {
        entry,
        file,
        terminal: None,
        unknown: vec![],
        unknown_count: 0,
        _lease: None,
    };
    if cancel.is_cancelled() {
        return Err("directory read cancelled".into());
    }
    if stage.entry.is_link {
        stage.terminal = Some(LoadState::Partial(
            "link/reparse directory not followed; cycle-safe policy".into(),
        ));
        return Ok(stage);
    }
    stage._lease = Some(fm_platform_windows::directory_lease(&stage.entry.file.path).map_err(err)?);
    if fm_platform_windows::identity(stage._lease.as_ref().unwrap()).map_err(err)?
        != stage.entry.file.id
    {
        return Err("directory identity changed before read".into());
    }
    let iter = std::fs::read_dir(&stage.entry.file.path).map_err(err)?;
    let mut db = Connection::open(&stage.file).map_err(err)?;
    // Private stage/catalog files are discarded on process restart. Keep rollback
    // journaling for runtime atomicity, without durable fsync for disposable data.
    db.execute_batch("PRAGMA page_size=4096; PRAGMA max_page_count=16384; PRAGMA cache_size=-1024; PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF; CREATE TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT); CREATE TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);").map_err(err)?;
    let tx = db.transaction().map_err(err)?;
    let mut unknown = Vec::new();
    let mut unknown_count = 0usize;
    for item in iter {
        if cancel.is_cancelled() {
            return Err("directory read cancelled".into());
        }
        let item = match item {
            Ok(i) => i,
            Err(e) => {
                unknown_count += 1;
                if unknown.len() < 32 {
                    unknown.push(err(e));
                }
                continue;
            }
        };
        let p = item.path();
        let base = raw(Path::new(&item.file_name()));
        let name = item.file_name().to_string_lossy().into_owned();
        let read = fm_platform_windows::inspect(&p).map(|e| {
            (
                e.file,
                e.is_dir,
                e.is_link,
                e.size.min(i64::MAX as u64) as i64,
                e.modified_ms as i64,
                serde_json::to_string(&e.details).unwrap(),
            )
        });
        match read {
            Ok((f, dir, link, size, modified, details)) => {
                let kind = if dir {
                    String::new()
                } else {
                    p.extension()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default()
                };
                tx.execute(
                    "INSERT INTO stage VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
                    params![
                        base,
                        raw(&p),
                        name,
                        name.to_lowercase(),
                        kind,
                        f.id.volume as i64,
                        f.id.object as i64,
                        dir,
                        link,
                        size,
                        modified,
                        details
                    ],
                )
                .map_err(err)?;
            }
            Err(e) => {
                tx.execute("INSERT INTO bad VALUES(?,?,?)", params![base, name, err(e)])
                    .map_err(err)?;
            }
        }
        observed();
    }
    if cancel.is_cancelled() {
        return Err("directory read cancelled".into());
    }
    fm_platform_windows::verify(&stage.entry.file).map_err(err)?;
    if cancel.is_cancelled() {
        return Err("directory read cancelled".into());
    }
    tx.commit().map_err(err)?;
    stage.unknown = unknown;
    stage.unknown_count = unknown_count;
    drop(db);
    Ok(stage)
}

pub struct Catalog {
    db: Connection,
}
impl Catalog {
    pub fn open(file: &Path) -> Result<Self> {
        let db = Connection::open(file).map_err(err)?;
        db.create_collation("FM_NATURAL", natural).map_err(err)?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA page_size=4096; PRAGMA max_page_count=131072;
            PRAGMA cache_size=-4096; PRAGMA temp_store=FILE; PRAGMA journal_mode=DELETE; PRAGMA synchronous=OFF;
            CREATE TABLE IF NOT EXISTS node(id INTEGER PRIMARY KEY AUTOINCREMENT,parent INTEGER REFERENCES node ON DELETE CASCADE,
                path BLOB NOT NULL,base BLOB NOT NULL,name TEXT NOT NULL,key TEXT NOT NULL,kind TEXT NOT NULL,
                volume INTEGER NOT NULL,object INTEGER NOT NULL,dir INTEGER NOT NULL,link INTEGER NOT NULL,
                size INTEGER NOT NULL,modified INTEGER NOT NULL,details TEXT NOT NULL DEFAULT '{}',available INTEGER NOT NULL DEFAULT 1,
                state TEXT NOT NULL,UNIQUE(parent,base));
            CREATE INDEX IF NOT EXISTS node_parent ON node(parent);
            CREATE INDEX IF NOT EXISTS node_file_identity ON node(volume,object);
            CREATE INDEX IF NOT EXISTS node_identity ON node(parent,volume,object);
            CREATE TABLE IF NOT EXISTS panel(id INTEGER PRIMARY KEY,root INTEGER REFERENCES node ON DELETE CASCADE);
            CREATE TABLE IF NOT EXISTS expanded(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,PRIMARY KEY(panel,node));
            CREATE TABLE IF NOT EXISTS selection(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,PRIMARY KEY(panel,node));
            CREATE TABLE IF NOT EXISTS visible(panel INTEGER REFERENCES panel ON DELETE CASCADE,seq INTEGER,node INTEGER REFERENCES node ON DELETE CASCADE,depth INTEGER,PRIMARY KEY(panel,seq));
            CREATE INDEX IF NOT EXISTS visible_node ON visible(panel,node);
            CREATE TABLE IF NOT EXISTS issue(parent INTEGER REFERENCES node ON DELETE CASCADE,name TEXT,message TEXT);
            CREATE TABLE IF NOT EXISTS work(panel INTEGER REFERENCES panel ON DELETE CASCADE,node INTEGER REFERENCES node ON DELETE CASCADE,depth INTEGER,PRIMARY KEY(panel,node));
            CREATE TEMP TABLE stage(base BLOB PRIMARY KEY,path BLOB,name TEXT,key TEXT,kind TEXT,volume INTEGER,object INTEGER,dir INTEGER,link INTEGER,size INTEGER,modified INTEGER,details TEXT);
            CREATE TEMP TABLE bad(base BLOB PRIMARY KEY,name TEXT,message TEXT);
            PRAGMA user_version=2;").map_err(err)?;
        // Disposable process cache: never trust a previous process's watcher gap or selection.
        db.execute_batch("DELETE FROM panel; DELETE FROM node;")
            .map_err(err)?;
        Ok(Self { db })
    }
    pub fn open_panel(&self, panel: u64, root: &Path) -> Result<RowId> {
        self.open_panel_entry(panel, &fm_platform_windows::inspect(root).map_err(err)?)
    }
    pub fn open_panel_entry(&self, panel: u64, entry: &Entry) -> Result<RowId> {
        if !entry.is_dir {
            return Err("panel root is not a directory".into());
        }
        let root = &entry.file.path;
        let file = &entry.file;
        let id = self
            .db
            .query_row(
                "SELECT id FROM node WHERE parent IS NULL AND path=? AND volume=? AND object=?",
                params![raw(root), file.id.volume as i64, file.id.object as i64],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(err)?;
        let id = if let Some(id) = id {
            id
        } else {
            // Stale root object at same path is not silently reused.
            self.db
                .execute(
                    "DELETE FROM node WHERE parent IS NULL AND path=?",
                    [raw(root)],
                )
                .map_err(err)?;
            self.db.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(NULL,?,?,?,'','',?,?,1,?,0,0,?)",params![raw(root),raw(root),root.display().to_string(),file.id.volume as i64,file.id.object as i64,entry.is_link,state_text(&LoadState::Unknown)]).map_err(err)?;
            self.db.last_insert_rowid()
        };
        self.db
            .execute("DELETE FROM panel WHERE id=?", [panel as i64])
            .map_err(err)?;
        self.db
            .execute("INSERT INTO panel VALUES(?,?)", params![panel as i64, id])
            .map_err(err)?;
        self.db
            .execute(
                "INSERT INTO expanded VALUES(?,?)",
                params![panel as i64, id],
            )
            .map_err(err)?;
        Ok(RowId(id))
    }
    /// Called only with an application-verified operation receipt. A scan subsequently
    /// verifies the bound root under a native lease before publishing fresh metadata.
    pub fn rebind_panel(
        &mut self,
        panel: u64,
        previous: &LocatedFile,
        bound: &LocatedFile,
        cancel: &Cancel,
    ) -> Result<()> {
        let root = self.root(panel)?;
        let current = self.entry(root)?.file;
        if current == *bound {
            return Ok(());
        } // shared root already followed by another panel
        if current != *previous {
            return Err("root relocation receipt expired".into());
        }
        let old_prefix = raw(&previous.path.join(""));
        let new_prefix = raw(&bound.path.join(""));
        let tx = self.db.transaction().map_err(err)?;
        if previous.id != bound.id {
            // Cross-volume copy has new physical identities. Do not inherit selected children.
            tx.execute("DELETE FROM node WHERE parent=?", [root.0])
                .map_err(err)?;
        } else {
            let mut cursor = 0;
            loop {
                let child=tx.query_row("WITH RECURSIVE t(id) AS(SELECT id FROM node WHERE parent=?1 UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT id,path FROM node WHERE id IN(SELECT id FROM t) AND id>?2 ORDER BY id LIMIT 1", params![root.0,cursor], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?))).optional().map_err(err)?;
                let Some((id, old)) = child else {
                    break;
                };
                cursor = id;
                if cancel.is_cancelled() {
                    return Err("root relocation cancelled".into());
                }
                if !old.starts_with(&old_prefix) {
                    return Err("cached descendant outside relocation root".into());
                }
                let mut new = new_prefix.clone();
                new.extend_from_slice(&old[old_prefix.len()..]);
                tx.execute("UPDATE node SET path=? WHERE id=?", params![new, id])
                    .map_err(err)?;
            }
        }
        tx.execute(
            "UPDATE node SET path=?,base=?,name=?,volume=?,object=?,available=1 WHERE id=?",
            params![
                raw(&bound.path),
                raw(&bound.path),
                bound.path.display().to_string(),
                bound.id.volume as i64,
                bound.id.object as i64,
                root.0
            ],
        )
        .map_err(err)?;
        tx.commit().map_err(err)
    }
    pub fn close_panel(&self, panel: u64) -> Result<()> {
        self.db
            .execute("DELETE FROM panel WHERE id=?", [panel as i64])
            .map_err(err)?;
        self.db
            .execute(
                "DELETE FROM node WHERE parent IS NULL AND id NOT IN(SELECT root FROM panel)",
                [],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn root(&self, panel: u64) -> Result<RowId> {
        self.db
            .query_row("SELECT root FROM panel WHERE id=?", [panel as i64], |r| {
                r.get(0)
            })
            .map(RowId)
            .map_err(err)
    }
    pub fn entry(&self, id: RowId) -> Result<Entry> {
        self.db
            .query_row(
                "SELECT path,name,volume,object,dir,link,size,modified,details FROM node WHERE id=?",
                [id.0],
                entry_row,
            )
            .map_err(err)
    }
    pub fn capture_memory(
        &self,
        panel: u64,
        root: RowId,
        options: &ViewOptions,
        primary: Option<RowId>,
        anchor: Option<RowId>,
        anchor_index: usize,
        fractional_ratio: f32,
        state: LoadState,
    ) -> Result<ViewMemory> {
        let memory = ViewMemory {
            schema: VIEW_MEMORY_SCHEMA,
            root: self.entry(root)?.file,
            options: options.clone(),
            query_scope: options.query.as_ref().map(|_| 0),
            selected: vec![],
            expanded: vec![],
            parents: vec![],
            primary: primary.and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor: anchor.and_then(|row| self.entry(row).ok().map(|e| e.file)),
            anchor_index,
            fractional_ratio,
            state,
        };
        let mut builder = ViewMemoryBuilder::new(memory)?;
        for (sql, kind) in [
            (
                "SELECT node FROM selection WHERE panel=? ORDER BY node",
                MemoryItems::Selected,
            ),
            (
                "SELECT node FROM expanded WHERE panel=? ORDER BY node",
                MemoryItems::Expanded,
            ),
            (
                "WITH RECURSIVE needed(id) AS(SELECT n.parent FROM node n JOIN selection s ON n.id=s.node WHERE s.panel=?1 AND n.parent IS NOT NULL UNION SELECT node FROM expanded WHERE panel=?1 UNION SELECT n.parent FROM node n JOIN needed d ON n.id=d.id WHERE n.parent IS NOT NULL) SELECT id FROM needed ORDER BY id",
                MemoryItems::Parents,
            ),
        ] {
            let mut statement = self.db.prepare(sql).map_err(err)?;
            let rows = statement
                .query_map([panel as i64], |r| r.get::<_, i64>(0))
                .map_err(err)?;
            for row in rows {
                let file = self.entry(RowId(row.map_err(err)?))?.file;
                builder.push(
                    match kind {
                        MemoryItems::Selected => MemoryItems::Selected,
                        MemoryItems::Expanded => MemoryItems::Expanded,
                        MemoryItems::Parents => MemoryItems::Parents,
                    },
                    file,
                )?;
            }
        }
        builder.finish()
    }
    pub fn restore_expand_cached(&self, panel: u64, row: RowId) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO expanded VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn memory_node(&self, root: RowId, file: &LocatedFile) -> Result<Option<RowId>> {
        let mut q = self
            .db
            .prepare("SELECT id,path FROM node WHERE volume=? AND object=? AND available=1")
            .map_err(err)?;
        let rows = q
            .query_map(params![file.id.volume as i64, file.id.object as i64], |r| {
                Ok((RowId(r.get::<_, i64>(0)?), path(r.get::<_, Vec<u8>>(1)?)))
            })
            .map_err(err)?;
        let wanted = path_key(&file.path);
        for row in rows {
            let (id, location) = row.map_err(err)?;
            if path_key(&location) == wanted && self.contains(root, id)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
    pub fn restore_memory_state(
        &mut self,
        panel: u64,
        root: RowId,
        memory: &ViewMemory,
    ) -> Result<(Option<RowId>, Option<RowId>, MemoryRestoreSummary)> {
        let mut selected = Vec::new();
        for file in &memory.selected {
            if let Some(row) = self.memory_node(root, file)? {
                selected.push(row);
            }
        }
        let mut expanded = Vec::new();
        for file in &memory.expanded {
            if let Some(row) = self.memory_node(root, file)? {
                expanded.push(row);
            }
        }
        let primary = memory
            .primary
            .as_ref()
            .and_then(|file| self.memory_node(root, file).ok().flatten());
        let anchor = memory
            .anchor
            .as_ref()
            .and_then(|file| self.memory_node(root, file).ok().flatten());
        let tx = self.db.transaction().map_err(err)?;
        tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
            .map_err(err)?;
        tx.execute("DELETE FROM expanded WHERE panel=?", [panel as i64])
            .map_err(err)?;
        for row in &selected {
            tx.execute(
                "INSERT INTO selection VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        }
        for row in &expanded {
            tx.execute(
                "INSERT INTO expanded VALUES(?,?)",
                params![panel as i64, row.0],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        let missing =
            memory.selected.len() - selected.len() + memory.expanded.len() - expanded.len();
        let notice = if missing == 0 {
            "会话身份状态已恢复".into()
        } else {
            format!("会话恢复完成；{missing}项消失或身份变化，未恢复这些选择/展开")
        };
        Ok((
            primary,
            anchor,
            MemoryRestoreSummary {
                selected: selected.len(),
                wanted_selected: memory.selected.len(),
                expanded: expanded.len(),
                wanted_expanded: memory.expanded.len(),
                notice,
            },
        ))
    }
    pub fn state(&self, id: RowId) -> Result<LoadState> {
        self.db
            .query_row("SELECT state FROM node WHERE id=?", [id.0], |r| r.get(0))
            .map(state_read)
            .map_err(err)
    }
    pub fn set_state(&self, id: RowId, s: LoadState) -> Result<()> {
        self.db
            .execute(
                "UPDATE node SET state=? WHERE id=?",
                params![state_text(&s), id.0],
            )
            .map(|_| ())
            .map_err(err)
    }
    pub fn issue_count(&self, root: RowId) -> Result<usize> {
        self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT
            (SELECT count(*) FROM issue WHERE parent IN(SELECT id FROM t))+
            (SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state NOT IN(?2,?3,?4,?5))",params![root.0,state_text(&LoadState::Unknown),state_text(&LoadState::Loading),state_text(&LoadState::Complete),state_text(&LoadState::Empty)],|r|r.get::<_,usize>(0)).map_err(err)
    }
    /// Test/reference wrapper; production dispatches prepare_scan on bounded I/O threads.
    #[cfg(test)]
    pub fn scan(&mut self, id: RowId, cancel: &Cancel) -> Result<bool> {
        self.scan_observed(id, cancel, || {})
    }
    #[cfg(test)]
    fn scan_observed(
        &mut self,
        id: RowId,
        cancel: &Cancel,
        observed: impl FnMut(),
    ) -> Result<bool> {
        if cancel.is_cancelled() {
            self.set_state(id, LoadState::Cancelled)?;
            return Ok(false);
        }
        let entry = self.entry(id)?;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let file = Path::new(self.db.path().unwrap())
            .parent()
            .unwrap()
            .join(format!(
                "scan-{}.sqlite",
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
        match prepare_scan(entry, file, cancel, observed) {
            Ok(stage) => self.apply_scan(id, stage, cancel),
            Err(_) if cancel.is_cancelled() => {
                self.set_state(id, LoadState::Cancelled)?;
                Ok(false)
            }
            Err(e) => {
                self.set_state(id, LoadState::Failed(e))?;
                Ok(false)
            }
        }
    }
    /// Imports only a completed private stage. No filesystem calls occur during publication.
    pub fn apply_scan(&mut self, id: RowId, stage: ScanStage, cancel: &Cancel) -> Result<bool> {
        let _timing=fm_contracts::directory_timing::Span::new("apply_scan",&stage.entry.file.path);
        if cancel.is_cancelled() {
            return Err("staged publication cancelled".into());
        }
        let current = self.entry(id)?;
        if current.file.id != stage.entry.file.id || current.file.path != stage.entry.file.path {
            return Err("staged directory identity/location expired".into());
        }
        if let Some(state) = &stage.terminal {
            let changed = self.state(id)? != *state;
            self.set_state(id, state.clone())?;
            return Ok(changed);
        }
        self.db
            .execute(
                "ATTACH DATABASE ? AS incoming",
                [stage.file.to_str().ok_or("invalid private stage path")?],
            )
            .map_err(err)?;
        let result = (|| {
            let unknown = &stage.unknown;
            let unknown_count = stage.unknown_count;
            let tx = self.db.transaction().map_err(err)?;
            tx.execute_batch("DELETE FROM stage; DELETE FROM bad; INSERT INTO stage SELECT * FROM incoming.stage; INSERT INTO bad SELECT * FROM incoming.bad;").map_err(err)?;
            let before: i64 = tx
                .query_row("SELECT count(*) FROM node WHERE parent=?", [id.0], |r| {
                    r.get(0)
                })
                .map_err(err)?;
            let metadata_changed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM stage s LEFT JOIN node n ON n.parent=?1 AND n.base=s.base WHERE n.id IS NULL OR n.volume!=s.volume OR n.object!=s.object OR n.dir!=s.dir OR n.link!=s.link OR n.size!=s.size OR n.modified!=s.modified OR n.details!=s.details OR n.available=0)",[id.0],|r|r.get(0)).map_err(err)?;
            // Same-name replaced objects must obtain a fresh RowId, never inherit selection.
            tx.execute("DELETE FROM node WHERE parent=? AND EXISTS(SELECT 1 FROM stage s WHERE s.base=node.base AND (s.volume!=node.volume OR s.object!=node.object))",[id.0]).map_err(err)?;
            // Unique same-parent rename is safe; hard-link ambiguity deliberately creates a new RowId.
            tx.execute("UPDATE node SET base=(SELECT base FROM stage s WHERE s.volume=node.volume AND s.object=node.object) WHERE parent=? AND base NOT IN(SELECT base FROM stage) AND
            (SELECT count(*) FROM stage s WHERE s.volume=node.volume AND s.object=node.object)=1 AND
            (SELECT count(*) FROM node n WHERE n.parent=node.parent AND n.volume=node.volume AND n.object=node.object)=1 AND
            NOT EXISTS(SELECT 1 FROM node n JOIN stage s ON n.base=s.base WHERE n.parent=node.parent AND s.volume=node.volume AND s.object=node.object)",[id.0]).map_err(err)?;
            // Directory rename changes locations, not descendant identities or selection.
            // Stream descendants from disk; never collect the whole subtree in RAM.
            let mut rename_cursor = 0;
            loop {
                let renamed=tx.query_row("SELECT n.id,n.path,s.path FROM node n JOIN stage s ON n.base=s.base WHERE n.parent=? AND n.path!=s.path AND n.dir=1 AND n.id>? ORDER BY n.id LIMIT 1",params![id.0,rename_cursor],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?,r.get::<_,Vec<u8>>(2)?))).optional().map_err(err)?;
                let Some((directory, old, new)) = renamed else {
                    break;
                };
                rename_cursor = directory;
                let old_prefix = raw(&path(old).join(""));
                let new_prefix = raw(&path(new).join(""));
                let mut cursor = 0;
                loop {
                    let descendant=tx.query_row("WITH RECURSIVE t(id) AS(SELECT id FROM node WHERE parent=?1 UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT id,path FROM node WHERE id IN(SELECT id FROM t) AND id>?2 ORDER BY id LIMIT 1",params![directory,cursor],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,Vec<u8>>(1)?))).optional().map_err(err)?;
                    let Some((child, old_path)) = descendant else {
                        break;
                    };
                    cursor = child;
                    if cancel.is_cancelled() {
                        drop(tx);
                        return Err("staged publication cancelled".into());
                    }
                    if !old_path.starts_with(&old_prefix) {
                        return Err("cached descendant path does not match renamed parent".into());
                    }
                    let mut new_path = new_prefix.clone();
                    new_path.extend_from_slice(&old_path[old_prefix.len()..]);
                    tx.execute(
                        "UPDATE node SET path=? WHERE id=?",
                        params![new_path, child],
                    )
                    .map_err(err)?;
                }
            }
            tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,details,state)
            SELECT ?,path,base,name,key,kind,volume,object,dir,link,size,modified,details,? FROM stage WHERE true
            ON CONFLICT(parent,base) DO UPDATE SET path=excluded.path,name=excluded.name,key=excluded.key,kind=excluded.kind,
            volume=excluded.volume,object=excluded.object,dir=excluded.dir,link=excluded.link,size=excluded.size,modified=excluded.modified,details=excluded.details,available=1",params![id.0,state_text(&LoadState::Unknown)]).map_err(err)?;
            if unknown.is_empty() {
                tx.execute("DELETE FROM node WHERE parent=? AND base NOT IN(SELECT base FROM stage) AND base NOT IN(SELECT base FROM bad)",[id.0]).map_err(err)?;
            }
            tx.execute("UPDATE node SET available=0 WHERE parent=? AND (base IN(SELECT base FROM bad) OR base NOT IN(SELECT base FROM stage))",[id.0]).map_err(err)?;
            tx.execute("DELETE FROM issue WHERE parent=?", [id.0])
                .map_err(err)?;
            tx.execute("INSERT INTO issue SELECT ?,name,message FROM bad", [id.0])
                .map_err(err)?;
            for message in unknown {
                tx.execute("INSERT INTO issue VALUES(?,NULL,?)", params![id.0, message])
                    .map_err(err)?;
            }
            let failures: usize = tx
                .query_row("SELECT count(*) FROM bad", [], |r| r.get::<_, usize>(0))
                .map_err(err)?
                + unknown_count;
            let count: i64 = tx
                .query_row("SELECT count(*) FROM stage", [], |r| r.get(0))
                .map_err(err)?;
            let s = if failures > 0 {
                LoadState::Partial(format!(
                    "{failures} read errors; unavailable entries retained; details in private issue records"
                ))
            } else if count == 0 {
                LoadState::Empty
            } else {
                LoadState::Complete
            };
            let previous_state = tx
                .query_row("SELECT state FROM node WHERE id=?", [id.0], |r| r.get(0))
                .map(state_read)
                .map_err(err)?;
            tx.execute(
                "UPDATE node SET state=? WHERE id=?",
                params![state_text(&s), id.0],
            )
            .map_err(err)?;
            let changed =
                before != count || metadata_changed || failures > 0 || previous_state != s;
            if cancel.is_cancelled() {
                drop(tx);
                return Err("staged publication cancelled".into());
            }
            tx.execute_batch("DELETE FROM stage; DELETE FROM bad;")
                .map_err(err)?;
            tx.commit().map_err(err)?;
            Ok(changed)
        })();
        let detached = self
            .db
            .execute_batch("DETACH DATABASE incoming")
            .map_err(err);
        result.and_then(|changed| detached.map(|_| changed))
    }
    pub fn expanded(&self, panel: u64, id: RowId) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM expanded WHERE panel=? AND node=?)",
                params![panel as i64, id.0],
                |r| r.get(0),
            )
            .map_err(err)
    }
    pub fn enqueue_expansion(&self, panel: u64, id: RowId, how: Expansion) -> Result<()> {
        let root = self.root(panel)?;
        let valid:bool=self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT EXISTS(SELECT 1 FROM t JOIN node n USING(id) WHERE n.id=? AND dir=1)",params![root.0,id.0],|r|r.get(0)).map_err(err)?;
        if !valid {
            return Err("stale expansion target".into());
        }
        self.db
            .execute("DELETE FROM work WHERE panel=?", [panel as i64])
            .map_err(err)?;
        if how == Expansion::Collapse {
            self.db.execute("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) DELETE FROM expanded WHERE panel=?2 AND node IN(SELECT id FROM t) AND node!=?3",params![id.0,panel as i64,root.0]).map_err(err)?;
        } else {
            let depth = match how {
                Expansion::One => 1,
                Expansion::Depth(d) => d.max(1) as i64,
                Expansion::All => -1,
                _ => 0,
            };
            self.db
                .execute(
                    "INSERT INTO work VALUES(?,?,?)",
                    params![panel as i64, id.0, depth],
                )
                .map_err(err)?;
        }
        Ok(())
    }
    pub fn next_work(&self, panel: u64) -> Result<Option<(RowId, i64)>> {
        self.db
            .query_row(
                "SELECT node,depth FROM work WHERE panel=? ORDER BY node LIMIT 1",
                [panel as i64],
                |r| Ok((RowId(r.get(0)?), r.get(1)?)),
            )
            .optional()
            .map_err(err)
    }
    pub fn finish_work(&self, panel: u64, id: RowId, depth: i64, descend: bool) -> Result<()> {
        self.db
            .execute(
                "DELETE FROM work WHERE panel=? AND node=?",
                params![panel as i64, id.0],
            )
            .map_err(err)?;
        self.db
            .execute(
                "INSERT OR IGNORE INTO expanded VALUES(?,?)",
                params![panel as i64, id.0],
            )
            .map_err(err)?;
        if descend && (depth < 0 || depth > 1) {
            self.db.execute("INSERT OR IGNORE INTO work SELECT ?,id,? FROM node WHERE parent=? AND dir=1 AND available=1",params![panel as i64,if depth<0{-1}else{depth-1},id.0]).map_err(err)?;
        }
        Ok(())
    }
    pub fn stop_work(&self, panel: u64) -> Result<()> {
        self.db
            .execute("DELETE FROM work WHERE panel=?", [panel as i64])
            .map(|_| ())
            .map_err(err)
    }
    pub fn refresh_queue(&self, panel: u64) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO work SELECT ?,node,1 FROM expanded WHERE panel=?",
                params![panel as i64, panel as i64],
            )
            .map_err(err)?;
        Ok(())
    }
    pub fn resync_queue(&self, panel: u64) -> Result<()> {
        let root = self.root(panel)?;
        self.db.execute("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) INSERT OR IGNORE INTO work SELECT ?2,n.id,1 FROM node n WHERE n.id IN(SELECT id FROM t) AND n.dir=1 AND (n.state!=?3 OR EXISTS(SELECT 1 FROM node child WHERE child.parent=n.id))",params![root.0,panel as i64,state_text(&LoadState::Unknown)]).map(|_|()).map_err(err)
    }
    pub fn unknown_count(&self, root: RowId) -> Result<usize> {
        self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT count(*) FROM node WHERE id IN(SELECT id FROM t) AND dir=1 AND state=?2",params![root.0,state_text(&LoadState::Unknown)],|r|r.get(0)).map_err(err)
    }
    pub fn db_enqueue_refresh(&self, panel: u64, id: RowId) -> Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO work VALUES(?,?,1)",
                params![panel as i64, id.0],
            )
            .map(|_| ())
            .map_err(err)
    }
    pub fn project(
        &mut self,
        panel: u64,
        options: &ViewOptions,
        anchor: Option<RowId>,
        fallback: usize,
    ) -> Result<(usize, usize, usize, usize)> {
        let root = self.root(panel)?;
        let _timing=fm_contracts::directory_timing::Span::new("project_sort",std::path::Path::new(""));
        let order = crate::view_projection::order_clause(
            options.sort,
            options.descending,
            options.grouping,
        );
        let tx = self.db.transaction().map_err(err)?;
        tx.execute("DELETE FROM visible WHERE panel=?", [panel as i64])
            .map_err(err)?;
        let total: usize;
        if let Some(q) = &options.query {
            total = tx
                .query_row(
                    "SELECT count(*) FROM node WHERE parent=? AND instr(key,?)>0",
                    params![root.0, q.to_lowercase()],
                    |r| r.get(0),
                )
                .map_err(err)?;
            tx.execute(&format!("INSERT INTO visible SELECT ?,row_number() OVER(ORDER BY {order})-1,id,0 FROM
                (SELECT * FROM node WHERE parent=? AND instr(key,?)>0 ORDER BY {order} LIMIT ? OFFSET ?)"),params![panel as i64,root.0,q.to_lowercase(),MAX_PAGE as i64,options.query_offset as i64]).map_err(err)?;
        } else {
            let sql=format!("WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id),
                keep(id) AS(SELECT id FROM node WHERE id IN(SELECT id FROM scope) AND instr(key,?3)>0 UNION SELECT n.parent FROM node n JOIN keep k ON n.id=k.id WHERE n.parent IS NOT NULL),
                ranked AS(SELECT n.id,n.parent,row_number() OVER(PARTITION BY parent ORDER BY {order}) rn FROM node n WHERE id IN(SELECT id FROM scope)),
                tree(id,depth,ord) AS(SELECT id,0,printf('%012d',rn) FROM ranked WHERE parent=?1 AND (?3='' OR id IN(SELECT id FROM keep))
                UNION ALL SELECT n.id,t.depth+1,t.ord||'/'||printf('%012d',n.rn) FROM ranked n JOIN tree t ON n.parent=t.id
                WHERE (EXISTS(SELECT 1 FROM expanded WHERE panel=?2 AND node=t.id) OR ?3!='') AND (?3='' OR n.id IN(SELECT id FROM keep)))
                INSERT INTO visible SELECT ?2,row_number() OVER(ORDER BY ord)-1,id,depth FROM tree");
            tx.execute(
                &sql,
                params![root.0, panel as i64, options.filter.to_lowercase()],
            )
            .map_err(err)?;
            total = tx
                .query_row(
                    "SELECT count(*) FROM visible WHERE panel=?",
                    [panel as i64],
                    |r| r.get(0),
                )
                .map_err(err)?;
        }
        let count = tx
            .query_row(
                "SELECT count(*) FROM visible WHERE panel=?",
                [panel as i64],
                |r| r.get::<_, usize>(0),
            )
            .map_err(err)?;
        let selected = tx
            .query_row(
                "SELECT count(*) FROM selection WHERE panel=?",
                [panel as i64],
                |r| r.get::<_, usize>(0),
            )
            .map_err(err)?;
        let mut anchor_index = None;
        if let Some(id) = anchor {
            anchor_index=tx.query_row("WITH RECURSIVE ancestors(id,level) AS(VALUES(?,0) UNION ALL SELECT n.parent,a.level+1 FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL)
                SELECT v.seq FROM ancestors a JOIN visible v ON a.id=v.node WHERE v.panel=? ORDER BY a.level LIMIT 1",params![id.0,panel as i64],|r|r.get(0)).optional().map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok((
            count,
            total,
            selected,
            anchor_index.unwrap_or(fallback.min(count.saturating_sub(1))),
        ))
    }
    pub fn page(&self, panel: u64, start: usize) -> Result<Vec<DirectoryRow>> {
        let mut s=self.db.prepare("SELECT n.path,n.name,n.volume,n.object,n.dir,n.link,n.size,n.modified,n.id,v.depth,
            EXISTS(SELECT 1 FROM expanded WHERE panel=?1 AND node=n.id),EXISTS(SELECT 1 FROM selection WHERE panel=?1 AND node=n.id),n.available,n.state,n.details
            FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=?1 AND v.seq>=?2 ORDER BY v.seq LIMIT ?3").map_err(err)?;
        let mapped = s
            .query_map(
                params![panel as i64, start as i64, DIRECTORY_PAGE as i64],
                |r| {
                    Ok(DirectoryRow {
                        tree_lines: None,
                        id: RowId(r.get(8)?),
                        entry: entry_row(r)?,
                        depth: r.get(9)?,
                        expanded: r.get(10)?,
                        selected: r.get(11)?,
                        available: r.get(12)?,
                        state: state_read(r.get(13)?),
                    })
                },
            )
            .map_err(err)?;
        let mut rows = Vec::new();
        let mut bytes = 0;
        for r in mapped {
            let row = r.map_err(err)?;
            let size = raw(&row.entry.file.path).len() * 3
                + row.entry.name.len() * 6
                + state_text(&row.state).len() * 6
                + 512;
            if size > MAX_FRAME_BYTES {
                return Err("one directory display row exceeds message limit".into());
            }
            if bytes + size > MAX_FRAME_BYTES {
                break;
            }
            bytes += size;
            rows.push(row);
        }
        Ok(rows)
    }
    /// Selection changes do not change ordering, filtering or membership. Reuse the
    /// accepted projection instead of sorting/reinserting every directory row.
    pub fn selection_summary(
        &self,
        panel: u64,
        anchor: Option<RowId>,
        fallback: usize,
        total: usize,
    ) -> Result<(usize, usize, usize, usize)> {
        let rows: usize = self
            .db
            .query_row(
                "SELECT count(*) FROM visible WHERE panel=?",
                [panel as i64],
                |r| r.get(0),
            )
            .map_err(err)?;
        let selected: usize = self
            .db
            .query_row(
                "SELECT count(*) FROM selection WHERE panel=?",
                [panel as i64],
                |r| r.get(0),
            )
            .map_err(err)?;
        let index=match anchor {
            Some(id)=>self.db.query_row("WITH RECURSIVE ancestors(id,level) AS(VALUES(?,0) UNION ALL SELECT n.parent,a.level+1 FROM node n JOIN ancestors a ON n.id=a.id WHERE n.parent IS NOT NULL) SELECT v.seq FROM ancestors a JOIN visible v ON a.id=v.node WHERE v.panel=? ORDER BY a.level LIMIT 1",params![id.0,panel as i64],|r|r.get(0)).optional().map_err(err)?,
            None=>None,
        };
        Ok((
            rows,
            total,
            selected,
            index.unwrap_or(fallback.min(rows.saturating_sub(1))),
        ))
    }
    pub fn select(&mut self, panel: u64, command: SelectionCommand) -> Result<()> {
        let command = match command {
            SelectionCommand::Index { index, toggle } => SelectionCommand::One {
                row: self.row_at(panel, index)?,
                toggle,
            },
            SelectionCommand::RangeFrom {
                anchor,
                end,
                additive,
            } => SelectionCommand::Range {
                start: self.index_of(panel, anchor)?.unwrap_or(end),
                end,
                additive,
            },
            other => other,
        };
        let tx = self.db.transaction().map_err(err)?;
        match command {
            SelectionCommand::Clear => {
                tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                    .map_err(err)?;
            }
            SelectionCommand::All => {
                tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                    .map_err(err)?;
                tx.execute(
                    "INSERT INTO selection SELECT panel,node FROM visible WHERE panel=?",
                    [panel as i64],
                )
                .map_err(err)?;
            }
            SelectionCommand::One { row, toggle } => {
                let visible: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM visible WHERE panel=? AND node=?)",
                        params![panel as i64, row.0],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                if !visible {
                    return Err("selection row no longer visible".into());
                }
                let selected: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM selection WHERE panel=? AND node=?)",
                        params![panel as i64, row.0],
                        |r| r.get(0),
                    )
                    .map_err(err)?;
                if !toggle {
                    tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                        .map_err(err)?;
                }
                if toggle && selected {
                    tx.execute(
                        "DELETE FROM selection WHERE panel=? AND node=?",
                        params![panel as i64, row.0],
                    )
                    .map_err(err)?;
                } else {
                    tx.execute(
                        "INSERT OR IGNORE INTO selection VALUES(?,?)",
                        params![panel as i64, row.0],
                    )
                    .map_err(err)?;
                }
            }
            SelectionCommand::Range {
                start,
                end,
                additive,
            } => {
                if !additive {
                    tx.execute("DELETE FROM selection WHERE panel=?", [panel as i64])
                        .map_err(err)?;
                }
                tx.execute("INSERT OR IGNORE INTO selection SELECT panel,node FROM visible WHERE panel=? AND seq BETWEEN ? AND ?",params![panel as i64,start.min(end) as i64,start.max(end) as i64]).map_err(err)?;
            }
            SelectionCommand::Index { .. } | SelectionCommand::RangeFrom { .. } => unreachable!(),
        }
        tx.commit().map_err(err)
    }
    pub fn row_at(&self, panel: u64, index: usize) -> Result<RowId> {
        self.db
            .query_row(
                "SELECT node FROM visible WHERE panel=? AND seq=?",
                params![panel as i64, index as i64],
                |r| r.get(0),
            )
            .map(RowId)
            .map_err(err)
    }
    pub fn index_of(&self, panel: u64, row: RowId) -> Result<Option<usize>> {
        self.db
            .query_row(
                "SELECT seq FROM visible WHERE panel=? AND node=?",
                params![panel as i64, row.0],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }
    pub fn capture(&self, panel: u64, one: Option<RowId>) -> Result<Vec<LocatedFile>> {
        let count: usize = if one.is_some() {
            1
        } else {
            self.db
                .query_row(
                    "SELECT count(*) FROM selection WHERE panel=?",
                    [panel as i64],
                    |r| r.get(0),
                )
                .map_err(err)?
        };
        if count > DIRECTORY_OPERATION_LIMIT {
            return Err(format!(
                "{count} selected; operation limit {DIRECTORY_OPERATION_LIMIT}; no partial execution"
            ));
        }
        let mut s=self.db.prepare("SELECT n.path,n.volume,n.object,n.available FROM node n WHERE (?2 IS NULL AND id IN(SELECT node FROM selection WHERE panel=?1)) OR (id=?2 AND id IN(SELECT node FROM visible WHERE panel=?1)) ORDER BY n.id").map_err(err)?;
        let rows = s
            .query_map(params![panel as i64, one.map(|i| i.0)], |r| {
                Ok((
                    LocatedFile {
                        path: path(r.get(0)?),
                        id: FileId {
                            volume: r.get::<_, i64>(1)? as u64,
                            object: r.get::<_, i64>(2)? as u64,
                        },
                    },
                    r.get::<_, bool>(3)?,
                ))
            })
            .map_err(err)?;
        let mut files = Vec::with_capacity(count);
        let mut bytes = 0;
        for r in rows {
            let (f, available) = r.map_err(err)?;
            if !available {
                return Err("selected entry unavailable; refresh required".into());
            }
            bytes += raw(&f.path).len() * 3 + 128;
            if bytes > MAX_FRAME_BYTES {
                return Err("captured sources exceed bounded message; no partial execution".into());
            }
            files.push(f);
        }
        if files.len() != count {
            return Err("captured selection changed; no partial execution".into());
        }
        Ok(files)
    }
    pub fn affected(&self, changed: &Path) -> Result<Vec<RowId>> {
        let mut s = self
            .db
            .prepare("SELECT id FROM node WHERE dir=1 AND (path=?1 OR path=?2)")
            .map_err(err)?;
        s.query_map(
            params![raw(changed), raw(changed.parent().unwrap_or(changed))],
            |r| Ok(RowId(r.get(0)?)),
        )
        .map_err(err)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(err)
    }
    pub fn contains(&self, root: RowId, id: RowId) -> Result<bool> {
        self.db.query_row("WITH RECURSIVE t(id) AS(VALUES(?) UNION ALL SELECT n.id FROM node n JOIN t ON n.parent=t.id) SELECT EXISTS(SELECT 1 FROM t WHERE id=?)",params![root.0,id.0],|r|r.get(0)).map_err(err)
    }
    pub fn cache_bytes(&self) -> Result<u64> {
        let pages: u64 = self
            .db
            .query_row("PRAGMA page_count", [], |r| r.get(0))
            .map_err(err)?;
        Ok(pages * 4096)
    }
    pub fn details(&self, id: RowId) -> Result<String> {
        let state = self.state(id)?;
        let count: usize = self
            .db
            .query_row("SELECT count(*) FROM issue WHERE parent=?", [id.0], |r| {
                r.get(0)
            })
            .map_err(err)?;
        let mut text = format!(
            "目录状态：{state:?}\n直接读取问题：{count}\n未知目录尚未读取；链接目录不自动跟随。\n"
        );
        let mut s = self
            .db
            .prepare("SELECT name,message FROM issue WHERE parent=? LIMIT 128")
            .map_err(err)?;
        for r in s
            .query_map([id.0], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(err)?
        {
            let (name, message) = r.map_err(err)?;
            let line = format!("{}: {message}\n", name.unwrap_or_else(|| "迭代读取".into()));
            if text.len() + line.len() > 65536 {
                break;
            }
            text.push_str(&line);
        }
        if count > 128 {
            text.push_str("诊断仅显示前 128 项；部分状态保留，刷新可重试。\n");
        }
        Ok(text)
    }
}
fn entry_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        details: serde_json::from_str::<EntryDetails>(&r.get::<_, String>("details")?)
            .unwrap_or_default(),
        file: LocatedFile {
            path: path(r.get(0)?),
            id: FileId {
                volume: r.get::<_, i64>(2)? as u64,
                object: r.get::<_, i64>(3)? as u64,
            },
        },
        name: r.get(1)?,
        is_dir: r.get(4)?,
        is_link: r.get(5)?,
        size: r.get::<_, i64>(6)? as u64,
        modified_ms: r.get::<_, i64>(7)? as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static NONCE: AtomicU64 = AtomicU64::new(0);
    struct Sample(PathBuf);
    impl Sample {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "fm-m2-catalog-{}-{}",
                std::process::id(),
                NONCE.fetch_add(1, AtomicOrdering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        fn catalog(&self) -> Catalog {
            Catalog::open(&self.0.join("cache.sqlite")).unwrap()
        }
        fn root(&self) -> PathBuf {
            let p = self.0.join("root");
            fs::create_dir(&p).unwrap();
            p
        }
    }
    impl Drop for Sample {
        fn drop(&mut self) {
            assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
            assert!(
                self.0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m2-catalog-")
            );
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn list(c: &mut Catalog, p: u64) -> Vec<DirectoryRow> {
        c.project(p, &ViewOptions::default(), None, 0).unwrap();
        c.page(p, 0).unwrap()
    }
    fn expand(c: &mut Catalog, p: u64, id: RowId, how: Expansion) {
        c.enqueue_expansion(p, id, how).unwrap();
        while let Some((n, d)) = c.next_work(p).unwrap() {
            c.scan(n, &Cancel::default()).unwrap();
            let descend = !c.entry(n).unwrap().is_link
                && !matches!(
                    c.state(n).unwrap(),
                    LoadState::Failed(_) | LoadState::Cancelled
                );
            c.finish_work(p, n, d, descend).unwrap();
        }
    }
    #[test]
    fn root_relocation_preserves_rows_selection_expansion_and_anchor() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir(root.join("child")).unwrap();
        fs::write(root.join("child/selected.txt"), b"selected").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let before = list(&mut c, 1);
        let child = before
            .iter()
            .find(|r| r.entry.name == "selected.txt")
            .unwrap()
            .clone();
        c.select(
            1,
            SelectionCommand::One {
                row: child.id,
                toggle: false,
            },
        )
        .unwrap();
        let previous = c.entry(id).unwrap().file;
        let new = sample.0.join("renamed");
        fs::rename(&root, &new).unwrap();
        let bound = fm_platform_windows::locate(&new).unwrap();
        c.rebind_panel(1, &previous, &bound, &Cancel::default())
            .unwrap();
        let (_, _, _, anchor) = c
            .project(1, &ViewOptions::default(), Some(child.id), 0)
            .unwrap();
        let after = c.page(1, 0).unwrap();
        let selected = after.iter().find(|r| r.id == child.id).unwrap();
        assert!(selected.selected);
        assert_eq!(selected.entry.file.id, child.entry.file.id);
        assert_eq!(selected.entry.file.path, new.join("child/selected.txt"));
        assert_eq!(anchor, 1);
        c.refresh_queue(1).unwrap();
        while let Some((n, d)) = c.next_work(1).unwrap() {
            c.scan(n, &Cancel::default()).unwrap();
            c.finish_work(1, n, d, true).unwrap();
        }
        assert!(
            list(&mut c, 1)
                .iter()
                .any(|r| r.id == child.id && r.selected)
        );
        fs::rename(&new, &root).unwrap();
        c.rebind_panel(1, &bound, &previous, &Cancel::default())
            .unwrap();
        assert_eq!(c.entry(child.id).unwrap().file, child.entry.file);
        let stale = LocatedFile {
            id: FileId {
                volume: 0,
                object: 0,
            },
            path: root,
        };
        assert!(
            c.rebind_panel(1, &stale, &bound, &Cancel::default())
                .is_err()
        );
    }
    #[test]
    fn atomic_cancel_failure_and_empty_are_distinct() {
        let sample = Sample::new();
        let root = sample.root();
        fs::write(root.join("old.txt"), b"old").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let old = list(&mut c, 1)[0].id;
        fs::write(root.join("new.txt"), b"new").unwrap();
        let cancel = Cancel::default();
        c.scan_observed(id, &cancel, || cancel.cancel()).unwrap();
        assert_eq!(c.state(id).unwrap(), LoadState::Cancelled);
        assert_eq!(list(&mut c, 1).len(), 1);
        assert_eq!(list(&mut c, 1)[0].id, old);
        fs::rename(&root, sample.0.join("gone")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        assert!(matches!(c.state(id).unwrap(), LoadState::Failed(_)));
        assert_eq!(list(&mut c, 1).len(), 1);
        let empty = sample.0.join("empty");
        fs::create_dir(&empty).unwrap();
        let empty_id = c.open_panel(2, &empty).unwrap();
        assert_eq!(c.state(empty_id).unwrap(), LoadState::Unknown);
        c.scan(empty_id, &Cancel::default()).unwrap();
        assert_eq!(c.state(empty_id).unwrap(), LoadState::Empty);
        assert!(list(&mut c, 2).is_empty());
    }
    #[test]
    fn selection_summary_preserves_filtered_order_and_query_total() {
        let sample = Sample::new();
        let root = sample.root();
        for i in 0..48 {
            fs::write(root.join(format!("file-{i}.txt")), b"safe").unwrap();
        }
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let options = ViewOptions {
            filter: "file-1".into(),
            ..Default::default()
        };
        let (count, total, _, _) = c.project(1, &options, None, 0).unwrap();
        let before = c.page(1, 0).unwrap();
        assert_eq!(count, 11);
        c.select(
            1,
            SelectionCommand::Range {
                start: 2,
                end: 5,
                additive: false,
            },
        )
        .unwrap();
        let anchor = before[5].id;
        let (after_count, after_total, selected, index) =
            c.selection_summary(1, Some(anchor), 0, total).unwrap();
        assert_eq!(
            (after_count, after_total, selected, index),
            (count, total, 4, 5)
        );
        let after = c.page(1, 0).unwrap();
        assert_eq!(
            before.iter().map(|r| r.id).collect::<Vec<_>>(),
            after.iter().map(|r| r.id).collect::<Vec<_>>()
        );
        assert_eq!(after.iter().filter(|r| r.selected).count(), 4);
        // Reuse a paged query's total, which is distinct from visible page count.
        assert_eq!(
            c.selection_summary(1, None, 999, 9999).unwrap(),
            (count, 9999, 4, count - 1)
        );
    }
    #[test]
    fn entry_identity_hard_links_rename_replacement_and_anchor() {
        let sample = Sample::new();
        let root = sample.root();
        fs::write(root.join("a.txt"), b"A").unwrap();
        fs::hard_link(root.join("a.txt"), root.join("b.txt")).unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let rows = list(&mut c, 1);
        assert_eq!(rows[0].entry.file.id, rows[1].entry.file.id);
        assert_ne!(rows[0].id, rows[1].id);
        fs::write(root.join("unique.txt"), b"U").unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let unique = list(&mut c, 1)
            .into_iter()
            .find(|r| r.entry.name == "unique.txt")
            .unwrap();
        c.select(
            1,
            SelectionCommand::One {
                row: unique.id,
                toggle: false,
            },
        )
        .unwrap();
        fs::rename(root.join("unique.txt"), root.join("0-renamed.txt")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let (_, _, selected, anchor) = c
            .project(1, &ViewOptions::default(), Some(unique.id), 2)
            .unwrap();
        assert_eq!(selected, 1);
        assert_eq!(anchor, 0);
        assert_eq!(c.page(1, 0).unwrap()[0].id, unique.id);
        assert!(
            c.capture(1, None).unwrap()[0]
                .path
                .ends_with("0-renamed.txt")
        );
        fs::write(root.join("replacement.tmp"), b"X").unwrap();
        fs::remove_file(root.join("0-renamed.txt")).unwrap();
        fs::rename(root.join("replacement.tmp"), root.join("0-renamed.txt")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        assert_ne!(list(&mut c, 1)[0].id, unique.id);
        assert!(c.capture(1, None).unwrap().is_empty());
    }
    #[test]
    fn recursive_depth_parent_order_filter_and_panel_independence() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir_all(root.join("parent/child/grandchild")).unwrap();
        fs::write(root.join("parent/child/中文-match10.txt"), b"10").unwrap();
        fs::write(root.join("parent/child/中文-match2.txt"), b"2").unwrap();
        fs::write(root.join("parent/own.txt"), b"own").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        c.open_panel(2, &root).unwrap();
        expand(&mut c, 1, id, Expansion::Depth(2));
        let shallow = list(&mut c, 1);
        assert_eq!(
            shallow
                .iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            ["parent", "child", "own.txt"]
        );
        assert_eq!(list(&mut c, 2).len(), 1);
        expand(&mut c, 1, id, Expansion::All);
        let rows = list(&mut c, 1);
        assert_eq!(
            rows.iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            [
                "parent",
                "child",
                "grandchild",
                "中文-match2.txt",
                "中文-match10.txt",
                "own.txt"
            ]
        );
        assert_eq!(rows[3].depth, 2);
        assert_eq!(rows[5].depth, 1);
        let options = ViewOptions {
            filter: "match".into(),
            ..Default::default()
        };
        let (n, _, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!(n, 4);
        assert_eq!(
            c.page(1, 0)
                .unwrap()
                .iter()
                .map(|r| r.entry.name.as_str())
                .collect::<Vec<_>>(),
            ["parent", "child", "中文-match2.txt", "中文-match10.txt"]
        );
        let child = rows[1].id;
        let child_file = rows[3].id;
        c.enqueue_expansion(1, child, Expansion::Collapse).unwrap();
        let (_, _, _, anchor) = c
            .project(1, &ViewOptions::default(), Some(child_file), 3)
            .unwrap();
        assert_eq!(anchor, 1);
        assert_eq!(list(&mut c, 2).len(), 1);
    }
    #[test]
    fn full_data_sort_query_selection_and_page_bounds() {
        let sample = Sample::new();
        let root = sample.root();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        // 1100 catalog entries, deliberately inserted out of display order; no disk benchmark.
        let tx = c.db.transaction().unwrap();
        for n in (0..1100).rev() {
            let name = format!("中文-{n}.txt");
            tx.execute("INSERT INTO node(parent,path,base,name,key,kind,volume,object,dir,link,size,modified,state) VALUES(?,?,?,?,?,'txt',1,?,0,0,?,?,?)",params![id.0,raw(&root.join(&name)),raw(Path::new(&name)),name,name.to_lowercase(),n as i64,n as i64,n as i64,state_text(&LoadState::Unknown)]).unwrap();
        }
        tx.commit().unwrap();
        let options = ViewOptions {
            sort: SortKey::Size,
            descending: true,
            ..Default::default()
        };
        let (n, total, _, _) = c.project(1, &options, None, 0).unwrap();
        assert_eq!((n, total), (1100, 1100));
        let page = c.page(1, 1000).unwrap();
        assert_eq!(page.len(), 100);
        assert_eq!(page[0].entry.size, 99);
        c.select(1, SelectionCommand::All).unwrap();
        assert!(c.capture(1, None).unwrap_err().contains("no partial"));
        c.select(
            1,
            SelectionCommand::Range {
                start: 1095,
                end: 1099,
                additive: false,
            },
        )
        .unwrap();
        assert_eq!(c.capture(1, None).unwrap().len(), 5);
        let query = ViewOptions {
            query: Some("中文".into()),
            query_offset: 1000,
            ..Default::default()
        };
        let (n, total, _, _) = c.project(1, &query, None, 0).unwrap();
        assert_eq!((n, total), (100, 1100));
        assert_eq!(c.page(1, 0).unwrap()[0].entry.name, "中文-1000.txt");
        assert!(c.page(1, 0).unwrap().len() <= DIRECTORY_PAGE);
        assert!(c.cache_bytes().unwrap() < DIRECTORY_CACHE_BYTES);
    }
    #[test]
    fn original_utf16_path_round_trip() {
        #[cfg(windows)]
        {
            use std::{ffi::OsString, os::windows::ffi::OsStringExt};
            let p = PathBuf::from(OsString::from_wide(&[0x4e2d, 0xd800, 0x0061]));
            assert_eq!(path(raw(&p)), p);
        }
    }
    #[test]
    fn renamed_parent_preserves_descendant_identity_and_selection() {
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir_all(root.join("parent/child")).unwrap();
        fs::write(root.join("parent/child/leaf.txt"), b"leaf").unwrap();
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let before = list(&mut c, 1);
        let leaf = before[2].id;
        c.select(
            1,
            SelectionCommand::One {
                row: leaf,
                toggle: false,
            },
        )
        .unwrap();
        fs::rename(root.join("parent"), root.join("renamed")).unwrap();
        c.scan(id, &Cancel::default()).unwrap();
        let after = list(&mut c, 1);
        assert_eq!(
            before.iter().map(|r| r.id).collect::<Vec<_>>(),
            after.iter().map(|r| r.id).collect::<Vec<_>>()
        );
        assert!(after[2].entry.file.path.ends_with("renamed/child/leaf.txt"));
        assert_eq!(
            c.capture(1, None).unwrap()[0].path,
            after[2].entry.file.path
        );
    }
    #[cfg(windows)]
    #[test]
    fn real_junction_cycle_is_explicit_and_not_traversed() {
        use std::os::windows::process::CommandExt;
        let sample = Sample::new();
        let root = sample.root();
        fs::create_dir(root.join("parent")).unwrap();
        fs::write(root.join("parent/leaf.txt"), b"leaf").unwrap();
        let link = root.join("parent/cycle");
        assert!(link.starts_with(&root));
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(root.to_string_lossy().replace('/', "\\"))
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "junction sample creation: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut c = sample.catalog();
        let id = c.open_panel(1, &root).unwrap();
        expand(&mut c, 1, id, Expansion::All);
        let rows = list(&mut c, 1);
        assert_eq!(rows.len(), 3);
        let link = rows.iter().find(|r| r.entry.name == "cycle").unwrap();
        assert!(link.entry.is_link && link.entry.is_dir);
        assert!(matches!(link.state, LoadState::Partial(_)));
        assert!(c.issue_count(id).unwrap() > 0);
        assert!(c.details(link.id).unwrap().contains("cycle-safe"));
    }
}
