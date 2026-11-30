//! Read-only, bounded diagnostics for the current catalog projection.
use super::*;

impl Catalog {
    pub fn diagnostics(&self, panel: u64, root: RowId) -> Result<DirectoryDiagnostics> {
        const LIMIT: usize = 64;
        let scope = self.entry(root)?.file.path;
        let (files, folders) = self.db.query_row(
            "SELECT coalesce(sum(n.dir=0),0),coalesce(sum(n.dir=1),0) FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=?",
            [panel as i64], |row| Ok((row.get(0)?, row.get(1)?)),
        ).map_err(err)?;
        let metadata = self.metadata_status(panel)?;
        let scope_sql = "WITH RECURSIVE scope(id) AS(VALUES(?1) UNION ALL SELECT n.id FROM node n JOIN scope s ON n.parent=s.id)";
        let enumeration_failures: usize = self.db.query_row(
            &format!("{scope_sql} SELECT (SELECT count(*) FROM issue WHERE parent IN(SELECT id FROM scope))+(SELECT count(*) FROM node WHERE id IN(SELECT id FROM scope) AND (json_type(state,'$.Failed') IS NOT NULL OR json_type(state,'$.Partial') IS NOT NULL))"),
            [root.0], |row| row.get(0),
        ).map_err(err)?;
        let mut problems = Vec::new();
        let mut query = self.db.prepare(
            "SELECT n.path,json_extract(n.details,'$.verification.Failed') FROM visible v JOIN node n ON n.id=v.node WHERE v.panel=? AND json_type(n.details,'$.verification.Failed') IS NOT NULL ORDER BY v.seq LIMIT 65",
        ).map_err(err)?;
        let rows = query.query_map([panel as i64], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
        }).map_err(err)?;
        for row in rows {
            let (bytes, reason) = row.map_err(err)?;
            problems.push(DirectoryProblem { path: path(bytes), kind: DirectoryProblemKind::Metadata, reason });
        }
        drop(query);
        if problems.len() <= LIMIT {
            let mut query = self.db.prepare(&format!(
                "{scope_sql} SELECT n.path,coalesce(json_extract(n.state,'$.Failed'),json_extract(n.state,'$.Partial')) FROM node n WHERE n.id IN(SELECT id FROM scope) AND (json_type(n.state,'$.Failed') IS NOT NULL OR json_type(n.state,'$.Partial') IS NOT NULL) ORDER BY n.id LIMIT 65"
            )).map_err(err)?;
            let rows = query.query_map([root.0], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))).map_err(err)?;
            for row in rows {
                let (bytes, reason) = row.map_err(err)?;
                problems.push(DirectoryProblem { path: path(bytes), kind: DirectoryProblemKind::Enumeration, reason });
                if problems.len() > LIMIT { break; }
            }
        }
        if problems.len() <= LIMIT {
            let mut query = self.db.prepare(&format!(
                "{scope_sql} SELECT n.path,i.name,i.message FROM issue i JOIN node n ON n.id=i.parent WHERE i.parent IN(SELECT id FROM scope) ORDER BY i.parent,i.name LIMIT 65"
            )).map_err(err)?;
            let rows = query.query_map([root.0], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, String>(2)?))).map_err(err)?;
            for row in rows {
                let (bytes, name, reason) = row.map_err(err)?;
                let parent = path(bytes);
                let target = name.map_or_else(|| parent.clone(), |name| parent.join(name));
                problems.push(DirectoryProblem { path: target, kind: DirectoryProblemKind::Enumeration, reason });
                if problems.len() > LIMIT { break; }
            }
        }
        let truncated = metadata.failed.saturating_add(enumeration_failures) > problems.len() || problems.len() > LIMIT;
        problems.truncate(LIMIT);
        Ok(DirectoryDiagnostics { scope, files, folders, metadata, enumeration_failures, problems, truncated })
    }
}

// A single gated event records consecutive apply phases. Clock and JSON work
// are absent without directory timing; the event write itself is excluded.
pub(super) struct ScanApplyTiming(Option<ScanApplyClock>);
struct ScanApplyClock {
    path:PathBuf,started:std::time::Instant,boundary:std::time::Instant,
    phases:[Option<f64>;16],complete:bool,membership_noop:Option<bool>,
}
impl ScanApplyTiming {
    pub(super) fn new(path:&Path)->Self {
        Self(fm_contracts::directory_timing::enabled().then(||{
            let now=std::time::Instant::now();
            ScanApplyClock{path:path.to_owned(),started:now,boundary:now,phases:[None;16],complete:false,membership_noop:None}
        }))
    }
    pub(super) fn mark(&mut self,slot:usize) {
        if let Some(clock)=self.0.as_mut() {
            let now=std::time::Instant::now();clock.phases[slot]=Some(now.duration_since(clock.boundary).as_secs_f64()*1000.);clock.boundary=now;
        }
    }
    pub(super) fn membership_noop(&mut self,value:bool) {if let Some(clock)=self.0.as_mut(){clock.membership_noop=Some(value);}}
    pub(super) fn complete(&mut self,complete:bool) {if let Some(clock)=self.0.as_mut(){clock.complete=complete;}}
}
impl Drop for ScanApplyTiming {
    fn drop(&mut self) {
        if let Some(clock)=self.0.take() {
            let values=clock.phases;
            fm_contracts::directory_timing::emit("catalog_scan_apply_steps",&clock.path,
                serde_json::json!({"complete":clock.complete,"membership_noop":clock.membership_noop,"clock":"monotonic_wall",
                    "validate_ms":values[0],"attach_ms":values[1],"copy_ms":values[2],
                    "retain_metadata_ms":values[3],"compare_ms":values[4],"replace_ms":values[5],
                    "rename_files_ms":values[6],"rename_directories_ms":values[7],"upsert_ms":values[8],
                    "missing_ms":values[9],"issues_ms":values[10],"state_ms":values[11],
                    "audit_and_cancel_ms":values[12],"cleanup_ms":values[13],"commit_ms":values[14],
                    "detach_ms":values[15],"total_ms":clock.started.elapsed().as_secs_f64()*1000.}));
        }
    }
}
