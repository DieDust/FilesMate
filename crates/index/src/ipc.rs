//! Versioned read-only index IPC. File operations are deliberately absent.
use crate::{Command, DirectoryCommand, Scope};
use fm_contracts::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
pub mod broker;
pub const PROTOCOL_MAJOR: u32 = 1;
// Minor 9 adds explicit main-storage budget changes and disk usage status.
// Host and worker must be rebuilt together; old and future minor peers fail closed.
pub const PROTOCOL_MINOR: u32 = 9;
pub const QUEUE: usize = 16;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WirePath(#[serde(with = "platform_path")] pub PathBuf);
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Hello {
        major: u32,
        minor: u32,
        schema: u32,
        frame: usize,
        generation: u64,
        cache: WirePath,
        read_binding: crate::read_scope::ReadBinding,
    },
    Search {
        ticket: Ticket,
        path: WirePath,
        expected: Option<FileId>,
        scope: Scope,
        options: ViewOptions,
        query_generation: u64,
        cancelled: bool,
    },
    Rebind {
        ticket: Ticket,
        previous: LocatedFile,
        bound: LocatedFile,
        cancelled: bool,
    },
    Refresh {
        ticket: Ticket,
        cancelled: bool,
    },
    Resume {
        ticket: Ticket,
        cancelled: bool,
    },
    Options {
        ticket: Ticket,
        query_generation: u64,
        options: ViewOptions,
    },
    Expand {
        ticket: Ticket,
        row: RowId,
        how: Expansion,
    },
    Page {
        ticket: Ticket,
        revision: u64,
        start: usize,
    },
    Anchor {
        ticket: Ticket,
        row: Option<RowId>,
        index: usize,
    },
    Select {
        ticket: Ticket,
        revision: u64,
        selection: SelectionCommand,
        primary: Option<RowId>,
    },
    Details {
        ticket: Ticket,
        preview: Ticket,
        row: RowId,
    },
    CaptureMemory {
        ticket: Ticket,
        revision: Option<u64>,
        request: u64,
        fractional_ratio: f32,
    },
    RestoreMemory {
        ticket: Ticket,
        request: u64,
        memory: ViewMemory,
    },
    Capture {
        ticket: Ticket,
        revision: u64,
        request: u64,
        one: Option<RowId>,
    },
    CaptureSelection {
        ticket: Ticket,
        revision: u64,
        expected_selection_revision: u64,
        request: u64,
        one: Option<RowId>,
    },
    Close {
        session: u64,
    },
    Register {
        path: WirePath,
    },
    RegisterMany {
        paths: Vec<WirePath>,
    },
    Manage {
        request: u64,
        action: crate::management::Action,
    },
    RootChanges {
        changes: Vec<(LocatedFile, Option<LocatedFile>)>,
    },
    Relocate {
        previous: LocatedFile,
        bound: LocatedFile,
    },
    Invalidate,
    Changed {
        paths: Vec<WirePath>,
    },
    NotificationGap,
    Cancel {
        ticket: Ticket,
    },
    Pause {
        request: u64,
        paths: Vec<WirePath>,
    },
    Release {
        request: u64,
    },
    Shutdown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Response {
    Management(crate::management::Reply),
    Hello {
        major: u32,
        minor: u32,
        schema: u32,
        frame: usize,
        generation: u64,
        pid: u32,
    },
    Event(DirectoryUpdate),
    Pause {
        request: u64,
        result: Result<(), String>,
    },
    Failure {
        ticket: Option<Ticket>,
        request: Option<u64>,
        message: String,
    },
    Bye,
}
impl Request {
    pub fn request(&self) -> Option<u64> {
        match self {
            Self::CaptureMemory { request, .. }
            | Self::Capture { request, .. }
            | Self::CaptureSelection { request, .. }
            | Self::Manage { request, .. } => Some(*request),
            _ => None,
        }
    }
    pub fn ticket(&self) -> Option<Ticket> {
        match self {
            Self::Search { ticket, .. }
            | Self::Rebind { ticket, .. }
            | Self::Refresh { ticket, .. }
            | Self::Resume { ticket, .. }
            | Self::Options { ticket, .. }
            | Self::Expand { ticket, .. }
            | Self::Page { ticket, .. }
            | Self::Anchor { ticket, .. }
            | Self::Select { ticket, .. }
            | Self::Details { ticket, .. }
            | Self::CaptureMemory { ticket, .. }
            | Self::RestoreMemory { ticket, .. }
            | Self::Capture { ticket, .. }
            | Self::CaptureSelection { ticket, .. }
            | Self::Cancel { ticket } => Some(*ticket),
            _ => None,
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::RegisterMany { paths } if paths.len() > crate::INDEX_ROOT_LIMIT => {
                Err("登记根超过64，未截断".into())
            }

            Self::Changed { paths } | Self::Pause { paths, .. } if paths.len() > 1025 => {
                Err("路径数量超过1025，未截断".into())
            }
            Self::RootChanges { changes } if changes.len() > 1024 => {
                Err("位置回执超过1024，未截断".into())
            }
            Self::Manage { action: crate::management::Action::ReplaceExclusions { rules, .. }, .. } => crate::exclusions::validate(rules),
            Self::RestoreMemory { memory, .. } => memory.validate(),
            Self::CaptureMemory {
                fractional_ratio, ..
            } if !fractional_ratio.is_finite() || !(0.0..=1.0).contains(fractional_ratio) => {
                Err("滚动比例无效".into())
            }
            _ => Ok(()),
        }
    }
}
pub fn event_ticket(e: &DirectoryUpdate) -> Ticket {
    match e {
        DirectoryUpdate::View(v) => v.ticket,
        DirectoryUpdate::ScanProgress(p) => p.ticket,
        DirectoryUpdate::ProvisionalRows { ticket, .. } => *ticket,
        DirectoryUpdate::OrderingPending { ticket, .. }
        | DirectoryUpdate::Diagnostics { ticket, .. }
        | DirectoryUpdate::Metadata { ticket, .. }
        | DirectoryUpdate::PageDeferred { ticket, .. }
        | DirectoryUpdate::IndexBackend { ticket, .. }
        | DirectoryUpdate::Page { ticket, .. }
        | DirectoryUpdate::MemoryCaptured { ticket, .. }
        | DirectoryUpdate::MemoryRestored { ticket, .. }
        | DirectoryUpdate::Captured { ticket, .. }
        | DirectoryUpdate::Details { ticket, .. }
        | DirectoryUpdate::Rejected { ticket, .. }
        | DirectoryUpdate::Error { ticket, .. } => *ticket,
    }
}
pub fn event_request(e: &DirectoryUpdate) -> Option<u64> {
    match e {
        DirectoryUpdate::Diagnostics { request, .. }
        | DirectoryUpdate::MemoryCaptured { request, .. }
        | DirectoryUpdate::Captured { request, .. } => Some(*request),
        _ => None,
    }
}
struct Budget(Vec<u8>);
impl Write for Budget {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.0.len().saturating_add(b.len()) > MAX_FRAME_BYTES {
            return Err(std::io::Error::other("IPC frame exceeds 1 MiB"));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>, String> {
    let mut b = Budget(Vec::with_capacity(4096));
    serde_json::to_writer(&mut b, v).map_err(|e| e.to_string())?;
    Ok(b.0)
}
pub fn write_frame<T: Serialize>(writer: &mut impl Write, v: &T) -> Result<(), String> {
    let b = encode(v)?;
    writer
        .write_all(&(b.len() as u32).to_le_bytes())
        .map_err(|e| e.to_string())?;
    writer.write_all(&b).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}
pub fn read_frame<T: serde::de::DeserializeOwned>(
    reader: &mut impl Read,
) -> Result<Option<T>, String> {
    let mut header = [0; 4];
    let n = reader.read(&mut header[..1]).map_err(|e| e.to_string())?;
    if n == 0 {
        return Ok(None);
    }
    reader
        .read_exact(&mut header[1..])
        .map_err(|e| e.to_string())?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err("IPC frame length outside 1 MiB budget".into());
    }
    let mut b = vec![0; len];
    reader.read_exact(&mut b).map_err(|e| e.to_string())?;
    serde_json::from_slice(&b)
        .map(Some)
        .map_err(|e| e.to_string())
}
struct Token {
    cancel: Cancel,
    path: PathBuf,
    scope: Scope,
    user_cancelled: bool,
}
type Tokens = Arc<Mutex<HashMap<Ticket, Token>>>;
fn fresh(
    tokens: &Tokens,
    ticket: Ticket,
    path: Option<PathBuf>,
    scope: Option<Scope>,
    cancelled: bool,
) -> Result<Cancel, String> {
    let mut all = tokens.lock().map_err(|e| e.to_string())?;
    let previous = all.keys().find(|t| t.session == ticket.session).copied();
    let old = previous.and_then(|t| all.remove(&t));
    if let Some(t) = &old {
        t.cancel.cancel()
    }
    if all.len() >= DIRECTORY_PANELS {
        return Err("IPC查询会话达到8个上限".into());
    }
    let cancel = Cancel::default();
    if cancelled {
        cancel.cancel();
    }
    all.insert(
        ticket,
        Token {
            cancel: cancel.clone(),
            path: path
                .or_else(|| old.as_ref().map(|t| t.path.clone()))
                .unwrap_or_default(),
            scope: scope
                .or_else(|| old.as_ref().map(|t| t.scope))
                .unwrap_or(Scope::Subtree),
            user_cancelled: cancelled,
        },
    );
    Ok(cancel)
}
fn child(tokens: &Tokens, ticket: Ticket) -> Result<Cancel, String> {
    tokens
        .lock()
        .map_err(|e| e.to_string())?
        .get(&ticket)
        .map(|t| t.cancel.child())
        .ok_or_else(|| "IPC会话代次已过期".into())
}
fn command(
    r: Request,
    tokens: &Tokens,
    reply: &mpsc::SyncSender<DirectoryUpdate>,
    management: &mpsc::SyncSender<crate::management::Reply>,
) -> Result<Option<Command>, String> {
    Ok(Some(match r {
        Request::Search {
            ticket,
            path,
            expected,
            scope,
            options,
            query_generation,
            cancelled,
        } => Command::Search {
            ticket,
            cancel: fresh(tokens, ticket, Some(path.0.clone()), Some(scope), cancelled)?,
            path: path.0,
            expected,
            scope,
            options,
            query_generation,
            reply: reply.clone(),
        },
        Request::Rebind {
            ticket,
            previous,
            bound,
            cancelled,
        } => Command::Directory(DirectoryCommand::Rebind {
            ticket,
            cancel: fresh(tokens, ticket, Some(bound.path.clone()), None, cancelled)?,
            previous,
            bound,
        }),
        Request::Refresh { ticket, cancelled } => Command::Directory(DirectoryCommand::Refresh {
            ticket,
            cancel: fresh(tokens, ticket, None, None, cancelled)?,
        }),
        Request::Resume { ticket, cancelled } => Command::Resume {
            ticket,
            cancel: fresh(tokens, ticket, None, None, cancelled)?,
        },
        Request::Options {
            ticket,
            query_generation,
            options,
        } => Command::Directory(DirectoryCommand::Options {
            ticket,
            query_generation,
            options,
        }),
        Request::Expand { ticket, row, how } => Command::Directory(DirectoryCommand::Expand {
            ticket,
            row,
            how,
            cancel: child(tokens, ticket)?,
        }),
        Request::Page {
            ticket,
            revision,
            start,
        } => Command::Directory(DirectoryCommand::Page {
            ticket,
            revision,
            start,
        }),
        Request::Anchor { ticket, row, index } => {
            Command::Directory(DirectoryCommand::Anchor { ticket, row, index })
        }
        Request::Select {
            ticket,
            revision,
            selection,
            primary,
        } => Command::Directory(DirectoryCommand::Select {
            ticket,
            revision,
            selection,
            primary,
        }),
        Request::Details {
            ticket,
            preview,
            row,
        } => Command::Directory(DirectoryCommand::Details {
            ticket,
            preview,
            row,
        }),
        Request::CaptureMemory {
            ticket,
            revision,
            request,
            fractional_ratio,
        } => Command::Directory(DirectoryCommand::CaptureMemory {
            ticket,
            revision,
            request,
            fractional_ratio,
            reply: reply.clone(),
        }),
        Request::RestoreMemory {
            ticket,
            request,
            memory,
        } => Command::Directory(DirectoryCommand::RestoreMemory {
            ticket,
            request,
            memory,
        }),
        Request::Capture {
            ticket,
            revision,
            request,
            one,
        } => Command::Directory(DirectoryCommand::Capture {
            ticket,
            revision,
            request,
            one,
            reply: reply.clone(),
        }),
        Request::CaptureSelection { ticket, revision, expected_selection_revision, request, one } =>
            Command::Directory(DirectoryCommand::CaptureSelection {
                ticket, revision, expected_selection_revision, request, one,
                reply: reply.clone(),
            }),
        Request::Close { session } => {
            let mut all = tokens.lock().map_err(|e| e.to_string())?;
            all.retain(|t, c| {
                if t.session == session {
                    c.cancel.cancel();
                    false
                } else {
                    true
                }
            });
            Command::Directory(DirectoryCommand::Close(session))
        }
        Request::Register { path } => Command::Register(path.0),
        Request::RegisterMany { paths } => {
            Command::RegisterMany(paths.into_iter().map(|p| p.0).collect())
        }
        Request::Manage { request, action } => Command::Manage {
            request,
            action,
            reply: management.clone(),
        },
        Request::RootChanges { changes } => Command::RootChanges(changes),
        Request::Relocate { previous, bound } => Command::Relocate { previous, bound },
        Request::Invalidate => Command::Invalidate,
        Request::Changed { paths } => Command::Changed(paths.into_iter().map(|p| p.0).collect()),
        Request::NotificationGap => Command::NotificationGap,
        _ => return Ok(None),
    }))
}
enum PauseControl {
    Acquire(u64, Vec<PathBuf>),
}
fn related(path: &std::path::Path, scope: Scope, paths: &[PathBuf]) -> bool {
    if scope == Scope::Global {
        return true;
    }
    let k = path_key(path);
    paths.iter().any(|p| {
        let p = path_key(p);
        k == p || k.starts_with(&(p.clone() + "005c")) || p.starts_with(&(k.clone() + "005c"))
    })
}
/// Exact peer and explicit capability admission, before any Store/cache startup.
pub(crate) fn admit_read_binding(major:u32,minor:u32,schema:u32,frame:usize,
    binding:crate::read_scope::ReadBinding)->Result<crate::read_scope::ReadScope,String> {
    if major != PROTOCOL_MAJOR || minor != PROTOCOL_MINOR || schema != crate::INDEX_SCHEMA || frame != MAX_FRAME_BYTES {
        return Err("IPC version/schema/frame mismatch".into());
    }
    crate::read_scope::ReadScope::from_binding(binding)
}
/// Plain-token child process. stdout is protocol-only; no filesystem execution RPC.
pub fn worker() -> Result<(), String> {
    let mut input = std::io::stdin().lock();
    let Some(Request::Hello {
        major,
        minor,
        schema,
        frame,
        generation,
        cache,
        read_binding,
    }) = read_frame(&mut input)?
    else {
        return Err("IPC requires hello first".into());
    };
    let read_scope = admit_read_binding(major,minor,schema,frame,read_binding)?;
    let inspect_only=read_scope.inspect_only();
    crate::WORKER_MODE.store(true, std::sync::atomic::Ordering::Release);
    let tag_root=if read_scope.volume_allowed() { std::env::var_os(crate::tag_projection::ENV).map(PathBuf::from) } else { None };
    let client = match crate::Client::start_with_read_scope(cache.0,tag_root,read_scope) {
        Ok(client)=>client,
        Err(error)=>{
            // A negative startup reply is never a Hello. Preserve the actual
            // Store error instead of leaving the broker waiting on a dead pipe.
            write_frame(&mut std::io::stdout().lock(),&Response::Failure{
                ticket:None,request:None,message:error.chars().take(512).collect(),
            })?;
            return Err(error);
        }
    };
    let (out, rx) = mpsc::sync_channel::<Response>(QUEUE);
    std::thread::Builder::new()
        .name("fm-index-ipc-output".into())
        .spawn(move || {
            let mut output = std::io::stdout().lock();
            while let Ok(r) = rx.recv() {
                if write_frame(&mut output, &r).is_err() {
                    std::process::exit(3)
                }
                if matches!(r, Response::Bye) {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    out.send(Response::Hello {
        major: PROTOCOL_MAJOR,
        minor: PROTOCOL_MINOR,
        schema: crate::INDEX_SCHEMA,
        frame: MAX_FRAME_BYTES,
        generation,
        pid: std::process::id(),
    })
    .map_err(|e| e.to_string())?;
    let (reply, events) = mpsc::sync_channel(QUEUE);
    let pump = out.clone();
    std::thread::Builder::new()
        .name("fm-index-ipc-events".into())
        .spawn(move || {
            while let Ok(e) = events.recv() {
                if pump.send(Response::Event(e)).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let (management, management_rx) = mpsc::sync_channel(4);
    let management_out = out.clone();
    std::thread::Builder::new()
        .name("fm-index-ipc-management".into())
        .spawn(move || {
            while let Ok(e) = management_rx.recv() {
                if management_out.send(Response::Management(e)).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let tokens: Tokens = Arc::new(Mutex::new(HashMap::new()));
    let (controls, crx) = mpsc::sync_channel::<PauseControl>(4);
    let held = Arc::new(Mutex::new(
        None::<(u64, PauseGuard, Vec<Ticket>, Vec<PathBuf>)>,
    ));
    let acquired = held.clone();
    let gate = tokens.clone();
    let pause_out = out.clone();
    let index = client.clone();
    std::thread::Builder::new()
        .name("fm-index-ipc-pause".into())
        .spawn(move || {
            while let Ok(control) = crx.recv() {
                match control {
                    PauseControl::Acquire(id, paths) => {
                        if acquired.lock().unwrap().is_some() {
                            let _ = pause_out.send(Response::Pause {
                                request: id,
                                result: Err("后台暂停已占用".into()),
                            });
                            continue;
                        }
                        let affected = {
                            let all = gate.lock().unwrap();
                            all.iter()
                                .filter(|(_, t)| related(&t.path, t.scope, &paths))
                                .map(|(k, t)| {
                                    t.cancel.cancel();
                                    *k
                                })
                                .collect::<Vec<_>>()
                        };
                        match file_reads().pause(&paths, &Cancel::default()) {
                            Ok(guard) => {
                                *acquired.lock().unwrap() = Some((id, guard, affected, paths));
                                let _ = pause_out.send(Response::Pause {
                                    request: id,
                                    result: Ok(()),
                                });
                            }
                            Err(e) => {
                                resume_safe(&gate, &index, &affected);
                                let _ = pause_out.send(Response::Pause {
                                    request: id,
                                    result: Err(e),
                                });
                            }
                        }
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    while let Some(r) = read_frame::<Request>(&mut input)? {
        let ticket = r.ticket();
        let request = r.request();
        if inspect_only&&!matches!(&r,Request::Manage{action:crate::management::Action::Inspect,..}|Request::Shutdown) {
            out.send(Response::Failure{ticket,request,message:"Inspect Store admits only metadata Inspect and Shutdown".into()}).map_err(|e|e.to_string())?;
            continue;
        }
        if let Err(message) = r.validate() {
            out.send(Response::Failure {
                ticket,
                request,
                message,
            })
            .map_err(|e| e.to_string())?;
            continue;
        }
        match r {
            Request::Hello { .. } => return Err("duplicate IPC hello".into()),
            Request::Cancel { ticket } => {
                if let Some(t) = tokens.lock().map_err(|e| e.to_string())?.get_mut(&ticket) {
                    t.user_cancelled = true;
                    t.cancel.cancel()
                }
            }
            Request::Pause { request, paths } => {
                if controls
                    .try_send(PauseControl::Acquire(
                        request,
                        paths.into_iter().map(|p| p.0).collect(),
                    ))
                    .is_err()
                {
                    out.send(Response::Pause {
                        request,
                        result: Err("暂停控制队列已满".into()),
                    })
                    .map_err(|e| e.to_string())?
                }
            }
            Request::Release { request } => {
                let held = {
                    let mut slot = held.lock().map_err(|e| e.to_string())?;
                    if slot.as_ref().is_some_and(|h| h.0 == request) {
                        slot.take()
                    } else {
                        None
                    }
                };
                if let Some((_, guard, affected, paths)) = held {
                    let mut all = tokens.lock().map_err(|e| e.to_string())?;
                    let mut resume = Vec::new();
                    for ticket in affected {
                        if let Some(t) = all.get_mut(&ticket).filter(|t| !t.user_cancelled) {
                            let cancel = Cancel::default();
                            t.cancel = cancel.clone();
                            resume.push((ticket, cancel));
                        }
                    }
                    client.send(Command::ReleaseReadPause {
                        guard,
                        paths,
                        resume,
                    })?;
                }
            }
            Request::Shutdown => {
                out.send(Response::Bye).map_err(|e| e.to_string())?;
                return Ok(());
            }
            r => {
                let result = command(r, &tokens, &reply, &management)
                    .and_then(|c| c.map_or(Ok(()), |c| client.send(c)));
                if let Err(message) = result {
                    out.send(Response::Failure {
                        ticket,
                        request,
                        message,
                    })
                    .map_err(|e| e.to_string())?
                }
            }
        }
    }
    Ok(())
}
fn resume_safe(tokens: &Tokens, index: &crate::Client, affected: &[Ticket]) {
    let mut all = tokens.lock().unwrap();
    for ticket in affected {
        if let Some(t) = all.get_mut(ticket).filter(|t| !t.user_cancelled) {
            let cancel = Cancel::default();
            t.cancel = cancel.clone();
            let _ = index.send(Command::ResumeIfRootMatches {
                ticket: *ticket,
                cancel,
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing_rejects_oversize_truncation_and_execution_verbs() {
        assert!(
            read_frame::<Request>(&mut &((MAX_FRAME_BYTES as u32 + 1).to_le_bytes())[..]).is_err()
        );
        assert!(read_frame::<Request>(&mut &[8, 0, 0, 0, b'{'][..]).is_err());
        assert!(serde_json::from_str::<Request>("{\"Delete\":{\"path\":\"E:\\\\user\"}}").is_err());
        assert!(encode(&"x".repeat(MAX_FRAME_BYTES)).is_err());
        let mut bytes = Vec::new();
        write_frame(
            &mut bytes,
            &Request::Cancel {
                ticket: Ticket {
                    session: 1,
                    lane: Lane::Directory,
                    generation: 2,
                },
            },
        )
        .unwrap();
        assert!(matches!(
            read_frame::<Request>(&mut &bytes[..]).unwrap(),
            Some(Request::Cancel { .. })
        ));
    }
}
