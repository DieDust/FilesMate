//! Native Model Context Protocol (MCP) server for FilesMate (`filesmate-rust.exe --mcp`).
//!
//! Launches headlessly over stdio JSON-RPC 2.0 (supporting both newline-delimited JSON
//! and `Content-Length` framing) with zero GUI overhead, while connecting over an
//! authenticated local Named Pipe bridge when a FilesMate desktop window is running.

pub(crate) mod bridge;
pub(crate) mod clients;
mod connect_ui;
mod readonly;
mod jobs;
mod policy;
pub(crate) mod review;
#[cfg(windows)]
mod setup_exit;
pub(crate) mod tools;
pub(crate) mod ui;

use bridge::{BridgeRequest, BridgeResponse, PendingBridgeCall};
use gpui::App;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use tools::ToolContext;

const PROTOCOL_VERSION: &str = "2024-11-05";
const SUPPORTED_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const SERVER_NAME: &str = "filesmate-mcp";
const SERVER_VERSION: &str = match option_env!("FILESMATE_RELEASE_VERSION") {
    Some(release) => release,
    None => env!("CARGO_PKG_VERSION"),
};

/// Checks command-line arguments and runs the headless MCP server if `--mcp` is requested.
/// Returns `Some(exit_code)` when handled, or `None` to continue normal GUI startup.
pub(crate) fn run_if_requested() -> Option<i32> {
    // Ordinary desktop launches can contain non-Unicode Windows file names.
    // Avoid decoding them (and building a second argument list) on that path.
    if !std::env::args_os().skip(1).any(|a| a == "--mcp") {
        return None;
    }
    let Ok(args) = std::env::args_os().map(|arg| arg.into_string()).collect::<Result<Vec<_>,_>>() else {
        eprintln!("filesmate --mcp: Invalid command line");
        return Some(2);
    };
    #[cfg(windows)]
    if setup_exit::install_in_progress() {
        return Some(0);
    }
    match parse_options(&args) {
        Ok(options) => Some(run_stdio(options)),
        Err(err) => {
            eprintln!("filesmate --mcp: {err}");
            Some(2)
        }
    }
}

#[derive(Default)]
struct ServerOptions {
    link: Option<String>,
    read_only: bool,
    settings_override: Option<PathBuf>,
    data_override: Option<PathBuf>,
    allowed_roots: Vec<PathBuf>,
}

fn parse_options(args: &[String]) -> Result<ServerOptions, String> {
    let mut options = ServerOptions::default();
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--read-only" => options.read_only = true,
            flag if flag.starts_with(clients::access::PREFIX)=>{
                let key=&flag[clients::access::PREFIX.len()..];
                if !clients::access::valid(key) || options.link.replace(key.to_owned()).is_some(){return Err("Invalid MCP registration".into())}
            }
            "--settings-dir" | "--data-dir" | "--allowed-root" => {
                let path = PathBuf::from(args.next().ok_or_else(|| format!("Missing value for {arg}"))?);
                match arg.as_str() {
                    "--settings-dir" => options.settings_override = Some(path),
                    "--data-dir" => options.data_override = Some(path),
                    _ => options.allowed_roots.push(path),
                }
            }
            _ => {}
        }
    }
    Ok(options)
}

fn resolve_context(options: ServerOptions) -> Result<ToolContext, String> {
    let ServerOptions { link,read_only, settings_override, data_override, allowed_roots } = options;
    let (settings_dir, data_dir) = if let (Some(s), Some(d)) = (settings_override.clone(), data_override.clone()) {
        (s, d)
    } else {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let req = fm_settings::profile_paths::Request {
            mode: fm_settings::profile_paths::RequestedMode::Auto,
            data_override,
            settings_override,
            local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        };
        let plan = fm_settings::profile_paths::resolve(&exe, &req)?;
        (plan.settings_directory, plan.data_directory)
    };

    Ok(ToolContext {
        auth:policy::Session::new(link,read_only),
        space: Default::default(), cancel: Default::default(),
        settings_dir,
        data_dir,
        allowed_roots,
        read_only,
    })
}

#[derive(Clone, Copy)]
enum Framing {
    Line,
    ContentLength,
}

// Keep reading cancellation notifications while an inventory or hash is in
// flight. A bounded queue still serializes normal requests and file operations.
fn run_stdio(options: ServerOptions) -> i32 {
    use fm_contracts::Cancel;
    use std::sync::{Arc, Mutex, mpsc};
    // Discovery uses static metadata. Resolve the profile (including the installed
    // executable hash) once, before any tool or resource can access user data.
    let closing = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let forced = options.read_only;
    let link=options.link.clone();
    let mut context = std::cell::LazyCell::new(|| resolve_context(options));
    let (tx, rx) = mpsc::sync_channel(16);
    let tx = Arc::new(tx);
    let pending = Arc::new(Mutex::new(Vec::<(Value, Cancel)>::new()));
    // Holding a sender while waiting for setup would prevent EOF from ending the server.
    #[cfg(windows)]
    {
        let stop = Arc::downgrade(&tx);
        let calls = pending.clone();
        let exit = closing.clone();
        setup_exit::listen(move || {
            exit.store(true, std::sync::atomic::Ordering::Release);
            let Some(tx) = stop.upgrade() else { return };
            for (_, token) in calls.lock().unwrap().iter() { token.cancel(); }
            let _ = tx.send(None);
        });
    }
    let active = pending.clone();
    let eof = closing.clone();
    let input = std::thread::Builder::new().name("mcp-input".into()).spawn(move || {
        let mut reader = BufReader::new(io::stdin().lock());
        let mut framing = Framing::Line;
        loop {
            let msg = match read_message(&mut reader, &mut framing) {
                Ok(Some(v)) => v,
                Ok(None) => break,
                Err(e) => {
                    if tx.send(Some((Err(e), framing, Cancel::default()))).is_err() { break; }
                    continue;
                }
            };
            if msg["method"] == "notifications/cancelled" {
                if let Some(id) = msg["params"].get("requestId") {
                    for (key, token) in active.lock().unwrap().iter() {
                        if key == id { token.cancel(); }
                    }
                }
                continue;
            }
            let token = Cancel::default();
            if msg["method"] == "tools/call" && let Some(id) = msg.get("id") {
                active.lock().unwrap().push((id.clone(), token.clone()));
            }
            if tx.send(Some((Ok(msg), framing, token))).is_err() { break; }
        }
        eof.store(true, std::sync::atomic::Ordering::Release);
        // Never leave a pending consent prompt executable after the client disconnects.
        for (_,token) in active.lock().unwrap().iter(){ token.cancel(); }
    });
    if input.is_err() { return 2; }
    let mut writer = io::stdout().lock();
    while let Ok(Some((msg, framing, token))) = rx.recv() {
        let reply = match msg {
            Ok(msg) => {
                let result = if token.is_cancelled() {
                    None
                } else {
                    let read_only=forced || link.as_ref().is_some_and(|id| {
                        matches!(msg["method"].as_str(),Some("initialize"|"tools/list"|"prompts/list"|"prompts/get"))
                        && clients::access::load(id,&ui::exe_path_string(),false).map_or(true,|b|b.grant.mode==clients::Mode::ReadOnly)
                    });
                    dispatch_jsonrpc(read_only, &msg, || {
                        let ctx = std::cell::LazyCell::force_mut(&mut context)
                            .as_mut().map_err(|err| err.clone())?;
                        ctx.cancel = token.clone();
                        ctx.auth.jobs.closing = closing.clone();
                        ctx.read_only=ctx.auth.refresh()?;
                        Ok(&*ctx)
                    })
                };
                if msg["method"] == "tools/call" && let Some(id) = msg.get("id") {
                    pending.lock().unwrap().retain(|(key, _)| key != id);
                }
                result
            }
            Err(err) => Some(json!({"jsonrpc":"2.0", "id":Value::Null,
                "error":{"code":-32700,"message":format!("Parse error: {err}")}})),
        };
        if !token.is_cancelled() && let Some(reply) = reply
            && write_message(&mut writer, &reply, &framing).is_err() {
            break;
        }
    }
    0
}

fn read_message<R: BufRead>(reader: &mut R, framing: &mut Framing) -> Result<Option<Value>, String> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            *framing = Framing::ContentLength;
            let len: usize = v
                .trim()
                .parse()
                .map_err(|_| "Invalid Content-Length header".to_owned())?;
            if len > 16 * 1024 * 1024 {
                return Err("Content-Length exceeds 16 MB limit".into());
            }
            // Drain remaining headers until blank line.
            loop {
                line.clear();
                let hn = reader.read_line(&mut line).map_err(|e| e.to_string())?;
                if hn == 0 || line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).map_err(|e| e.to_string())?;
            let val: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
            return Ok(Some(val));
        }
        *framing = Framing::Line;
        let val: Value = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        return Ok(Some(val));
    }
}

fn write_message<W: Write>(writer: &mut W, msg: &Value, framing: &Framing) -> io::Result<()> {
    let body = serde_json::to_string(msg).map_err(io::Error::other)?;
    match framing {
        Framing::Line => {
            writer.write_all(body.as_bytes())?;
            writer.write_all(b"\n")?;
        }
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        }
    }
    writer.flush()
}

fn dispatch_jsonrpc<'a>(
    read_only: bool,
    req: &Value,
    context: impl FnOnce() -> Result<&'a ToolContext, String>,
) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications have no `id` and expect no reply.
    if id.is_none() {
        return None;
    }
    let id = id.unwrap();

    let result = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            let version = if SUPPORTED_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSION
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION
                },
                "instructions": if read_only { "Read only. Check coverage and cursors. Reuse IDs, release_snapshot when done. While status=scanning, wait using continue_with. Never execute changes." } else { "Reuse IDs and check coverage. Check workspace_status(view=permissions) before changes. Preview first. A job_id is not success. Tell the user when pending_approval, then use operation_status after their response. Never replay an uncertain write. Only FilesMate can collect user approval. If recycling is disabled relay the settings hint once on request. Never bypass a refusal." }
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": if read_only { readonly::catalog(tools::list_tools()) } else { jobs::catalog(tools::list_tools()) } })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match context().and_then(|ctx| jobs::call(ctx, name, &args)) {
                Ok(payload) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": serde_json::to_string(&payload).unwrap_or_default()
                    }],
                    "structuredContent": payload,
                    "isError": false
                })),
                Err(err) => Ok(json!({
                    "content": [{
                        "type": "text",
                        "text": err
                    }],
                    "isError": true
                })),
            }
        }
        "resources/list" => Ok(json!({ "resources": tools::list_resources() })),
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            context().and_then(|ctx| tools::read_resource(ctx, uri))
        }
        "prompts/list" => Ok(json!({ "prompts": if read_only { readonly::prompts(tools::list_prompts()) } else { tools::list_prompts() } })),
        "prompts/get" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if read_only { readonly::prompt(name, &args) } else { tools::get_prompt(name, &args) }
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            }));
        }
    };

    Some(match result {
        Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err(message) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32602, "message": message }
        }),
    })
}

/// Executes one queued MCP UI bridge request on GPUI's main thread inside `app_lifecycle::poll`.
pub(crate) fn dispatch_gui_call(call: PendingBridgeCall, cx: &mut App) {
    if call.expired() {
        call.respond(BridgeResponse::err("Request expired"));
        return;
    }
    // Review dialogs belong to the application, independent of file tabs.
    // In tray mode there is no Browser entity. Keep using the same operation
    // hub for identity checks, history, and undo.
    if matches!(&call.request, BridgeRequest::Review{..}|BridgeRequest::ReviewCheck{..}) {
        let Some(services)=cx.try_global::<crate::PickerAppServices>().cloned() else{
            call.respond(BridgeResponse::err("FilesMate services are unavailable")); return;
        };
        let response=match &call.request {
            BridgeRequest::Review{request}=>review::open(services.theme,request.clone(),cx),
            BridgeRequest::ReviewCheck{id,commit,abandon}=>review::check(services.operations,id,*commit,*abandon,cx),
            _=>unreachable!(),
        };
        call.respond(response);
        return;
    }
    let Some((window_handle, browser)) = crate::app_lifecycle::active_browser_window(cx) else {
        call.respond(BridgeResponse::err("No live FilesMate window is open"));
        return;
    };

    let request = call.request.clone();
    let response = match window_handle.update(cx, |_, window, cx| {
        execute_on_browser(browser, request, window, cx)
    }) {
        Ok(resp) => resp,
        Err(_) => BridgeResponse::err("Primary FilesMate window became unavailable"),
    };
    call.respond(response);
}

fn pin_json(pin: &fm_settings::Pin) -> Value {
    json!({
        "label": pin.label,
        "path": pin.location().map(|f| f.path.display().to_string()),
        "url": pin.website(),
    })
}

fn tab_kind_name(kind: crate::TabKind) -> &'static str {
    match kind {
        crate::TabKind::Home => "home",
        crate::TabKind::Directory => "directory",
        crate::TabKind::Search => "search",
        crate::TabKind::Settings => "settings",
        crate::TabKind::Recycle => "recycle",
        crate::TabKind::Space => "space",
    }
}

fn execute_on_browser(
    browser: gpui::Entity<crate::Browser>,
    request: BridgeRequest,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> BridgeResponse {
    match request {
        BridgeRequest::Review{..} | BridgeRequest::ReviewCheck{..}=>BridgeResponse::err("Review requires the application dispatcher"),
        BridgeRequest::WorkspaceStatus => browser.read_with(cx, |b, cx| {
            let tabs: Vec<Value> = b
                .tabs
                .iter()
                .enumerate()
                .map(|(idx, tab)| {
                    json!({
                        "index": idx,
                        "active": idx == b.active,
                        "kind": tab_kind_name(tab.kind),
                        "directory": tab.session.directory.display().to_string(),
                        "space_analyzer": tab.space_page.as_ref().map(|p| p.read(cx).status_summary()),
                    })
                })
                .collect();
            let active_tab = &b.tabs[b.active];
            let split_panes: Vec<Value> = active_tab
                .panes
                .model
                .visible()
                .map(|peer| {
                    let p = peer.read(cx);
                    let pt = &p.tabs[p.active];
                    json!({
                        "kind": tab_kind_name(pt.kind),
                        "directory": pt.session.directory.display().to_string(),
                        "space_analyzer": pt.space_page.as_ref().map(|sp| sp.read(cx).status_summary()),
                    })
                })
                .collect();
            let prefs = &b.preferences.read(cx).prefs;
            let collection_items: Vec<String> = prefs
                .collection
                .items
                .iter()
                .map(|i| i.file.path.display().to_string())
                .collect();
            let pinned: Vec<Value> = prefs
                .navigation
                .pins
                .iter()
                .map(pin_json)
                .collect();
            let bookmarks: Vec<Value> = prefs
                .navigation
                .bookmarks
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .map(pin_json)
                .collect();
            BridgeResponse::ok(json!({
                "active_tab_index": b.active,
                "active_directory": active_tab.session.directory.display().to_string(),
                "tabs": tabs,
                "split_panes": split_panes,
                "collection_count": collection_items.len(),
                "collection_items": collection_items,
                "pinned": pinned,
                "bookmarks": bookmarks,
            }))
        }),
        BridgeRequest::BookmarksList => browser.read_with(cx, |b, cx| {
            let prefs = &b.preferences.read(cx).prefs;
            BridgeResponse::ok(json!({
                "gui_connected": true,
                "pinned": prefs.navigation.pins.iter().map(pin_json).collect::<Vec<_>>(),
                "bookmarks": prefs.navigation.bookmarks.as_deref().unwrap_or(&[]).iter().map(pin_json).collect::<Vec<_>>(),
            }))
        }),
        BridgeRequest::OpenFolder { path, split } => {
            let p = PathBuf::from(&path);
            let Ok(located) = fm_platform_windows::locate(&p) else {
                return BridgeResponse::err(format!("Cannot locate folder: {path}"));
            };
            if split {
                if !browser.update(cx, |b, cx| crate::workspace_host::open_folder_beside(b, located, cx)) {
                    return BridgeResponse::err("Cannot open a split pane on the current tab".to_owned());
                }
            } else {
                browser.update(cx, |b, cx| {
                    let session = b.tabs[b.active].session.id;
                    let dest = b.clicked_new_tab_destination(cx);
                    b.open_verified_clicked_tab(session, located, dest, cx);
                });
            }
            window.activate_window();
            BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "opened": path, "split": split }))
        }
        BridgeRequest::RevealFile { path } => {
            let p = PathBuf::from(&path);
            let Ok(located) = fm_platform_windows::locate(&p) else {
                return BridgeResponse::err(format!("Cannot locate file: {path}"));
            };
            browser.update(cx, |b, cx| {
                if b.tabs[b.active].kind == crate::TabKind::Space {
                    crate::workspace_host::reveal_from_space(b, located, cx);
                } else {
                    b.locate_captured_file(located, cx);
                }
            });
            window.activate_window();
            BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "revealed": path }))
        }
        BridgeRequest::AnalyzeSpace { path } => {
            let p = PathBuf::from(&path);
            if !p.is_dir() {
                return BridgeResponse::err(format!("Space analysis target must be a directory: {path}"));
            }
            browser.update(cx, |b, cx| b.analyze_space(p, cx));
            window.activate_window();
            BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "analyzing": path }))
        }
        BridgeRequest::PreviewFile { path } => {
            let p = PathBuf::from(&path);
            let Ok(located) = fm_platform_windows::locate(&p) else {
                return BridgeResponse::err(format!("Cannot locate file for preview: {path}"));
            };
            // Activating the browser after the popup would immediately dismiss it.
            window.activate_window();
            if !browser.update(cx, |b, cx| b.show_preview_card(located, false, false, cx)) {
                return BridgeResponse::err(format!("Cannot open a preview window for: {path}"));
            }
            BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "previewing": path }))
        }
        BridgeRequest::CollectionList => browser.read_with(cx, |b, cx| {
            let items = &b.preferences.read(cx).prefs.collection.items;
            BridgeResponse::ok(json!({
                "gui_connected": true,
                "count": items.len(),
                "items": items.iter().map(|i| json!({
                    "id": i.id,
                    "path": i.file.path.display().to_string(),
                })).collect::<Vec<_>>(),
            }))
        }),
        BridgeRequest::CollectionAdd { paths, open_drawer } => {
            let mut located = Vec::new();
            for raw in &paths {
                match fm_platform_windows::locate(Path::new(raw)) {
                    Ok(loc) => located.push(loc),
                    Err(e) => return BridgeResponse::err(format!("Cannot locate {raw}: {e}")),
                }
            }
            let count = browser.update(cx, |b, cx| {
                b.collect_located_files(located, cx);
                if open_drawer && !b.collection.open {
                    b.collection.set_open(true, false);
                    cx.notify();
                }
                b.preferences.read(cx).prefs.collection.items.len()
            });
            BridgeResponse::ok(json!({
                "gui_connected": true,
                "ok": true,
                "added": paths.len(),
                "count": count,
            }))
        }
        BridgeRequest::CollectionRemove { paths } => {
            let want: std::collections::HashSet<String> = paths
                .iter()
                .map(|p| p.replace('/', "\\").to_lowercase())
                .collect();
            let result = browser.update(cx, |b, cx| {
                let mut col = b.preferences.read(cx).prefs.collection.clone();
                let rev = col.revision;
                let ids: Vec<u64> = col
                    .items
                    .iter()
                    .filter(|i| want.contains(&i.file.path.to_string_lossy().replace('/', "\\").to_lowercase()))
                    .map(|i| i.id)
                    .collect();
                if !ids.is_empty() {
                    col.command(rev, fm_settings::collection::Command::Remove(ids))?;
                    b.preferences
                        .update(cx, |s, cx| s.replace_collection(rev, col, cx))?;
                    b.sync_collection(cx);
                    cx.notify();
                }
                Ok::<usize, String>(b.preferences.read(cx).prefs.collection.items.len())
            });
            match result {
                Ok(count) => BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "count": count })),
                Err(e) => BridgeResponse::err(e),
            }
        }
        BridgeRequest::CollectionClear => {
            let result = browser.update(cx, |b, cx| {
                let mut col = b.preferences.read(cx).prefs.collection.clone();
                let rev = col.revision;
                col.command(rev, fm_settings::collection::Command::Clear)?;
                b.preferences
                    .update(cx, |s, cx| s.replace_collection(rev, col, cx))?;
                b.sync_collection(cx);
                cx.notify();
                Ok::<(), String>(())
            });
            match result {
                Ok(()) => BridgeResponse::ok(json!({ "gui_connected": true, "ok": true, "count": 0 })),
                Err(e) => BridgeResponse::err(e),
            }
        }
        BridgeRequest::TagsChanged => {
            browser.update(cx, |b, cx| b.refresh_tag_catalog(cx));
            BridgeResponse::ok(json!({ "gui_connected": true, "ok": true }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn handle_jsonrpc(ctx: &ToolContext, req: &Value) -> Option<Value> {
        dispatch_jsonrpc(ctx.read_only, req, || Ok(ctx))
    }

    #[test]
    fn discovery_needs_no_profile_and_failed_validation_blocks_data_access() {
        for read_only in [false, true] {
            for method in ["initialize", "ping", "tools/list", "resources/list", "prompts/list", "prompts/get"] {
                let req = json!({"id": 1, "method": method});
                let reply = dispatch_jsonrpc(read_only, &req, || panic!("profile read on {method}"));
                assert!(reply.is_some());
            }
            let call = json!({"id": 2, "method": "tools/call", "params": {"name": "workspace_status"}});
            let resource = json!({"id": 3, "method": "resources/read", "params": {"uri": "filesmate://workspace"}});
            let deny = || Err("invalid profile".to_owned());
            let reply = dispatch_jsonrpc(read_only, &call, deny).unwrap();
            assert_eq!(reply["result"]["isError"], true);
            assert_eq!(reply["result"]["content"][0]["text"], "invalid profile");
            let reply = dispatch_jsonrpc(read_only, &resource, deny).unwrap();
            assert_eq!(reply["error"]["message"], "invalid profile");
        }
    }

    #[test]
    fn options_parse_values_before_announcing_read_only_mode() {
        let args = ["app", "--mcp", "--allowed-root", "--read-only", "--settings-dir", "s", "--data-dir", "d"]
            .map(String::from);
        let options = parse_options(&args).unwrap();
        assert!(!options.read_only);
        assert_eq!(options.allowed_roots, [PathBuf::from("--read-only")]);
        assert!(parse_options(&args[..7]).is_err());
        let mut options = parse_options(&["app".into(), "--mcp".into(), "--read-only".into()]).unwrap();
        assert!(options.read_only);
        options.settings_override = Some("s".into());
        options.data_override = Some("d".into());
        assert!(resolve_context(options).unwrap().read_only);
    }

    fn test_ctx(dir: &TempDir, read_only: bool) -> ToolContext {
        let settings = dir.path().join("settings");
        let data = dir.path().join("data");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        ToolContext {
            auth:{let mut a=policy::Session::new(None,read_only);a.review_stub=true;a},
            space: Default::default(), cancel: Default::default(),
            settings_dir: settings,
            data_dir: data,
            allowed_roots: vec![work],
            read_only,
        }
    }

    #[test]
    fn inventory_is_scoped_pinned_and_invalidated_by_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_ctx(&tmp, false);
        let root = ctx.allowed_roots[0].clone();
        let sub = root.join("child");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("item.tmp"), b"test").unwrap();
        let query = |path: &Path| tools::call_tool(&ctx, "analyze_space", &json!({"path":path, "include_cleanup":true})).unwrap();
        let first = query(&root);
        assert_eq!(first["snapshot"]["reused"], false);
        let pin = &first["snapshot"]["id"];
        assert_eq!(first["cleanup"]["temp_and_backup_files"]["total_count"], 1);
        assert_eq!(query(&sub)["snapshot"]["reused"], true);
        let filter = || tools::call_tool(&ctx, "find_cleanup_candidates", &json!({"root":sub, "snapshot_id":pin}));
        assert_eq!(filter().unwrap()["snapshot"]["id"], *pin);
        assert!(tools::call_tool(&ctx,"analyze_space",&json!({"path":tmp.path(),"snapshot_id":pin})).is_err());
        let dest = sub.join("new");
        tools::call_tool(&ctx, "create_directory", &json!({"paths":[dest]})).unwrap();
        assert!(filter().is_err());
        let second = query(&root);
        assert_eq!(second["snapshot"]["reused"], false);
        assert_ne!(second["snapshot"]["id"], *pin);
        assert_eq!(second["cleanup"]["empty_directories"]["total_count"], 1);
    }

    #[test]
    fn readonly_catalog_and_direct_requests_agree() {
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(&dir, true);
        let source = dir.path().join("keep.txt");
        std::fs::write(&source, b"unchanged").unwrap();
        let calls = super::readonly::catalog(tools::list_tools());
        assert!(!calls.as_array().unwrap().iter().any(|tool|tool["name"]=="create_directory"));
        for tool in calls.as_array().unwrap() {
            let schema = &tool["inputSchema"]["properties"];
            if schema.get("dry_run").is_some() {
                assert_eq!(schema["dry_run"]["enum"], json!([true]));
            }
            for action in schema["action"]["enum"].as_array().into_iter().flatten() {
                assert!(super::readonly::permits(tool["name"].as_str().unwrap(), &json!({"action":action})));
            }
        }
        for tool in ["recycle_files","batch_transfer","batch_organize","batch_rename"] {
            for value in [json!(false),json!("true"),Value::Null,json!(1)] {
                assert!(!super::readonly::permits(tool,&json!({"dry_run":value})));
            }
        }
        for (name, args) in [
            ("create_directory", json!({"paths":[dir.path().join("unexpected")]})),
            ("recycle_files", json!({"paths":[source]})),
            ("batch_transfer",json!({"mode":"copy","conflict":"overwrite","operations":[{"source":source,"destination":source}]})),
            ("batch_organize",json!({"directory":dir.path(),"dry_run":false})),
            ("batch_rename",json!({"mappings":[{"path":source,"new_name":"renamed"}]})),
            ("collection_manage",json!({"action":"clear"})),
            ("tags_manage",json!({"action":"create","tag_name":"unexpected"})),
            ("recycle_bin_manage",json!({"action":"restore"})),
            ("ui_action",json!({"action":"delete","path":source})),
            ("write_file",json!({"path":source,"content":"new"})),
        ] {
            let result=handle_jsonrpc(&ctx,&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
            assert_eq!(result["result"]["isError"],true,"{name}");
            assert!(result["result"]["content"][0]["text"].as_str().unwrap().contains("read-only"));
        }
        assert_eq!(std::fs::read(source).unwrap(),b"unchanged");
        assert!(!dir.path().join("unexpected").exists());
    }

    #[test]
    fn mcp_protocol_initialize_and_catalogs() {
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(&dir, false);
        let init = handle_jsonrpc(
            &ctx,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } }),
        )
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], SERVER_NAME);

        let list = handle_jsonrpc(&ctx, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 18);
        assert!(tools.iter().any(|t| t["name"] == "directory_tree"));
        assert!(tools.iter().any(|t| t["name"] == "batch_organize"));
        assert!(tools.iter().any(|t| t["name"] == "analyze_space"));
        assert!(tools.iter().any(|t| t["name"] == "find_duplicates"));
        assert!(tools.iter().any(|t| t["name"] == "recycle_files"));
        assert!(tools.iter().any(|t| t["name"] == "tags_manage"));

        let res = handle_jsonrpc(&ctx, &json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" })).unwrap();
        assert!(res["result"]["resources"].as_array().unwrap().len() >= 5);

        let prompts = handle_jsonrpc(&ctx, &json!({ "jsonrpc": "2.0", "id": 4, "method": "prompts/list" })).unwrap();
        assert!(prompts["result"]["prompts"].as_array().unwrap().len() >= 4);
    }

    #[test]
    fn readonly_tags_are_scoped_pageable_and_do_not_create_a_catalog() {
        let dir = TempDir::new().unwrap();
        let mut reader = test_ctx(&dir,true);
        let writer = test_ctx(&dir,false);
        let base=dir.path().join("work");
        let scoped=base.join("lessons");
        std::fs::create_dir_all(&scoped).unwrap();
        reader.allowed_roots=vec![scoped.clone()];
        let one=scoped.join("甲.txt");
        let two=scoped.join("乙.txt");
        let outside=base.join("other.txt");
        for p in [&one,&two,&outside] {std::fs::write(p,b"fixture").unwrap();}
        let tags = |ctx: &ToolContext, args: Value| tools::call_tool(ctx,"tags_manage",&args);
        assert_eq!(tags(&reader,json!({"action":"list"})).unwrap()["tags"], json!([]));
        assert!(!reader.data_dir.join("metadata-v1/tags.sqlite3").exists());
        tags(&writer,json!({"action":"create","tag_name":"复习"})).unwrap();
        tags(&writer,json!({"action":"assign","tag_name":"复习","paths":[one,two,outside]})).unwrap();
        let mut request=json!({"action":"search","tag_name":"复习","limit":1});
        let mut results=Vec::new();
        for _ in 0..3 {
            let page=tags(&reader,request.clone()).unwrap();
            results.extend(page["files"].as_array().unwrap().iter().cloned());
            if page["has_more"]==false { break; }
            request["cursor"]=page["next_cursor"].clone();
        }
        assert_eq!(results.len(),2);
        assert!(results.contains(&json!(one)) && results.contains(&json!(two)));
        request["cursor"]=json!("invalid");
        assert!(tags(&reader,request).is_err());
    }

    #[test]
    fn mcp_analyze_duplicates_rename_tags_and_sandbox() {
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(&dir, false);
        let work = dir.path().join("work");
        let sub = work.join("Media");
        let empty = work.join("EmptySub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let payload = vec![b'A'; 4096];
        let a = sub.join("clip_a.bin");
        let b = sub.join("clip_b.bin");
        let c = work.join("notes.txt");
        std::fs::write(&a, &payload).unwrap();
        std::fs::write(&b, &payload).unwrap();
        std::fs::write(&c, "hello filesmate mcp test").unwrap();

        // 1. analyze_space
        let space = tools::call_tool(&ctx, "analyze_space", &json!({ "path": work.display().to_string() })).unwrap();
        assert_eq!(space["files"], 3);
        assert!(space["empty_directories"].as_array().unwrap().iter().any(|v| v.as_str().unwrap().ends_with("EmptySub")));

        // 2. find_duplicates
        let dups = tools::call_tool(&ctx, "find_duplicates", &json!({ "roots": [work.display().to_string()], "min_size_bytes": 100 })).unwrap();
        assert_eq!(dups["total_duplicate_groups"], 1);
        assert_eq!(dups["total_reclaimable_bytes"], 4096);

        // 3. search_files with content_contains
        let hits = tools::call_tool(&ctx, "search_files", &json!({ "root": work.display().to_string(), "content_contains": "filesmate mcp" })).unwrap();
        assert_eq!(hits["returned"], 1);

        // 4. batch_rename dry_run then apply
        let dry = tools::call_tool(&ctx, "batch_rename", &json!({
            "directory": sub.display().to_string(),
            "find": "clip_",
            "replace": "video_",
            "dry_run": true
        })).unwrap();
        assert_eq!(dry["ok"], true);
        assert!(a.exists());
        let applied = tools::call_tool(&ctx, "batch_rename", &json!({
            "directory": sub.display().to_string(),
            "find": "clip_",
            "replace": "video_",
            "dry_run": false
        })).unwrap();
        assert_eq!(applied["renamed"], 2);
        assert!(sub.join("video_a.bin").exists());

        // 5. tags_manage create + assign + search
        let created = tools::call_tool(&ctx, "tags_manage", &json!({ "action": "create", "tag_name": "AI整理", "color_hex": "#10b981" })).unwrap();
        let tag_id = created["created"]["id"].as_i64().unwrap();
        tools::call_tool(&ctx, "tags_manage", &json!({
            "action": "assign",
            "tag_id": tag_id,
            "paths": [c.display().to_string()]
        })).unwrap();
        let found = tools::call_tool(&ctx, "tags_manage", &json!({ "action": "search", "tag_id": tag_id })).unwrap();
        assert_eq!(found["count"], 1);

        // 6. directory_tree + batch_organize (defaults to dry_run: true, then apply)
        let tree = tools::call_tool(&ctx, "directory_tree", &json!({ "root": work.display().to_string(), "max_depth": 2 })).unwrap();
        assert!(tree["nodes_visited"].as_u64().unwrap() >= 3);

        let messy = work.join("MessyDownloads");
        std::fs::create_dir_all(&messy).unwrap();
        std::fs::write(messy.join("photo.jpg"), b"jpg").unwrap();
        std::fs::write(messy.join("report.pdf"), b"pdf").unwrap();
        std::fs::write(messy.join("archive.zip"), b"zip").unwrap();
        let org_plan = tools::call_tool(&ctx, "batch_organize", &json!({ "directory": messy.display().to_string() })).unwrap();
        assert_eq!(org_plan["dry_run"], true);
        assert_eq!(org_plan["total_planned_or_moved"], 3);
        assert!(messy.join("photo.jpg").exists());
        let org_exec = tools::call_tool(&ctx, "batch_organize", &json!({ "directory": messy.display().to_string(), "dry_run": false })).unwrap();
        assert_eq!(org_exec["moved"], 3);
        assert!(messy.join("Images").join("photo.jpg").exists());
        assert!(messy.join("Documents").join("report.pdf").exists());
        assert!(messy.join("Archives").join("archive.zip").exists());

        // 7. allowed_root & read_only enforcement
        assert!(tools::call_tool(&ctx, "list_directory", &json!({ "path": r"C:\Windows" })).is_err());
        let ro_ctx = test_ctx(&dir, true);
        assert!(tools::call_tool(&ro_ctx, "create_directory", &json!({ "paths": [work.join("blocked").display().to_string()] })).is_err());
        assert!(tools::call_tool(&ro_ctx, "batch_organize", &json!({ "directory": messy.display().to_string(), "dry_run": false })).is_err());
    }

    #[test]
    fn mcp_transfer_preserves_inputs_on_failure_and_rejects_overlapping_paths() {
        use std::fs;
        let dir = TempDir::new().unwrap();
        let ctx = test_ctx(&dir, false);
        let root = dir.path().join("work");
        let folder = root.join("original");
        fs::create_dir(&folder).unwrap();
        let a = folder.join("a.txt");
        let b = folder.join("b.txt");
        fs::write(&a, "alpha").unwrap();
        fs::write(&b, "beta").unwrap();
        let transfer = |mode: &str, source: &std::path::Path, destination: &std::path::Path, conflict: &str| {
            tools::call_tool(&ctx, "batch_transfer", &json!({
                "mode":mode, "conflict":conflict, "dry_run":false, "operations":[{"source":source, "destination":destination}]
            })).unwrap()
        };
        assert_eq!(transfer("move", &a, &a, "overwrite")["failed"], 1);
        assert_eq!(transfer("move", &folder, &root, "overwrite")["failed"], 1);
        assert_eq!(transfer("copy", &folder, &folder.join("child"), "overwrite")["failed"], 1);
        assert!(!folder.join("child").exists());
        let alias = root.join("alias.txt");
        fs::hard_link(&a, &alias).unwrap();
        assert_eq!(transfer("copy", &a, &alias, "overwrite")["failed"], 1);
        let cycle = tools::call_tool(&ctx, "batch_rename", &json!({"mappings":[
            {"path":a,"new_name":"b.txt"},{"path":b,"new_name":"a.txt"}
        ]})).unwrap();
        assert_eq!(cycle["ok"], false);
        assert_eq!(fs::read(&a).unwrap(), b"alpha");
        assert_eq!(fs::read(&b).unwrap(), b"beta");
        assert_eq!(transfer("copy", &a, &b, "skip")["skipped"], 1);
        assert_eq!(transfer("copy", &a, &b, "overwrite")["succeeded"], 1);
        assert_eq!(fs::read(&b).unwrap(), b"alpha");
        let copy = root.join("copied");
        assert_eq!(transfer("copy", &folder, &copy, "skip")["succeeded"], 1);
        assert_eq!(fs::read(copy.join("b.txt")).unwrap(), b"alpha");
        assert_eq!(transfer("move", &b, &copy, "rename")["succeeded"], 1);
        assert_eq!(fs::read(copy.join("b (1).txt")).unwrap(), b"alpha");
        assert!(!b.exists());
    }
}
