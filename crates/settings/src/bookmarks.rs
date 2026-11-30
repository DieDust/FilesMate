//! Independent reference destinations, preserving the old unassigned shared list.
use crate::{DefaultPinnedFolder, Navigation, PIN_LIMIT, Pin, Preferences};
use fm_contracts::LocatedFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface { Bar, Sidebar }

/// The preview and drop adapters share the same stable-ID admission rule.
pub fn reorder_allowed(surface:Surface,source:Surface,expected:&[Pin],current:&[Pin],id:u64,before:Option<u64>)->bool {
    surface==source && expected==current && current.iter().any(|p|p.id==id)
        && before!=Some(id) && before.is_none_or(|anchor|current.iter().any(|p|p.id==anchor))
}

#[derive(Clone, Debug)]
pub enum Command {
    Add {
        directory: LocatedFile,
        label: String,
    },
    SetDefaultPin {
        folder: DefaultPinnedFolder,
        directory: Option<LocatedFile>,
        pinned: bool,
    },
    Rename {
        id: u64,
        label: String,
    },
    Remove(u64),
    MoveBefore {
        id: u64,
        before: u64,
    },
    Shift {
        id: u64,
        down: bool,
    },
    SetBarVisible(bool),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changed {
    Selected(u64),
    Updated,
}
fn label(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 64 || value.chars().any(char::is_control) {
        return Err("Bookmark label must contain 1 to 64 visible characters".into());
    }
    Ok(value.to_owned())
}
impl Preferences {
    pub fn seed_default_pins(&mut self, mut resolve: impl FnMut(DefaultPinnedFolder) -> Option<LocatedFile>) {
        self.navigation.bookmarks = Some(Vec::new());
        for folder in DefaultPinnedFolder::ALL {
            let Some(directory) = resolve(folder) else { continue; };
            let _ = self.bookmark_command(Command::SetDefaultPin { folder, directory: Some(directory), pinned: true });
        }
        self.navigation.initialized = true;
    }

    /// Validates a complete candidate before committing; errors never partially mutate settings.
    pub fn bookmark_command(&mut self, command: Command) -> Result<Changed, String> {
        self.reference_command(Surface::Sidebar, command)
    }
    pub fn reference_command(&mut self, surface: Surface, command: Command) -> Result<Changed, String> {
        if let Command::SetBarVisible(visible) = command {
            self.bookmark_bar_visible = visible;
            return Ok(Changed::Updated);
        }
        if surface != Surface::Sidebar && matches!(command, Command::SetDefaultPin { .. }) {
            return Err("Windows default folders are managed in the sidebar".into());
        }
        let mut navigation = self.navigation.clone();
        // Snapshot before either side changes. No legacy item is deleted or
        // silently reassigned, including items not created by this version.
        let mut bar = navigation.bookmarks.take().unwrap_or_else(|| navigation.pins.clone());
        let next_id = self
            .bookmark_next_id
            .max(navigation.pins.iter().chain(bar.iter()).map(|pin| pin.id).max().unwrap_or(0) + 1);
        if surface == Surface::Bar { std::mem::swap(&mut navigation.pins, &mut bar); }
        let previous_count = navigation.pins.len();
        let changed = navigation.bookmark_command(command, next_id)?;
        let added = navigation.pins.len() > previous_count;
        if surface == Surface::Bar { std::mem::swap(&mut navigation.pins, &mut bar); }
        navigation.bookmarks = Some(bar);
        navigation.validate()?;
        if added {
            self.bookmark_next_id = next_id + 1;
        }
        self.navigation = navigation;
        Ok(changed)
    }
}
impl Navigation {
    fn add_pin(&mut self, directory: LocatedFile, name: &str, default_folder: Option<DefaultPinnedFolder>, next_id: u64) -> Result<Changed, String> {
        fm_contracts::valid_saved_location(&directory)?;
        let label = label(name)?;
        if let Some(pin) = self.pins.iter().find(|pin| pin.directory.id == directory.id) {
            return Ok(Changed::Selected(pin.id));
        }
        if self.pins.len() >= PIN_LIMIT { return Err("Bookmark limit reached".into()); }
        if next_id > 1_000_000 { return Err("Bookmark identity budget exhausted".into()); }
        self.pins.push(Pin { id: next_id, label, directory, unavailable: None, default_folder, custom_label: false });
        self.initialized = true;
        Ok(Changed::Selected(next_id))
    }

    fn bookmark_command(&mut self, command: Command, next_id: u64) -> Result<Changed, String> {
        match command {
            Command::Add { directory, label } => self.add_pin(directory, &label, None, next_id),
            Command::SetDefaultPin { folder, directory, pinned } => {
                let current = self.default_pin(folder, directory.as_ref()).map(|pin| pin.id);
                match (pinned, current) {
                    (true, Some(id)) => Ok(Changed::Selected(id)),
                    (false, Some(id)) => self.bookmark_command(Command::Remove(id), next_id),
                    (false, None) => Ok(Changed::Updated),
                    (true, None) => {
                        let directory = directory.ok_or_else(|| crate::localization::tr("系统文件夹不可用"))?;
                        self.add_pin(directory, folder.label(), Some(folder), next_id)
                    }
                }
            }
            Command::Rename { id, label: value } => {
                let label = label(&value)?;
                let pin = self.pins
                    .iter_mut()
                    .find(|pin| pin.id == id)
                    .ok_or("Bookmark has closed")?;
                if pin.display_label() != label {
                    pin.label = label;
                    pin.default_folder = None;
                }
                if pin.default_folder.is_none() {
                    pin.custom_label = true;
                }
                Ok(Changed::Selected(id))
            }
            Command::Remove(id) => {
                let index = self
                    .pins
                    .iter()
                    .position(|pin| pin.id == id)
                    .ok_or("Bookmark has closed")?;
                self.pins.remove(index);
                Ok(Changed::Updated)
            }
            Command::MoveBefore { id, before } => {
                let from = self
                    .pins
                    .iter()
                    .position(|pin| pin.id == id)
                    .ok_or("Bookmark has closed")?;
                self.pins
                    .iter()
                    .find(|pin| pin.id == before)
                    .ok_or("Bookmark destination has closed")?;
                if id != before {
                    let pin = self.pins.remove(from);
                    let to = self.pins.iter().position(|pin| pin.id == before).unwrap();
                    self.pins.insert(to, pin);
                }
                Ok(Changed::Selected(id))
            }
            Command::Shift { id, down } => {
                let from = self
                    .pins
                    .iter()
                    .position(|pin| pin.id == id)
                    .ok_or("Bookmark has closed")?;
                let to = if down {
                    from.checked_add(1).filter(|to| *to < self.pins.len())
                } else {
                    from.checked_sub(1)
                };
                if let Some(to) = to {
                    self.pins.swap(from, to);
                }
                Ok(Changed::Selected(id))
            }
            Command::SetBarVisible(_) => unreachable!(),
        }
    }
}

#[cfg(test)]
#[path="reference_tests.rs"]
mod reference_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::FileId;
    fn file(id: u64) -> LocatedFile {
        LocatedFile {
            id: FileId {
                volume: 1,
                object: id,
            },
            path: format!("C:/fixture/{id}").into(),
        }
    }
    fn add(p: &mut Preferences, id: u64) -> u64 {
        match p
            .bookmark_command(Command::Add {
                directory: file(id),
                label: format!("Folder {id}"),
            })
            .unwrap()
        {
            Changed::Selected(id) => id,
            _ => unreachable!(),
        }
    }
    #[test]
    fn default_folder_switch_uses_existing_pin_and_can_restore_it() {
        let mut prefs = Preferences::default();
        let folder = DefaultPinnedFolder::Videos;
        let location = file(7);
        let custom = add(&mut prefs, 7);
        prefs.reference_command(Surface::Bar, Command::Add { directory: location.clone(), label: "My videos".into() }).unwrap();
        assert_eq!(prefs.navigation.default_pin(folder, Some(&location)).unwrap().id, custom);
        let toggle = |pinned| Command::SetDefaultPin { folder, directory: Some(location.clone()), pinned };
        assert_eq!(prefs.bookmark_command(toggle(true)).unwrap(), Changed::Selected(custom));
        assert_eq!(prefs.navigation.pins[0].label, "Folder 7");
        prefs.bookmark_command(Command::Remove(custom)).unwrap();
        assert!(prefs.navigation.default_pin(folder, Some(&location)).is_none());
        prefs.bookmark_command(toggle(true)).unwrap();
        assert_eq!(prefs.navigation.default_pin(folder, Some(&location)).unwrap().default_folder, Some(folder));
        prefs.bookmark_command(toggle(false)).unwrap();
        assert!(prefs.navigation.pins.is_empty());
        assert_eq!(prefs.navigation.references(Surface::Bar).len(), 1);
    }
    #[test]
    fn bookmark_lifecycle_retains_existing_pin_schema() {
        let mut p = Preferences::default();
        let a = add(&mut p, 10);
        let b = add(&mut p, 20);
        let c = add(&mut p, 30);
        assert_eq!(add(&mut p, 10), a);
        assert_eq!(p.navigation.pins.len(), 3);
        p.bookmark_command(Command::MoveBefore { id: a, before: c })
            .unwrap();
        assert_eq!(
            p.navigation
                .pins
                .iter()
                .map(|pin| pin.id)
                .collect::<Vec<_>>(),
            vec![b, a, c]
        );
        p.bookmark_command(Command::Rename {
            id: b,
            label: " renamed ".into(),
        })
        .unwrap();
        assert_eq!(p.navigation.pins[0].label, "renamed");
        p.bookmark_command(Command::SetBarVisible(false)).unwrap();
        p.bookmark_command(Command::Remove(a)).unwrap();
        let decoded: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(!decoded.bookmark_bar_visible);
        assert_eq!(decoded.navigation.pins, p.navigation.pins);
        decoded.validate().unwrap();
        p.bookmark_command(Command::Remove(c)).unwrap();
        assert!(
            add(&mut p, 40) > c,
            "closed bookmark IDs must never be reused"
        );
    }
    #[test]
    fn rejected_commands_leave_persisted_state_intact() {
        let mut p = Preferences::default();
        let a = add(&mut p, 10);
        let old = serde_json::to_vec(&p).unwrap();
        for command in [
            Command::Rename {
                id: a,
                label: "\n".into(),
            },
            Command::MoveBefore { id: a, before: 999 },
            Command::Remove(999),
        ] {
            assert!(p.bookmark_command(command).is_err());
            assert_eq!(serde_json::to_vec(&p).unwrap(), old);
        }
        for id in 11..(10 + PIN_LIMIT as u64) {
            add(&mut p, id);
        }
        assert!(
            p.bookmark_command(Command::Add {
                directory: file(99),
                label: "overflow".into()
            })
            .is_err()
        );
    }
    #[test]
    fn schema5_original_backup_and_new_bookmark_toolbar_settings_survive_restart() {
        use crate::{SCHEMA, Store, toolbar_layout::Item};
        use std::{
            fs,
            time::{SystemTime, UNIX_EPOCH},
        };
        let base = std::env::temp_dir().canonicalize().unwrap();
        let root = base.join(format!(
            "fm-bookmark-migration-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let old = br#"{"schema":5,"revision":42,"preferences":{"skin":"Forest"},"unknown":{"retained":true}}"#;
        fs::write(root.join("settings.json"), old).unwrap();
        let (mut store, loaded) = Store::open(root.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert!(loaded.snapshot.preferences.bookmark_bar_visible);
        assert_eq!(fs::read(root.join("schema5-original.json")).unwrap(), old);
        let mut snapshot = loaded.snapshot;
        let id = add(&mut snapshot.preferences, 10);
        snapshot
            .preferences
            .bookmark_command(Command::SetBarVisible(false))
            .unwrap();
        snapshot
            .preferences
            .toolbar
            .set_item(Item {
                key: "toolbar-copy".into(),
                visible: false,
                show_text: true,
                hide_icon: true,
                label: Some("Copy selected files".into()),
                group: None,
            })
            .unwrap();
        snapshot.revision += 1;
        store.save(&snapshot).unwrap();
        drop(store);
        let (store, loaded) = Store::open(root.clone(), None).unwrap();
        assert!(loaded.writable);
        assert_eq!(loaded.snapshot.schema, SCHEMA);
        assert_eq!(loaded.snapshot.preferences.navigation.pins[0].id, id);
        assert!(!loaded.snapshot.preferences.bookmark_bar_visible);
        assert!(loaded.snapshot.preferences.bookmark_next_id > id);
        assert_eq!(
            loaded.snapshot.preferences.toolbar.item("toolbar-copy"),
            snapshot.preferences.toolbar.item("toolbar-copy")
        );
        assert_eq!(fs::read(root.join("schema5-original.json")).unwrap(), old);
        assert_eq!(fs::read(root.join("settings.bak")).unwrap(), old);
        drop(store);
        assert_eq!(root.parent(), Some(base.as_path()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("fm-bookmark-migration-")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
