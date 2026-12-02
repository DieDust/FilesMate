//! Integration seam for authentic outer Preferences and the current Store queue.
//! No extra setting, no renderer/validator/engine dispatch, no file I/O.
//! Place alongside sealed compat_order.rs, not the retired nested enum stage.
use super::compat_order::{self, Error as RuleError, Lane, Rank, KEY};
use fm_settings::{Preferences, Snapshot, SCHEMA};
use serde_json::Value;
use std::sync::mpsc::{SyncSender, TrySendError};

use fm_contracts::SearchResultType as Type;

pub(crate) const REGISTERED_APPS: &str = "registered_apps";
pub(crate) const FILE_TYPES: [(&str, Type); 7] = [
    ("shortcut", Type::Shortcut), ("application", Type::Application), ("document", Type::Document),
    ("image", Type::Image), ("media", Type::Media), ("folder", Type::Folder), ("other", Type::Other),
];

pub(crate) const DEFAULT_CUSTOM_ORDER: [&str; 8] = [
    REGISTERED_APPS, "folder", "document", "image", "media", "shortcut", "application", "other",
];

pub(crate) fn displayed_order(prefs: &Preferences) -> Vec<&'static str> {
    let mut order = Vec::with_capacity(FILE_TYPES.len() + 1);
    if let Effective::Valid(rank) = read_effective(prefs) {
        let observed = if rank.mirror_conflict() { &rank.observed_legacy } else { &rank.order };
        for name in observed {
            if name == REGISTERED_APPS { order.push(REGISTERED_APPS); }
            else if let Some((key, _)) = FILE_TYPES.into_iter().find(|(key, _)| name == key) { order.push(key); }
        }
        if rank.lane == Lane::Legacy && !order.contains(&REGISTERED_APPS) {
            order.insert(0, REGISTERED_APPS);
        }
    }
    for (name, _) in FILE_TYPES {
        if !order.contains(&name) { order.push(name); }
    }
    if !order.contains(&REGISTERED_APPS) { order.push(REGISTERED_APPS); }
    order
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Effective {
    Valid(Rank),
    // Scoped to this ranking feature. Never substitute an old/raw selection.
    Unavailable(RuleError),
    EncodingUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Availability {
    Neutral,
    ExplicitAppsFirst,
    RequiresTypedFiles,
    MirrorConflict,
    Unavailable,
}

impl Effective {
    /// This reports scope-independent capabilities, not current query admission.
    /// A caller may label ExplicitAppsFirst only on the existing current
    /// admitted Quick All/Global best-match app lane, never for raw file search.
    pub(crate) fn availability(&self) -> Availability {
        let Self::Valid(rank) = self else { return Availability::Unavailable; };
        if rank.mirror_conflict() { return Availability::MirrorConflict; }
        if !rank.projected().is_empty() { return Availability::RequiresTypedFiles; }
        if rank.lane == Lane::Canonical && !rank.order.is_empty() {
            // The trusted parser admits exactly one remaining non-file kind
            // and disallows any duplicate.
            Availability::ExplicitAppsFirst
        } else {
            Availability::Neutral
        }
    }
}

pub(crate) fn read_effective(p: &Preferences) -> Effective {
    let Ok(raw) = serde_json::to_value(&p.search.ranking.type_priority) else {
        return Effective::EncodingUnavailable;
    };
    // Reuse the sealed parser without serializing/allocating unrelated prefs.
    let mut view = serde_json::json!({"search":{"ranking":{"type_priority":raw}}});
    if let Some(envelope) = p.extensions.get(KEY) {
        let Some(obj) = envelope.as_object() else {
            return Effective::Unavailable(RuleError::Shape("order extension"));
        };
        let Some(version) = obj.get("version").and_then(Value::as_u64) else {
            return Effective::Unavailable(RuleError::Shape("order version"));
        };
        if version != compat_order::VERSION {
            return Effective::Unavailable(RuleError::UnsupportedVersion(version));
        }
        let Some(order) = obj.get("order").and_then(Value::as_array) else {
            return Effective::Unavailable(RuleError::Shape("canonical order missing or invalid"));
        };
        if order.len() > 8 {
            return Effective::Unavailable(RuleError::Shape("type count"));
        }
        if order.iter().any(|kind| kind.as_str().is_none_or(|s| s.len() > 24)) {
            return Effective::Unavailable(RuleError::Shape("type name"));
        }
        // Read path is bounded even if a future/opaque peer value is large.
        // Its complete bytes still ride the whole writer snapshot, unchanged.
        view[KEY] = serde_json::json!({"version":version,"order":order});
    }
    match compat_order::read(&view) {
        Ok(rank) => Effective::Valid(rank),
        Err(error) => Effective::Unavailable(error),
    }
}

/// Returns a changed effective value for the app query owner's subscription.
/// Extension peers and unrelated settings do not invalidate a current query.
/// Initial hydrate must separately use read_effective; subscriptions are not
/// initial loads. This function does not replay, poll or start any query.
pub(crate) fn effective_change(before: &Preferences, after: &Preferences) -> Option<Effective> {
    if before.search.ranking.type_priority == after.search.ranking.type_priority
        && before.extensions.get(KEY) == after.extensions.get(KEY)
    {
        return None;
    }
    let before = read_effective(before);
    let after = read_effective(after);
    (before != after).then_some(after)
}

#[derive(Debug)]
pub(crate) enum SaveError {
    ReadOnly,
    Rule(RuleError),
    Encode(serde_json::Error),
    TypedValidation(String),
    QueueFull,
    QueueClosed,
}

/// Authoritative queue-before-publish boundary. The caller must invoke this
/// on the owning serialized settings entity while the source state and writer
/// are current, and after authorizing the same captured editor generation.
/// Returns a pending/accepted snapshot; this is not a durable save receipt.
/// On failure or unchanged values, nothing is sent and source stays immutable.
pub(crate) fn queue_order_edit(
    tx: &SyncSender<Snapshot>,
    current: &Preferences,
    writable: bool,
    current_revision: u64,
    captured_revision: u64,
    requested: &Value,
) -> Result<Option<Snapshot>, SaveError> {
    if !writable { return Err(SaveError::ReadOnly); }
    if current_revision != captured_revision {
        return Err(SaveError::Rule(RuleError::Stale));
    }
    let source = Snapshot { schema: SCHEMA, revision: current_revision, preferences: current.clone() };
    let value = serde_json::to_value(source).map_err(SaveError::Encode)?;
    let Some(edit) = compat_order::plan_edit(&value, u64::from(SCHEMA), captured_revision, requested)
        .map_err(SaveError::Rule)?
    else { return Ok(None); };
    let complete: Snapshot = serde_json::from_value(edit.snapshot).map_err(SaveError::Encode)?;
    complete.preferences.validate().map_err(SaveError::TypedValidation)?;
    tx.try_send(complete.clone()).map_err(|e| match e {
        TrySendError::Full(_) => SaveError::QueueFull,
        TrySendError::Disconnected(_) => SaveError::QueueClosed,
    })?;
    Ok(Some(complete))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc::{sync_channel, TryRecvError};

    #[test]
    fn apps_only_queues_one_whole_update_despite_unchanged_raw_order() {
        let (tx,rx) = sync_channel(1);
        let mut p = Preferences::default();
        p.extensions.insert("opaque_peer".into(),json!({"leave":true}));
        let accepted = queue_order_edit(&tx,&p,true,2,2,&json!(["registered_apps"]))
            .unwrap().unwrap();
        let queued = rx.try_recv().unwrap();
        assert_eq!(serde_json::to_value(&accepted).unwrap(),serde_json::to_value(&queued).unwrap());
        assert!(matches!(rx.try_recv(),Err(TryRecvError::Empty)));
        assert_eq!(accepted.revision,3);
        assert_eq!(p.search.ranking.type_priority,accepted.preferences.search.ranking.type_priority);
        assert_eq!(accepted.preferences.extensions["opaque_peer"],p.extensions["opaque_peer"]);
        assert!(!p.extensions.contains_key(KEY));
        assert_eq!(effective_change(&p,&accepted.preferences).unwrap().availability(),Availability::ExplicitAppsFirst);
        assert!(queue_order_edit(&tx,&accepted.preferences,true,3,3,&json!(["registered_apps"])).unwrap().is_none());
        assert!(matches!(rx.try_recv(),Err(TryRecvError::Empty)));
    }

    #[test]
    fn no_publish_for_full_closed_readonly_or_stale() {
        let p = Preferences::default();
        let frozen = serde_json::to_value(&p).unwrap();
        let (tx,rx) = sync_channel(0);
        let wanted = json!(["registered_apps"]);
        assert!(matches!(queue_order_edit(&tx,&p,true,0,0,&wanted),Err(SaveError::QueueFull)));
        drop(rx);
        assert!(matches!(queue_order_edit(&tx,&p,true,0,0,&wanted),Err(SaveError::QueueClosed)));
        assert!(matches!(queue_order_edit(&tx,&p,true,1,0,&wanted),Err(SaveError::Rule(RuleError::Stale))));
        assert!(matches!(queue_order_edit(&tx,&p,false,0,0,&wanted),Err(SaveError::ReadOnly)));
        assert_eq!(frozen,serde_json::to_value(&p).unwrap());
    }

    #[test]
    fn extension_only_semantics_and_historical_edits_are_observed_honestly() {
        let mut p = Preferences::default();
        let mut q = p.clone();
        q.reduce_motion = !p.reduce_motion;
        assert!(effective_change(&p,&q).is_none());
        p.extensions.insert(KEY.into(),json!({"version":1,"order":["registered_apps"],"opaque":0}));
        assert_eq!(read_effective(&p).availability(),Availability::ExplicitAppsFirst);
        q=p.clone();
        q.extensions.get_mut(KEY).unwrap()["opaque"] = json!(1);
        assert!(effective_change(&p,&q).is_none());
        let mut raw_conflict=q.clone();
        raw_conflict.search.ranking.type_priority = serde_json::from_value(json!(["folder"])).unwrap();
        assert_eq!(effective_change(&q,&raw_conflict).unwrap().availability(),Availability::MirrorConflict);
        q.extensions.get_mut(KEY).unwrap()["version"] = json!(9);
        assert_eq!(effective_change(&p,&q).unwrap().availability(),Availability::Unavailable);
        p.search.ranking.type_priority = serde_json::from_value(json!(["folder"])).unwrap();
        p.extensions.get_mut(KEY).unwrap()["order"] = json!(["folder","registered_apps"]);
        assert_eq!(read_effective(&p).availability(),Availability::RequiresTypedFiles);
    }
}
