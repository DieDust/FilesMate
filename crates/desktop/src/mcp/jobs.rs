//! Approval-bound writes run off the stdio dispatcher. The journal is evidence,
//! never authority: neither an id nor a stored record can resume a command.
use super::{
    ToolContext,
    clients::{access, storage},
    policy, tools,
};
use fm_settings::localization::{self, Language};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    fs::{self, File},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_RECORDS: usize = 64;
const RETENTION: u64 = 7 * 24 * 3600;
const REPLAY_WINDOW: u64 = 120;
const PAGE: usize = 100;
const MAX_ACTIVE: usize = 16;

#[derive(Default)]
pub(super) struct Connection {
    pub closing: Arc<AtomicBool>,
    tasks: RefCell<Vec<thread::JoinHandle<()>>>,
    writer: Option<RefCell<Writer>>,
}
impl Drop for Connection {
    fn drop(&mut self) {
        if !self.tasks.get_mut().is_empty() {
            self.closing.store(true, Ordering::Release);
        }
        for handle in self.tasks.get_mut().drain(..) {
            let _ = handle.join();
        }
    }
}

impl Connection {
    // EOF revokes unconfirmed work. After commit, finish accounting even if the
    // transport vanishes. A forced process exit is reconciled from the lease.
    pub fn disconnected(&self) -> bool {
        self.closing.load(Ordering::Acquire)
            && self
                .writer
                .as_ref()
                .is_some_and(|w| w.borrow().row.state != State::Running)
    }
    pub fn waiting(&self, ctx: &ToolContext, count: usize) -> Result<(), String> {
        if let Some(w) = &self.writer {
            policy::current(ctx, false)?;
            let mut w = w.borrow_mut();
            w.row.count = Some(count);
            w.transition(State::PendingApproval)?;
            w.signal();
        }
        Ok(())
    }
    fn gate(
        &self,
        ctx: &ToolContext,
        name: &str,
        mut keep_alive: impl FnMut() -> Result<(), String>,
    ) -> Result<Option<File>, String> {
        let Some(writer) = &self.writer else {
            return Ok(None);
        };
        let path = writer.borrow().store.dir.parent().unwrap().join(name);
        let mut last = std::time::Instant::now();
        let mut delay = 10;
        loop {
            policy::current(ctx, false)?;
            if let Some(file) = writer.borrow().store.try_lock(&path)? {
                return Ok(Some(file));
            }
            if last.elapsed() >= Duration::from_secs(1) {
                keep_alive()?;
                last = std::time::Instant::now();
            }
            thread::sleep(Duration::from_millis(delay));
            delay = (delay * 2).min(160);
        }
    }
    pub fn launch(&self, ctx: &ToolContext) -> Result<Option<File>, String> {
        self.gate(ctx, "review-launch.lock", || Ok(()))
    }
    pub fn running(&self, ctx: &ToolContext) -> Result<(), String> {
        self.commit(ctx, || Ok(()))
    }
    // Never hold an execution lock while awaiting a person's decision.
    pub fn commit(
        &self,
        ctx: &ToolContext,
        keep_alive: impl FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(w) = &self.writer {
            let turn = self.gate(ctx, "commit.lock", keep_alive)?;
            policy::current(ctx, true)?;
            let mut w = w.borrow_mut();
            w.turn = turn;
            w.transition(State::Running)?;
            if ctx.cancel.is_cancelled() || self.closing.load(Ordering::Acquire) {
                return Err("MCP_CANCELLED".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum State {
    Queued,
    PendingApproval,
    Running,
    Completed,
    Partial,
    Failed,
    Cancelled,
    Unknown,
}
impl State {
    fn done(self) -> bool {
        !matches!(self, Self::Queued | Self::PendingApproval | Self::Running)
    }
    fn key(self) -> &'static str {
        match self {
            Self::Queued => "mcp.job.queued",
            Self::PendingApproval => "mcp.job.pending",
            Self::Running => "mcp.job.running",
            Self::Completed => "mcp.job.completed",
            Self::Partial => "mcp.job.partial",
            Self::Failed => "mcp.job.failed",
            Self::Cancelled => "mcp.review.cancelled",
            Self::Unknown => "mcp.review.unknown",
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn error(lang: Language, code: &str, key: &'static str) -> String {
    format!("{code} · {}", localization::text(lang, key))
}
fn unavailable(lang: Language) -> String {
    error(lang, "MCP_JOB_STORAGE", "mcp.job.storage")
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Record {
    id: String,
    tool: String,
    fingerprint: String,
    request: Option<String>,
    state: State,
    count: Option<usize>,
    updated: u64,
    receipt: bool,
}
impl Record {
    fn recover(&mut self) {
        if !self.state.done() {
            self.state = if self.state == State::Running {
                State::Unknown
            } else {
                State::Cancelled
            };
        }
    }
    fn info(&self, lang: Language) -> Value {
        let mut out = json!({"job_id":self.id,"tool":self.tool,"status":self.state,
            "done":self.state.done(),"updated_unix":self.updated,
            "message":localization::text(lang,self.state.key())});
        if let Some(n) = self.count {
            out["item_count"] = json!(n);
        }
        if self.state.done() {
            out["ok"] = json!(self.state == State::Completed);
            out["receipt_available"] = json!(self.receipt);
        }
        out
    }
    fn matches(&self, fp: &str, key: Option<&str>, lang: Language) -> Result<bool, String> {
        if key.is_some() && key == self.request.as_deref() {
            if fp != self.fingerprint {
                return Err(error(lang, "MCP_REQUEST_CONFLICT", "mcp.job.conflict"));
            }
            return Ok(true);
        }
        Ok(fp == self.fingerprint
            && (!self.state.done()
                || self.state == State::Unknown
                || (key.is_none()
                    && matches!(self.state, State::Completed | State::Partial)
                    && now().saturating_sub(self.updated) < REPLAY_WINDOW)))
    }
}

// One small index per local registration, grant revision, profile and CLI
// boundary. Aggregate queries are reserved for registered clients. Manual
// connections must keep the unguessable job id to recover a receipt.
struct Store {
    dir: PathBuf,
    lang: Language,
    managed: bool,
}
impl Store {
    fn new(ctx: &ToolContext) -> Result<Self, String> {
        let lang = policy::language(ctx);
        let registration = ctx.auth.registration();
        let scope = serde_json::to_vec(&(
            registration,
            &ctx.settings_dir,
            &ctx.data_dir,
            &ctx.allowed_roots,
        ))
        .map_err(|_| unavailable(lang))?;
        let dir = access::jobs_dir()
            .map_err(|_| unavailable(lang))?
            .join(format!("{:x}", Sha256::digest(scope)));
        storage::check(&dir).map_err(|_| unavailable(lang))?;
        Ok(Self {
            dir,
            lang,
            managed: registration.is_some(),
        })
    }
    fn try_lock(&self, path: &std::path::Path) -> Result<Option<File>, String> {
        let err = || unavailable(self.lang);
        fs::create_dir_all(&self.dir).map_err(|_| err())?;
        storage::check(&path).map_err(|_| err())?;
        let f = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| err())?;
        match f.try_lock() {
            Ok(()) => Ok(Some(f)),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(_) => Err(err()),
        }
    }
    // Only hold the journal lock while reading/replacing the small index. Each
    // live worker has a separate OS lease so a crash cannot orphan its peers.
    fn index_lock(&self) -> Result<File, String> {
        let start = std::time::Instant::now();
        let p = self.dir.join("active.lock");
        loop {
            if let Some(f) = self.try_lock(&p)? {
                return Ok(f);
            }
            if start.elapsed() > Duration::from_secs(2) {
                return Err(unavailable(self.lang));
            }
            thread::sleep(Duration::from_millis(4));
        }
    }
    fn lease(&self, id: &str) -> Result<Option<File>, String> {
        debug_assert!(access::valid(id));
        self.try_lock(&self.dir.join(format!("{id}.lock")))
    }
    fn save(&self, before: Option<&str>, rows: &[Record]) -> Result<(), String> {
        let raw = serde_json::to_string(rows).map_err(|_| unavailable(self.lang))?;
        storage::swap(&self.dir.join("index.json"), before, Some(&raw))
            .map_err(|_| unavailable(self.lang))
    }
    fn load(&self) -> Result<(Option<String>, Vec<Record>), String> {
        let fail = || unavailable(self.lang);
        let text = storage::read(&self.dir.join("index.json")).map_err(|_| fail())?;
        let mut entries: Vec<Record> =
            serde_json::from_str(text.as_deref().unwrap_or("[]")).map_err(|_| fail())?;
        if entries.len() > MAX_RECORDS || entries.iter().any(|r| !access::valid(&r.id)) {
            return Err(fail());
        }
        for row in &mut entries {
            if !row.state.done() && self.lease(&row.id)?.is_some() {
                row.recover()
            }
        }
        Ok((text, entries))
    }
    fn receipt_path(&self, id: &str) -> PathBuf {
        debug_assert!(access::valid(id));
        self.dir.join(format!("{id}.json"))
    }
    fn detail(&self, row: &Record, offset: usize, limit: usize) -> Result<Value, String> {
        let mut info = row.info(self.lang);
        if row.receipt {
            let raw = storage::read(&self.receipt_path(&row.id))
                .map_err(|_| unavailable(self.lang))?
                .ok_or_else(|| unavailable(self.lang))?;
            let mut result: Value =
                serde_json::from_str(&raw).map_err(|_| unavailable(self.lang))?;
            for field in ["results", "items"] {
                if let Some(items) = result.get_mut(field).and_then(Value::as_array_mut) {
                    let n = items.len();
                    let end = offset.saturating_add(limit).min(n);
                    items.truncate(end);
                    items.drain(..offset.min(end));
                    info["total_items"] = json!(n);
                    info["next_offset"] = if end < n { json!(end) } else { Value::Null };
                    break;
                }
            }
            info["result"] = result;
        }
        Ok(info)
    }
    fn query(&self, args: &Value) -> Result<Value, String> {
        let invalid = || error(self.lang, "MCP_JOB_NOT_FOUND", "mcp.job.not_found");
        let (_, entries) = {
            let _index = self.index_lock()?;
            self.load()?
        };
        let offset = args
            .get("offset")
            .map(|n| {
                n.as_u64()
                    .and_then(|x| usize::try_from(x).ok())
                    .ok_or_else(invalid)
            })
            .transpose()?
            .unwrap_or(0);
        let limit = args
            .get("limit")
            .map(|n| {
                n.as_u64()
                    .filter(|x| (1..=200).contains(x))
                    .ok_or_else(invalid)
            })
            .transpose()?
            .unwrap_or(PAGE as u64) as usize;
        if let Some(id) = args.get("job_id") {
            let id = id
                .as_str()
                .filter(|v| access::valid(v))
                .ok_or_else(invalid)?;
            let r = entries.iter().find(|x| x.id == id).ok_or_else(invalid)?;
            return self.detail(r, offset, limit);
        }
        if !self.managed {
            return Err(invalid());
        }
        let page = entries
            .iter()
            .skip(offset)
            .take(limit)
            .map(|r| r.info(self.lang))
            .collect::<Vec<_>>();
        let end = offset.saturating_add(page.len());
        Ok(json!({"jobs":page,"next_offset":(end<entries.len()).then_some(end)}))
    }
}

struct Writer {
    store: Store,
    row: Record,
    turn: Option<File>,
    ack: Option<mpsc::Sender<Value>>,
    _lease: File,
}
impl Writer {
    fn transition(&mut self, state: State) -> Result<(), String> {
        let _index = self.store.index_lock()?;
        let (before, mut rows) = self.store.load()?;
        let current = rows
            .iter_mut()
            .find(|r| r.id == self.row.id && !r.state.done())
            .ok_or_else(|| unavailable(self.store.lang))?;
        self.row.state = state;
        self.row.updated = now();
        *current = self.row.clone();
        self.store.save(before.as_deref(), &rows)
    }
    fn signal(&mut self) {
        if let Some(tx) = self.ack.take() {
            let _ = tx.send(self.row.info(self.store.lang));
        }
    }
    fn finish(&mut self, result: Result<Value, String>) -> Result<(), String> {
        let (state, result) = match result {
            Ok(v) => (classify(&v), v),
            Err(e) => {
                let state = if e.starts_with("MCP_RESULT_UNKNOWN") {
                    State::Unknown
                } else if e.starts_with("MCP_CANCELLED") {
                    State::Cancelled
                } else if self.row.state == State::Running && !e.starts_with("MCP_NOT_STARTED") {
                    State::Unknown
                } else {
                    State::Failed
                };
                (state, json!({"error":e}))
            }
        };
        let file = self.store.receipt_path(&self.row.id);
        let text = result.to_string();
        self.row.receipt =
            text.len() <= 16 * 1024 * 1024 && storage::swap(&file, None, Some(&text)).is_ok();
        // A missing receipt must never look like an all-clear for a write.
        self.transition(
            if !self.row.receipt && matches!(state, State::Partial | State::Completed) {
                State::Unknown
            } else {
                state
            },
        )?;
        if let Some(tx) = self.ack.take() {
            if let Ok(v) = self.store.detail(&self.row, 0, PAGE) {
                let _ = tx.send(v);
            }
        }
        Ok(())
    }
}
fn classify(v: &Value) -> State {
    let mut successes = 0;
    let mut failures = 0;
    for item in v["results"]
        .as_array()
        .or_else(|| v["items"].as_array())
        .into_iter()
        .flatten()
    {
        match item["status"].as_str() {
            Some("unknown") => return State::Unknown,
            Some(
                "error" | "failed" | "cancelled" | "skipped" | "skipped_conflict" | "conflict"
                | "blocked" | "excluded_by_user",
            ) => failures += 1,
            Some("ok" | "recycled") => successes += 1,
            _ => match item["ok"].as_bool() {
                Some(true) => successes += 1,
                Some(false) => failures += 1,
                None => {}
            },
        }
    }
    if failures > 0 || v["ok"] == false || v["failed"].as_u64().unwrap_or(0) > 0 {
        if successes > 0 {
            State::Partial
        } else {
            State::Failed
        }
    } else {
        State::Completed
    }
}

fn asynchronous(name: &str, args: &Value) -> bool {
    match name {
        "create_directory" => true,
        "recycle_files" | "batch_transfer" | "batch_organize" | "batch_rename" => {
            args["dry_run"] == false
        }
        "recycle_bin_manage" => args["action"] == "restore",
        "collection_manage" => matches!(args["action"].as_str(), Some("remove" | "clear")),
        "tags_manage" => args["action"] == "remove",
        _ => false,
    }
}
pub(super) fn catalog(mut tools: Value) -> Value {
    let list = tools.as_array_mut().unwrap();
    for tool in list.iter_mut() {
        if matches!(
            tool["name"].as_str(),
            Some(
                "create_directory"
                    | "recycle_files"
                    | "batch_transfer"
                    | "batch_organize"
                    | "batch_rename"
                    | "recycle_bin_manage"
                    | "collection_manage"
                    | "tags_manage"
            )
        ) {
            tool["inputSchema"]["properties"]["request_id"] = json!({"type":"string","minLength":1,"maxLength":128,"description":"Stable retry key for a single write."});
        }
    }
    list.push(json!({
        "name":"operation_status",
        "description":"Read a write job by job_id. Registered clients can omit it for recent jobs. pending_approval needs a person in FilesMate. Never resubmit an uncertain write. Page with next_offset.",
        "inputSchema":{"type":"object","properties":{
            "job_id":{"type":"string","pattern":"^[0-9a-f]{32}$"},
            "limit":{"type":"integer","minimum":1,"maximum":200},
            "offset":{"type":"integer","minimum":0}
        },"additionalProperties":false}
    }));
    tools
}

fn fingerprint(name: &str, args: &Value) -> String {
    let mut canonical = args.clone();
    if let Some(a) = canonical.as_object_mut() {
        a.remove("request_id");
    }
    // Selection order is irrelevant for a recycle request. Never use this
    // digest as a substitute for checking identities at commit time.
    if name == "recycle_files"
        && let Some(paths) = canonical["paths"].as_array_mut()
    {
        paths.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    format!("{:x}", Sha256::digest(json!([name, canonical]).to_string()))
}

pub(super) fn call(ctx: &ToolContext, name: &str, args: &Value) -> Result<Value, String> {
    if ctx.read_only || (!asynchronous(name, args) && name != "operation_status") {
        return tools::call_tool(ctx, name, args);
    }
    if name == "recycle_files" && !ctx.auth.recycling(ctx.read_only) {
        return Err(policy::disabled(ctx));
    }
    policy::current(ctx, true)?;
    let store = Store::new(ctx)?;
    if name == "operation_status" {
        return store.query(args);
    }
    let lang = store.lang;
    let busy = || error(lang, "MCP_REVIEW_BUSY", "mcp.review.busy");
    let key = args
        .get("request_id")
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty() && s.chars().count() <= 128)
                .map(|s| format!("{:x}", Sha256::digest(s)))
                .ok_or_else(|| error(lang, "MCP_REQUEST_CONFLICT", "mcp.job.conflict"))
        })
        .transpose()?;
    let fp = fingerprint(name, args);
    let connection = &ctx.auth.jobs;
    let mut tasks = connection.tasks.borrow_mut();
    tasks.retain(|t| !t.is_finished());
    let index = store.index_lock()?;
    let (before, mut journal) = store.load()?;
    // Resolve a previously bound key before considering an identical in-flight selection.
    let bound = key
        .as_ref()
        .and_then(|k| journal.iter().find(|row| row.request.as_ref() == Some(k)));
    for row in bound.into_iter().chain(journal.iter()) {
        if row.matches(&fp, key.as_deref(), lang)? {
            let mut reply = store.detail(row, 0, PAGE)?;
            reply["reused"] = json!(true);
            return Ok(reply);
        }
    }
    if tasks.len() >= MAX_ACTIVE || journal.iter().filter(|r| !r.state.done()).count() >= MAX_ACTIVE
    {
        return Err(busy());
    }
    let id = access::nonce().map_err(|_| unavailable(lang))?;
    let lease = store.lease(&id)?.ok_or_else(busy)?;
    let mut expired = Vec::new();
    let mut active = journal.iter().filter(|r| !r.state.done()).count();
    let mut left = MAX_RECORDS - 1;
    journal.retain(|r| {
        if !r.state.done() {
            active -= 1;
            left -= 1;
            return true;
        }
        if left <= active || now().saturating_sub(r.updated) > RETENTION {
            expired.push(r.id.clone());
            return false;
        }
        left -= 1;
        true
    });
    let row = Record {
        id,
        tool: name.to_owned(),
        fingerprint: fp,
        request: key,
        state: State::Queued,
        count: None,
        updated: now(),
        receipt: false,
    };
    journal.insert(0, row.clone());
    store.save(before.as_deref(), &journal)?;
    drop(index);
    let queued = row.info(lang);
    for id in expired {
        for path in [
            store.receipt_path(&id),
            store.dir.join(format!("{id}.lock")),
        ] {
            if storage::check(&path).is_ok() {
                let _ = fs::remove_file(path);
            }
        }
    }
    let (tx, rx) = mpsc::channel();
    let writer = Writer {
        store,
        row,
        ack: Some(tx),
        _lease: lease,
        turn: None,
    };
    let mut worker = Connection::default();
    worker.closing = connection.closing.clone();
    worker.writer = Some(RefCell::new(writer));
    let local = ToolContext {
        auth: ctx.auth.worker(worker),
        space: ctx.space.clone(),
        cancel: ctx.cancel.clone(),
        settings_dir: ctx.settings_dir.clone(),
        data_dir: ctx.data_dir.clone(),
        allowed_roots: ctx.allowed_roots.clone(),
        read_only: ctx.read_only,
    };
    let tool = name.to_owned();
    let args = args.clone();
    let handle = thread::Builder::new()
        .name("mcp-file-job".into())
        .spawn(move || {
            let result = tools::call_tool(&local, &tool, &args);
            local.space.invalidate();
            let mut writer = local.auth.jobs.writer.as_ref().unwrap().borrow_mut();
            if writer.finish(result).is_err() {
                // A future reader will reconcile the last durable checkpoint after
                // the OS drops the writer lease. Never infer a successful write.
                eprintln!("MCP_JOB_STORAGE {}", writer.row.id);
            }
        })
        .map_err(|_| unavailable(lang))?;
    tasks.push(handle);
    // Return the real consent state for a warm desktop. Cold starts and large
    // validation passes only get this small, bounded head start.
    Ok(rx
        .recv_timeout(Duration::from_millis(250))
        .unwrap_or(queued))
}

#[cfg(test)]
mod tests;
