//! Host-neutral tag state and command mapping. No widget, global profile lookup,
//! file access on the caller thread, or automatic desktop admission is installed.
//! Hosts bind on real context transitions, then poll on their existing event loop.
use crate::{context_menu as menu, tag_commands as commands, tag_metadata as metadata, tag_search};
use fm_contracts::{FileId, LocatedFile, context_menu::MenuCommand};
use std::{collections::HashSet, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub command: commands::Context,
    pub query_generation: u64,
}
#[derive(Clone, Debug)]
pub struct Selection {
    pub revision: u64,
    pub files: Vec<LocatedFile>,
    pub items: Vec<(FileId, Vec<metadata::Tag>)>,
}
impl Selection {
    /// Common, mixed and absent checks share one actual per-identity projection.
    pub fn assigned_count(&self, tag: i64) -> usize {
        self.items.iter().filter(|(_, tags)| tags.iter().any(|t| t.id == tag)).count()
    }
}
/// Read-only, identity-keyed labels for an already admitted directory page.
/// This projection never captures selection or grants mutation authority.
#[derive(Clone, Debug)]
pub struct RowProjection {
    pub revision: u64,
    pub items: Vec<(FileId, Vec<metadata::Tag>)>,
}
#[derive(Clone, Copy)]
enum Kind { Catalog, Projection, Rows, Mutation, Search, Revision }

pub struct Controller {
    service: commands::Service,
    context: Option<Context>,
    captured: Vec<LocatedFile>,
    pending: Option<(Kind, commands::Pending)>,
    catalog: Option<metadata::Snapshot>,
    selection: Option<Selection>,
    row_ids: Vec<FileId>,
    rows: Option<RowProjection>,
    results: Option<tag_search::Page>,
    error: Option<String>,
}
impl Controller {
    pub fn start(explicit_data_root: PathBuf) -> Result<Self, String> {
        Ok(Self { service: commands::Service::start(explicit_data_root)?, context: None,
            captured: Vec::new(), pending: None, catalog: None, selection: None, row_ids: Vec::new(), rows: None, results: None, error: None })
    }
    pub fn catalog(&self) -> Option<&metadata::Snapshot> { self.catalog.as_ref() }
    pub fn selection(&self) -> Option<&Selection> { self.selection.as_ref() }
    pub fn rows(&self) -> Option<&RowProjection> { self.rows.as_ref() }
    pub fn project_rows(&mut self, identities: Vec<FileId>) -> Result<(), String> {
        if identities.is_empty() || identities.len() > metadata::FILE_BATCH_LIMIT
            || identities.iter().copied().collect::<HashSet<_>>().len() != identities.len() {
            return Err("Invalid bounded tag row projection".into());
        }
        let revision = self.catalog.as_ref().ok_or("Load tag catalog first")?.revision;
        self.submit(Kind::Rows, revision, commands::Command::TagsFor { identities: identities.clone() })?;
        self.row_ids = identities;
        self.rows = None;
        Ok(())
    }
    pub fn results(&self) -> Option<&tag_search::Page> { self.results.as_ref() }
    pub fn error(&self) -> Option<&str> { self.error.as_deref() }
    pub fn busy(&self) -> bool { self.pending.is_some() }
    /// Read-only revision/row probes may be preempted by a user command.
    pub fn blocking(&self) -> bool {
        self.pending.as_ref().is_some_and(|(kind, _)| !matches!(kind, Kind::Revision | Kind::Rows))
    }
    pub fn bind(&mut self, current: Option<Context>) -> Result<(), String> {
        if self.context != current {
            // Also cancels when only the query generation changed, which is not
            // otherwise part of the lower-level command context.
            self.service.bind(None)?;
            self.pending = None;
            self.captured.clear();
            self.catalog = None; self.selection = None; self.results = None; self.rows = None; self.row_ids.clear(); self.error = None;
            self.context = None;
            self.service.bind(current.map(|c| c.command))?;
            self.context = current;
        }
        Ok(())
    }
    fn submit(&mut self, kind: Kind, revision: u64, command: commands::Command) -> Result<(), String> {
        if !matches!(kind, Kind::Revision) && matches!(self.pending.as_ref(), Some((Kind::Revision | Kind::Rows, _))) {
            // Dropping Pending cancels this read only; never cancel another mutation.
            self.pending = None;
        }
        if self.busy() { return Err("Tag workflow busy".into()); }
        let context = self.context.ok_or("No current tag owner")?;
        let pending = self.service.submit(context.command, revision, command)?;
        self.pending = Some((kind, pending)); self.error = None;
        Ok(())
    }
    /// Cheap cross-window synchronization; retain a current projection when unchanged.
    pub fn check_revision(&mut self) -> Result<(), String> {
        self.submit(Kind::Revision, 0, commands::Command::Revision)
    }
    pub fn refresh(&mut self) -> Result<(), String> {
        self.submit(Kind::Catalog, 0, commands::Command::Snapshot)
    }
    /// The caller captures the selected identities via its existing directory
    /// actor, then supplies a newly recomputed live menu context. The menu must
    /// explicitly opt in only after a real tag editor host is connected.
    pub fn capture_selection(&mut self, model: &menu::MenuModel, current: menu::Context,
        files: Vec<LocatedFile>) -> Result<(), String> {
        let context = self.context.ok_or("No current tag owner")?;
        let b = current.binding; let c = context.command;
        if b.owner != c.owner || b.ticket != c.ticket || b.revision != c.view_revision
            || b.selection_epoch != c.selection_epoch || b.query_generation != context.query_generation
        { return Err("Stale tag selection context".into()); }
        model.admit(MenuCommand::Tags, current, menu::ShellBridge::default(), true)
            .map_err(|e| format!("Tag selection unavailable: {e:?}"))?;
        if files.len() != current.selected { return Err("Invalid captured tag selection".into()); }
        let revision = self.catalog.as_ref().ok_or("Load tag catalog first")?.revision;
        self.capture_result_selection(revision, files)
    }
    /// The host validates the revision and exact entries in its active tag result page.
    /// Assignment still reopens and verifies each captured identity on the worker.
    pub fn capture_result_selection(&mut self, revision: u64, files: Vec<LocatedFile>) -> Result<(), String> {
        self.validate_result_files(revision, &files)?;
        self.submit(Kind::Projection, revision, commands::Command::TagsFor {
            identities: files.iter().map(|f| f.id).collect() })?;
        self.captured = files;
        self.selection = None;
        Ok(())
    }
    fn validate_result_files(&self, revision: u64, files: &[LocatedFile]) -> Result<(), String> {
        let mut identities = HashSet::new();
        if self.catalog.as_ref().map(|snapshot| snapshot.revision) != Some(revision)
            || files.is_empty() || files.len() > metadata::FILE_BATCH_LIMIT
            || files.iter().any(|f| !f.path.is_absolute() || !identities.insert(f.id))
        { return Err("Invalid captured tag selection".into()); }
        Ok(())
    }
    pub fn clear_selection(&mut self) {
        if matches!(&self.pending, Some((Kind::Projection, _))) { self.pending = None; }
        self.captured.clear();
        self.selection = None;
    }
    pub fn assign_result_tag(&mut self, revision: u64, files: Vec<LocatedFile>,
        from: Option<i64>, to: i64) -> Result<(), String> {
        self.validate_result_files(revision, &files)?;
        let mode = from.map_or(metadata::Assignment::Add, metadata::Assignment::MoveFrom);
        self.submit(Kind::Mutation, revision, commands::Command::Assign { files, ids: vec![to], mode })
    }
    /// Definitions use the same durable commands as assignments. A successful
    /// write reloads the catalog and captured selection before enabling another.
    pub fn edit_catalog(&mut self, command: commands::Command) -> Result<(), String> {
        if !matches!(command, commands::Command::Create { .. } | commands::Command::Update { .. }
            | commands::Command::Delete { .. } | commands::Command::Reorder { .. }
            | commands::Command::SaveDefinition { .. } | commands::Command::SaveType { .. }
            | commands::Command::MoveTags { .. } | commands::Command::DeleteTags { .. }
            | commands::Command::RestoreDeletedTags { .. })
        { return Err("Not a tag catalog command".into()); }
        let revision = self.catalog.as_ref().ok_or("Load tag catalog first")?.revision;
        self.submit(Kind::Mutation, revision, command)
    }
    pub fn assign(&mut self, ids: Vec<i64>, mode: metadata::Assignment) -> Result<(), String> {
        let selection = self.selection.as_ref().ok_or("Load current tag selection first")?;
        let catalog = self.catalog.as_ref().ok_or("Load tag catalog first")?;
        if selection.revision != catalog.revision { return Err("Stale tag projection; refresh".into()); }
        let files = selection.files.clone();
        self.submit(Kind::Mutation, catalog.revision, commands::Command::Assign { files, ids, mode })
    }
    pub fn search(&mut self, request: tag_search::Request) -> Result<(), String> {
        let catalog = self.catalog.as_ref().ok_or("Load tag catalog first")?;
        if !catalog.contains_scope(request.scope) { return Err("Unknown tag or type".into()); }
        self.submit(Kind::Search, catalog.revision, commands::Command::Search { request })?;
        self.results = None;
        Ok(())
    }
    /// Feed only verified same-identity operation receipts. This does not infer
    /// tags for replacements, cross-volume copies, or unobserved path aliases.
    pub fn observe_locations(&mut self, files: Vec<LocatedFile>) -> Result<(), String> {
        let revision = self.catalog.as_ref().ok_or("Load tag catalog first")?.revision;
        self.submit(Kind::Mutation, revision, commands::Command::Observe { files })
    }
    /// Returns whether one completion was processed. Never blocks. Errors leave
    /// no stale actionable projection and remain visible until refresh/retry.
    pub fn poll(&mut self, current: Option<Context>) -> Result<bool, String> {
        self.bind(current)?;
        let Some((kind, pending)) = self.pending.as_mut() else { return Ok(false); };
        let kind = *kind;
        let delivery = match self.service.poll(pending, self.context.map(|c| c.command)) {
            Ok(Some(delivery)) => delivery,
            Ok(None) => return Ok(false),
            Err(error) => return self.fail(error),
        };
        self.pending = None;
        let result = delivery.result.and_then(|reply| self.accept(kind, reply));
        match result { Ok(()) => Ok(true), Err(error) => self.fail(error) }
    }
    fn fail(&mut self, error: String) -> Result<bool, String> {
        self.pending = None; self.catalog = None; self.selection = None; self.results = None; self.rows = None; self.row_ids.clear();
        self.error = Some(error.clone()); Err(error)
    }
    fn reload_after_row_revision(&mut self) -> Result<(), String> {
        self.catalog = None; self.selection = None; self.results = None;
        self.rows = None; self.row_ids.clear();
        // Only typed read-version drift retries. Actual backend errors still
        // flow through fail(), never get disguised as empty tags or a retry.
        self.submit(Kind::Catalog, 0, commands::Command::Snapshot)
    }
    fn accept(&mut self, kind: Kind, reply: commands::Reply) -> Result<(), String> {
        match (kind, reply) {
            (Kind::Revision, commands::Reply::Revision(revision)) => {
                if self.catalog.as_ref().map(|c| c.revision) != Some(revision) {
                    self.catalog = None; self.selection = None; self.results = None; self.rows = None; self.row_ids.clear();
                    self.submit(Kind::Catalog, 0, commands::Command::Snapshot)?;
                }
            },
            (Kind::Catalog, commands::Reply::Snapshot(snapshot)) => {
                let revision = snapshot.revision;
                self.catalog = Some(snapshot); self.selection = None; self.results = None; self.rows = None; self.row_ids.clear();
                if !self.captured.is_empty() {
                    self.submit(Kind::Projection, revision, commands::Command::TagsFor {
                        identities: self.captured.iter().map(|f| f.id).collect() })?;
                }
            },
            (Kind::Projection, commands::Reply::Tags { revision, items }) => {
                if self.catalog.as_ref().map(|c| c.revision) != Some(revision)
                    || items.len() != self.captured.len()
                    || items.iter().zip(&self.captured).any(|((id, _), file)| *id != file.id)
                { return Err("Tag catalog changed during selection; refresh".into()); }
                self.selection = Some(Selection { revision, files: self.captured.clone(), items });
            },
            (Kind::Rows, commands::Reply::Tags { revision, items }) => {
                if items.len() != self.row_ids.len()
                    || items.iter().zip(&self.row_ids).any(|((id, _), expected)| id != expected) {
                    return Err("Tag row projection identity mismatch".into());
                }
                if self.catalog.as_ref().map(|c| c.revision) != Some(revision) {
                    self.reload_after_row_revision()?;
                } else {
                    self.rows = Some(RowProjection { revision, items });
                    self.row_ids.clear();
                }
            },
            (Kind::Rows, commands::Reply::TagsChanged { .. }) => {
                self.reload_after_row_revision()?;
            },
            (Kind::Projection, commands::Reply::TagsChanged { .. }) => {
                return Err("Tag catalog changed during selection; refresh".into());
            },
            (Kind::Mutation, commands::Reply::Created(_)) | (Kind::Mutation, commands::Reply::Changed(_)) => {
                self.catalog = None; self.selection = None; self.results = None; self.rows = None; self.row_ids.clear();
                self.submit(Kind::Catalog, 0, commands::Command::Snapshot)?;
            },
            (Kind::Search, commands::Reply::Search(page)) => {
                if self.catalog.as_ref().map(|c| c.revision) != Some(page.revision) {
                    return Err("Tag search revision changed".into());
                }
                self.results = Some(page);
            },
            _ => return Err("Unexpected tag command reply".into()),
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
#[path = "tag_workflow_tests.rs"]
mod tests;
