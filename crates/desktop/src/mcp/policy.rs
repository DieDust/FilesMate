//! Enforcement is independent of tool discovery, Skill text and assistant claims.
//! Only the desktop can approve a frozen plan. An approval is never an RPC argument.
use super::{
    ToolContext,
    bridge::BridgeRequest,
    clients::{Grant, Mode, access},
    tools,
};
use fm_contracts::LocatedFile;
use fm_settings::localization::{self, Language};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Session {
    key: Option<String>,
    forced: bool,
    bound: Option<access::Binding>,
    folders: Arc<Mutex<Vec<LocatedFile>>>,
    pub(super) jobs: super::jobs::Connection,
    #[cfg(test)]
    pub(super) review_stub: bool,
}
impl Session {
    pub(super) fn new(key: Option<String>, forced: bool) -> Self {
        Self {
            key,
            forced,
            ..Default::default()
        }
    }
    pub(super) fn refresh(&mut self) -> Result<bool, String> {
        if let Some(id) = &self.key {
            let b = access::load(id, &super::ui::exe_path_string(), self.bound.is_none()).map_err(
                |_| "MCP_LINK_REVOKED · Reconnect this client in FilesMate.".to_string(),
            )?;
            if self.bound.as_ref() != Some(&b) {
                self.folders = Default::default();
            }
            self.bound = Some(b);
        }
        Ok(self.forced
            || self
                .bound
                .as_ref()
                .is_some_and(|b| b.grant.mode == Mode::ReadOnly))
    }
    pub(super) fn recycling(&self, read_only: bool) -> bool {
        !read_only
            && !self.forced
            && self
                .bound
                .as_ref()
                .is_some_and(|b| b.grant.mode != Mode::ReadOnly && b.grant.recycle)
    }
    pub(super) fn worker(&self, jobs: super::jobs::Connection) -> Self {
        Self {
            key: self.key.clone(),
            forced: self.forced,
            bound: self.bound.clone(),
            folders: self.folders.clone(),
            jobs,
            #[cfg(test)]
            review_stub: self.review_stub,
        }
    }
    pub(super) fn registration(&self) -> Option<(&str, &str)> {
        self.key.as_deref().zip(self.bound.as_ref().map(|b| b.revision.as_str()))
    }
    fn client(&self) -> Option<&'static str> {
        self.bound.as_ref().map(|b| b.client.name())
    }
    fn grant(&self) -> Grant {
        self.bound
            .as_ref()
            .map(|b| b.grant.clone())
            .unwrap_or_default()
    }
}
pub(super) fn language(ctx: &ToolContext) -> Language {
    tools::read_settings_snapshot(ctx)
        .ok()
        .and_then(|p| p.language)
        .unwrap_or_else(localization::current)
}
fn fail(ctx: &ToolContext, code: &str, key: &'static str) -> String {
    format!("{code} · {}", localization::text(language(ctx), key))
}
pub(super) fn disabled(ctx: &ToolContext) -> String {
    let hint = if ctx.auth.forced || ctx.auth.bound.is_none() {
        "mcp.access.manual_hint"
    } else if ctx.read_only {
        "mcp.access.read_hint"
    } else {
        "mcp.access.hint"
    };
    let lang = language(ctx);
    format!(
        "MCP_RECYCLE_DISABLED · {} · {}",
        ctx.auth.client().unwrap_or("MCP"),
        localization::text(lang, hint)
    )
}
pub(super) fn status(ctx: &ToolContext) -> Value {
    let s = &ctx.auth;
    let g = s.grant();
    let enabled = s.recycling(ctx.read_only);
    let linked = !ctx.read_only && s.bound.is_some();
    let auto = if linked { g.approvals() } else { Default::default() };
    let folders = s.folders.lock().unwrap();
    let mut v = json!({"client":s.client(),"managed":s.bound.is_some(),
        "mode":if ctx.read_only{Mode::ReadOnly}else{g.mode},"read_only":ctx.read_only,
        "access":if ctx.read_only{"read_only"}else{"read_write"},
        "automatic_scope":if !linked || !(auto.mkdir || auto.copy || auto.move_items || auto.rename) {
            "none"
        } else if g.folder.is_some() {"folder"} else {"all_local"},
        "auto_approve":{"create_directory":auto.mkdir,"copy":auto.copy,"move":auto.move_items,"rename":auto.rename},
        "copy_directories":auto.copy && g.auto.is_some(),
        "review_window":"grouped","max_batch_items":2048,
        "recycle_enabled":enabled,"recycle_confirmation":"every_request","permanent_delete":false,
        "automatic_folder":g.folder.as_ref().filter(|_| !ctx.read_only).map(|f|&f.path),
        "session_folder":folders.first().map(|f|&f.path),
        "session_folders":folders.iter().map(|f|&f.path).collect::<Vec<_>>()});
    if !enabled {
        v["recycle_hint"] = json!(disabled(ctx));
    }
    v
}
pub(super) fn current(ctx: &ToolContext, verify: bool) -> Result<(), String> {
    if ctx.cancel.is_cancelled() || ctx.auth.jobs.disconnected() {
        return Err(fail(ctx, "MCP_CANCELLED", "mcp.review.cancelled"));
    }
    if ctx.read_only
        || ctx.auth.forced
        || ctx.auth.key.as_ref().is_some_and(|id| {
            access::load(id, &super::ui::exe_path_string(), verify)
                .ok()
                .as_ref()
                != ctx.auth.bound.as_ref()
        })
    {
        return Err(fail(ctx, "MCP_PERMISSION_CHANGED", "mcp.review.changed"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum Kind {
    Recycle,
    Copy,
    Move,
    OverwriteCopy,
    OverwriteMove,
    Rename,
    Organize,
    Mkdir,
    Restore,
    Untag,
    Remove,
    Clear,
}
impl Kind {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Recycle => "mcp.review.recycle",
            Self::Copy => "mcp.review.copy",
            Self::Move => "mcp.review.move",
            Self::OverwriteCopy => "mcp.review.overwrite_copy",
            Self::OverwriteMove => "mcp.review.overwrite_move",
            Self::Rename => "mcp.review.rename",
            Self::Organize => "mcp.review.organize",
            Self::Mkdir => "mcp.review.mkdir",
            Self::Restore => "mcp.review.restore",
            Self::Untag => "mcp.review.untag",
            Self::Remove => "mcp.review.remove",
            Self::Clear => "mcp.review.clear",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub file: LocatedFile,
    pub dir: bool,
    pub size: u64,
    modified: u64,
}
impl Stamp {
    fn capture(path: &Path) -> Result<Self, String> {
        let file = fm_platform_windows::locate(path).map_err(|e| e.to_string())?;
        let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        Ok(Self {
            file,
            dir: m.is_dir(),
            size: m.len(),
            modified: m.last_write_time(),
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Item {
    pub path: PathBuf,
    pub source: Option<Stamp>,
    pub to: Option<PathBuf>,
    target: Option<Stamp>,
    parent: Option<LocatedFile>,
}
fn parent(path: &Path) -> Option<LocatedFile> {
    path.ancestors()
        .skip(1)
        .find(|p| p.exists())
        .and_then(|p| fm_platform_windows::locate(p).ok())
}
fn local(ctx: &ToolContext, path: &Path) -> Result<(), String> {
    let raw = path.to_str().ok_or("Invalid path")?;
    ctx.validate_path(raw, true)?;
    if !access::plain_local(path)
        || raw.get(2..).is_none_or(|s| s.contains(':'))
        || path
            .components()
            .filter_map(|c| {
                if let std::path::Component::Normal(n) = c {
                    n.to_str()
                } else {
                    None
                }
            })
            .any(|n| {
                n.ends_with(['.', ' '])
                    || n.chars().any(|c| {
                        c.is_control()
                            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    })
            })
        || fm_platform_windows::shell_commands::features::home::is_network_path(path)
        || access::protected(path, ctx.auth.bound.as_ref())
    {
        return Err(fail(ctx, "MCP_UNSAFE_PATH", "mcp.review.unsafe"));
    }
    Ok(())
}
impl Item {
    pub(super) fn pair(ctx: &ToolContext, path: &Path, to: Option<&Path>) -> Result<Self, String> {
        local(ctx, path)?;
        let source = Some(Stamp::capture(path)?);
        let mut item = Self {
            path: path.into(),
            source,
            to: to.map(PathBuf::from),
            target: None,
            parent: None,
        };
        if let Some(dst) = to {
            local(ctx, dst)?;
            if dst.try_exists().map_err(|e| e.to_string())? {
                item.target = Some(Stamp::capture(dst)?);
            }
            item.parent = parent(dst);
        }
        Ok(item)
    }
    pub(super) fn destination(ctx: &ToolContext, path: &Path) -> Result<Self, String> {
        local(ctx, path)?;
        Ok(Self {
            path: path.into(),
            source: None,
            to: None,
            target: None,
            parent: parent(path),
        })
    }
    pub(super) fn reference(path: PathBuf) -> Self {
        Self {
            path,
            source: None,
            to: None,
            target: None,
            parent: None,
        }
    }
    pub(super) fn verify(&self, ctx: &ToolContext) -> Result<(), String> {
        if ctx.cancel.is_cancelled() {
            return Err(fail(ctx, "MCP_CANCELLED", "mcp.review.cancelled"));
        }
        if self.source.is_none() && self.parent.is_none() {
            return Ok(());
        }
        local(ctx, &self.path)?;
        let changed = || fail(ctx, "MCP_ITEM_CHANGED", "mcp.review.item_changed");
        if let Some(src) = &self.source
            && Stamp::capture(&self.path).ok().as_ref() != Some(src)
        {
            return Err(changed());
        }
        if let Some(p) = &self.parent
            && fm_platform_windows::locate(&p.path).ok().as_ref() != Some(p)
        {
            return Err(changed());
        }
        if let Some(dst) = self
            .to
            .as_deref()
            .or_else(|| self.source.is_none().then_some(self.path.as_path()))
        {
            local(ctx, dst)?;
            if let Some(target) = &self.target {
                if Stamp::capture(dst).ok().as_ref() != Some(target) {
                    return Err(changed());
                }
            } else if dst.try_exists().map_err(|_| changed())? {
                return Err(changed());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Review {
    pub id: String,
    pub kind: Kind,
    pub client: Option<String>,
    pub items: Vec<Item>,
    #[serde(default)]
    pub folders: Vec<PathBuf>,
}
fn additive(kind: Kind, items: &[Item]) -> bool {
    matches!(kind, Kind::Mkdir | Kind::Copy)
        && items
            .iter()
            .all(|i| i.target.is_none() && !i.source.as_ref().is_some_and(|s| s.dir))
}
// Apply one policy to the entire frozen batch. Mixed scopes and any existing
// destination must stay on the interactive path, even in Automatic mode.
fn automatic(grant:&Grant, kind:Kind, items:&[Item]) -> bool {
    if items.is_empty() || grant.mode==Mode::ReadOnly || grant.check().is_err() ||
        items.iter().any(|item| item.target.is_some() || item.parent.is_none()) { return false; }
    let flags=grant.approvals();
    // Creating a missing destination parent and renaming during a move
    // both require their own opt-in, even inside an automatic folder.
    if !flags.mkdir && items.iter().any(|i| i.to.as_ref().is_some_and(|dst|
        dst.parent() != i.parent.as_ref().map(|p| p.path.as_path()))) {
        return false;
    }
    let allowed=match kind {
        Kind::Mkdir=>flags.mkdir && items.iter().all(|i|i.source.is_none() && i.to.is_none()),
        Kind::Copy=>flags.copy && (grant.auto.is_some() || additive(kind,items)),
        Kind::Move=>flags.move_items && items.iter().all(|i|
            i.to.as_ref().is_some_and(|dst| flags.rename || i.path.file_name()==dst.file_name())),
        Kind::Rename=>flags.rename,
        _=>false,
    };
    if !allowed {return false}
    match grant.mode {
        Mode::Safe=>kind==Kind::Mkdir,
        // local() and the request's allowed roots are enforced for both paths
        // by Item::verify before this decision and again before the write.
        Mode::Automatic=>match &grant.folder {
            Some(folder) => within(folder,items),
            None => grant.all_local,
        },
        Mode::ReadOnly=>false,
    }
}
fn within(folder: &LocatedFile, items: &[Item]) -> bool {
    Grant::folder(&folder.path).ok().as_ref() == Some(folder)
        && items.iter().all(|i| {
            std::iter::once(&i.path)
                .chain(i.to.iter())
                .all(|path| path != &folder.path && path.starts_with(&folder.path))
        })
}

// Use the immediate parents of the actual items. Never infer a shared
// ancestor, grant a volume, or widen the approved CLI roots.
fn paths(items: &[Item]) -> impl Iterator<Item = &PathBuf> {
    items
        .iter()
        .flat_map(|i| std::iter::once(&i.path).chain(i.to.iter()))
}
fn scoped(folders: &[LocatedFile], items: &[Item]) -> bool {
    if folders.is_empty() {
        return false;
    }
    let by_path: std::collections::HashMap<_, _> =
        folders.iter().map(|f| (f.path.as_path(), f)).collect();
    let mut checked = std::collections::HashMap::new();
    paths(items).all(|p| {
        p.ancestors().skip(1).any(|parent| {
            by_path.get(parent).is_some_and(|f| {
                *checked
                    .entry(parent)
                    .or_insert_with(|| Grant::folder(parent).ok().as_ref() == Some(*f))
            })
        })
    })
}
fn session_folders(ctx: &ToolContext, items: &[Item]) -> Vec<LocatedFile> {
    let mut unique = std::collections::HashSet::new();
    let candidates: Vec<_> = paths(items)
        .filter_map(|p| p.parent())
        .filter(|p| unique.insert(*p))
        .filter(|p| {
            p.parent().is_some() && local(ctx, p).is_ok() && ctx.guard_destructive(p).is_ok()
        })
        .filter_map(|p| Grant::folder(p).ok())
        .collect();
    let parents: std::collections::HashSet<_> = candidates.iter().map(|f| f.path.clone()).collect();
    candidates
        .into_iter()
        .filter(|f| !f.path.ancestors().skip(1).any(|p| parents.contains(p)))
        .collect()
}
fn start_review(ctx: &ToolContext, request: Review) -> Result<Value, String> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let unavailable = || fail(ctx, "MCP_APPROVAL_UNAVAILABLE", "mcp.review.offline");
    let req = BridgeRequest::Review { request };
    // Only absence of the pipe permits an on-demand launch. A denied, busy
    // or ambiguous send must never turn into a second request.
    if let Some(response) = ctx.bridge_call(&req).map_err(|_| unavailable())? {
        return Ok(response);
    }
    if ctx.auth.bound.is_none()
        || !tools::read_settings_snapshot(ctx)
            .is_ok_and(|p| super::bridge::bridge_enabled_in_prefs(&p))
    {
        return Err(unavailable());
    }
    current(ctx, true)?;
    let mut host = Command::new(std::env::current_exe().map_err(|_| unavailable())?)
        .arg("--mcp-review-only")
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| unavailable())?;
    let since = Instant::now();
    while since.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
        current(ctx, false)?;
        if let Some(response) = ctx.bridge_call(&req).map_err(|_| unavailable())? {
            return Ok(response);
        }
        if host.try_wait().ok().flatten().is_some() {
            break;
        }
    }
    Err(unavailable())
}

// Waiting for a person has no deadline. Only bound how long we wait
// for a receipt once the recycle operation has actually been submitted.
fn execution_timed_out(submitted: Option<Instant>, now: Instant) -> bool {
    submitted.is_some_and(|start| now.duration_since(start) >= Duration::from_secs(300))
}

// The desktop keeps the checked identities. A commit message carries only a
// single-use ticket and cannot supply replacement paths or a different selection.
pub(super) fn approve(
    ctx: &ToolContext,
    kind: Kind,
    items: &[Item],
) -> Result<Option<Value>, String> {
    if items.is_empty() {
        return Ok(None);
    }
    if items.len() > 2048 {
        return Err(fail(ctx, "MCP_BATCH_LIMIT", "mcp.review.limit"));
    }
    current(ctx, true)?;
    if kind == Kind::Recycle && !ctx.auth.recycling(ctx.read_only) {
        return Err(disabled(ctx));
    }
    for item in items {
        item.verify(ctx)?;
    }
    let mut session = Vec::new();
    if ctx.auth.bound.is_some() {
        let g = ctx.auth.grant();
        let temporary = additive(kind,items);
        if automatic(&g,kind,items)
            || (temporary && scoped(&ctx.auth.folders.lock().unwrap(), items))
        {
            ctx.auth.jobs.running(ctx)?;
            // The grant can be revoked or its directory replaced while a different
            // approved write finishes. Re-check identities after acquiring the turn.
            if !automatic(&g,kind,items)
                && !(temporary && scoped(&ctx.auth.folders.lock().unwrap(),items)) {
                return Err(fail(ctx,"MCP_ITEM_CHANGED","mcp.review.item_changed"));
            }
            return Ok(None);
        }
        if temporary {session = session_folders(ctx, items);}
    }
    #[cfg(test)]
    if ctx.auth.review_stub && kind != Kind::Recycle {
        ctx.auth.jobs.running(ctx)?;
        return Ok(None);
    }
    let id = access::nonce().map_err(|_| "MCP_REVIEW_ID")?;
    let request = Review {
        id: id.clone(),
        kind,
        client: ctx.auth.client().map(str::to_owned),
        items: items.to_vec(),
        folders: session.iter().map(|f| f.path.clone()).collect(),
    };
    let offline = || fail(ctx, "MCP_APPROVAL_UNAVAILABLE", "mcp.review.offline");
    let unknown = || fail(ctx, "MCP_RESULT_UNKNOWN", "mcp.review.unknown");
    // Two requests arriving before the desktop starts must share the same host.
    let start = {
        let _launch = ctx.auth.jobs.launch(ctx)?;
        start_review(ctx, request)?
    };
    if start["state"] == "failed" { return Err(offline()); }
    if start["state"] != "waiting" {
        return Err(fail(ctx, "MCP_REVIEW_BUSY", "mcp.review.busy"));
    }
    if let Err(err) = ctx.auth.jobs.waiting(ctx, items.len()) {
        let _ = ctx.bridge_call(&BridgeRequest::ReviewCheck { id, commit:false, abandon:true });
        return Err(err);
    }
    let mut approved:Option<Vec<usize>> = None;
    let mut submitted: Option<Instant> = None;
    let mut commit = false;
    loop {
        if !commit {
            std::thread::sleep(Duration::from_millis(320));
        }
        if ctx.cancel.is_cancelled() || ctx.auth.jobs.disconnected()
            || execution_timed_out(submitted, Instant::now())
        {
            if submitted.is_some() {
                return Err(unknown());
            }
            let _ = ctx.bridge_call(&BridgeRequest::ReviewCheck {
                id: id.clone(),
                commit: false,
                abandon: true,
            });
            return Err(fail(ctx, "MCP_CANCELLED", "mcp.review.cancelled"));
        }
        if commit {
            current(ctx, true)?;
            ctx.auth.jobs.commit(ctx, || {
                let response=ctx.bridge_call(&BridgeRequest::ReviewCheck {id:id.clone(),commit:false,abandon:false})
                    .ok().flatten().ok_or_else(offline)?;
                if response["state"]!="accepted" {return Err(fail(ctx,"MCP_CANCELLED","mcp.review.cancelled"))}
                Ok(())
            })?;
            if let Some(indices)=approved.take() {
                for i in indices { items[i].verify(ctx)?; }
            }
            submitted = Some(Instant::now());
        }
        let response = ctx
            .bridge_call(&BridgeRequest::ReviewCheck {
                id: id.clone(),
                commit,
                abandon: false,
            })
            .ok()
            .flatten()
            .ok_or_else(|| if submitted.is_some() { unknown() } else { offline() })?;
        commit = false;
        match response["state"].as_str() {
            Some("waiting" | "running") => continue,
            Some("accepted") if submitted.is_none() => {
                current(ctx, true)?;
                if kind == Kind::Recycle {
                    let selection = response["selected"].as_array().ok_or_else(offline)?;
                    if selection.is_empty() {
                        return Err(offline());
                    }
                    for i in selection {
                        items
                            .get(i.as_u64().ok_or_else(offline)? as usize)
                            .ok_or_else(offline)?
                            .verify(ctx)?;
                    }
                    approved=Some(selection.iter().map(|n|n.as_u64().unwrap() as usize).collect());
                    commit = true;
                } else {
                    for item in items {
                        item.verify(ctx)?;
                    }
                    ctx.auth.jobs.running(ctx)?;
                    if let Some(indices) = response["folders"].as_array() {
                        let mut saved = ctx.auth.folders.lock().unwrap();
                        for index in indices {
                            let Some(f) = index.as_u64().and_then(|i| session.get(i as usize))
                            else {
                                continue;
                            };
                            if Grant::folder(&f.path).ok().as_ref() != Some(f) {
                                continue;
                            }
                            saved.retain(|old| old.path != f.path);
                            saved.push(f.clone());
                        }
                    }
                    return Ok(None);
                }
            }
            Some("done") if submitted.is_some() => return Ok(Some(response["result"].clone())),
            Some("failed") => return Err(fail(ctx, "MCP_NOT_STARTED", "mcp.review.failed")),
            _ if submitted.is_some() => return Err(unknown()),
            _ => return Err(fail(ctx, "MCP_CANCELLED", "mcp.review.cancelled")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::call_tool;
    use super::*;
    fn context(dir: &Path) -> ToolContext {
        ToolContext {
            space: Default::default(),
            cancel: Default::default(),
            settings_dir: dir.join("settings"),
            data_dir: dir.join("data"),
            allowed_roots: vec![dir.to_owned()],
            read_only: false,
            auth: Session::default(),
        }
    }
    #[test]
    fn user_wait_does_not_spend_the_recycle_receipt_budget() {
        let later = Instant::now() + Duration::from_secs(86_400);
        assert!(!execution_timed_out(None, later));
        assert!(!execution_timed_out(Some(later), later + Duration::from_secs(299)));
        assert!(execution_timed_out(Some(later), later + Duration::from_secs(300)));
    }

    #[test]
    fn optional_automation_scope_roundtrips_without_enabling_other_actions() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let left = dir.path().join("left");
        let right = dir.path().join("right");
        fs::create_dir(&left).unwrap();
        fs::create_dir(&right).unwrap();
        let src = left.join("doc.txt");
        fs::write(&src, b"test").unwrap();
        let pair = [Item::pair(&ctx, &src, Some(&right.join("doc.txt"))).unwrap()];
        let renamed = [Item::pair(&ctx, &src, Some(&right.join("new.txt"))).unwrap()];
        let mut grant = Grant::default();
        grant.set_actions(access::AutoApprove { move_items: true, ..Default::default() });
        let wire = serde_json::to_value(&grant).unwrap();
        assert_eq!(wire["all_local"], true);
        let original: Grant = serde_json::from_value(wire).unwrap();
        assert!(automatic(&original, Kind::Move, &pair));
        assert!(!automatic(&original, Kind::Move, &renamed));
        for kind in [Kind::Copy, Kind::Rename, Kind::Recycle] {
            assert!(!automatic(&original, kind, &pair));
        }
        grant.set_folder(Some(Grant::folder(&left).unwrap()));
        assert!(!grant.all_local && grant.check().is_ok());
        assert!(!automatic(&grant, Kind::Move, &pair));
        grant.all_local = true;
        assert!(grant.check().is_err());
        grant.set_folder(None);
        assert_eq!(grant, original);
        grant.recycle = true;
        assert!(!automatic(&grant, Kind::Recycle, &pair));
        grant.set_writable(false, None);
        assert_eq!(grant, Grant::read_only());
        grant.set_writable(true, Some(&original));
        assert_eq!(grant, original);
        grant.all_local = false;
        assert!(grant.check().is_err());
        assert!(!automatic(&grant, Kind::Move, &pair));
    }

    #[test]
    fn legacy_grants_never_expand_from_missing_scope_data() {
        let dir = tempfile::tempdir().unwrap();
        let broken: Grant = serde_json::from_value(json!({
            "mode":"automatic","folder":null,"recycle":false
        })).unwrap();
        assert!(broken.check().is_err());
        let mut legacy: Grant = serde_json::from_value(json!({
            "mode":"safe","folder":null,"recycle":true
        })).unwrap();
        legacy.set_folder(Some(Grant::folder(dir.path()).unwrap()));
        assert_eq!(legacy.approvals(), access::AutoApprove::default());
        legacy.set_folder(None);
        assert_eq!(legacy.mode, Mode::Safe);
        assert!(legacy.recycle && !legacy.all_local);
    }

    #[test]
    fn new_connections_and_inherited_permissions_have_distinct_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let pending = [Item::destination(&ctx, &dir.path().join("new")).unwrap()];
        let mut grant = Grant::default();
        assert!(automatic(&grant, Kind::Mkdir, &pending));
        assert!(!grant.recycle);
        for kind in [Kind::Copy, Kind::Move, Kind::Rename, Kind::Recycle] {
            assert!(!automatic(&grant, kind, &pending));
        }
        grant.set_writable(false, None);
        assert!(!automatic(&grant, Kind::Mkdir, &pending));

        let legacy: Grant = serde_json::from_value(json!({
            "mode":"safe","folder":null,"recycle":false
        })).unwrap();
        assert!(!automatic(&legacy, Kind::Mkdir, &pending));
        let legacy: Grant = serde_json::from_value(json!({
            "mode":"automatic","folder":Grant::folder(dir.path()).unwrap(),"recycle":false
        })).unwrap();
        assert!(automatic(&legacy, Kind::Mkdir, &pending));
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        let dst = dir.path().join("dst");
        let pair = [Item::pair(&ctx, &src, Some(&dst)).unwrap()];
        assert!(!automatic(&legacy, Kind::Copy, &pair));
        fs::write(src.join("test"), b"data").unwrap();
        let single = [Item::pair(&ctx, &src.join("test"), Some(&dst)).unwrap()];
        assert!(automatic(&legacy, Kind::Copy, &single));
        assert!(!automatic(&legacy, Kind::Move, &single));
    }

    #[test]
    fn automatic_actions_require_all_flags_and_both_paths_inside_the_pinned_scope() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let root = dir.path().join("approved");
        let dest = root.join("destination");
        fs::create_dir_all(&dest).unwrap();
        let src = root.join("source");
        let external = dir.path().join("external");
        fs::write(&src, b"test").unwrap();
        fs::write(&external, b"outside").unwrap();
        let pair = |src: &Path, dst: &Path| Item::pair(&ctx, src, Some(dst)).unwrap();
        let plain = [pair(&src, &dest.join("source"))];
        let renamed = [pair(&src, &dest.join("different"))];
        let new_parent = [pair(&src, &dest.join("deep").join("source"))];
        let mut grant = Grant {
            mode: Mode::Automatic,
            folder: Some(Grant::folder(&root).unwrap()),
            all_local: false,
            recycle: true,
            auto: Some(access::AutoApprove {move_items:true, ..Default::default()}),
        };
        assert!(automatic(&grant, Kind::Move, &plain));
        assert!(!automatic(&grant, Kind::Copy, &plain));
        assert!(!automatic(&grant, Kind::Move, &renamed));
        assert!(!automatic(&grant, Kind::Rename, &renamed));
        assert!(!automatic(&grant, Kind::Move, &new_parent));
        grant.auto = Some(access::AutoApprove {mkdir:true,copy:true,move_items:true,rename:true});
        assert!(automatic(&grant, Kind::Move, &new_parent));
        assert!(automatic(&grant, Kind::Move, &renamed));
        assert!(automatic(&grant, Kind::Rename, &[pair(&src, &root.join("changed"))]));
        assert!(automatic(&grant, Kind::Copy, &plain));
        for kind in [Kind::Recycle, Kind::OverwriteCopy, Kind::OverwriteMove, Kind::Restore] {
            assert!(!automatic(&grant, kind, &plain));
        }
        for item in [pair(&src,&dir.path().join("outside")),pair(&external,&dest.join("in")),pair(&src,&dest)] {
            assert!(!automatic(&grant, Kind::Copy, &[plain[0].clone(), item]));
        }
        fs::rename(&root, dir.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(!automatic(&grant, Kind::Move, &plain));
    }

    #[test]
    fn no_claimed_approval_or_malformed_argument_can_recycle_files() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let f = dir.path().join("safe.txt");
        fs::write(&f, "keep").unwrap();
        for value in [json!("false"), json!(0), json!(null), json!(true)] {
            let preview =
                call_tool(&ctx, "recycle_files", &json!({"paths":[f],"dry_run":value})).unwrap();
            assert_eq!(preview["dry_run"], true);
            assert_eq!(preview["recycle_enabled"], false);
            assert!(
                preview["recycle_hint"]
                    .as_str()
                    .unwrap()
                    .contains("MCP_RECYCLE_DISABLED")
            );
        }
        let err = call_tool(
            &ctx,
            "recycle_files",
            &json!({"paths":[f],"dry_run":false,
            "user_confirmed":true,"client":"Codex","mode":"automatic","recycle_enabled":true}),
        )
        .unwrap_err();
        assert!(err.contains("MCP_RECYCLE_DISABLED"));
        assert_eq!(fs::read(&f).unwrap(), b"keep");
        assert_eq!(status(&ctx)["recycle_enabled"], false);
        assert!(call_tool(&ctx, "recycle_bin_manage", &json!({"action":"empty"})).is_err());
    }
    #[test]
    fn folders_in_a_batch_stay_narrow_and_revalidate_their_own_identities() {
        let base = tempfile::tempdir().unwrap();
        let ctx = context(base.path());
        let a = base.path().join("a");
        let b = base.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::create_dir(a.join("nested")).unwrap();
        let items = [
            a.join("new"),
            b.join("new"),
            a.join("nested/new"),
            a.join("two"),
        ]
        .map(|p| Item::destination(&ctx, &p).unwrap());
        let offered = session_folders(&ctx, &items);
        assert_eq!(offered.len(), 2);
        assert!(scoped(&offered, &items));
        assert!(!scoped(&offered[..1], &items));
        assert!(scoped(&offered[..1], &items[2..]));
        assert!(!scoped(
            &offered,
            &[Item::reference(base.path().join("other"))]
        ));
        assert!(!scoped(&offered, &[Item::reference(a.clone())]));
        fs::rename(&b, base.path().join("saved")).unwrap();
        fs::create_dir(&b).unwrap();
        assert!(!scoped(&offered, &items));
        assert!(scoped(&offered, &items[..1]));
    }
    #[test]
    fn approval_is_bound_to_both_identities_and_to_a_fresh_folder() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        fs::write(&a, "same").unwrap();
        let item = Item::pair(&ctx, &a, Some(&b)).unwrap();
        assert!(item.verify(&ctx).is_ok());
        assert!(additive(Kind::Copy, std::slice::from_ref(&item)));
        assert!(!additive(Kind::Move, std::slice::from_ref(&item)));
        assert!(!additive(Kind::Recycle, std::slice::from_ref(&item)));
        let folder = Grant::folder(dir.path()).unwrap();
        fs::write(&b, "collision").unwrap();
        assert!(item.verify(&ctx).is_err());
        let overwrite = Item::pair(&ctx, &a, Some(&b)).unwrap();
        assert!(!additive(Kind::Copy, std::slice::from_ref(&overwrite)));
        fs::rename(&a, dir.path().join("old")).unwrap();
        fs::write(&a, "same").unwrap();
        assert!(overwrite.verify(&ctx).is_err());
        assert!(!within(
            &folder,
            &[Item::reference(
                dir.path().with_extension("sibling").join("a")
            )]
        ));
    }
}
