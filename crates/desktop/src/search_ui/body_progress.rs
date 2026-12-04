use crate::body_content::{Hit, indexed};
use fm_contracts::{Cancel, SearchRanking};
use gpui::BackgroundExecutor;
use std::time::Instant;

pub(crate) enum Update {
    Rows(Vec<Hit>),
    Progress(String),
    Finished(Result<String, String>),
}

pub(crate) fn start(query: indexed::Query, cancel: Cancel, executor: &BackgroundExecutor)
    -> async_channel::Receiver<Update> {
    // Results and indexing progress share the same query cancellation token.
    let (sender, receiver) = async_channel::unbounded();
    executor.spawn(async move {
        let final_state = indexed::search(query, &cancel, |rows| {
            let _ = sender.try_send(Update::Rows(rows));
        }, |status| {
            let _ = sender.try_send(Update::Progress(status));
        });
        let _ = sender.try_send(Update::Finished(final_state));
    }).detach();
    receiver
}

pub(crate) fn start_names(query: indexed::Query, ranking: SearchRanking, cancel: Cancel, executor: &BackgroundExecutor)
    -> async_channel::Receiver<Vec<Hit>> {
    let (sender, receiver) = async_channel::bounded(2);
    executor.spawn(async move {
        let Ok(rows) = indexed::names(&query, ranking, &cancel) else { return; };
        let mut rows = rows.into_iter();
        while !cancel.is_cancelled() {
            let batch: Vec<_> = rows.by_ref().take(128).collect();
            if batch.is_empty() || sender.send(batch).await.is_err() { break; }
        }
    }).detach();
    receiver
}

pub(crate) fn record_first_batch(surface: &str, lane: &str, ticket: u64, started: Instant, rows: usize) {
    crate::record(serde_json::json!({
        "event": "body_search_ui_first_batch", "surface": surface, "lane": lane,
        "ticket": ticket, "elapsed_ms": started.elapsed().as_millis(), "rows": rows,
    }));
}
