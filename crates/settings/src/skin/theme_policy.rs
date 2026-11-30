//! Persisted policy with an independent retained mode for legacy profiles and unavailable OS appearance.
use crate::{Preferences, Snapshot};
use std::sync::mpsc::SyncSender;
use fm_contracts::{Skin, ThemeSnapshot};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePolicy {
    Fixed(Skin),
    System,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemAppearance {
    Light,
    Dark,
}
impl ThemePolicy {
    pub fn resolve(self, retained: Skin, appearance: Option<SystemAppearance>) -> Skin {
        match self {
            Self::Fixed(skin) => skin,
            Self::System => match appearance {
                Some(SystemAppearance::Light) => Skin::Light,
                Some(SystemAppearance::Dark) => Skin::Dark,
                None => retained,
            },
        }
    }
    pub fn theme(
        self,
        preferences: &Preferences,
        appearance: Option<SystemAppearance>,
        revision: u64,
    ) -> ThemeSnapshot {
        let mut effective = preferences.clone();
        effective.skin = self.resolve(preferences.skin, appearance);
        effective.theme(revision)
    }
}

/// Only a missing field is legacy fallback. Explicit null or unknown enum values are rejected.
pub(crate) fn deserialize_policy<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<ThemePolicy>, D::Error> {
    ThemePolicy::deserialize(deserializer).map(Some)
}

impl Preferences {
    pub fn theme_policy(&self) -> ThemePolicy {
        self.theme_policy.unwrap_or(ThemePolicy::Fixed(self.skin))
    }
    pub fn set_theme_policy(&mut self, policy: ThemePolicy) {
        if let ThemePolicy::Fixed(mode) = policy { self.skin = mode; }
        self.theme_policy = Some(policy);
    }
}

/// Admit through the existing settings queue before publishing a different live policy.
/// Reuses skin's bounded serialization/revision checks; unrelated preferences are retained.
pub fn queue_policy(prefs: &Preferences, revision: u64, policy: ThemePolicy, tx: &SyncSender<Snapshot>) -> Result<Snapshot, String> {
    let mut next = prefs.clone();
    next.set_theme_policy(policy);
    super::queue_preferences(next, revision, tx)
}
