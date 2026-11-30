//! Pure skin editor/import service. The existing Store remains the only profile writer.
pub mod builtin_skins;
pub mod theme_policy;
use crate::{Preferences, Snapshot};
use fm_contracts::{
    Skin,
    skin::{Color, Palette},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
    sync::mpsc::SyncSender,
};

pub const SKIN_SCHEMA: u16 = 1;
pub const SKIN_LIMIT: usize = 64 * 1024;
pub const SKIN_FORMAT: &str = "filesmate-skin";
pub const SAVED_SKIN_LIMIT: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSkin {
    pub id: u64,
    pub document: SkinDocument,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkinLibrary {
    pub next_id: u64,
    pub entries: Vec<SavedSkin>,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}
impl Default for SkinLibrary {
    fn default() -> Self {
        Self {
            next_id: 1,
            entries: Vec::new(),
            extensions: BTreeMap::new(),
        }
    }
}
impl SkinLibrary {
    pub fn validate(&self) -> Result<(), String> {
        if self.next_id == 0 || self.entries.len() > SAVED_SKIN_LIMIT {
            return Err("Skin library limit is invalid".into());
        }
        if self
            .extensions
            .keys()
            .any(|k| ["next_id", "entries"].contains(&k.as_str()))
        {
            return Err("Skin library extension shadows a known field".into());
        }
        for (i, entry) in self.entries.iter().enumerate() {
            entry.document.validate()?;
            if entry.id == 0
                || entry.id >= self.next_id
                || self.entries[..i].iter().any(|other| {
                    other.id == entry.id
                        || other.document.name.trim().to_lowercase()
                            == entry.document.name.trim().to_lowercase()
                })
            {
                return Err("Saved skins must have unique names and identities".into());
            }
        }
        Ok(())
    }
    pub fn find(&self, id: u64) -> Result<&SkinDocument, String> {
        self.entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| &entry.document)
            .ok_or_else(|| "Saved skin no longer exists".into())
    }
    pub fn add_new(&mut self, mut document: SkinDocument) -> Result<u64, String> {
        self.validate()?;
        document.name = document.name.trim().to_owned();
        document.resolve_auto();
        document.validate()?;
        if let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.document.name.trim().to_lowercase() == document.name.to_lowercase())
        {
            return if entry.document == document {
                Ok(entry.id)
            } else {
                Err("A skin with this name exists; choose a new name".into())
            };
        }
        if self.entries.len() == SAVED_SKIN_LIMIT {
            return Err("Saved skin limit reached".into());
        }
        let id = self.next_id;
        let next = id.checked_add(1).ok_or("Skin identity exhausted")?;
        self.entries.push(SavedSkin { id, document });
        self.next_id = next;
        Ok(id)
    }
}

/// Editor draft never owns unrelated preferences. Rebase only at save admission.
#[derive(Clone, Debug)]
pub struct SkinDraft {
    base: Option<SkinDocument>,
    pub document: SkinDocument,
    pub mode: Skin,
}
impl SkinDraft {
    pub fn new(prefs: &Preferences) -> Self {
        Self {
            base: prefs.custom_skin.clone(),
            document: prefs.export_skin(),
            mode: prefs.skin,
        }
    }
    pub fn theme(&self, prefs: &Preferences, revision: u64) -> fm_contracts::ThemeSnapshot {
        let mut base = prefs.clone();
        base.skin = self.mode;
        base.custom_skin = Some(self.document.clone());
        base.theme(revision)
    }
    pub fn save(
        &mut self,
        prefs: &Preferences,
        revision: u64,
        tx: &SyncSender<Snapshot>,
    ) -> Result<Snapshot, String> {
        if self.base != prefs.custom_skin {
            return Err("Skin changed elsewhere; reopen the editor before saving".into());
        }
        let snapshot = queue_skin(prefs, revision, Some(self.document.clone()), tx)?;
        self.base = snapshot.preferences.custom_skin.clone();
        Ok(snapshot)
    }
    /// Save a new named choice while retaining the source/current skin unchanged.
    pub fn save_as_new(
        &self,
        prefs: &Preferences,
        revision: u64,
        tx: &SyncSender<Snapshot>,
    ) -> Result<(Snapshot, u64), String> {
        if self.base != prefs.custom_skin {
            return Err("Skin changed elsewhere; reopen the editor before saving".into());
        }
        let mut next = prefs.clone();
        let id = next.skin_library.add_new(self.document.clone())?;
        if next.skin_library == prefs.skin_library {
            return Ok((
                Snapshot {
                    schema: crate::SCHEMA,
                    revision,
                    preferences: next,
                },
                id,
            ));
        }
        Ok((queue_preferences(next, revision, tx)?, id))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinDocument {
    pub format: String,
    pub schema: u16,
    pub name: String,
    pub light: Palette,
    pub dark: Palette,
    pub forest: Palette,
    #[serde(flatten)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}
impl Default for SkinDocument {
    fn default() -> Self {
        Self {
            format: SKIN_FORMAT.into(),
            schema: SKIN_SCHEMA,
            name: "FilesMate".into(),
            light: Palette::builtin(Skin::Light),
            dark: Palette::builtin(Skin::Dark),
            forest: Palette::builtin(Skin::Forest),
            extensions: BTreeMap::new(),
        }
    }
}
impl SkinDocument {
    pub fn palette(&self, mode: Skin) -> &Palette {
        match mode {
            Skin::Light => &self.light,
            Skin::Dark => &self.dark,
            Skin::Forest => &self.forest,
        }
    }
    pub fn palette_mut(&mut self, mode: Skin) -> &mut Palette {
        match mode {
            Skin::Light => &mut self.light,
            Skin::Dark => &mut self.dark,
            Skin::Forest => &mut self.forest,
        }
    }
    /// Accent updates automatic roles, preserving explicit overrides in this mode.
    pub fn set_accent(&mut self, mode: Skin, color: Color) {
        let palette = self.palette_mut(mode);
        palette.accent = color;
        palette.resolve_auto();
    }
    pub fn resolve_auto(&mut self) {
        for palette in [&mut self.light, &mut self.dark, &mut self.forest] {
            palette.sidebar = Some(palette.sidebar_color());
            palette.resolve_auto();
        }
    }
    /// Restore one mode; a complete reset is Preferences::reset_skin.
    pub fn reset_mode(&mut self, mode: Skin) {
        *self.palette_mut(mode) = Palette::builtin(mode);
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.format != SKIN_FORMAT {
            return Err("Not a FilesMate skin document".into());
        }
        if self.schema != SKIN_SCHEMA {
            return Err(format!("Unsupported skin schema {}", self.schema));
        }
        if self.name.trim().is_empty()
            || self.name.chars().count() > 80
            || self.name.chars().any(char::is_control)
        {
            return Err("Skin name must contain 1-80 printable characters".into());
        }
        if self
            .extensions
            .keys()
            .any(|k| ["format", "schema", "name", "light", "dark", "forest"].contains(&k.as_str()))
        {
            return Err("Skin extension shadows a known field".into());
        }
        for palette in [&self.light, &self.dark, &self.forest] {
            palette.validate()?;
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > SKIN_LIMIT {
            return Err("Skin document exceeds 64 KiB".into());
        }
        Ok(())
    }
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > SKIN_LIMIT {
            return Err("Skin document exceeds 64 KiB".into());
        }
        let mut doc: Self =
            serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(bytes))
                .map_err(|e| e.to_string())?;
        doc.validate()?;
        doc.resolve_auto();
        Ok(doc)
    }
    /// Always exports all modes, even while a different mode is active.
    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let mut resolved = self.clone();
        resolved.resolve_auto();
        let bytes = serde_json::to_vec_pretty(&resolved).map_err(|e| e.to_string())?;
        if bytes.len() > SKIN_LIMIT {
            return serde_json::to_vec(&resolved).map_err(|e| e.to_string());
        }
        Ok(bytes)
    }
    pub fn read(path: &Path) -> Result<Self, String> {
        let file = fm_platform_windows::source_lease(path, false).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take((SKIN_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        Self::from_json(&bytes)
    }
    /// Explicit destination, create-new only: an existing skin/config is never overwritten.
    pub fn export_new(&self, path: &Path) -> Result<(), String> {
        let bytes = self.to_json()?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if let Err(error) = result {
            let _ = std::fs::remove_file(path);
            return Err(error.to_string());
        }
        Ok(())
    }
}

impl Preferences {
    pub fn export_skin(&self) -> SkinDocument {
        let mut document = builtin_skins::effective_document(self).map(|doc| doc.into_owned()).unwrap_or_default();
        document.resolve_auto();
        document
    }
    /// Transactional draft edit: validate before replacing any live preference.
    pub fn import_skin(&mut self, bytes: &[u8]) -> Result<(), String> {
        let doc = SkinDocument::from_json(bytes)?;
        self.custom_skin = Some(doc);
        Ok(())
    }
    /// Leaves the active mode, fonts, opacity, collection and new-file settings intact.
    pub fn reset_skin(&mut self) {
        self.custom_skin = None;
    }
}

/// Admission is done before the UI publishes a new theme. Queue failures leave it untouched.
pub fn queue_skin(
    prefs: &Preferences,
    revision: u64,
    document: Option<SkinDocument>,
    tx: &SyncSender<Snapshot>,
) -> Result<Snapshot, String> {
    let mut next = prefs.clone();
    next.custom_skin = document.map(|mut document| {
        document.resolve_auto();
        document
    });
    queue_preferences(next, revision, tx)
}
fn queue_preferences(
    next: Preferences,
    revision: u64,
    tx: &SyncSender<Snapshot>,
) -> Result<Snapshot, String> {
    next.validate()?;
    let snapshot = Snapshot {
        schema: crate::SCHEMA,
        revision: revision
            .checked_add(1)
            .ok_or("Settings revision exhausted")?,
        preferences: next,
    };
    if serde_json::to_vec_pretty(&snapshot)
        .map_err(|e| e.to_string())?
        .len() as u64
        > crate::LIMIT
    {
        return Err("Settings document exceeds 1 MiB".into());
    }
    tx.try_send(snapshot.clone())
        .map_err(|e| format!("Skin was not applied: {e}"))?;
    Ok(snapshot)
}
