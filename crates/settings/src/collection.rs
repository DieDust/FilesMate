//! A collection contains references only. Adding/removing a reference never moves/deletes a file.
use fm_contracts::LocatedFile;
use serde::{Deserialize, Serialize};

pub const ITEM_LIMIT: usize = 256;
pub const BYTE_LIMIT: usize = 256 * 1024;
const ID_LIMIT: u64 = 1_000_000;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub file: LocatedFile,
    #[serde(default)]
    pub unavailable: Option<String>,
}
impl Item {
    pub fn name(&self) -> String {
        self.file
            .path
            .file_name()
            .unwrap_or(self.file.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collection {
    pub revision: u64,
    pub next_id: u64,
    pub items: Vec<Item>,
}
impl Default for Collection {
    fn default() -> Self {
        Self {
            revision: 0,
            next_id: 1,
            items: Vec::new(),
        }
    }
}
#[derive(Clone, Debug)]
pub enum Command {
    Add(Vec<LocatedFile>),
    Remove(Vec<u64>),
    Clear,
    Availability {
        id: u64,
        reason: Option<String>,
    },
    /// An observed, verified external relocation; this command performs no filesystem mutation.
    Rebind {
        id: u64,
        previous: LocatedFile,
        current: LocatedFile,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub revision: u64,
    pub ids: Vec<u64>,
}
impl Collection {
    pub fn validate(&self) -> Result<(), String> {
        if self.next_id == 0 || self.next_id > ID_LIMIT + 1 || self.items.len() > ITEM_LIMIT {
            return Err("Collection identity/item budget exceeded".into());
        }
        for (index, item) in self.items.iter().enumerate() {
            fm_contracts::valid_saved_location(&item.file)?;
            if item.id == 0
                || item.id >= self.next_id
                || item.id > ID_LIMIT
                || self.items[..index]
                    .iter()
                    .any(|old| old.id == item.id || old.file == item.file)
                || item.unavailable.as_ref().is_some_and(|reason| {
                    reason.trim().is_empty()
                        || reason.chars().count() > 512
                        || reason.chars().any(char::is_control)
                })
            {
                return Err("Collection reference identity/state is invalid".into());
            }
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > BYTE_LIMIT {
            return Err("Collection reference byte budget exceeded".into());
        }
        Ok(())
    }
    /// Applies a validated candidate atomically. UI callbacks must carry the displayed revision.
    pub fn command(&mut self, expected_revision: u64, command: Command) -> Result<Change, String> {
        self.validate()?;
        if self.revision != expected_revision {
            return Err("Collection view changed; refresh before acting".into());
        }
        let mut next = self.clone();
        let mut ids = Vec::new();
        match command {
            Command::Add(files) => {
                if files.is_empty() || files.len() > ITEM_LIMIT {
                    return Err("Collection add count is invalid".into());
                }
                for file in files {
                    fm_contracts::valid_saved_location(&file)?;
                    if let Some(old) = next.items.iter().find(|item| item.file == file) {
                        if !ids.contains(&old.id) {
                            ids.push(old.id);
                        }
                        continue;
                    }
                    if next.next_id > ID_LIMIT {
                        return Err("Collection identities exhausted".into());
                    }
                    let id = next.next_id;
                    next.next_id += 1;
                    next.items.push(Item {
                        id,
                        file,
                        unavailable: None,
                    });
                    ids.push(id);
                }
            }
            Command::Remove(remove) => {
                if remove.is_empty() || remove.len() > ITEM_LIMIT {
                    return Err("Collection removal count is invalid".into());
                }
                for (index, id) in remove.iter().enumerate() {
                    if remove[..index].contains(id) || next.items.iter().all(|item| item.id != *id)
                    {
                        return Err("Collection reference has closed or is duplicated".into());
                    }
                }
                next.items.retain(|item| !remove.contains(&item.id));
                ids = remove;
            }
            Command::Clear => {
                ids = next.items.iter().map(|item| item.id).collect();
                next.items.clear();
            }
            Command::Availability { id, reason } => {
                next.items
                    .iter_mut()
                    .find(|item| item.id == id)
                    .ok_or("Collection reference has closed")?
                    .unavailable = reason;
                ids.push(id);
            }
            Command::Rebind {
                id,
                previous,
                current,
            } => {
                let item = next
                    .items
                    .iter_mut()
                    .find(|item| item.id == id)
                    .ok_or("Collection reference has closed")?;
                if item.file != previous {
                    return Err("Collection source reference changed".into());
                }
                item.file = current;
                item.unavailable = None;
                ids.push(id);
            }
        }
        if next.items != self.items {
            next.revision = next
                .revision
                .checked_add(1)
                .ok_or("Collection revision exhausted")?;
        }
        next.validate()?;
        *self = next;
        Ok(Change {
            revision: self.revision,
            ids,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(id: u64) -> LocatedFile {
        LocatedFile {
            id: fm_contracts::FileId {
                volume: 1,
                object: id,
            },
            path: format!("C:/collection-fixture/{id}.txt").into(),
        }
    }
    #[test]
    fn collection_duplicates_atomic_budget_and_non_reused_ids() {
        let mut collection = Collection::default();
        let first = collection
            .command(0, Command::Add(vec![file(1), file(1), file(2)]))
            .unwrap();
        assert_eq!(first.ids.len(), 2);
        assert_eq!(collection.items.len(), 2);
        let before = collection.clone();
        assert!(collection.command(0, Command::Clear).is_err());
        assert_eq!(collection, before);
        assert!(
            collection
                .command(1, Command::Remove(vec![first.ids[0], 999]))
                .is_err()
        );
        assert_eq!(collection, before);
        collection.command(1, Command::Clear).unwrap();
        let new = collection.command(2, Command::Add(vec![file(3)])).unwrap();
        assert!(new.ids[0] > first.ids[1]);
        let old = collection.clone();
        let many = (10..10 + ITEM_LIMIT as u64).map(file).collect();
        assert!(collection.command(3, Command::Add(many)).is_err());
        assert_eq!(collection, old);
    }
    #[test]
    fn collection_rebind_availability_and_failed_commands_are_atomic() {
        let mut collection = Collection::default();
        collection
            .command(0, Command::Add(vec![file(1), file(2)]))
            .unwrap();
        let before = collection.clone();
        assert!(
            collection
                .command(
                    1,
                    Command::Availability {
                        id: 1,
                        reason: Some("\n".into())
                    }
                )
                .is_err()
        );
        assert!(
            collection
                .command(
                    1,
                    Command::Rebind {
                        id: 1,
                        previous: file(99),
                        current: file(3)
                    }
                )
                .is_err()
        );
        assert!(
            collection
                .command(
                    1,
                    Command::Rebind {
                        id: 1,
                        previous: file(1),
                        current: file(2)
                    }
                )
                .is_err()
        );
        assert_eq!(collection, before);
        collection
            .command(
                1,
                Command::Availability {
                    id: 1,
                    reason: Some("source missing".into()),
                },
            )
            .unwrap();
        let mut relocated = file(1);
        relocated.path = "C:/collection-fixture/renamed.txt".into();
        collection
            .command(
                2,
                Command::Rebind {
                    id: 1,
                    previous: file(1),
                    current: relocated.clone(),
                },
            )
            .unwrap();
        assert_eq!(collection.items[0].file, relocated);
        assert_eq!(collection.items[0].name(), "renamed.txt");
        assert_eq!(collection.items[0].unavailable, None);
        assert_eq!(collection.revision, 3);
    }
    #[test]
    fn collection_encoded_budget_and_counter_exhaustion_preserve_state() {
        let mut collection = Collection::default();
        let files = (1..=10)
            .map(|id| {
                let mut value = file(id);
                value.path =
                    format!("C:/collection-fixture/{}/{}.txt", "a".repeat(30000), id).into();
                value
            })
            .collect();
        assert!(
            collection
                .command(0, Command::Add(files))
                .unwrap_err()
                .contains("byte budget")
        );
        assert_eq!(collection, Collection::default());
        collection.next_id = ID_LIMIT + 1;
        let before = collection.clone();
        assert!(collection.command(0, Command::Add(vec![file(1)])).is_err());
        assert_eq!(collection, before);
        collection = Collection::default();
        collection.revision = u64::MAX;
        let before = collection.clone();
        assert!(
            collection
                .command(u64::MAX, Command::Add(vec![file(1)]))
                .is_err()
        );
        assert_eq!(collection, before);
    }
    #[test]
    fn collection_schema6_original_and_reference_settings_survive_upgrade() {
        use crate::{SCHEMA, Store};
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            "fm-collection-migration-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let old = br#"{"schema":6,"revision":7,"preferences":{"bookmark_bar_visible":false,"bookmark_next_id":20},"unknown_original":true}"#;
        fs::write(root.join("settings.json"), old).unwrap();
        let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert!(!loaded.snapshot.preferences.bookmark_bar_visible);
        assert_eq!(loaded.snapshot.preferences.bookmark_next_id, 20);
        let mut snapshot = loaded.snapshot;
        snapshot
            .preferences
            .collection
            .command(0, Command::Add(vec![file(1)]))
            .unwrap();
        snapshot.revision += 1;
        store.save(&snapshot).unwrap();
        drop(store);
        let (store, loaded) = Store::open(root.clone(), None).unwrap();
        assert_eq!(
            loaded.snapshot.preferences.collection,
            snapshot.preferences.collection
        );
        assert_eq!(fs::read(root.join("schema6-original.json")).unwrap(), old);
        assert_eq!(fs::read(root.join("settings.bak")).unwrap(), old);
        drop(store);
        assert_eq!(root.parent(), Some(base.as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-collection-migration-")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
