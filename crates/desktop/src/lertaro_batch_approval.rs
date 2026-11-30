//! Shares the single approval granted to one explicit multi-volume submission.
use super::{ApprovedProcess, LaunchFailure, Process, elevate, pin_payload};
use crate::lertaro_live_driver::transport::{self, Pipe};
use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
}

pub(crate) struct ApprovalBatch {
    letters: String,
    token: String,
    state: Mutex<State>,
    automatic: bool,
}

enum State {
    Pending,
    Connected(Connection),
    Closed,
}

struct Connection {
    pipe: Pipe,
    _broker: ApprovedProcess,
    remaining: String,
}

fn drive_letter(root: &Path) -> Option<char> {
    let root = root.to_str()?.as_bytes();
    (root.len() == 3 && root[0].is_ascii_alphabetic() && &root[1..] == b":\\")
        .then(|| char::from(root[0].to_ascii_uppercase()))
}

fn unavailable(reason: &'static str) -> LaunchFailure {
    LaunchFailure::NotStarted(reason.into())
}

impl ApprovalBatch {
    pub(crate) fn is_automatic(&self) -> bool { self.automatic }

    pub(crate) fn new<'a>(roots: impl IntoIterator<Item = &'a Path>) -> Result<Option<Arc<Self>>, String> {
        Self::with_policy(roots, false)
    }

    pub(crate) fn for_automatic<'a>(roots: impl IntoIterator<Item = &'a Path>) -> Result<Option<Arc<Self>>, String> {
        Self::with_policy(roots, true)
    }

    fn with_policy<'a>(roots: impl IntoIterator<Item = &'a Path>, automatic: bool) -> Result<Option<Arc<Self>>, String> {
        let mut letters = String::new();
        for root in roots {
            let letter = drive_letter(root).ok_or("所选列表含无效的磁盘")?;
            if !letters.contains(letter) {
                letters.push(letter);
            }
        }
        if letters.is_empty() || (!automatic && letters.len() < 2) {
            return Ok(None);
        }
        Ok(Some(Arc::new(Self {
            letters,
            token: crate::lertaro_live_setup::guid()?,
            state: Mutex::new(State::Pending),
            automatic,
        })))
    }

    pub(super) fn launch(&self, helper: &Path, payload: &[(PathBuf, String)], pins: Vec<File>,
                         root: &Path, command: &str) -> Result<Process, LaunchFailure> {
        let Some(letter) = drive_letter(root).filter(|letter| self.letters.contains(*letter)) else {
            return Err(unavailable("此磁盘不在本次授权范围内"));
        };
        // A startup request has no interactive fallback. It can only use a prior grant.
        if self.automatic { return super::index_access::launch(command, pins); }
        let mut state = self.state.lock().map_err(|_| unavailable("批量授权状态不可用"))?;
        // This batch never raises a second prompt, including after a cancelled
        // prompt, a broken connection or an unconfirmed bootstrap receipt.
        let mut connection = match std::mem::replace(&mut *state, State::Closed) {
            State::Pending => self.connect(helper, payload)?,
            State::Connected(connection) => connection,
            State::Closed => return Err(unavailable("本批系统授权已结束，请重新提交需要启动的磁盘")),
        };
        let child = connection.launch(letter, command, pins)?;
        if !connection.remaining.is_empty() {
            *state = State::Connected(connection);
        }
        Ok(child)
    }

    fn connect(&self, helper: &Path, payload: &[(PathBuf, String)]) -> Result<Connection, LaunchFailure> {
        let creation = transport::creation_time(unsafe { GetCurrentProcess() })
            .map_err(|_| unavailable("无法验证当前应用进程身份"))?;
        let pid = std::process::id();
        let parameters = format!("--live-batch-v1 {pid} {creation} {} {}", self.token, self.letters);
        let broker = elevate(helper, &parameters, pin_payload(helper, payload)?)?;
        let broker_creation = transport::creation_time(broker.handle)
            .map_err(|_| unavailable("批量授权后台身份无法确认"))?;
        let pipe = transport::connect_named(
            &format!("FilesMate-Lertaro-{}", self.token),
            broker.pid,
            broker_creation,
            Duration::from_secs(14),
            &transport::Cancel::default(),
        ).map_err(|_| unavailable("批量授权后台未连接"))?;
        Ok(Connection { pipe, _broker: broker, remaining: self.letters.clone() })
    }
}

impl Connection {
    fn launch(&mut self, letter: char, command: &str, pins: Vec<File>) -> Result<Process, LaunchFailure> {
        let slot = self.remaining.find(letter).ok_or_else(|| unavailable("此磁盘已提交过本次授权"))?;
        if command.len() > 192 || !command.is_ascii() {
            return Err(unavailable("索引启动参数无效"));
        }

        self.pipe.renew(Duration::from_secs(10));
        let mut request = Vec::with_capacity(command.len() + 2);
        request.extend_from_slice(&[letter as u8, command.len() as u8]);
        request.extend_from_slice(command.as_bytes());
        let mut receipt = [0u8; 12];
        self.pipe.write_all(&request).and_then(|_| self.pipe.read_exact(&mut receipt))
            .map_err(|_| unavailable("批量授权后台未确认此盘启动"))?;

        let pid = u32::from_le_bytes(receipt[..4].try_into().unwrap());
        let creation = u64::from_le_bytes(receipt[4..].try_into().unwrap());
        let raw = unsafe { OpenProcess(0x00101000, 0, pid) };
        if raw.is_null() {
            return Err(unavailable("无法确认此盘索引进程"));
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        if creation == 0 || transport::creation_time(handle.as_raw_handle()).ok() != Some(creation) {
            return Err(unavailable("此盘索引进程身份已改变"));
        }
        let process = Process::Approved(ApprovedProcess { handle: handle.into_raw_handle(), pid, _pins: pins });
        let mut accepted = [0u8; 1];
        self.pipe.write_all(&[0xAC]).and_then(|_| self.pipe.read_exact(&mut accepted))
            .map_err(|_| unavailable("此盘索引启动确认失败"))?;
        if accepted != [0xAC] {
            return Err(unavailable("批量授权后台拒绝此盘启动"));
        }
        self.remaining.remove(slot);
        Ok(process)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_is_only_created_for_distinct_local_drive_roots() {
        assert!(ApprovalBatch::new([Path::new(r"D:\"), Path::new(r"d:\")]).unwrap().is_none());
        assert!(ApprovalBatch::new([Path::new(r"D:\"), Path::new(r"E:\")]).unwrap().is_some());
        assert!(ApprovalBatch::new([Path::new(r"D:\folder"), Path::new(r"E:\")]).is_err());
        assert!(ApprovalBatch::for_automatic([Path::new(r"D:\")]).unwrap().is_some());
    }
}
