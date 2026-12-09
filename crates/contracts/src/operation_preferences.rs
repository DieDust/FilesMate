//! Independent preference values; integration owns adding fields to persisted Preferences.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConflictPolicy {
    #[default]
    Ask,
    Skip,
    KeepBoth,
    Replace,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeletePolicy {
    /// Preserve the established recoverable Recycle command.
    #[default]
    Recycle,
    ConfirmRecycle,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OperationPreferences {
    pub conflict: ConflictPolicy,
    pub delete: DeletePolicy,
    pub permanent_delete: bool,
    pub confirm_permanent_delete: bool,
    pub show_progress: bool,
    pub show_notification_cards: bool,
    /// Active product Undo/Redo limit. Resolved older receipts are archived without deleting objects.
    /// Isolated acceptance mode retains its strict admission limit.
    pub history_limit: usize,
    /// Optional completion notices only; errors and uncertainty remain mandatory.
    pub notify: bool,
}
impl Default for OperationPreferences {
    fn default() -> Self {
        Self {
            conflict: ConflictPolicy::Ask,
            delete: DeletePolicy::Recycle,
            permanent_delete: false,
            confirm_permanent_delete: true,
            show_progress: true,
            show_notification_cards: true,
            history_limit: 32,
            notify: true,
        }
    }
}
impl OperationPreferences {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=32).contains(&self.history_limit) {
            return Err("Active history limit must be 1..=32; archived receipts never delete retained objects".into());
        }
        Ok(())
    }
}
/// Optional local replacement safety copies only. Configuration backups and mandatory
/// Windows Recycle/undo receipts are separate and are never disabled by this setting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileBackupPreferences {
    pub enabled: bool,
}
impl FileBackupPreferences {
    pub fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}
