//! Explicit queries sent to the process that owns the authenticated index hosts.
use super::{backend, wire, LocatedFile, IndexDirectoryScope, Cancel};
use std::sync::{Arc, OnceLock};

#[derive(serde::Serialize, serde::Deserialize)]
pub enum QueryRequest {
    Status,
    #[cfg(feature = "experimental-native-filename-index")]
    DocumentStamp { directory: Option<IndexDirectoryScope> },
    Verify { revision: u64 },
    Directory { revision: u64, directory: LocatedFile },
    Search { query: wire::Query, revision: u64, refresh: bool },
}

#[derive(serde::Serialize, serde::Deserialize)]
pub enum QueryReply {
    Status(u64),
    #[cfg(feature = "experimental-native-filename-index")]
    DocumentStamp(super::NativeDocumentStamp),
    Verified,
    Directory(IndexDirectoryScope),
    Search { revision: u64, hits: Vec<wire::Hit>,
        #[serde(default, skip_serializing_if = "Option::is_none")] matched: Option<usize> },
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Request {
    pub owner: u32,
    pub authority: u64,
    pub query: QueryRequest,
}

impl Request {
    /// Body discovery has its own bounded queue and does not delay ordinary filename queries.
    pub fn is_document_discovery(&self) -> bool {
        match &self.query {
            #[cfg(feature = "experimental-native-filename-index")]
            QueryRequest::DocumentStamp { .. } => true,
            QueryRequest::Search { query, .. } => query.document_candidates,
            _ => false,
        }
    }
}

type Bridge = dyn Fn(Request, &Cancel) -> Result<QueryReply, String> + Send + Sync;
static CALL: OnceLock<Arc<Bridge>> = OnceLock::new();

pub fn install(call: Arc<Bridge>) -> Result<(), String> {
    CALL.set(call).map_err(|_| "Index query owner is already set".into())
}

pub(super) fn enabled() -> bool { CALL.get().is_some() }

pub(super) fn invoke(query: QueryRequest, owner: u32, authority: u64, cancel: &Cancel) -> Result<QueryReply, String> {
    if cancel.is_cancelled() { return Err("Query cancelled".into()); }
    let call = CALL.get().ok_or("Index query owner is unavailable")?;
    call(Request { owner, authority, query }, cancel)
}

pub fn serve(request: Request, cancel: &Cancel) -> Result<QueryReply, String> {
    if enabled() || request.owner != std::process::id() || request.authority != backend::epoch() || cancel.is_cancelled() {
        return Err("Search source changed".into());
    }
    let endpoint = backend::serving_endpoints().into_iter().next().ok_or("No search source is available")?;
    let native = endpoint.is_native();
    let config = endpoint.config;
    let result = match request.query {
        QueryRequest::Status => backend::status(&config, cancel).map(QueryReply::Status),
        #[cfg(feature = "experimental-native-filename-index")]
        QueryRequest::DocumentStamp { directory } if native =>
            backend::document_stamp(directory.as_ref(), cancel).map(QueryReply::DocumentStamp),
        #[cfg(feature = "experimental-native-filename-index")]
        QueryRequest::DocumentStamp { .. } => Err("Native document scope is unavailable".into()),
        QueryRequest::Verify { revision } => {
            backend::verify_display_batch(&config, revision, cancel).map(|()| QueryReply::Verified)
        }
        QueryRequest::Directory { revision, directory } => {
            let scope = fm_index::read_scope::ReadScope::ordinary();
            let source = scope.inspect(&directory.path).map_err(|error| error.to_string())?;
            if !source.is_dir || source.is_link || source.file != directory {
                return Err("Indexed directory identity changed".into());
            }
            backend::bind_directory(request.authority, revision, directory, cancel).map(QueryReply::Directory)
        }
        QueryRequest::Search { query, revision, refresh } => {
            if !native {
                super::filename_grammar::check(&query.text)?;
                query.encode().map_err(|error| error.to_string())?;
            }
            if let Some(directory) = &query.directory {
                let scope = fm_index::read_scope::ReadScope::ordinary();
                let source = scope.inspect(&directory.directory.path).map_err(|error| error.to_string())?;
                if !source.is_dir || source.is_link || source.file != directory.directory {
                    return Err("Indexed directory identity changed".into());
                }
            }
            let intent = if refresh { backend::QueryIntent::Refresh } else { backend::QueryIntent::Initial };
            backend::query(&config, &query, revision, cancel, intent)
                .map(|(revision, hits, matched)| QueryReply::Search { revision, hits, matched })
        }
    };
    if request.authority != backend::epoch() || cancel.is_cancelled() {
        return Err("Search source changed".into());
    }
    result
}
