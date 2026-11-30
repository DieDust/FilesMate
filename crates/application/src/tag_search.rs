//! Bounded, identity-verified search within one tag or type. Runs only on the
//! existing tag worker. A stored location is a hint, never an open authorization.
use crate::tag_metadata::{PAGE_LIMIT, Scope, Store};
use fm_contracts::{Cancel, Entry, FileId, LocatedFile};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub revision: u64,
    pub scope: Scope,
    pub needle: String,
    pub after: FileId,
}
#[derive(Clone, Debug)]
pub struct Request {
    pub scope: Scope,
    pub text: String,
    pub after: Option<Cursor>,
    /// Maximum stored identities examined, not a promise of this many matches.
    pub limit: usize,
}
impl Request {
    pub fn validate(&self) -> Result<(), String> {
        let invalid_scope = match self.scope {
            Scope::Tag(id) => id <= 0,
            Scope::Type { id, color } => id.is_some_and(|id| id <= 0) || color.is_some_and(|rgb| rgb > 0xffffff),
        };
        if invalid_scope || self.limit == 0 || self.limit > PAGE_LIMIT
            || self.text.len() > 256 || self.text.chars().any(char::is_control)
            || self.after.as_ref().is_some_and(|c| c.needle.len() > 1024)
        {
            return Err("Invalid tag search request".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct Unavailable {
    pub file: LocatedFile,
    pub reason: String,
}
#[derive(Clone, Debug)]
pub struct Page {
    pub revision: u64,
    pub scope: Scope,
    pub needle: String,
    pub entries: Vec<Entry>,
    pub unavailable: Vec<Unavailable>,
    pub examined: usize,
    pub next: Option<Cursor>,
}
pub(crate) fn search(store: &Store, request: Request, expected: u64, cancel: &Cancel) -> Result<Page, String> {
    request.validate()?;
    let needle = request.text.trim().to_lowercase();
    if request.after.as_ref().is_some_and(|c| c.revision != expected || c.scope != request.scope || c.needle != needle) {
        return Err("Stale or mismatched tag search cursor".into());
    }
    if cancel.is_cancelled() { return Err("Tag search cancelled".into()); }
    let page = store.find_scope(request.scope, request.after.map(|c| c.after), request.limit)?;
    if page.revision != expected { return Err("Tag catalog changed; restart search".into()); }
    let mut result = Page { revision: page.revision, scope: request.scope, needle: needle.clone(),
        entries: Vec::new(), unavailable: Vec::new(), examined: page.files.len(),
        next: page.next.map(|after| Cursor { revision: page.revision, scope: request.scope, needle: needle.clone(), after }) };
    for file in page.files {
        if cancel.is_cancelled() { return Err("Tag search cancelled".into()); }
        match fm_platform_windows::resolve(&file, cancel) {
            Ok(entry) if entry.name.to_lowercase().contains(&needle) => result.entries.push(entry),
            Ok(_) => {},
            Err(error) => result.unavailable.push(Unavailable { file, reason: error.to_string() }),
        }
    }
    if cancel.is_cancelled() { return Err("Tag search cancelled".into()); }
    if store.revision()? != expected { return Err("Tag catalog changed during search; retry".into()); }
    Ok(result)
}
