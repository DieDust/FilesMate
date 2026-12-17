//! Keep the ordering of one live panel during an exact native refresh.
//! This is a receipt for rows already in SQLite, not another copy of the directory.
//! A receipt can only be redeemed after the native scan compared every entry.
use super::*;

pub(super) struct Resident {
    root: RowId,
    panel: u64,
    revision: u64,
    data_version: i64,
    options: ViewOptions,
    rows: usize,
    total: usize,
    confirmed: bool,
}

fn eligible(options: &ViewOptions) -> bool {
    // Only catalog-only, deterministic keys. A tag, verified size, relative
    // calendar expression or time-dependent predicate needs the regular path.
    matches!(
        options.sort,
        SortKey::Name
            | SortKey::Type
            | SortKey::Extension
            | SortKey::Location
            | SortKey::FullPath
            | SortKey::NameLength
    ) && options.filter.is_empty()
        && options.allowed_file_patterns.is_empty()
        && !options.query_extended
        && options.index_directory.is_none()
        && !options.document_candidates
        && !options.full_filename_results
        && options.query.as_ref().is_none_or(|s| s.len() <= 4096)
        && options.search.as_ref().is_none_or(|s| {
            options.query.is_some()
                && s.conditions.modified.is_empty()
                && s.usage.is_empty()
                && s.hidden.len() <= 256
                && s.category.extensions.len() <= 256
        })
}

fn version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA main.data_version", [], |r| r.get(0))
}

fn flat(db: &Connection, panel: u64, root: RowId) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM expanded WHERE panel=?1 AND node!=?2)",
        params![panel as i64, root.0],
        |r| r.get(0),
    )
}

impl Resident {
    pub(super) fn remember(
        db: &Connection,
        root: RowId,
        panel: u64,
        revision: u64,
        options: &ViewOptions,
        rows: usize,
        total: usize,
    ) -> rusqlite::Result<Option<Self>> {
        if revision == u64::MAX || total < 128 || !eligible(options) || !flat(db, panel, root)? {
            return Ok(None);
        }
        Ok(Some(Self {
            panel,
            root,
            revision,
            data_version: version(db)?,
            options: options.clone(),
            rows,
            total,
            confirmed: false,
        }))
    }
    // Called only after an exact membership comparison with a committed
    // status-only publication. The root itself is never a visible child.
    pub(super) fn confirm(&mut self, root: RowId, before: u64, after: u64) {
        if root == self.root
            && before == self.revision
            && after != u64::MAX
            && before.checked_add(1) == Some(after)
        {
            self.confirmed = true;
            self.revision = after;
        }
    }
    pub(super) fn counts_if_current(
        &mut self,
        db: &Connection,
        panel: u64,
        root: RowId,
        revision: u64,
        options: &ViewOptions,
    ) -> rusqlite::Result<Option<(usize, usize)>> {
        if !self.confirmed
            || revision != self.revision
            || root != self.root
            || panel != self.panel
            || &self.options != options
            || self.data_version != version(db)?
            || !flat(db, panel, root)?
        {
            return Ok(None);
        }
        // Reopening the panel can cascade-delete the old visible rows even
        // when its root has not changed. Every other projector replaces this
        // receipt on commit, including an incremental branch splice.
        let count = db.query_row(
            "SELECT count(*) FROM visible WHERE panel=?",
            [panel as i64],
            |r| r.get::<_, usize>(0),
        )?;
        self.confirmed = false;
        Ok((count == self.rows).then_some((count, self.total)))
    }
}
