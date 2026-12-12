use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

pub(crate) const DATABASE: &str = "metadata-v1/tags.sqlite3";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Catalog {
    tags: Vec<Tag>,
    types: Vec<TagType>,
    bindings: BTreeMap<i64, i64>,
    files: Vec<TaggedFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaggedFile {
    file: LocatedFile,
    tags: Vec<i64>,
}

impl Catalog {
    pub(crate) fn capture(data: &Path) -> Result<Option<Self>> {
        let path = data.join(DATABASE);
        if !path.try_exists().map_err(error)? {
            return Ok(None);
        }
        let db =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(error)?;
        db.busy_timeout(Duration::from_millis(750)).map_err(error)?;
        db.execute_batch("PRAGMA trusted_schema=OFF")
            .map_err(error)?;
        verify_catalog(&db)?;
        let tx = db.unchecked_transaction().map_err(error)?;
        let tags = tx
            .prepare("SELECT id,name,color,position FROM tag ORDER BY position,id LIMIT 257")
            .map_err(error)?
            .query_map([], tag)
            .map_err(error)?
            .collect::<rusqlite::Result<_>>()
            .map_err(error)?;
        let has_types: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='tag_type_binding')",
            [], |row| row.get(0),
        ).map_err(error)?;
        let (types, bindings) = if has_types {
            let types = tx
                .prepare("SELECT id,name,icon FROM tag_type ORDER BY id LIMIT 65")
                .map_err(error)?
                .query_map([], |row| {
                    Ok(TagType {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        icon: row.get(2)?,
                    })
                })
                .map_err(error)?
                .collect::<rusqlite::Result<_>>()
                .map_err(error)?;
            let bindings = tx
                .prepare("SELECT tag_id,type_id FROM tag_type_binding")
                .map_err(error)?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(error)?
                .collect::<rusqlite::Result<_>>()
                .map_err(error)?;
            (types, bindings)
        } else {
            (Vec::new(), BTreeMap::new())
        };
        let mut stmt = tx.prepare(
            "SELECT f.located,(SELECT group_concat(a.tag_id) FROM assignment a WHERE a.file_key=f.identity)
             FROM file f ORDER BY f.identity LIMIT ?1",
        ).map_err(error)?;
        let mut rows = stmt.query([FILE_LIMIT + 1]).map_err(error)?;
        let mut files = Vec::new();
        while let Some(row) = rows.next().map_err(error)? {
            let located: String = row.get(0).map_err(error)?;
            let file = serde_json::from_str(&located).map_err(error)?;
            let tags: String = row.get(1).map_err(error)?;
            let tags = tags
                .split(',')
                .map(str::parse::<i64>)
                .collect::<std::result::Result<_, _>>()
                .map_err(error)?;
            files.push(TaggedFile { file, tags });
        }
        let catalog = Self {
            tags,
            types,
            bindings,
            files,
        };
        catalog.validate()?;
        Ok(Some(catalog))
    }

    pub(crate) fn validate(&self) -> Result<()> {
        let invalid = || fm_settings::localization::tr("profile.backup.invalid_tags").to_owned();
        if self.tags.len() > TAG_LIMIT
            || self.types.len() > TYPE_LIMIT
            || self.files.len() > FILE_LIMIT as usize
        {
            return Err(invalid());
        }
        let mut tag_ids = HashSet::new();
        let mut tag_names = HashSet::new();
        for tag in &self.tags {
            let (clean, normalized) = name(&tag.name, tag.color).map_err(|_| invalid())?;
            if clean != tag.name
                || tag.id <= 0
                || !tag_ids.insert(tag.id)
                || !tag_names.insert(normalized)
            {
                return Err(invalid());
            }
        }
        let mut type_ids = HashSet::new();
        let mut type_names = HashSet::new();
        for tag_type in &self.types {
            let (clean, normalized) = name(&tag_type.name, 0).map_err(|_| invalid())?;
            if clean != tag_type.name
                || tag_type.id <= 0
                || !type_ids.insert(tag_type.id)
                || !type_names.insert(normalized)
                || tag_type.icon.len() > 160
                || tag_type.icon.chars().any(char::is_control)
            {
                return Err(invalid());
            }
        }
        if self
            .bindings
            .iter()
            .any(|(tag, category)| !tag_ids.contains(tag) || !type_ids.contains(category))
        {
            return Err(invalid());
        }
        let mut ids = HashSet::new();
        for entry in &self.files {
            fm_contracts::valid_saved_location(&entry.file).map_err(|_| invalid())?;
            if !ids.insert(entry.file.id)
                || entry.tags.is_empty()
                || entry.tags.len() > FILE_TAG_LIMIT
                || entry.tags.iter().collect::<HashSet<_>>().len() != entry.tags.len()
                || !entry.tags.iter().all(|tag| tag_ids.contains(tag))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub(crate) fn rebind(
        &mut self,
        mut resolve: impl FnMut(&LocatedFile) -> LocatedFile,
    ) -> Result<()> {
        let mut by_id = HashMap::<FileId, (LocatedFile, BTreeSet<i64>)>::new();
        for entry in self.files.drain(..) {
            let file = resolve(&entry.file);
            by_id
                .entry(file.id)
                .or_insert_with(|| (file, BTreeSet::new()))
                .1
                .extend(entry.tags);
        }
        self.files = by_id
            .into_values()
            .map(|(file, tags)| TaggedFile {
                file,
                tags: tags.into_iter().collect(),
            })
            .collect();
        self.files.sort_by_key(|entry| key(entry.file.id));
        self.validate()
    }

    pub(crate) fn write_database(&self, data: &Path) -> Result<PathBuf> {
        self.validate()?;
        let mut store = Store::open(data)?;
        let path = store.path().to_path_buf();
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(error)?;
        tx.execute("DELETE FROM tag_type", []).map_err(error)?;
        for entry in &self.types {
            let (_, normalized) = name(&entry.name, 0)?;
            tx.execute(
                "INSERT INTO tag_type(id,name,name_key,icon) VALUES(?1,?2,?3,?4)",
                params![entry.id, entry.name, normalized, entry.icon],
            )
            .map_err(error)?;
        }
        for entry in &self.tags {
            let (_, normalized) = name(&entry.name, entry.color)?;
            tx.execute(
                "INSERT INTO tag(id,name,name_key,color,position) VALUES(?1,?2,?3,?4,?5)",
                params![
                    entry.id,
                    entry.name,
                    normalized,
                    entry.color,
                    entry.position
                ],
            )
            .map_err(error)?;
        }
        for (tag_id, type_id) in &self.bindings {
            bind_type(&tx, *tag_id, Some(*type_id))?;
        }
        {
            let mut file = tx
                .prepare("INSERT INTO file(identity,located) VALUES(?1,?2)")
                .map_err(error)?;
            let mut assignment = tx
                .prepare("INSERT INTO assignment(file_key,tag_id) VALUES(?1,?2)")
                .map_err(error)?;
            for entry in &self.files {
                let identity = key(entry.file.id);
                file.execute(params![
                    identity,
                    serde_json::to_string(&entry.file).map_err(error)?
                ])
                .map_err(error)?;
                for tag in &entry.tags {
                    assignment.execute(params![identity, tag]).map_err(error)?;
                }
            }
        }
        tx.commit().map_err(error)?;
        store
            .db
            .execute_batch("PRAGMA journal_mode=DELETE")
            .map_err(error)?;
        drop(store);
        Ok(path)
    }
}
