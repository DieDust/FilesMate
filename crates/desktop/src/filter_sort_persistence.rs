//! Queue first, publish second; the existing Store remains the sole disk writer.
use fm_settings::{Preferences, Snapshot, filter_sort_settings::Draft};
use std::sync::mpsc::SyncSender;

pub(crate) struct Queued {
    pub snapshot: Snapshot,
    pub draft: Draft,
}
pub(crate) fn queue(
    current: &Preferences,
    revision: u64,
    saved: u64,
    writable: bool,
    compatibility_pending: bool,
    draft: &Draft,
    tx: &SyncSender<Snapshot>,
) -> Result<Option<Queued>, String> {
    if compatibility_pending {
        return Err("Compatibility confirmation is still saving".into());
    }
    if !writable {
        return Err("Filter/sort settings are read-only".into());
    }
    let preferences = draft.apply_to(current)?;
    let changed = serde_json::to_value(&preferences).map_err(|e| e.to_string())?
        != serde_json::to_value(current).map_err(|e| e.to_string())?;
    if !changed && saved >= revision {
        return Ok(None);
    }
    // Unchanged but not yet durable is an explicit retry, with a fresh receipt revision.
    let revision = revision
        .checked_add(1)
        .ok_or("Settings revision exhausted")?;
    let accepted = Draft::open(&preferences)?;
    let snapshot = Snapshot {
        schema: fm_settings::SCHEMA,
        revision,
        preferences,
    };
    tx.try_send(snapshot.clone())
        .map_err(|e| format!("Filter/sort settings not queued: {e}"))?;
    Ok(Some(Queued {
        snapshot,
        draft: accepted,
    }))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Receipt {
    Saving,
    Saved,
    Failed(String),
}
pub(crate) fn receipt(target: u64, saved: u64, failure: Option<&(u64, String)>) -> Receipt {
    if saved >= target {
        Receipt::Saved
    } else if let Some((_, error)) = failure.filter(|(revision, _)| *revision >= target) {
        Receipt::Failed(error.clone())
    } else {
        Receipt::Saving
    }
}
