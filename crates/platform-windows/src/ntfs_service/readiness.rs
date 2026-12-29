//! SCM registration and pipe readiness are separate observations. A transient
//! probe failure must never turn into a request to replace a running service.
use super::*;
use sha2::{Digest, Sha256};

const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const SERVICE_QUERY_STATUS: u32 = 4;
const SERVICE_QUERY_CONFIG: u32 = 1;
const SC_MANAGER_CONNECT: u32 = 1;

// Bump for any service-side fix or capability that must replace a deployed
// binary, including security changes that preserve the wire format.
pub(super) const GENERATION: u32 = 1;
// Before generation reporting, protocol 1 also covered versions without
// space analysis. Reuse only known compatible, protected release images.
const LEGACY_V1: &[&str] = &[
    "c2e87309db8686a38a40a0054542ae952a815d53e6ab961cd941f4b661a1c4e2", // polish445
    "88da0fc767b369f73d49ef173a6aa366e32d36c564a0be244ee19cff59a7aced", // polish448
    "6ee5df237d3a5956a99323d246e015299ee90bec6d090f42402a48d507b7dd63", // polish450
    "a9415afdb9c63c7d731ddc5b1b92a465da8d0bb3aa2af251447e1a34cd397cd5", // polish451
    "9542035622d1b2184b342c4e4a713256675c5d6948a8d625db9b47910fcc406f", // polish452
    "7ba0d0c74de7e2b466238593b8ced027c04887965d6ad89063ba7b1e14244e66", // polish453
    "2fb1c9068c6b993fb4ae74bcb03693d8028cbb4a4e6b1ac5faf25681f0be20eb", // polish454
    "e10cae09e66bc4bba8ae4547d6c47fc36a907e3af95098507a62d66f521c4fa8", // polish455
    "0b48747ccf46fd596714c290587cd71572c0b207af5cd55140521edfb92d9670", // polish456
    "0da4e553ea579d361cc139ad33405ee25b5ccee171e68caf73afc9e8bc0994ce", // polish458
    "f3af7960d7f78f19c46a74617a90c0e937a4ef7f525c611db8d9e6e0e32073b1", // polish459
    "4503228eec82df5515736a4d5ff65babde1abd4cf2a5bd11ad8eaa1e3dc01517", // polish460
    "2d06c253a4ebfbe02a0d4fe3dee0daac887012e98281a7fc1e79ebe24e07246c", // polish461
];

#[repr(C)]
#[derive(Default)]
struct Status {
    service_type: u32,
    state: u32,
    controls: u32,
    exit: u32,
    service_exit: u32,
    checkpoint: u32,
    wait_hint: u32,
    pid: u32,
    flags: u32,
}

#[repr(C)]
struct Config {
    service_type: u32,
    start: u32,
    error_control: u32,
    command: *const u16,
    group: *const u16,
    tag: u32,
    dependencies: *const u16,
    account: *const u16,
    display: *const u16,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn QueryServiceStatusEx(
        service: Handle,
        level: u32,
        buffer: *mut Status,
        size: u32,
        needed: *mut u32,
    ) -> i32;
    fn QueryServiceConfigW(
        service: Handle,
        buffer: *mut Config,
        size: u32,
        needed: *mut u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetNamedPipeServerProcessId(pipe: Handle, pid: *mut u32) -> i32;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: Handle,
        len: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn WaitForSingleObject(handle: Handle, timeout: u32) -> u32;
}

fn open(access: u32) -> io::Result<Option<ScHandleGuard>> {
    let scm = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
    if scm.is_null() {
        return Err(io::Error::last_os_error());
    }
    let _scm = ScHandleGuard(scm);
    let service = unsafe { OpenServiceW(scm, wide_null(SERVICE_NAME).as_ptr(), access) };
    if !service.is_null() {
        return Ok(Some(ScHandleGuard(service)));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST) {
        Ok(None)
    } else {
        Err(error)
    }
}

fn status(service: Handle) -> io::Result<Status> {
    let mut state = Status::default();
    let mut needed = 0;
    if unsafe {
        QueryServiceStatusEx(
            service,
            0,
            &mut state,
            size_of::<Status>() as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(state)
}

fn expected_config(service: Handle, deployed: &Path) -> io::Result<bool> {
    // QUERY_SERVICE_CONFIGW and its strings occupy at most 8 KiB.
    let mut buffer = [0usize; 8192 / size_of::<usize>()];
    let mut required = 0;
    let config = buffer.as_mut_ptr().cast::<Config>();
    if unsafe { QueryServiceConfigW(service, config, 8192, &mut required) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let cfg = unsafe { &*config };
    let sid = crate::private_directory::current_user()?;
    let expected = wide_null(&format!("\"{}\" --service {sid}", deployed.display()));
    let start = cfg.command as usize;
    if cfg.service_type != 0x10
        || cfg.start != 2
        || start % 2 != 0
        || start < buffer.as_ptr() as usize
        || start.saturating_add(expected.len() * 2) > buffer.as_ptr() as usize + 8192
    {
        return Ok(false);
    }
    Ok(unsafe { std::slice::from_raw_parts(cfg.command, expected.len()) } == expected)
}

// All readiness requests have fixed, small replies. A non-responsive service
// must not hold up setup or the index coordinator indefinitely.
pub(super) fn response(client: &mut NtfsServiceClient, op: u8, bytes: u32) -> io::Result<()> {
    client.send_request(op, &[])?;
    let handle = client.reader.get_ref().as_raw_handle();
    let until = Instant::now() + Duration::from_millis(400);
    loop {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                handle,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available >= bytes {
            break;
        }
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(4));
    }
    if read_u8(&mut client.reader)? != STATUS_OK {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

pub(super) fn handshake(pipe: &str, pid: u32) -> io::Result<NtfsServiceClient> {
    let mut client = NtfsServiceClient::connect_named(pipe, 150)?;
    let mut actual = 0;
    if unsafe { GetNamedPipeServerProcessId(client.reader.get_ref().as_raw_handle(), &mut actual) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 || actual != pid {
        return Err(io::ErrorKind::InvalidData.into());
    }
    response(&mut client, OP_PING, 9)?;
    if read_u32(&mut client.reader)? != PROTOCOL_VERSION || read_u32(&mut client.reader)? != pid {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(client)
}

fn state_after_probe(st: &Status, ping: impl FnOnce(u32) -> bool) -> ServiceStatus {
    match st.state {
        1 => ServiceStatus::Stopped,
        4 if st.service_type == 0x10 && st.pid != 0 && ping(st.pid) => {
            ServiceStatus::Running { pid: st.pid }
        }
        _ => ServiceStatus::Unavailable,
    }
}

pub(super) fn probe() -> ServiceStatus {
    let result = match open(SERVICE_QUERY_STATUS) {
        Ok(Some(svc)) => status(svc.0)
            .map(|st| state_after_probe(&st, |pid| handshake(PIPE_NAME, pid).is_ok()))
            .unwrap_or(ServiceStatus::Unavailable),
        Ok(None) => ServiceStatus::NotInstalled,
        Err(_) => ServiceStatus::Unavailable,
    };
    if !matches!(result, ServiceStatus::Running { .. }) && crate::elevation::is_elevated() {
        return ServiceStatus::DirectAdmin;
    }
    result
}

pub(super) fn registration_present() -> bool {
    matches!(open(SERVICE_QUERY_STATUS), Ok(Some(_)))
}

pub(super) fn running_process(service: Handle) -> io::Result<Option<OwnedHandle>> {
    let st = status(service)?;
    if st.state != 4 || st.pid == 0 || st.service_type != 0x10 {
        return Ok(None);
    }
    // Retain the handle before sending STOP. A PID from STOP_PENDING is not reliable.
    let raw = unsafe { OpenProcess(0x0010_0000, 0, st.pid) }; // SYNCHRONIZE only
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(raw) }))
}

pub(super) fn wait_exit(process: Option<&OwnedHandle>) -> bool {
    process.is_none_or(|p| unsafe { WaitForSingleObject(p.as_raw_handle(), 2000) } == 0)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Action {
    Ready,
    Install,
    Retry,
}

fn known_image(candidate: &[u8], deployed: &[u8]) -> bool {
    candidate == deployed
        || (GENERATION == 1
            && LEGACY_V1.contains(&format!("{:x}", Sha256::digest(deployed)).as_str()))
}

fn installation_action(candidate: &Path) -> io::Result<Action> {
    let Some(svc) = open(SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG)? else {
        return Ok(Action::Install);
    };
    let st = status(svc.0)?;
    match st.state {
        1 => return Ok(Action::Install),
        4 if st.pid != 0 => (),
        _ => return Ok(Action::Retry),
    }
    let dir = installed_service_dir().map_err(io::Error::other)?;
    let deployed = dir.join(SERVICE_EXE_NAME);
    if !protected_service_path(&dir, true)
        || !protected_service_path(&deployed, false)
        || !expected_config(svc.0, &deployed)?
    {
        return Ok(Action::Install);
    }
    let mut client = handshake(PIPE_NAME, st.pid)?;
    if known_image(&fs::read(candidate)?, &fs::read(&deployed)?) {
        return Ok(Action::Ready);
    }
    match response(&mut client, OP_GENERATION, 5) {
        Ok(()) if read_u32(&mut client.reader)? >= GENERATION => Ok(Action::Ready),
        Ok(()) => Ok(Action::Install),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(Action::Install),
        Err(e) => Err(e),
    }
}

pub(super) fn action(candidate: &Path) -> Action {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let action = installation_action(candidate).unwrap_or(Action::Retry);
        if action != Action::Retry || Instant::now() >= until {
            return action;
        }
        thread::sleep(Duration::from_millis(120));
    }
}

pub(super) fn wait_ready(timeout: Duration) -> bool {
    let until = Instant::now() + timeout;
    loop {
        if matches!(probe(), ServiceStatus::Running { .. }) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn can_restart(service: Handle, deployed: &Path) -> bool {
    protected_service_path(deployed, false) && expected_config(service, deployed).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_stop_is_distinct_from_transition_and_a_failed_ping() {
        let make = |state, pid| Status {
            state,
            pid,
            service_type: 0x10,
            ..Default::default()
        };
        assert_eq!(
            state_after_probe(&make(1, 0), |_| unreachable!()),
            ServiceStatus::Stopped
        );
        for state in [2, 3, 5, 6, 7, 0] {
            assert_eq!(
                state_after_probe(&make(state, 0), |_| unreachable!()),
                ServiceStatus::Unavailable
            );
        }
        assert_eq!(
            state_after_probe(&make(4, 0), |_| unreachable!()),
            ServiceStatus::Unavailable
        );
        assert_eq!(
            state_after_probe(&make(4, 711), |_| false),
            ServiceStatus::Unavailable
        );
        assert_eq!(
            state_after_probe(&make(4, 711), |p| p == 711),
            ServiceStatus::Running { pid: 711 }
        );
    }
    #[test]
    fn unrecognised_legacy_images_are_not_considered_compatible() {
        assert!(known_image(b"same", b"same"));
        assert!(!known_image(b"new", b"old"));
        assert!(
            LEGACY_V1
                .iter()
                .all(|h| h.len() == 64 && h.chars().all(|v| v.is_ascii_hexdigit()))
        );
    }
}
