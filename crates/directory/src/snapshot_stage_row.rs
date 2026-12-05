//! Reusable encodings for sequential native directory rows.
use super::{Result, encode_path, err};
use fm_contracts::{Entry, EntryDetails};
use rusqlite::{Statement, params};
use std::{borrow::Cow, path::Path};

#[derive(Default)]
pub(super) struct StageRow {
    base: Vec<u8>,
    path: Vec<u8>,
    details: Vec<u8>,
    last_details: Option<EntryDetails>,
}

pub(super) fn sort_key(name: &str) -> Cow<'_, str> {
    if name.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.to_lowercase())
    }
}

impl StageRow {
    pub(super) fn insert(&mut self, statement: &mut Statement<'_>, entry: &Entry, key: &str) -> Result<()> {
        let path = &entry.file.path;
        let base = path.file_name().ok_or("missing native filename")?;
        encode_path(Path::new(base), &mut self.base);
        encode_path(path, &mut self.path);
        if self.last_details.as_ref() != Some(&entry.details) {
            self.details.clear();
            serde_json::to_writer(&mut self.details, &entry.details).map_err(err)?;
            self.last_details = Some(entry.details.clone());
        }
        let details = std::str::from_utf8(&self.details).map_err(err)?;
        let extension = if entry.is_dir {
            Cow::Borrowed("")
        } else {
            path.extension().unwrap_or_default().to_string_lossy()
        };
        let kind = sort_key(&extension);
        statement.execute(params![
            self.base, self.path, entry.name, key, kind,
            entry.file.id.volume as i64, entry.file.id.object as i64,
            entry.is_dir, entry.is_link, entry.size.min(i64::MAX as u64) as i64,
            entry.modified_ms as i64, details
        ]).map_err(err)?;
        Ok(())
    }
}
