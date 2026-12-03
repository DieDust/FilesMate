//! Authenticated local request/reply channel between roles of the same installation.
use super::*;

const HEADER: &[u8; 8] = b"FM-ROLE1";
const PREFIX: usize = 40;
const MAX_MESSAGE: usize = 60 * 1024;
const MAX_RESPONSE: usize = 24 * 1024 * 1024;
type Dispatch = Box<dyn Fn(Request) -> Result<(), Request> + Send + Sync>;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn PeekNamedPipe(pipe: H, buffer: H, size: u32, read: *mut u32, available: *mut u32, left: *mut u32) -> i32;
}

#[derive(Clone, Copy)]
pub enum Role {
    FileManager,
    SearchLauncher,
}

pub struct Channel {
    peer: Peer,
    identity: Identity,
}

pub struct Request {
    pub process: Arc<ClientProcess>,
    pub body: Vec<u8>,
    reply: mpsc::SyncSender<Vec<u8>>,
    deadline: Instant,
    cancel: fm_contracts::Cancel,
}

pub struct ClientProcess {
    pid: u32,
    handle: Handle,
}

// A kernel process handle supports read-only waits from different threads.
unsafe impl Sync for ClientProcess {}

impl ClientProcess {
    pub fn pid(&self) -> u32 { self.pid }
    pub fn alive(&self) -> bool {
        matches!(process_exited(unsafe { WaitForSingleObject(self.handle.0, 0) }), Ok(false))
    }
}

impl Request {
    pub fn expired(&self) -> bool { Instant::now() >= self.deadline }
    pub fn cancel(&self) -> &fm_contracts::Cancel { &self.cancel }

    pub fn respond(self, body: Vec<u8>) -> io::Result<()> {
        if self.expired() || body.len() > MAX_RESPONSE {
            return Err(bad("Profile reply exceeded its budget"));
        }
        self.reply.try_send(body).map_err(io::Error::other)
    }
}

pub struct Server {
    requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn take(&self) -> Option<Request> { self.requests.try_recv().ok() }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.thread.take() { let _ = worker.join(); }
    }
}

impl Channel {
    pub fn new(plan: &Plan, role: Role) -> io::Result<Self> {
        let peer = Peer::current()?;
        let name = match role { Role::FileManager => "ManagerRPC", Role::SearchLauncher => "LauncherRPC" };
        let identity = Identity::in_namespace(plan, &peer, name)?;
        Ok(Self { peer, identity })
    }

    pub fn serve(self) -> io::Result<Server> {
        self.serve_with(Box::new(Err))
    }

    /// Intercept a bounded request on the transport thread. The callback can
    /// queue work and return immediately, leaving UI requests for the app loop.
    pub fn serve_with(self, dispatch: Dispatch) -> io::Result<Server> {
        let security = descriptor(&self.peer.sid)?;
        let pipes: Vec<_> = self.identity.names.iter().map(|name| reserve(name, &security)).collect::<io::Result<_>>()?;
        let (tx, requests) = mpsc::sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::Builder::new().name("profile-role-rpc".into())
            .spawn(move || self.serve_pipes(pipes, tx, worker_stop, dispatch))?;
        Ok(Server { requests, stop, thread: Some(worker) })
    }

    /// The caller retries a request only if it never reached a server. After
    /// the first write, a missing reply is a transport error with uncertain outcome.
    pub fn call(&self, message: &[u8], timeout: Duration, foreground: bool) -> io::Result<Option<Vec<u8>>> {
        self.call_cancellable(message, timeout, foreground, || false)
    }

    pub fn call_cancellable(
        &self, message: &[u8], timeout: Duration, foreground: bool, cancelled: impl Fn() -> bool,
    ) -> io::Result<Option<Vec<u8>>> {
        let payload = self.encode(message)?;
        let deadline = Instant::now() + timeout.min(BUDGET);
        let pipe = loop {
            if cancelled() { return Err(bad("Profile request cancelled")); }
            let mut busy = false;
            let mut connected = None;
            for name in &self.identity.names {
                let raw = unsafe { CreateFileW(name.as_ptr(), 0xc0000000, 0, ptr::null_mut(), 3, 0x110000, ptr::null_mut()) };
                if raw != INVALID { connected = Some(Handle(raw)); break; }
                match io::Error::last_os_error().raw_os_error() {
                    Some(2) => {}
                    Some(231) => busy = true,
                    _ => return Err(io::Error::last_os_error()),
                }
            }
            if let Some(pipe) = connected { break pipe; }
            if !busy { return Ok(None); }
            if Instant::now() >= deadline { return Err(bad("Profile role is busy")); }
            thread::sleep(TICK);
        };
        let mut pid = 0;
        if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut pid) } == 0 { return Err(io::Error::last_os_error()); }
        if !self.peer.verify_activation(pid)? { return Ok(None); }
        let mode = 2 | 1;
        if unsafe { SetNamedPipeHandleState(pipe.0, &mode, ptr::null(), ptr::null()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if foreground { unsafe { AllowSetForegroundWindow(pid); } }
        write(pipe.0, &payload)?;
        let mut buffer = vec![0; MAX_MESSAGE];
        let mut body = Vec::new();
        let mut total = None;
        loop {
            if cancelled() { return Err(bad("Profile request cancelled")); }
            if let Some(n) = read(pipe.0, &mut buffer)? {
                let frame = self.decode(&buffer[..n])?;
                let size = frame.get(..4).and_then(|size| size.try_into().ok()).map(u32::from_le_bytes)
                    .filter(|size| (*size as usize) <= MAX_RESPONSE).ok_or_else(|| bad("Invalid response length"))? as usize;
                if total.is_some_and(|prior| prior != size) || body.len() + frame.len() - 4 > size {
                    return Err(bad("Profile response frame exceeded its size"));
                }
                total = Some(size);
                body.extend_from_slice(&frame[4..]);
                if body.len() == size { return Ok(Some(body)); }
                continue;
            }
            if Instant::now() >= deadline { return Err(bad("Profile role reply timed out")); }
            thread::sleep(TICK);
        }
    }

    fn encode(&self, body: &[u8]) -> io::Result<Vec<u8>> {
        if body.len() > MAX_MESSAGE - PREFIX { return Err(bad("Profile message exceeded its budget")); }
        let mut result = Vec::with_capacity(PREFIX + body.len());
        result.extend_from_slice(HEADER);
        result.extend_from_slice(&self.identity.digest);
        result.extend_from_slice(body);
        Ok(result)
    }

    fn decode<'a>(&self, message: &'a [u8]) -> io::Result<&'a [u8]> {
        if message.len() < PREFIX || &message[..8] != HEADER || message[8..PREFIX] != self.identity.digest {
            return Err(bad("Invalid role message or foreign profile"));
        }
        Ok(&message[PREFIX..])
    }

    fn serve_pipes(self, pipes: Vec<Handle>, tx: mpsc::SyncSender<Request>, stop: Arc<AtomicBool>, dispatch: Dispatch) {
        let mut connections: Vec<_> = pipes.iter().map(|_| None).collect();
        let mut buffer = vec![0; MAX_MESSAGE];
        while !stop.load(Ordering::Acquire) {
            for (pipe, state) in pipes.iter().zip(&mut connections) {
                if state.is_none() {
                    if unsafe { ConnectNamedPipe(pipe.0, ptr::null_mut()) } != 0 { continue; }
                    match io::Error::last_os_error().raw_os_error() {
                        Some(535) => {}
                        Some(536) => continue,
                        _ => { unsafe { DisconnectNamedPipe(pipe.0); } continue; }
                    }
                    let mut pid = 0;
                    if unsafe { GetNamedPipeClientProcessId(pipe.0, &mut pid) } == 0 {
                        unsafe { DisconnectNamedPipe(pipe.0); }
                        continue;
                    }
                    let raw = unsafe { OpenProcess(0x1000 | 0x00100000, 0, pid) };
                    if raw.is_null() {
                        unsafe { DisconnectNamedPipe(pipe.0); }
                        continue;
                    }
                    let handle = Handle(raw);
                    if self.peer.verify_process(&handle, pid).is_err() {
                        unsafe { DisconnectNamedPipe(pipe.0); }
                        continue;
                    }
                    let process = Arc::new(ClientProcess { pid, handle });
                    *state = Some(Connection { process, deadline: Instant::now() + BUDGET, phase: Phase::Receive, cancel: fm_contracts::Cancel::default() });
                }
                if !self.step(pipe, state.as_mut().unwrap(), &mut buffer, &tx, &dispatch) {
                    unsafe { DisconnectNamedPipe(pipe.0); }
                    *state = None;
                }
            }
            thread::sleep(TICK);
        }
    }

    fn step(&self, pipe: &Handle, client: &mut Connection, buffer: &mut [u8], tx: &mpsc::SyncSender<Request>, dispatch: &Dispatch) -> bool {
        if Instant::now() >= client.deadline { return false; }
        match &mut client.phase {
            Phase::Receive => {
                let n = match read(pipe.0, buffer) { Ok(Some(n)) => n, Ok(None) => return true, Err(_) => return false };
                let Ok(body) = self.decode(&buffer[..n]) else { return false; };
                let (reply, receiver) = mpsc::sync_channel(1);
                let request = Request { process: client.process.clone(), body: body.to_vec(), reply,
                    deadline: client.deadline, cancel: client.cancel.clone() };
                if let Err(request) = dispatch(request) {
                    if tx.try_send(request).is_err() { return false; }
                }
                client.phase = Phase::Response(receiver);
                true
            }
            Phase::Response(receiver) => match receiver.try_recv() {
                Ok(body) => {
                    client.phase = Phase::Sending { body, offset: 0 };
                    self.step(pipe, client, buffer, tx, dispatch)
                }
                Err(mpsc::TryRecvError::Empty) => {
                    let mut available = 0;
                    unsafe { PeekNamedPipe(pipe.0, ptr::null_mut(), 0, ptr::null_mut(), &mut available, ptr::null_mut()) != 0 }
                }
                Err(mpsc::TryRecvError::Disconnected) => false,
            },
            Phase::Sending { body, offset } => {
                let end = (*offset + MAX_MESSAGE - PREFIX - 4).min(body.len());
                let mut frame = Vec::with_capacity(end - *offset + 4);
                frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
                frame.extend_from_slice(&body[*offset..end]);
                match self.encode(&frame).and_then(|message| write(pipe.0, &message)) {
                    Ok(()) => {
                        *offset = end;
                        if end == body.len() { client.phase = Phase::Sent; }
                        true
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock
                        || error.raw_os_error() == Some(232) => true,
                    Err(_) => false,
                }
            }
            Phase::Sent => matches!(read(pipe.0, buffer), Ok(None)),
        }
    }
}

enum Phase { Receive, Response(mpsc::Receiver<Vec<u8>>), Sending { body: Vec<u8>, offset: usize }, Sent }
struct Connection { process: Arc<ClientProcess>, deadline: Instant, phase: Phase, cancel: fm_contracts::Cancel }
impl Drop for Connection {
    fn drop(&mut self) { self.cancel.cancel(); }
}
