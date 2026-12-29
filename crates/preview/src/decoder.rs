//! Versioned, bounded, read-only native decoder protocol over inherited private pipes.
use fm_contracts::*;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Cursor, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Mutex, OnceLock, atomic::{AtomicUsize, Ordering}},
    thread,
    time::{Duration, Instant},
};
const REQUEST_BYTES: u64 = 128 * 1024;
const FRAME_BYTES: u64 = 1_004_104;
const PDF_HEADER_BYTES: usize = 4096;
const PDF_RASTER_BYTES: usize = fm_platform_windows::pdf_preview::MAX_PIXELS as usize * 4;
const PDF_FRAME_BYTES: u64 = (PDF_RASTER_BYTES + PDF_HEADER_BYTES + 12) as u64;
const MAGIC: &[u8; 8] = b"FMPRV001";
static CHILDREN: AtomicUsize = AtomicUsize::new(0);
static THUMBNAIL_CHILDREN: AtomicUsize = AtomicUsize::new(0);
pub(crate) struct Permit(bool);
pub(crate) fn acquire(cancel: &Cancel) -> io::Result<Permit> {
    acquire_kind(cancel, false)
}
fn acquire_kind(cancel: &Cancel, thumbnail: bool) -> io::Result<Permit> {
    let children = if thumbnail {
        &THUMBNAIL_CHILDREN
    } else {
        &CHILDREN
    };
    let limit = 2;
    let started = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(io::Error::other("preview cancelled"));
        }
        if children
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < limit).then_some(n + 1)
            })
            .is_ok()
        {
            return Ok(Permit(thumbnail));
        }
        if started.elapsed() >= Duration::from_millis(250) {
            return Err(io::Error::new(io::ErrorKind::WouldBlock, "原生解码预算暂满（最多两个任务）"));
        }
        thread::park_timeout(Duration::from_millis(10));
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let children = if self.0 {
            &THUMBNAIL_CHILDREN
        } else {
            &CHILDREN
        };
        children.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Serialize, Deserialize)]
struct Request {
    schema: u32,
    nonce: u64,
    file: LocatedFile,
    page: u32,
    #[serde(default)]
    poster: bool,
    #[serde(default)]
    office: bool,
    #[serde(default)]
    thumbnail_edge: Option<u32>,
    #[serde(default)]
    pdf_edge: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf_tile: Option<PdfTile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PdfTile {
    pub tile: crate::model::pdf::Tile,
    pub rotation: u16,
}
#[derive(Serialize, Deserialize)]
struct Header {
    schema: u32,
    nonce: u64,
    pages: u32,
    page: u32,
    length: usize,
    error: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    pdf_edge: Option<u32>,
    #[serde(default)]
    page_size: Option<(f32, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raster_size: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pdf_tile: Option<PdfTile>,
}
#[derive(Clone, Copy)]
enum DecodeKind { Pdf(u32), Poster, Office, Thumbnail }
impl DecodeKind {
    fn limits(self) -> (u64, usize, usize) {
        match self {
            Self::Pdf(_) => (PDF_FRAME_BYTES, PDF_HEADER_BYTES, PDF_RASTER_BYTES),
            _ => (FRAME_BYTES, 450_000, 1_000_000),
        }
    }
}
fn request_kind(request: &Request) -> io::Result<DecodeKind> {
    if request.pdf_tile.is_some_and(|clip| {
        request.poster || request.office || request.thumbnail_edge.is_some() || request.pdf_edge.is_none()
            || !clip.tile.valid() || !matches!(clip.rotation, 0 | 90 | 180 | 270)
    }) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid PDF tile"));
    }
    match (request.poster, request.office, request.thumbnail_edge, request.pdf_edge) {
        (false, false, None, edge) => {
            let edge = edge.unwrap_or(fm_platform_windows::pdf_preview::DEFAULT_EDGE);
            fm_platform_windows::pdf_preview::validate_edge(edge)?;
            Ok(DecodeKind::Pdf(edge))
        }
        (true, false, None, None) => Ok(DecodeKind::Poster),
        (false, true, None, None) => Ok(DecodeKind::Office),
        (false, false, Some(edge), None) if (1..=crate::DISPLAY_EDGE).contains(&edge) => Ok(DecodeKind::Thumbnail),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid or conflicting preview kind")),
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Metrics {
    pub pid: u32,
    pub kind: &'static str,
    pub elapsed_ms: u64,
    pub cpu_ms: u64,
    pub observed_private_max: u64,
    pub observed_working_set_max: u64,
    pub memory_samples: usize,
    pub exit: Option<i32>,
    pub cancelled: bool,
    pub timed_out: bool,
    pub close_acknowledged: bool,
    pub forced_termination: bool,
    pub shutdown_ms: u64,
    /// Process/transport outcome only; unknown exits never imply OOM or a corrupt file.
    pub failure: Option<&'static str>,
}
impl Metrics {
    /// Required acceptance predicate; cancellation or exit=1 alone cannot establish graceful close.
    pub fn graceful_media_shutdown(&self) -> bool {
        self.kind == "Windows.Media.Playback"
            && self.close_acknowledged
            && self.exit == Some(0)
            && !self.forced_termination
    }
}
#[derive(Debug)]
pub struct Frame {
    pub png: Vec<u8>,
    pub pdf_pixels: Option<crate::Pixels>,
    pub pages: u32,
    pub page: u32,
    pub text: Option<String>,
    /// Original PDF page size in DIPs, before any display rotation or resizing.
    pub page_size: Option<(f32, f32)>,
}
pub fn render(
    file: &LocatedFile,
    page: u32,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<Frame> {
    render_sized(file, page, fm_platform_windows::pdf_preview::DEFAULT_EDGE, cancel, observe)
}
/// Final PDF raster edge is in physical pixels; the worker returns original DIP geometry.
pub fn render_sized(
    file: &LocatedFile,
    page: u32,
    edge: u32,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<Frame> {
    fm_platform_windows::pdf_preview::validate_edge(edge)?;
    let mut frame = render_pdf(file, page, crate::PdfOptions { edge, ..Default::default() }, cancel, observe)?;
    // Keep the PNG response for callers of this public adapter. The preview reader uses the raw raster.
    if let Some(mut pixels) = frame.pdf_pixels.take() {
        use image::{ImageEncoder, codecs::png::{CompressionType, FilterType, PngEncoder}};
        for pixel in pixels.bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        PngEncoder::new_with_quality(&mut frame.png, CompressionType::Fast, FilterType::Sub)
            .write_image(&pixels.bgra, pixels.width, pixels.height, image::ExtendedColorType::Rgba8)
            .map_err(io::Error::other)?;
    }
    Ok(frame)
}
pub(crate) fn render_pdf(file: &LocatedFile, page: u32, options: crate::PdfOptions,
    cancel: &Cancel, observe: &mut impl FnMut(Metrics)) -> io::Result<Frame> {
    let tile = options.tile.map(|tile| PdfTile { tile, rotation: options.rotation });
    let result = render_kind(file, page, false, false, None, Some(options.edge), tile, cancel, observe);
    if !cancel.is_cancelled() && result.as_ref().is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock) {
        // Superseded preview work may still be releasing its decoder slot.
        return render_kind(file, page, false, false, None, Some(options.edge), tile, cancel, observe);
    }
    result
}
pub fn poster(
    file: &LocatedFile,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<Frame> {
    render_kind(file, 0, true, false, None, None, None, cancel, observe)
}
pub fn office(
    file: &LocatedFile,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<Frame> {
    render_kind(file, 0, false, true, None, None, None, cancel, observe)
}
/// Shares the hardened process protocol, but never takes an interactive preview permit.
pub fn thumbnail(file: &LocatedFile, edge: u32, cancel: &Cancel) -> io::Result<Frame> {
    thumbnail_observed(file,edge,cancel,&mut |_| {})
}
/// Observe the same bounded child used by the thumbnail client.
pub fn thumbnail_observed(file:&LocatedFile,edge:u32,cancel:&Cancel,observe:&mut impl FnMut(Metrics))->io::Result<Frame> {
    if !(1..=crate::DISPLAY_EDGE).contains(&edge) {
        return Err(io::Error::other("thumbnail edge exceeds budget"));
    }
    render_kind(file, 0, false, false, Some(edge), None, None, cancel, observe)
}
fn render_kind(
    file: &LocatedFile,
    page: u32,
    poster: bool,
    office: bool,
    thumbnail_edge: Option<u32>,
    pdf_edge: Option<u32>,
    pdf_tile: Option<PdfTile>,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<Frame> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let request = Request {
        schema: 1,
        nonce,
        file: file.clone(),
        page,
        poster,
        office,
        thumbnail_edge,
        pdf_edge,
        pdf_tile,
    };
    let kind = request_kind(&request)?;
    let frame_limit = kind.limits().0;
    let request_bytes = serde_json::to_vec(&request).map_err(io::Error::other)?;
    if request_bytes.len() as u64 > REQUEST_BYTES {
        return Err(io::Error::other("预览请求超过消息上限"));
    }
    let (bytes, successful_exit) = exchange(request_bytes, frame_limit, thumbnail_edge.is_some(),
        if thumbnail_edge.is_some() { "View thumbnail" } else if office { "Office bounded content" }
        else if poster { "Windows thumbnail" } else { "PDFium 157.0.8100.0" }, cancel, observe)?;
    decode_response(bytes, &request, successful_exit)
}
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(20);

struct PersistentWorker {
    child: Child,
    _job: fm_platform_windows::pdf_preview::DecoderJob,
    stdin: ChildStdin,
    stdout: ChildStdout,
    last_used: Instant,
}

// SAFETY: `DecoderJob` wraps an OS Job Object HANDLE that is thread-agnostic
// and closed with `CloseHandle` on drop; `PersistentWorker` is always guarded by a Mutex.
unsafe impl Send for PersistentWorker {}

impl PersistentWorker {
    fn spawn() -> io::Result<Self> {
        let mut command = Command::new(fm_platform_windows::process_lifetime::preview_worker_executable()?);
        command
            .arg("--preview-worker-session")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn()?;
        use std::os::windows::io::AsRawHandle;
        let handle = windows_handle(child.as_raw_handle());
        let job = match fm_platform_windows::pdf_preview::DecoderJob::limit(handle) {
            Ok(job) => job,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let stdin = child.stdin.take().ok_or_else(|| io::Error::other("missing worker stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| io::Error::other("missing worker stdout"))?;
        Ok(Self {
            child,
            _job: job,
            stdin,
            stdout,
            last_used: Instant::now(),
        })
    }

    fn alive(&mut self) -> bool {
        self.last_used.elapsed() < WORKER_IDLE_TIMEOUT
            && matches!(self.child.try_wait(), Ok(None))
    }

    fn terminate(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type WorkerSlot = OnceLock<Mutex<Option<PersistentWorker>>>;

static PDF_SESSION_WORKER: WorkerSlot = OnceLock::new();
static THUMB_SESSION_WORKER: WorkerSlot = OnceLock::new();
static VIDEO_THUMB_SESSION_WORKER: WorkerSlot = OnceLock::new();
static IMAGE_SESSION_WORKER: WorkerSlot = OnceLock::new();

pub fn shutdown_workers() {
    for slot in [
        &PDF_SESSION_WORKER,
        &THUMB_SESSION_WORKER,
        &VIDEO_THUMB_SESSION_WORKER,
        &IMAGE_SESSION_WORKER,
    ].into_iter().filter_map(OnceLock::get) {
        if let Ok(mut guard) = slot.lock()
            && let Some(worker) = guard.take()
        {
            worker.terminate();
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn TerminateProcess(process: *mut std::ffi::c_void, exit_code: u32) -> i32;
}

fn exchange_persistent(
    slot: &'static WorkerSlot,
    request_bytes: &[u8],
    frame_limit: u64,
    label: &'static str,
    cancel: &Cancel,
    observe: &mut impl FnMut(Metrics),
) -> io::Result<(Vec<u8>, bool)> {
    let lock = slot.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().map_err(|_| io::Error::other("preview worker lock poisoned"))?;
    if guard.as_mut().is_some_and(|w| !w.alive()) {
        if let Some(stale) = guard.take() {
            stale.terminate();
        }
    }
    let mut worker = match guard.take() {
        Some(w) => w,
        None => PersistentWorker::spawn()?,
    };
    drop(guard);

    let started = Instant::now();
    let pid = worker.child.id();
    use std::os::windows::io::AsRawHandle;
    let raw_handle = worker.child.as_raw_handle() as usize;
    let handle = windows_handle(worker.child.as_raw_handle());
    let mut metrics = Metrics {
        pid,
        kind: label,
        elapsed_ms: 0,
        cpu_ms: 0,
        observed_private_max: 0,
        observed_working_set_max: 0,
        memory_samples: 0,
        exit: None,
        cancelled: false,
        timed_out: false,
        close_acknowledged: false,
        forced_termination: false,
        shutdown_ms: 0,
        failure: None,
    };

    let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<io::Result<Vec<u8>>>(1);
    let mut forced = false;
    let mut timed_out = false;
    let mut cancelled_flag = false;

    let io_result = thread::scope(|scope| {
        let stdin = &mut worker.stdin;
        let stdout = &mut worker.stdout;
        scope.spawn(move || {
            let res = (|| -> io::Result<Vec<u8>> {
                let len = u32::try_from(request_bytes.len())
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "request too large"))?;
                stdin.write_all(&len.to_le_bytes())?;
                stdin.write_all(request_bytes)?;
                stdin.flush()?;
                let mut hdr = [0u8; 4];
                stdout.read_exact(&mut hdr)?;
                let resp_len = u32::from_le_bytes(hdr) as u64;
                if resp_len == 0 || resp_len > frame_limit {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "decoder frame exceeds budget"));
                }
                let mut buf = vec![0u8; resp_len as usize];
                stdout.read_exact(&mut buf)?;
                Ok(buf)
            })();
            let _ = done_tx.send(res);
        });

        loop {
            match done_rx.recv_timeout(Duration::from_millis(15)) {
                Ok(res) => break res,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(io::Error::other("preview worker io disconnected"));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let (cpu, private, working, available) = fm_platform_windows::pdf_preview::counters(handle);
                    metrics.cpu_ms = metrics.cpu_ms.max(cpu);
                    if available {
                        metrics.memory_samples += 1;
                        metrics.observed_private_max = metrics.observed_private_max.max(private);
                        metrics.observed_working_set_max = metrics.observed_working_set_max.max(working);
                    }
                    if cancel.is_cancelled() || started.elapsed() > Duration::from_secs(3) {
                        cancelled_flag = cancel.is_cancelled();
                        timed_out = !cancelled_flag;
                        forced = true;
                        #[cfg(windows)]
                        unsafe {
                            let _ = TerminateProcess(raw_handle as *mut std::ffi::c_void, 1);
                        }
                        break Err(io::Error::new(
                            if cancelled_flag { io::ErrorKind::Interrupted } else { io::ErrorKind::TimedOut },
                            if cancelled_flag { "preview cancelled" } else { "预览解码超时" },
                        ));
                    }
                }
            }
        }
    });

    metrics.elapsed_ms = started.elapsed().as_millis() as u64;
    metrics.cancelled = cancelled_flag;
    metrics.timed_out = timed_out;
    metrics.forced_termination = forced;

    match io_result {
        Ok(bytes) if !forced => {
            metrics.exit = Some(0);
            observe(metrics);
            worker.last_used = Instant::now();
            if let Ok(mut guard) = lock.lock() {
                if guard.is_none() {
                    *guard = Some(worker);
                } else {
                    worker.terminate();
                }
            } else {
                worker.terminate();
            }
            Ok((bytes, true))
        }
        Err(err) => {
            worker.terminate();
            metrics.failure = Some(if cancelled_flag { "cancelled" } else if timed_out { "timeout" } else { "io" });
            observe(metrics);
            Err(err)
        }
        Ok(_) => {
            worker.terminate();
            observe(metrics);
            Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled"))
        }
    }
}

/// Shared child boundary for image schema 1 and bounded PDF metadata schema 2.
pub(crate) fn exchange(request_bytes: Vec<u8>, frame_limit: u64, thumbnail: bool,
    label: &'static str, cancel: &Cancel, observe: &mut impl FnMut(Metrics)) -> io::Result<(Vec<u8>,bool)> {
    let _permit = acquire_kind(cancel, thumbnail)?;
    // Keep the independent photo, video and interactive decode queues warm.
    let slot = match label {
        "video thumbnail pixels" => Some(&VIDEO_THUMB_SESSION_WORKER),
        _ if thumbnail => Some(&THUMB_SESSION_WORKER),
        "PDFium 157.0.8100.0" => Some(&PDF_SESSION_WORKER),
        "WIC image region" | "WIC display image" => Some(&IMAGE_SESSION_WORKER),
        _ => None,
    };
    if let Some(slot) = slot {
        match exchange_persistent(slot, &request_bytes, frame_limit, label, cancel, observe) {
            Ok(response) => return Ok(response),
            Err(_) if cancel.is_cancelled() => {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "preview cancelled"));
            }
            Err(error) if error.kind() == io::ErrorKind::TimedOut => return Err(error),
            // Older companion builds may only understand the single-request protocol.
            Err(_) => {}
        }
    }
    let mut command = Command::new(fm_platform_windows::process_lifetime::preview_worker_executable()?);
    command
        .arg("--preview-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let started = Instant::now();
    let mut child = command.spawn()?;
    use std::os::windows::io::AsRawHandle;
    let handle = windows_handle(child.as_raw_handle());
    let _job = match fm_platform_windows::pdf_preview::DecoderJob::limit(handle) {
        Ok(job) => job,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    let mut stdin = child.stdin.take().unwrap();
    let write = thread::spawn(move || stdin.write_all(&request_bytes));
    let stdout = child.stdout.take().unwrap();
    let read = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(frame_limit + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let mut metrics = Metrics {
        pid: child.id(),
        kind: label,
        elapsed_ms: 0,
        cpu_ms: 0,
        observed_private_max: 0,
        observed_working_set_max: 0,
        memory_samples: 0,
        exit: None,
        cancelled: false,
        timed_out: false,
        close_acknowledged: false,
        forced_termination: false,
        shutdown_ms: 0,
        failure: None,
    };
    let status = loop {
        let (cpu, private, working, available) = fm_platform_windows::pdf_preview::counters(handle);
        metrics.cpu_ms = metrics.cpu_ms.max(cpu);
        if available {
            metrics.memory_samples += 1;
            metrics.observed_private_max = metrics.observed_private_max.max(private);
            metrics.observed_working_set_max = metrics.observed_working_set_max.max(working);
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancel.is_cancelled() || started.elapsed() > Duration::from_secs(3) {
            metrics.cancelled = cancel.is_cancelled();
            metrics.timed_out = !metrics.cancelled;
            metrics.forced_termination = true;
            let _ = child.kill();
            break child.wait()?;
        }
        thread::park_timeout(Duration::from_millis(20));
    };
    metrics.exit = status.code();
    metrics.elapsed_ms = started.elapsed().as_millis() as u64;
    metrics.cpu_ms = metrics
        .cpu_ms
        .max(fm_platform_windows::pdf_preview::counters(handle).0);
    let _ = write.join();
    let read = read.join().map_err(|_| io::Error::other("预览处理进程响应读取线程异常")).and_then(|result| result);
    let outcome = crate::decoder_failure::Outcome { pid: metrics.pid, exit: metrics.exit,
        success: status.success(), cancelled: metrics.cancelled || cancel.is_cancelled(), timed_out: metrics.timed_out };
    metrics.failure = outcome.failure_class(&read);
    observe(metrics.clone());
    let bytes = outcome.resolve(read)?;
    Ok((bytes, true))
}
fn decode_response(mut bytes: Vec<u8>, request: &Request, successful_exit: bool) -> io::Result<Frame> {
    if !successful_exit { return Err(crate::decoder_failure::process_exit(None, None)); }
    let kind = request_kind(request)?;
    let (frame_limit, header_limit, body_limit) = kind.limits();
    let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
    if bytes.len() as u64 > frame_limit { return Err(invalid("decoder frame exceeds message budget")); }
    let mut input = Cursor::new(bytes.as_slice());
    let mut magic = [0; 8];
    crate::decoder_failure::read_exact(&mut input, &mut magic, "消息标识")?;
    if &magic != MAGIC { return Err(invalid("invalid decoder frame version")); }
    let mut length = [0; 4];
    crate::decoder_failure::read_exact(&mut input, &mut length, "消息头长度")?;
    let length = u32::from_le_bytes(length) as usize;
    if length > header_limit { return Err(invalid("decoder header exceeds budget")); }
    let mut header = vec![0; length];
    crate::decoder_failure::read_exact(&mut input, &mut header, "消息头")?;
    let h: Header = serde_json::from_slice(&header).map_err(|_| invalid("invalid decoder header"))?;
    if request.schema != 1 || h.schema != 1 || h.nonce != request.nonce || h.page != request.page
        || h.pdf_edge != request.pdf_edge || h.pdf_tile != request.pdf_tile
        || h.text.as_ref().is_some_and(|s| s.len() > crate::office::content::WIRE)
        || (!request.office && h.text.is_some())
        || (request.office && (h.length != 0 || h.text.is_none()) && h.error.is_none()) {
        return Err(invalid("obsolete or incompatible decoder response"));
    }
    if h.length > body_limit { return Err(invalid("decoder image exceeds budget")); }
    if h.error.is_some() {
        if h.length != 0 || h.pages != 0 || h.text.is_some() || h.page_size.is_some() || h.raster_size.is_some()
            || input.position() != bytes.len() as u64 {
            return Err(invalid("invalid decoder error response"));
        }
        return Err(io::Error::other(h.error.unwrap()));
    }
    let body_start = input.position() as usize;
    if bytes.len().checked_sub(body_start) != Some(h.length) {
        return Err(invalid("invalid decoder frame length"));
    }
    let raster_size = match kind {
        DecodeKind::Pdf(edge) => {
            let (width, height) = h.page_size.ok_or_else(|| invalid("PDF page dimensions are missing"))?;
            fm_platform_windows::pdf_preview::validate_page_size(width, height)?;
            if h.pages == 0 || h.page >= h.pages { return Err(invalid("PDF response page is out of range")); }
            let (width, height) = h.raster_size.ok_or_else(|| invalid("PDF raster dimensions are missing"))?;
            fm_platform_windows::pdf_preview::validate_raster(width, height, edge)?;
            if (u64::from(width) * u64::from(height) * 4) != h.length as u64 {
                return Err(invalid("invalid PDF raster length"));
            }
            Some((width, height))
        }
        _ if h.page_size.is_some() || h.raster_size.is_some() || h.pages != 0 => {
            return Err(invalid("non-PDF response contains PDF metadata"));
        }
        _ => None,
    };
    // Strip the wire header from the same allocation and charge only the final raster.
    drop(bytes.drain(..body_start));
    bytes.shrink_to_fit();
    let (png, pdf_pixels) = if let Some((width, height)) = raster_size {
        (Vec::new(), Some(crate::Pixels { width, height, bgra: bytes }))
    } else {
        (bytes, None)
    };
    Ok(Frame { png, pdf_pixels, pages: h.pages, page: h.page, text: h.text, page_size: h.page_size })
}
fn windows_handle(
    raw: std::os::windows::io::RawHandle,
) -> fm_platform_windows::pdf_preview::ProcessHandle {
    fm_platform_windows::pdf_preview::process_handle(raw)
}
struct CachedPdfDoc {
    file: LocatedFile,
    len: u64,
    mtime: u64,
    doc: crate::pdf_engine::Document,
}

fn process_schema1_request(
    request: &Request,
    pdf_cache: &mut Option<CachedPdfDoc>,
) -> io::Result<Vec<u8>> {
    if request.schema != 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad schema"));
    }
    let kind = request_kind(request)?;
    let mut pdf_source_io = None;
    let mut raster_size = None;
    let result: io::Result<(Vec<u8>, u32, Option<String>, Option<(f32, f32)>)> = match kind {
        DecodeKind::Thumbnail => crate::thumbnails::worker_png(&request.file, request.thumbnail_edge.unwrap())
            .map(|bytes| (bytes, 0, None, None)),
        DecodeKind::Office => (|| {
            let mut source = fm_platform_windows::source_lease(&request.file.path, false)?;
            if fm_platform_windows::identity(&source)? != request.file.id {
                return Err(io::Error::other("Office identity changed"));
            }
            let extension = request.file.path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            let cancel = Cancel::default();
            let text = if crate::office::content::supported(&extension) {
                crate::office::content::worker(&mut source, &extension, &cancel)?
            } else {
                crate::office::read_package(&mut source, &extension, &cancel)?
            };
            Ok((vec![], 0, Some(text), None))
        })(),
        DecodeKind::Poster => fm_platform_windows::thumbnail_preview::render(&request.file)
            .map(|bytes| (bytes, 0, None, None)),
        DecodeKind::Pdf(edge) => (|| {
            use std::os::windows::fs::MetadataExt;
            let meta = std::fs::metadata(&request.file.path).ok();
            let cur_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let cur_mtime = meta.as_ref().map(|m| m.last_write_time()).unwrap_or(0);
            let reuse = pdf_cache.as_ref().is_some_and(|c| {
                c.file == request.file && c.len == cur_len && c.mtime == cur_mtime
            });
            if !reuse {
                *pdf_cache = None;
                match crate::pdf_engine::Document::open_for_session(&request.file) {
                    Ok(doc) => {
                        *pdf_cache = Some(CachedPdfDoc {
                            file: request.file.clone(),
                            len: cur_len,
                            mtime: cur_mtime,
                            doc,
                        });
                    }
                    Err(pdfium_err) if request.pdf_tile.is_none() => {
                        let winrt = fm_platform_windows::pdf_preview::render_sized(&request.file, request.page, edge)
                            .map_err(|_| pdfium_err)?;
                        let rgba = image::load_from_memory_with_format(&winrt.png, image::ImageFormat::Png)
                            .map_err(io::Error::other)?
                            .into_rgba8();
                        let (w, h) = rgba.dimensions();
                        fm_platform_windows::pdf_preview::validate_raster(w, h, edge)?;
                        let mut bgra = rgba.into_raw();
                        for px in bgra.chunks_exact_mut(4) {
                            px.swap(0, 2);
                        }
                        raster_size = Some((w, h));
                        return Ok((bgra, winrt.pages, None, Some((winrt.width_dip, winrt.height_dip))));
                    }
                    Err(err) => return Err(err),
                }
            }
            let doc = &pdf_cache.as_ref().unwrap().doc;
            let frame = doc.raster(request.page, edge, request.pdf_tile)?;
            fm_platform_windows::pdf_preview::validate_raster(frame.width, frame.height, edge)?;
            let stats = doc.io_stats();
            pdf_source_io = Some(serde_json::json!({"source_length":stats.source_length,"requests":stats.requests,"disk_bytes":stats.disk_bytes,"cache_hits":stats.cache_hits,"cached_bytes":stats.cached_bytes,"peak_cached_bytes":stats.peak_cached_bytes}));
            raster_size = Some((frame.width, frame.height));
            Ok((frame.bgra, frame.pages, None, Some((frame.width_dip, frame.height_dip))))
        })(),
    };
    let (body, pages, text, page_size, error) = match result {
        Ok((body, pages, text, page_size)) => (body, pages, text, page_size, None),
        Err(error) => (vec![], 0, None, None, Some(error.to_string().chars().take(512).collect::<String>())),
    };
    let header = Header {
        schema: 1, nonce: request.nonce, page: request.page, pages, length: body.len(), error, text,
        pdf_edge: request.pdf_edge, page_size, raster_size, pdf_tile: request.pdf_tile,
    };
    let mut wire = serde_json::to_value(&header).map_err(io::Error::other)?;
    if let Some(stats) = pdf_source_io {
        wire.as_object_mut().unwrap().insert("pdf_source_io".into(), stats);
    }
    let bytes = serde_json::to_vec(&wire).map_err(io::Error::other)?;
    let (frame_limit, header_limit, body_limit) = kind.limits();
    if bytes.len() > header_limit || body.len() > body_limit
        || (MAGIC.len() + 4 + bytes.len() + body.len()) as u64 > frame_limit
    {
        return Err(io::Error::other("frame limit exceeded"));
    }
    let mut frame = Vec::with_capacity(MAGIC.len() + 4 + bytes.len() + body.len());
    frame.extend_from_slice(MAGIC);
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(&bytes);
    frame.extend_from_slice(&body);
    Ok(frame)
}

#[derive(Deserialize)]
struct Version {
    schema: u32,
}

pub(crate) fn pixel_frame(
    magic: &[u8; 8],
    header: &impl Serialize,
    header_limit: usize,
    pixels: Option<&[u8]>,
) -> io::Result<Vec<u8>> {
    let header = serde_json::to_vec(header).map_err(io::Error::other)?;
    if header.len() > header_limit {
        return Err(io::Error::other("pixel frame header exceeds budget"));
    }
    let pixels = pixels.unwrap_or_default();
    let mut frame = Vec::with_capacity(magic.len() + 4 + header.len() + pixels.len());
    frame.extend_from_slice(magic);
    frame.extend_from_slice(&(header.len() as u32).to_le_bytes());
    frame.extend_from_slice(&header);
    frame.extend_from_slice(pixels);
    Ok(frame)
}

fn write_worker_frame(frame: io::Result<Vec<u8>>) -> i32 {
    let Ok(frame) = frame else { return 3; };
    let mut stdout = io::stdout().lock();
    if stdout.write_all(&frame).and_then(|_| stdout.flush()).is_err() {
        return 4;
    }
    0
}

/// Persistent length-framed preview worker loop (`--preview-worker-session`).
pub fn worker_session() -> i32 {
    // Keep one MTA reference across frames. Releasing the last COM reference
    // after every photo makes Windows unload and reload the imaging codecs.
    // Per-file decoders and leases still die at the end of each request.
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { CoUninitialize(); } }
    }
    let _apartment = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .is_ok().then(|| Apartment);
    let (requests, input) = std::sync::mpsc::sync_channel(0);
    // A parked reader owns stdin so an idle child can exit without polling Windows.
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        loop {
            let request = read_session_request(&mut stdin);
            let finished = !matches!(request, Ok(Some(_)));
            if requests.send(request).is_err() || finished {
                break;
            }
        }
    });
    let mut stdout = io::stdout().lock();
    let mut pdf_cache: Option<CachedPdfDoc> = None;
    loop {
        let input = match input.recv_timeout(WORKER_IDLE_TIMEOUT) {
            Ok(Ok(Some(input))) => input,
            Ok(Err(_)) => return 2,
            _ => return 0,
        };
        let frame = match serde_json::from_slice::<Version>(&input).map(|version| version.schema) {
            Ok(1) => {
                let Ok(request) = serde_json::from_slice::<Request>(&input) else {
                    return 2;
                };
                process_schema1_request(&request, &mut pdf_cache)
            }
            Ok(3) => crate::image_decode::worker_frame(&input),
            Ok(4) => crate::image_region::worker_frame(&input),
            _ => return 2,
        };
        let Ok(frame) = frame else {
            return 3;
        };
        let Ok(frame_len) = u32::try_from(frame.len()) else {
            return 3;
        };
        if stdout.write_all(&frame_len.to_le_bytes())
            .and_then(|_| stdout.write_all(&frame))
            .and_then(|_| stdout.flush())
            .is_err()
        {
            return 4;
        }
    }
}

fn read_session_request(stdin: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut length = [0; 4];
    match stdin.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let length = u32::from_le_bytes(length) as u64;
    if length == 0 || length > REQUEST_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid preview request length"));
    }
    let mut request = vec![0; length as usize];
    stdin.read_exact(&mut request)?;
    Ok(Some(request))
}

pub fn worker() -> i32 {
    let mut input = Vec::new();
    if std::io::stdin().take(REQUEST_BYTES + 1).read_to_end(&mut input).is_err()
        || input.len() as u64 > REQUEST_BYTES { return 2; }
    match serde_json::from_slice::<Version>(&input).map(|version| version.schema) {
        Ok(1) => {}
        Ok(2) => return crate::pdf_content::worker(&input),
        Ok(3) => return write_worker_frame(crate::image_decode::worker_frame(&input)),
        Ok(4) => return write_worker_frame(crate::image_region::worker_frame(&input)),
        Ok(5) => return crate::archive_preview::worker(&input),
        _ => return 2,
    }
    let request: Request = match serde_json::from_slice(&input) { Ok(request) => request, Err(_) => return 2 };
    if request.schema != 1 { return 2; }
    let kind = match request_kind(&request) { Ok(kind) => kind, Err(_) => return 2 };
    let mut pdf_source_io=None;
    let mut raster_size = None;
    let result: io::Result<(Vec<u8>, u32, Option<String>, Option<(f32, f32)>)> = match kind {
        DecodeKind::Thumbnail => crate::thumbnails::worker_png(&request.file, request.thumbnail_edge.unwrap())
            .map(|bytes| (bytes, 0, None, None)),
        DecodeKind::Office => (|| {
            let mut source = fm_platform_windows::source_lease(&request.file.path, false)?;
            if fm_platform_windows::identity(&source)? != request.file.id {
                return Err(io::Error::other("Office identity changed"));
            }
            let extension = request.file.path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
            let cancel = Cancel::default();
            let text = if crate::office::content::supported(&extension) {
                crate::office::content::worker(&mut source, &extension, &cancel)?
            } else {
                crate::office::read_package(&mut source, &extension, &cancel)?
            };
            Ok((vec![], 0, Some(text), None))
        })(),
        DecodeKind::Poster => fm_platform_windows::thumbnail_preview::render(&request.file)
            .map(|bytes| (bytes, 0, None, None)),
        DecodeKind::Pdf(edge) => (|| {
            match crate::pdf_engine::Document::open(&request.file) {
                Ok(doc) => {
                    let frame = doc.raster(request.page, edge, request.pdf_tile)?;
                    fm_platform_windows::pdf_preview::validate_raster(frame.width, frame.height, edge)?;
                    let stats = doc.io_stats();
                    pdf_source_io = Some(serde_json::json!({"source_length":stats.source_length,"requests":stats.requests,"disk_bytes":stats.disk_bytes,"cache_hits":stats.cache_hits,"cached_bytes":stats.cached_bytes,"peak_cached_bytes":stats.peak_cached_bytes}));
                    raster_size = Some((frame.width, frame.height));
                    Ok((frame.bgra, frame.pages, None, Some((frame.width_dip, frame.height_dip))))
                }
                Err(pdfium_err) if request.pdf_tile.is_none() => {
                    // Graceful WinRT PDF fallback when pdfium.dll is absent or fails to load.
                    let winrt = fm_platform_windows::pdf_preview::render_sized(&request.file, request.page, edge)
                        .map_err(|_| pdfium_err)?;
                    let rgba = image::load_from_memory_with_format(&winrt.png, image::ImageFormat::Png)
                        .map_err(io::Error::other)?
                        .into_rgba8();
                    let (w, h) = rgba.dimensions();
                    fm_platform_windows::pdf_preview::validate_raster(w, h, edge)?;
                    let mut bgra = rgba.into_raw();
                    for px in bgra.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                    raster_size = Some((w, h));
                    Ok((bgra, winrt.pages, None, Some((winrt.width_dip, winrt.height_dip))))
                }
                Err(err) => Err(err),
            }
        })(),
    };
    let (body, pages, text, page_size, error) = match result {
        Ok((body, pages, text, page_size)) => (body, pages, text, page_size, None),
        Err(error) => (vec![], 0, None, None, Some(error.to_string().chars().take(512).collect::<String>())),
    };
    let header = Header {
        schema: 1, nonce: request.nonce, page: request.page, pages, length: body.len(), error, text,
        pdf_edge: request.pdf_edge, page_size, raster_size, pdf_tile: request.pdf_tile,
    };
    let mut wire=match serde_json::to_value(&header){Ok(value)=>value,Err(_)=>return 3};
    if let Some(stats)=pdf_source_io{wire.as_object_mut().unwrap().insert("pdf_source_io".into(),stats);}
    let bytes = match serde_json::to_vec(&wire) { Ok(bytes) => bytes, Err(_) => return 3 };
    let (frame_limit, header_limit, body_limit) = kind.limits();
    if bytes.len() > header_limit || body.len() > body_limit
        || (MAGIC.len() + 4 + bytes.len() + body.len()) as u64 > frame_limit { return 3; }
    let mut output = std::io::stdout();
    if output.write_all(MAGIC)
        .and_then(|_| output.write_all(&(bytes.len() as u32).to_le_bytes()))
        .and_then(|_| output.write_all(&bytes))
        .and_then(|_| output.write_all(&body))
        .and_then(|_| output.flush()).is_err() { return 4; }
    0
}

#[cfg(test)]
mod thumbnail_tests {
    use super::*;
    #[test]
    fn thumbnail_permit_is_independent_of_both_interactive_permits() {
        let cancel = Cancel::default();
        let interactive_a = acquire(&cancel).unwrap();
        let interactive_b = acquire(&cancel).unwrap();
        let thumbnail = acquire_kind(&cancel, true).unwrap();
        assert_eq!(CHILDREN.load(Ordering::Acquire), 2);
        assert_eq!(THUMBNAIL_CHILDREN.load(Ordering::Acquire), 1);
        drop(thumbnail);
        assert_eq!(CHILDREN.load(Ordering::Acquire), 2);
        assert_eq!(THUMBNAIL_CHILDREN.load(Ordering::Acquire), 0);
        drop((interactive_a, interactive_b));
        assert_eq!(CHILDREN.load(Ordering::Acquire), 0);
    }
}

#[cfg(test)]
#[path = "pdf_decoder_protocol_tests.rs"]
mod pdf_protocol_tests;
