//! Read-only live projection of the application's explicit tag catalog.
//! No filesystem scan, index-row rewrite, tag writer or implicit user-data lookup.
use fm_contracts::ViewOptions;
use crate::guarded_sql::{Connection};
use rusqlite::{OpenFlags};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub(crate) const ENV: &str = "FM_TAG_DATA_ROOT";
const APP_ID: i64 = 0x464d5447;
const VIEW: &str = "CREATE TEMP VIEW fm_tag_sort AS
 SELECT file_key,group_concat(name,char(31)) AS sort_key FROM
 (SELECT a.file_key,t.name FROM fm_tag_catalog.assignment a
  JOIN fm_tag_catalog.tag t ON t.id=a.tag_id ORDER BY a.file_key,t.position,t.id)
 GROUP BY file_key";
pub(crate) fn used(options: &ViewOptions) -> bool {
    match options.search.as_ref() {
        Some(s) => s.sort == "tags" || s.ranking.secondary_sort.as_deref() == Some("tags"),
        None => options.sort == fm_contracts::SortKey::Tags,
    }
}
fn tag_key(identity: &str) -> Option<String> {
    let (volume, object) = identity.split_once(':')?;
    Some(format!(
        "{:016x}:{:016x}",
        volume.parse::<u64>().ok()?,
        object.parse::<u64>().ok()?
    ))
}
fn compare(a: &str, b: &str) -> Ordering {
    let mut a = a.split('\u{1f}').filter(|s| !s.is_empty());
    let mut b = b.split('\u{1f}').filter(|s| !s.is_empty());
    loop {
        match (a.next(), b.next()) {
            (Some(a), Some(b)) => {
                let order = fm_directory::catalog::natural(a, b);
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => return Ordering::Equal,
        }
    }
}
pub(crate) fn install(db: &Connection) -> Result<(), String> {
    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS fm_tag_sort(file_key TEXT PRIMARY KEY,sort_key TEXT NOT NULL)").map_err(|e|e.to_string())?;
    db.create_collation("FM_TAGS", compare)
        .map_err(|e| e.to_string())?;
    db.create_scalar_function(
        "fm_tag_key",
        1,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(tag_key(&ctx.get::<String>(0)?)),
    )
    .map_err(|e| e.to_string())
}
fn uri(path: &Path) -> Result<String, String> {
    let text = path.to_str().ok_or("标签仓库路径无法编码为 SQLite URI")?;
    let text = text
        .strip_prefix(r"\\?\")
        .unwrap_or(text)
        .replace('\\', "/");
    let mut result = String::from("file:");
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/:._-~".contains(&byte) {
            result.push(byte as char);
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result.push_str("?mode=ro");
    Ok(result)
}
pub(crate) struct Catalog {
    path: Option<PathBuf>,
    attached: bool,
    last: Instant,
    observed: Option<Result<u64, String>>,
}
impl Default for Catalog {
    fn default() -> Self {
        Self::new(None)
    }
}
impl Catalog {
    pub(crate) fn new(root: Option<PathBuf>) -> Self {
        Self {
            path: root.map(|r| r.join("metadata-v1/tags.sqlite3")),
            attached: false,
            last: Instant::now() - Duration::from_secs(1),
            observed: None,
        }
    }
    pub(crate) fn poll(&mut self, db: &Connection) -> bool {
        if self.last.elapsed() < Duration::from_millis(250) {
            return false;
        }
        self.last = Instant::now();
        let next = self.current(db);
        let changed = self.observed.as_ref() != Some(&next);
        self.observed = Some(next);
        changed
    }
    pub(crate) fn current(&mut self, db: &Connection) -> Result<u64, String> {
        let path = self.path.as_ref().ok_or("标签排序未绑定应用标签仓库")?;
        if !self.attached {
            let meta = match std::fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
                Err(e) => return Err(format!("标签仓库不可读：{e}")),
            };
            if !meta.is_file() || meta.file_type().is_symlink() {
                return Err("标签仓库必须是已知普通文件".into());
            }
            let cache = db.path().and_then(|p|Path::new(p).parent()).ok_or("私密内存索引不附加磁盘标签库")?;
            let check = crate::capacity_runtime::callers::open_for_cache(cache,path,crate::capacity_runtime::Role::ReadOnlyCatalog)
                .map_err(|e| e.to_string())?;
            check
                .busy_timeout(Duration::from_millis(250))
                .map_err(|e| e.to_string())?;
            let app: i64 = check
                .pragma_query_value(None, "application_id", |r| r.get(0))
                .map_err(|e| e.to_string())?;
            let version: i64 = check
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if app != APP_ID || version != 1 {
                return Err("未知标签仓库；未导入、迁移或重置".into());
            }
            check.prepare("SELECT s.revision,a.file_key,t.name,t.position,t.id FROM state s,assignment a JOIN tag t ON t.id=a.tag_id LIMIT 0").map_err(|e|e.to_string())?;
            let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
            db.attach_readonly_uri(&uri(&path)?, "fm_tag_catalog")
                .map_err(|e| format!("只读标签投影连接失败：{e}"))?;
            if let Err(e) = db.execute_batch(&format!("DROP TABLE temp.fm_tag_sort;{VIEW}")) {
                if !db.must_close() {
                    db.detach("fm_tag_catalog").map_err(|e|e.to_string())?;
                    db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS fm_tag_sort(file_key TEXT PRIMARY KEY,sort_key TEXT NOT NULL)").map_err(|e|e.to_string())?;
                }
                return Err(e.to_string());
            }
            self.attached = true;
        }
        db.query_row(
            "SELECT revision FROM fm_tag_catalog.state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
    }
}
#[cfg(test)]
pub(crate) mod tests;
