use super::{PREFERENCE_KEY, Result, STATE_LIMIT, State, digest, error, lease, valid_key};
use fm_settings::Preferences;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    pub schema: u16,
    pub key: String,
}
pub struct Repository {
    root: PathBuf,
}
/// Not a success receipt: adopt preferences only after the normal Settings Store ack.
pub struct Prepared {
    pub reference: Reference,
    pub already_present: bool,
    expected: Option<Reference>,
    visibility_change: Option<(bool, bool)>,
}
impl Prepared {
    /// Rebase only owned fields onto the latest preferences inside the existing
    /// writer admission step. Never queue a stale complete Preferences clone.
    pub fn apply_to(&self, current: &Preferences) -> Result<Preferences> {
        if Reference::from_preferences(current)? != self.expected {
            return Err("Migration reference changed before settings admission".into());
        }
        let mut candidate = current.clone();
        if let Some((before, after)) = self.visibility_change {
            if current.bookmark_bar_visible != before {
                return Err("Bookmark visibility changed before admission".into());
            }
            candidate.bookmark_bar_visible = after;
        }
        candidate.extensions.insert(
            PREFERENCE_KEY.into(),
            serde_json::to_value(&self.reference).map_err(error)?,
        );
        candidate.validate()?;
        if serde_json::to_vec(&candidate).map_err(error)?.len() > fm_settings::LIMIT as usize {
            return Err("Rebased preferences exceed the existing settings budget".into());
        }
        Ok(candidate)
    }
}
static TEMP_ID: AtomicU64 = AtomicU64::new(1);
fn read(path: &Path) -> Result<Vec<u8>> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(path)
        .map_err(error)?;
    lease::ordinary_file(&file)?;
    if file.metadata().map_err(error)?.len() > STATE_LIMIT as u64 {
        return Err("Migration state exceeds read budget".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(STATE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > STATE_LIMIT {
        return Err("Migration state grew beyond budget".into());
    }
    Ok(bytes)
}
impl Reference {
    pub fn from_preferences(preferences: &Preferences) -> Result<Option<Self>> {
        let Some(value) = preferences.extensions.get(PREFERENCE_KEY) else {
            return Ok(None);
        };
        let reference: Self = serde_json::from_value(value.clone()).map_err(error)?;
        if reference.schema != 1 || !valid_key(&reference.key) {
            return Err("Unknown migration reference; retain without resetting".into());
        }
        Ok(Some(reference))
    }
}
impl Repository {
    pub fn new(explicit_profile_root: PathBuf) -> Result<Self> {
        let _leases = lease::directories(&explicit_profile_root)?;
        Ok(Self {
            root: explicit_profile_root,
        })
    }
    fn directory(&self) -> PathBuf {
        self.root.join("compatibility/states-v1")
    }
    pub fn load_reference(&self, reference: &Reference) -> Result<State> {
        if reference.schema != 1 || !valid_key(&reference.key) {
            return Err("Unsupported migration reference".into());
        }
        let _leases = lease::directories(&self.directory())?;
        let bytes = read(&self.directory().join(format!("{}.json", reference.key)))?;
        if digest(&bytes) != reference.key {
            return Err("Migration state hash mismatch; original retained".into());
        }
        let state: State = serde_json::from_slice(&bytes).map_err(error)?;
        state.validate()?;
        Ok(state)
    }
    pub fn load(&self, preferences: &Preferences) -> Result<Option<State>> {
        Reference::from_preferences(preferences)?
            .map(|reference| self.load_reference(&reference))
            .transpose()
    }
    fn publish(&self, state: &State) -> Result<Reference> {
        state.validate()?;
        let bytes = serde_json::to_vec_pretty(state).map_err(error)?;
        if bytes.len() > STATE_LIMIT {
            return Err("Encoded migration state exceeds budget".into());
        }
        let key = digest(&bytes);
        let mut leases = lease::directories(&self.root)?;
        let mut directory = self.root.clone();
        for name in ["compatibility", "states-v1"] {
            directory.push(name);
            match fs::create_dir(&directory) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(value) => return Err(error(value)),
            }
            leases.extend(lease::directories(&directory)?);
        }
        // MoveFileW needs an extended path here. The parent is already leased;
        // keep the generated leaf names and the stored bookmark paths as supplied.
        let directory = fs::canonicalize(&directory).map_err(error)?;
        let target = directory.join(format!("{key}.json"));
        if target.exists() {
            if read(&target)? != bytes {
                return Err("Existing immutable migration state differs; no overwrite".into());
            }
            return Ok(Reference { schema: 1, key });
        }
        let mut chosen = None;
        for _ in 0..32 {
            let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let temporary = directory.join(format!("write-{}-{id}.tmp", std::process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(1)
                .open(&temporary)
            {
                Ok(mut file) => {
                    file.write_all(&bytes)
                        .and_then(|_| file.sync_all())
                        .map_err(error)?;
                    drop(file);
                    chosen = Some(temporary);
                    break;
                }
                Err(value) if value.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(value) => return Err(error(value)),
            }
        }
        let temporary = chosen.ok_or("Migration temporary-name budget exceeded")?;
        if let Err(value) = fm_platform_windows::publish_no_replace(&temporary, &target) {
            if !target.exists() || read(&target)? != bytes {
                return Err(error(value));
            }
            // The unused owned temp is retained. No recursive cleanup or deletion.
        }
        if read(&target)? != bytes {
            return Err("Published migration state failed verification".into());
        }
        Ok(Reference { schema: 1, key })
    }
    pub fn prepare_import(&self, seed: &State, preferences: &Preferences) -> Result<Prepared> {
        seed.validate()?;
        if let Some(reference) = Reference::from_preferences(preferences)? {
            let existing = self.load_reference(&reference)?;
            if existing.origin != seed.origin {
                return Err("Another migration origin already exists; no merge guessed".into());
            }
            return Ok(Prepared {
                expected: Some(reference.clone()),
                visibility_change: None,
                reference,
                already_present: true,
            });
        }
        if seed.revision != 1 {
            return Err("Migration import seed must start at revision 1".into());
        }
        let reference = self.publish(seed)?;
        let prepared = Prepared {
            expected: None,
            visibility_change: Some((preferences.bookmark_bar_visible, seed.bar_visible)),
            reference,
            already_present: false,
        };
        prepared.apply_to(preferences)?;
        Ok(prepared)
    }
    pub fn prepare_update(
        &self,
        state: &State,
        preferences: &Preferences,
        expected: &Reference,
    ) -> Result<Prepared> {
        if Reference::from_preferences(preferences)?.as_ref() != Some(expected) {
            return Err("Stale migration reference; no settings replacement".into());
        }
        let old = self.load_reference(expected)?;
        if old.origin != state.origin || old.revision.checked_add(1) != Some(state.revision) {
            return Err("Stale migration origin/revision".into());
        }
        let reference = self.publish(state)?;
        let prepared = Prepared {
            expected: Some(expected.clone()),
            visibility_change: (state.bar_visible != old.bar_visible)
                .then_some((preferences.bookmark_bar_visible, state.bar_visible)),
            reference,
            already_present: false,
        };
        prepared.apply_to(preferences)?;
        Ok(prepared)
    }
}
