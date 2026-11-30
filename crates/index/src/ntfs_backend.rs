use fm_contracts::*;
use fm_platform_windows::ntfs::{Journal, Record, Volume};
use crate::guarded_sql::{Connection};
use rusqlite::{params};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Cursor {
    pub volume: Volume,
    pub journal_id: u64,
    pub next_usn: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Continuity {
    Continue,
    Rebuild(&'static str),
}
pub fn continuity(saved: &Cursor, volume: &Volume, journal: &Journal) -> Continuity {
    if saved.volume.guid != volume.guid || saved.volume.serial != volume.serial {
        return Continuity::Rebuild("卷身份已变化");
    }
    if saved.journal_id != journal.id {
        return Continuity::Rebuild("USN日志已替换");
    }
    if saved.next_usn < journal.first.max(journal.lowest_valid) || saved.next_usn > journal.next {
        return Continuity::Rebuild("USN日志区间失效或不连续");
    }
    Continuity::Continue
}
// Rollback-journal staging is disposable, never a recoverable committed index.
// A failed operation invalidates the entire stage, even if SQLite reports an
// apparently usable connection. Already emitted candidates still require the
// caller's normal-enumeration baseline; they are not proof of completeness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StageState { Collecting, Poisoned, Consumed }
pub struct Tree {
    db: Option<Connection>,
    capacity: std::sync::Arc<crate::capacity_runtime::Policy>,
    path: PathBuf,
    identity: LocatedFile,
    state: StageState,
}
impl Tree {
    pub fn create(cache: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let cache = cache.canonicalize().map_err(super::error)?;
        let path = cache.join(format!(
            "ntfs-stage-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(super::error)?;
        let identity = fm_platform_windows::locate(&path).map_err(super::error)?;
        let opened = crate::capacity_runtime::callers::open_planned_for_cache(&cache,&path,crate::capacity_runtime::Role::Mft).map_err(super::error)?;
        let db=opened.db;
        let settings=crate::capacity_runtime::bundled::MFT_SETTINGS_SCHEMA;
        let settings=if db.automatic_growth_ready(){settings.replace("PRAGMA max_page_count=65536;","")}else{settings.to_owned()};
        db.execute_batch(&settings).map_err(super::error)?;
        Ok(Self {
            db: Some(db),
            capacity: opened.policy,
            path,
            identity,
            state: StageState::Collecting,
        })
    }
    pub fn add(&mut self, records: &[Record]) -> Result<(), String> {
        if self.state != StageState::Collecting {
            return Err("MFT暂存已失效或已消费；必须丢弃并重新采集，不能继续发布".into());
        }
        self.state = StageState::Poisoned;
        let result = self.add_inner(records);
        if result.is_ok() { self.state = StageState::Collecting; }
        result
    }
    fn add_inner(&mut self, records: &[Record]) -> Result<(), String> {
        // Bound both record count and encoded payload. A later batch failure
        // poisons the whole stage; no committed prefix is a completeness proof.
        let mut start=0;
        while start<records.len() {
            let mut end=start;let mut bytes=0usize;
            while end<records.len()&&end-start<128 {
                let n=super::raw(Path::new(&records[end].name)).len().checked_add(32).ok_or("MFT名称长度溢出")?;
                if n>2*1024*1024{return Err("单个MFT记录超过安全写入批次；未截断".into());}
                if bytes.checked_add(n).ok_or("MFT批次长度溢出")?>2*1024*1024{break;}
                bytes+=n;end+=1;
            }
            let mut old_bytes=0u64;
            for r in &records[start..end] {
                let old:u64=self.db.as_ref().unwrap().query_row("SELECT COALESCE((SELECT length(name)+32 FROM node WHERE id=?),0)",[r.file as i64],|r|r.get(0)).map_err(stage_sql_error)?;
                old_bytes=old_bytes.checked_add(old).ok_or("MFT旧数据长度溢出")?;
            }
            let _work=self.capacity.scope_work(crate::capacity_runtime::Work::Mft{encoded:crate::capacity_space::known_schema::EncodedWork{rows:(end-start) as u64,new_bytes:bytes as u64,old_bytes},resolving:false}).map_err(super::error)?;
            let tx=self.db.as_mut().unwrap().transaction().map_err(stage_sql_error)?;
            for r in &records[start..end] {
                tx.execute("INSERT INTO node VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET parent=excluded.parent,name=excluded.name,attrs=excluded.attrs",params![r.file as i64,r.parent as i64,super::raw(Path::new(&r.name)),r.attributes]).map_err(stage_sql_error)?;
            }
            tx.commit().map_err(stage_sql_error)?;start=end;
        }
        Ok(())
    }

    pub fn hydrate(
        &mut self,
        root: &LocatedFile,
        exclude: &Path,
        cancel: &Cancel,
        emit: impl FnMut(Entry) -> Result<(), String>,
    ) -> Result<usize, String> {
        if self.state != StageState::Collecting {
            return Err("MFT暂存已失效或已消费；不能解析或重复发布".into());
        }
        self.state = StageState::Poisoned;
        let result = self.hydrate_inner(root, exclude, cancel, emit);
        if result.is_ok() { self.state = StageState::Consumed; }
        result
    }
    fn hydrate_inner(
        &mut self,
        root: &LocatedFile,
        exclude: &Path,
        cancel: &Cancel,
        mut emit: impl FnMut(Entry) -> Result<(), String>,
    ) -> Result<usize, String> {
        fm_platform_windows::verify(root).map_err(super::error)?;
        self.db
            .as_ref()
            .unwrap()
            .execute(
                "INSERT INTO resolved VALUES(?,?,1)",
                params![root.id.object as i64, super::raw(&root.path)],
            )
            .map_err(super::error)?;
        let mut count = 0;
        loop {
            if cancel.is_cancelled() {
                return Err("MFT初建已取消，未宣称完整".into());
            }
            let pending = {
                let db = self.db.as_ref().unwrap();
                let mut q=db.prepare("SELECT n.id,r.path,n.name,n.attrs FROM node n JOIN resolved r ON n.parent=r.id AND r.traverse=1 LEFT JOIN resolved done ON done.id=n.id WHERE done.id IS NULL LIMIT 64").map_err(super::error)?;
                let x = q
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, Vec<u8>>(1)?,
                            r.get::<_, Vec<u8>>(2)?,
                            r.get::<_, u32>(3)?,
                        ))
                    })
                    .map_err(super::error)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(super::error)?;
                x
            };
            if pending.is_empty() {
                break;
            }
            let mut prepared=Vec::with_capacity(pending.len());
            for (id, parent, name, attrs) in pending {
                let path = decode(&parent)?.join(decode(&name)?);
                #[cfg(windows)]
                {
                    use std::os::windows::ffi::OsStrExt;
                    if path.as_os_str().encode_wide().count() > 32767 {
                        return Err("MFT路径超过Windows边界，枚举回退且不截断".into());
                    }
                }
                let excluded = path_key(&path) == path_key(exclude)
                    || path_key(&path).starts_with(&(path_key(exclude) + "005c"));
                let traverse = !excluded && attrs & 0x10 != 0 && attrs & 0x400 == 0;
                if excluded {
                    prepared.push((id,path,traverse,None));
                    continue;
                }
                let entry = fm_platform_windows::inspect(&path).map_err(super::error)?;
                if entry.file.id.volume != root.id.volume || entry.file.id.object != id as u64 {
                    return Err("MFT候选实际身份已变化，枚举回退".into());
                }
                // MFT names contain no size/mtime. Only actual handle metadata is published.
                prepared.push((id,path,traverse,Some(entry)));
            }
            {
                let bytes=prepared.iter().try_fold(0u64,|a,(_,path,_,_)|a.checked_add(super::raw(path).len() as u64+16).ok_or("MFT解析批次长度溢出"))?;
                let _work=self.capacity.scope_work(crate::capacity_runtime::Work::Mft{encoded:crate::capacity_space::known_schema::EncodedWork{rows:prepared.len() as u64,new_bytes:bytes,old_bytes:0},resolving:true}).map_err(super::error)?;
                let tx=self.db.as_mut().unwrap().transaction().map_err(stage_sql_error)?;
                for (id,path,traverse,_) in &prepared {
                    tx.execute("INSERT INTO resolved VALUES(?,?,?)",params![id,super::raw(path),traverse]).map_err(stage_sql_error)?;
                }
                tx.commit().map_err(stage_sql_error)?;
            }
            // Never hold the process SQL gate across filesystem reads or channel
            // publication: the receiving index actor also needs the same gate.
            for (_,_,_,entry) in prepared {
                if let Some(entry)=entry {emit(entry)?;count+=1;}
            }
        }
        fm_platform_windows::verify(root).map_err(super::error)?;
        Ok(count)
    }
}
fn stage_sql_error(error:rusqlite::Error)->String {
    let code=match &error {rusqlite::Error::SqliteFailure(native,_)=>Some(native.extended_code),_=>None};
    format!("MFT SQL错误 [sqlite={code:?}]：{error}")
}
fn decode(bytes: &[u8]) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if bytes.len() % 2 != 0 {
            return Err("MFT路径UTF16损坏".into());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )))
    }
    #[cfg(not(windows))]
    {
        Ok(PathBuf::from(
            String::from_utf8(bytes.to_vec()).map_err(super::error)?,
        ))
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        drop(self.db.take());
        // Exact file only; another identity or replacement is preserved.
        if fm_platform_windows::verify(&self.identity).is_ok() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
#[cfg(windows)]
pub fn bootstrap(
    root: &LocatedFile,
    cache: &Path,
    cancel: &Cancel,
    mut emit: impl FnMut(Entry) -> Result<(), String>,
) -> Result<Cursor, String> {
    let reader = fm_platform_windows::ntfs::Reader::open(&root.path).map_err(super::error)?;
    if reader.volume.serial != root.id.volume as u64 {
        return Err("卷序号与根身份不同，普通枚举".into());
    }
    let journal = reader.journal().map_err(super::error)?;
    let mut tree = Tree::create(cache)?;
    let mut next = 0;
    loop {
        if cancel.is_cancelled() {
            return Err("MFT初建取消".into());
        }
        match reader.enumerate(next, i64::MAX).map_err(super::error)? {
            None => break,
            Some(batch) => {
                if batch.records.is_empty() {
                    break;
                }
                next = batch.next;
                tree.add(&batch.records)?;
            }
        }
    }
    tree.hydrate(root, cache, cancel, |e| emit(e))?;
    let now = reader.journal().map_err(super::error)?;
    let cursor = Cursor {
        volume: reader.volume.clone(),
        journal_id: journal.id,
        next_usn: journal.next,
    };
    if continuity(&cursor, &reader.volume, &now) != Continuity::Continue {
        return Err("MFT初建期间日志失效，普通枚举回退".into());
    }
    Ok(cursor)
}
#[cfg(windows)]
pub fn changes(
    root: &LocatedFile,
    saved: &Cursor,
    cancel: &Cancel,
) -> Result<(Cursor, Vec<Record>), String> {
    let _read = file_reads().enter(&root.path, false, cancel)?;
    fm_platform_windows::verify(root).map_err(super::error)?;
    let reader = fm_platform_windows::ntfs::Reader::open(&root.path).map_err(super::error)?;
    let journal = reader.journal().map_err(super::error)?;
    if let Continuity::Rebuild(reason) = continuity(saved, &reader.volume, &journal) {
        return Err(reason.into());
    }
    let mut next = saved.next_usn;
    let mut records = Vec::new();
    while next < journal.next {
        if cancel.is_cancelled() {
            return Err("USN读取已取消".into());
        }
        let batch = reader.changes(next, journal.id).map_err(super::error)?;
        if batch.next as i64 <= next {
            return Err("USN游标未前进，需重新同步".into());
        }
        for record in batch.records {
            if record.usn < next {
                return Err("USN记录倒退，需重新同步".into());
            }
            if record.usn < journal.next {
                if records.len() >= 4096 {
                    return Err("USN本轮超过4096项预算，重新枚举而非截断".into());
                }
                records.push(record);
            }
        }
        next = (batch.next as i64).min(journal.next);
    }
    let current = reader.journal().map_err(super::error)?;
    let target = Cursor {
        volume: reader.volume.clone(),
        journal_id: journal.id,
        next_usn: journal.next,
    };
    if continuity(&target, &reader.volume, &current) != Continuity::Continue {
        return Err("USN读取期间日志失效".into());
    }
    fm_platform_windows::verify(root).map_err(super::error)?;
    Ok((target, records))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn continuity_checks_guid_serial_journal_lowest_valid_and_future_cursor() {
        let volume = Volume {
            mount: "E:\\".into(),
            guid: "volume-A".into(),
            serial: 1,
            filesystem: "NTFS".into(),
        };
        let j = Journal {
            id: 2,
            first: 10,
            next: 50,
            lowest_valid: 20,
        };
        let mut c = Cursor {
            volume: volume.clone(),
            journal_id: 2,
            next_usn: 20,
        };
        assert_eq!(continuity(&c, &volume, &j), Continuity::Continue);
        c.next_usn = 19;
        assert!(matches!(
            continuity(&c, &volume, &j),
            Continuity::Rebuild(_)
        ));
        c.next_usn = 51;
        assert!(matches!(
            continuity(&c, &volume, &j),
            Continuity::Rebuild(_)
        ));
        c.next_usn = 30;
        c.journal_id = 3;
        assert!(matches!(
            continuity(&c, &volume, &j),
            Continuity::Rebuild(_)
        ));
        c.journal_id = 2;
        c.volume.guid = "replacement".into();
        assert!(matches!(
            continuity(&c, &volume, &j),
            Continuity::Rebuild(_)
        ));
        c.volume.guid = volume.guid.clone();
        c.volume.serial = 9;
        assert!(matches!(
            continuity(&c, &volume, &j),
            Continuity::Rebuild(_)
        ));
    }
    #[test]
    #[ignore="real Windows MFT fixture; includes terminal FULL; run alone in a fresh process"]
    fn scoped_tree_hydrates_real_metadata_and_excludes_cycles_and_foreign_branches() {
        let f = std::env::temp_dir().join(format!("fm-m12-tree-{}", std::process::id()));
        std::fs::create_dir_all(f.join("root/nested")).unwrap();
        std::fs::create_dir_all(f.join("cache")).unwrap();
        std::fs::write(f.join("root/nested/中文.txt"), b"real bytes").unwrap();
        let root = fm_platform_windows::locate(&f.join("root")).unwrap();
        let dir = fm_platform_windows::inspect(&f.join("root/nested")).unwrap();
        let file = fm_platform_windows::inspect(&f.join("root/nested/中文.txt")).unwrap();
        let rec = |id, parent, name, attrs| Record {
            file: id,
            parent,
            usn: 1,
            timestamp: 0,
            reason: 0,
            attributes: attrs,
            name,
        };
        let mut t = Tree::create(&f.join("cache")).unwrap();
        t.add(&[
            rec(dir.file.id.object, root.id.object, "nested".into(), 0x10),
            rec(
                file.file.id.object,
                dir.file.id.object,
                "中文.txt".into(),
                0,
            ),
            rec(77, 78, "cycle-a".into(), 0x10),
            rec(78, 77, "cycle-b".into(), 0x10),
            rec(79, 80, "foreign".into(), 0),
        ])
        .unwrap();
        let mut found = Vec::new();
        assert_eq!(
            t.hydrate(&root, &f.join("cache"), &Cancel::default(), |e| {
                found.push(e);
                Ok(())
            })
            .unwrap(),
            2
        );
        assert!(found.iter().any(|e| e.file == file.file && e.size == 10));
        assert_eq!(t.state, StageState::Consumed);
        assert!(t.add(&[]).is_err());
        assert!(t.hydrate(&root, &f.join("cache"), &Cancel::default(), |_| {
            panic!("consumed stage must never publish again")
        }).is_err());
        drop(t);
        // Failure after metadata inspection must poison the stage permanently.
        let mut failed = Tree::create(&f.join("cache")).unwrap();
        failed.add(&[rec(dir.file.id.object, root.id.object, "nested".into(), 0x10)]).unwrap();
        assert!(failed.hydrate(&root, &f.join("cache"), &Cancel::default(), |_| {
            Err("injected publication failure".into())
        }).is_err());
        assert_eq!(failed.state, StageState::Poisoned);
        assert!(failed.add(&[]).is_err());
        assert!(failed.hydrate(&root, &f.join("cache"), &Cancel::default(), |_| {
            panic!("failed stage must never publish again")
        }).is_err());
        drop(failed);
        // An actual staging SQL failure must never permit stage reuse.
        let mut full = Tree::create(&f.join("cache")).unwrap();
        let fault="PRAGMA max_page_count=16; CREATE TRIGGER fill_stage BEFORE INSERT ON node BEGIN INSERT INTO resolved VALUES(999,zeroblob(1048576),0); END;";
        // Test-only fault installation, never an unregistered production script.
        full.capacity.register_schema_script(fault,&[]).unwrap();
        full.db.as_ref().unwrap().execute_batch(fault).unwrap();
        let full_error=full.add(&[rec(77, root.id.object, "owned".into(), 0)]).unwrap_err();
        assert!(full_error.contains("[sqlite=Some(13)]"),"expected actual SQLITE_FULL: {full_error}");
        assert_eq!(full.state, StageState::Poisoned);
        assert!(full.add(&[]).is_err());
        drop(full);
        for child in std::fs::read_dir(f.join("cache")).unwrap(){
            let child=child.unwrap();assert_eq!(child.file_name(),"sqlite-owned-temp");
            assert!(std::fs::read_dir(child.path()).unwrap().next().is_none());
        }
        let resolved = f.canonicalize().unwrap();
        assert!(
            resolved.starts_with(std::env::temp_dir().canonicalize().unwrap())
                && resolved
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("fm-m12-tree-")
        );
        std::fs::remove_dir_all(resolved).unwrap();
    }
}
