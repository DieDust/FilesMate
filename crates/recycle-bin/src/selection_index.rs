//! One bounded namespace scan, caching only explicitly selected candidates.
use crate::{
    ErrorKind, Failure, MAX_ENTRIES, MAX_SELECTION, RecycleIdentity, RestoreRequest, SCHEMA,
};
use fm_contracts::Cancel;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RestoreLookupStats {
    pub scans: usize,
    pub visited: usize,
    /// Full metadata sets read during lookup, not individual native API calls.
    pub metadata_sets: usize,
    pub selected: usize,
    pub matched: usize,
    pub cache_peak: usize,
}
pub(crate) struct SelectionIndex<C> {
    pub stats: RestoreLookupStats,
    records: HashMap<RecycleIdentity, Result<C, Failure>>,
}
impl<C> SelectionIndex<C> {
    pub fn take(&mut self, selected: &RecycleIdentity) -> Result<C, Failure> {
        self.records.remove(selected).unwrap_or_else(|| {
            Err(Failure::new(
                ErrorKind::InvalidRequest,
                "Identity was not prepared or was already consumed",
            ))
        })
    }
}

pub(crate) fn resolve_selection<R, C: Clone>(
    selected: &[RecycleIdentity],
    cancel: &Cancel,
    limit: usize,
    next: &mut dyn FnMut() -> Result<Option<(Vec<u16>, R)>, Failure>,
    metadata: &mut dyn FnMut(R) -> Result<(RecycleIdentity, C), Failure>,
    progress: &mut dyn FnMut(),
) -> Result<SelectionIndex<C>, Failure> {
    RestoreRequest {
        schema: SCHEMA,
        selected: selected.to_vec(),
    }
    .validate()?;
    if limit == 0 || limit > MAX_ENTRIES || selected.len() > MAX_SELECTION {
        return Err(Failure::new(
            ErrorKind::InvalidRequest,
            "Invalid identity lookup budget",
        ));
    }
    let mut wanted: HashMap<Vec<u16>, Vec<&RecycleIdentity>> =
        HashMap::with_capacity(selected.len());
    for id in selected {
        wanted.entry(id.parsing_name.clone()).or_default().push(id);
    }
    let mut records = HashMap::with_capacity(selected.len());
    let mut stats = RestoreLookupStats {
        scans: 1,
        selected: selected.len(),
        ..RestoreLookupStats::default()
    };
    let mut stop = None;
    while !wanted.is_empty() {
        if cancel.is_cancelled() {
            stop = Some(Failure::new(
                ErrorKind::Cancelled,
                "Identity lookup cancelled",
            ));
            break;
        }
        if stats.visited == limit {
            stop = Some(Failure::new(
                ErrorKind::Limit,
                "Identity lookup budget reached",
            ));
            break;
        }
        let (name, raw) = match next() {
            Ok(Some(value)) => value,
            Ok(None) => break,
            Err(error) => {
                stop = Some(error);
                break;
            }
        };
        stats.visited += 1;
        if stats.visited.is_multiple_of(256) {
            progress();
        }
        if cancel.is_cancelled() {
            stop = Some(Failure::new(
                ErrorKind::Cancelled,
                "Identity lookup cancelled",
            ));
            break;
        }
        let Some(ids) = wanted.remove(&name) else {
            continue;
        };
        stats.metadata_sets += 1;
        match metadata(raw) {
            Ok((observed, candidate)) => {
                for id in ids {
                    let record = if id == &observed {
                        stats.matched += 1;
                        Ok(candidate.clone())
                    } else {
                        Err(Failure::new(
                            ErrorKind::StaleIdentity,
                            "Selected recycle generation changed",
                        ))
                    };
                    records.insert(id.clone(), record);
                }
            }
            Err(error) => {
                if error.kind == ErrorKind::Cancelled {
                    stop = Some(error);
                    break;
                }
                for id in ids {
                    records.insert(id.clone(), Err(error.clone()));
                }
            }
        }
        stats.cache_peak = stats.cache_peak.max(stats.matched);
    }
    // Cancellation invalidates every cached candidate. Incomplete scans preserve
    // individually verified matches and return an explicit failure for unresolved IDs.
    if cancel.is_cancelled()
        || stop
            .as_ref()
            .is_some_and(|error| error.kind == ErrorKind::Cancelled)
    {
        records.clear();
        stats.matched = 0;
        if !stop
            .as_ref()
            .is_some_and(|error| error.kind == ErrorKind::Cancelled)
        {
            stop = Some(Failure::new(
                ErrorKind::Cancelled,
                "Identity lookup cancelled",
            ));
        }
    }
    for id in selected {
        records.entry(id.clone()).or_insert_with(|| {
            Err(stop.clone().unwrap_or_else(|| {
                Failure::new(
                    ErrorKind::StaleIdentity,
                    "Selected identity is no longer in the Recycle Bin",
                )
            }))
        });
    }
    Ok(SelectionIndex { stats, records })
}
