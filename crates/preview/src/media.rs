//! Bounded, versioned read-only media child for playback or media information.
use fm_contracts::*;
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
const SCHEMA: u32 = 1;
const MAGIC: &[u8; 8] = b"FMMED001";
const REQUEST_LIMIT: usize = 128 * 1024;
const HEADER_LIMIT: usize = 4096;
const FRAME_LIMIT: usize = 1_000_000;
#[derive(Serialize, Deserialize)]
struct Open {
    schema: u32,
    nonce: u64,
    file: LocatedFile,
    volume: f64,
    muted: bool,
    play_on_open: bool,
}
#[derive(Serialize, Deserialize)]
struct CommandPacket {
    schema: u32,
    nonce: u64,
    sequence: u64,
    command: MediaCommand,
}
#[derive(Serialize, Deserialize)]
struct Header {
    schema: u32,
    nonce: u64,
    sequence: u64,
    status: MediaStatus,
    width: u32,
    height: u32,
    length: usize,
    #[serde(default)]
    stopped: bool,
}
pub struct Update {
    pub status: MediaStatus,
    pub pixels: Option<crate::Pixels>,
    pub stopped: bool,
}
pub struct Handle {
    queue: Mutex<CommandQueue>,
    pub cancel: Cancel,
}
struct CommandQueue {
    sent: u64,
    tx: SyncSender<QueuedCommand>,
}
struct QueuedCommand {
    sequence: u64,
    command: MediaCommand,
}
pub struct Commands(Receiver<QueuedCommand>);

impl Handle {
    pub fn command(&self, command: MediaCommand) -> Result<(), String> {
        if matches!(command, MediaCommand::Stop) {
            self.cancel.cancel();
            return Ok(());
        }
        self.submit(command).map(|_| ())
    }

    /// The returned sequence is acknowledged by the worker after the seek.
    pub fn seek(&self, position_ms: u64) -> Result<u64, String> {
        self.submit(MediaCommand::Seek(position_ms))
    }

    fn submit(&self, command: MediaCommand) -> Result<u64, String> {
        if self.cancel.is_cancelled() {
            return Err("媒体会话已结束，请重新播放".into());
        }
        if !command.valid() {
            return Err("媒体命令参数无效".into());
        }
        let mut queue = self.queue.lock().map_err(|_| "媒体命令队列不可用".to_owned())?;
        let sequence = queue.sent.checked_add(1).filter(|&n| n != u64::MAX)
            .ok_or_else(|| "媒体命令序号已用尽".to_owned())?;
        queue.tx.try_send(QueuedCommand { sequence, command })
            .map_err(|_| "媒体命令队列暂满".to_owned())?;
        queue.sent = sequence;
        Ok(sequence)
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
pub fn channel(cancel: Cancel) -> (Handle, Commands) {
    let (tx, rx) = mpsc::sync_channel(8);
    (Handle { queue: Mutex::new(CommandQueue { sent: 0, tx }), cancel }, Commands(rx))
}
fn write_json(out: &mut impl Write, value: &impl Serialize, limit: usize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > limit {
        return Err(io::Error::other("Media message exceeds budget"));
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(&bytes)?;
    out.flush()
}
fn read_json<T: serde::de::DeserializeOwned>(input: &mut impl Read, limit: usize) -> io::Result<T> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let length = u32::from_le_bytes(len) as usize;
    if length > limit {
        return Err(io::Error::other("Media message exceeds budget"));
    }
    let mut bytes = vec![0; length];
    input.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
fn send_bounded<T>(tx: &SyncSender<T>, mut value: T, cancel: &Cancel) -> bool {
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        match tx.try_send(value) {
            Ok(()) => return true,
            Err(TrySendError::Disconnected(_)) => return false,
            Err(TrySendError::Full(v)) => value = v,
        }
        thread::park_timeout(Duration::from_millis(5));
    }
}
fn receive_frame(input: &mut impl Read, nonce: u64, last: &mut u64) -> io::Result<Update> {
    let mut magic = [0; 8];
    input.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(io::Error::other("Media protocol handshake failed"));
    }
    let header: Header = read_json(input, HEADER_LIMIT)?;
    if header.schema != SCHEMA || header.nonce != nonce || header.sequence <= *last {
        return Err(io::Error::other("Stale or incompatible media frame"));
    }
    if header.length > FRAME_LIMIT
        || header.width > 500
        || header.height > 500
        || header.status.error.as_ref().is_some_and(|s| s.len() > 2048)
        || !header.status.volume.is_finite()
        || !(0.0..=1.0).contains(&header.status.volume)
    {
        return Err(io::Error::other("Invalid media snapshot budget"));
    }
    if header.stopped
        && (header.length != 0
            || header.status.phase != MediaPhase::Paused
            || header.status.command_sequence != u64::MAX)
    {
        return Err(io::Error::other("Invalid native close acknowledgement"));
    }
    let pixels = if header.length == 0 {
        if header.width != 0 || header.height != 0 {
            return Err(io::Error::other("Invalid empty media frame"));
        }
        None
    } else {
        if header.width == 0
            || header.height == 0
            || header.width as usize * header.height as usize * 4 != header.length
        {
            return Err(io::Error::other("Invalid media frame dimensions"));
        }
        let mut bgra = vec![0; header.length];
        input.read_exact(&mut bgra)?;
        Some(crate::Pixels {
            width: header.width,
            height: header.height,
            bgra,
        })
    };
    *last = header.sequence;
    Ok(Update {
        status: header.status,
        pixels,
        stopped: header.stopped,
    })
}
/// The caller holds its application read guard until this returns, including child wait.
pub fn run(
    file: LocatedFile,
    volume: f64,
    muted: bool,
    play_on_open: bool,
    commands: Commands,
    cancel: &Cancel,
    mut update: impl FnMut(Update) -> bool,
    mut observe: impl FnMut(crate::decoder::Metrics),
) -> io::Result<()> {
    let _permit = crate::decoder::acquire(cancel)?;
    if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
        return Err(io::Error::other("Invalid media volume"));
    }
    if cancel.is_cancelled() {
        return Ok(());
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let request = Open {
        schema: SCHEMA,
        nonce,
        file,
        volume,
        muted,
        play_on_open,
    };
    if serde_json::to_vec(&request)
        .map_err(io::Error::other)?
        .len()
        > REQUEST_LIMIT
    {
        return Err(io::Error::other("Media request exceeds budget"));
    }
    let mut command = Command::new(fm_platform_windows::process_lifetime::preview_worker_executable()?);
    command
        .arg("--media-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    command.creation_flags(0x08000000);
    let started = Instant::now();
    let mut child = OwnedChild(command.spawn()?);
    let handle = fm_platform_windows::pdf_preview::process_handle(child.0.as_raw_handle());
    let _job = fm_platform_windows::pdf_preview::DecoderJob::limit(handle)?;
    let mut input = child.0.stdin.take().unwrap();
    let mut output = child.0.stdout.take().unwrap();
    let (writer_tx, writer_rx) = mpsc::sync_channel::<CommandPacket>(8);
    let (reader_tx, reader_rx) = mpsc::sync_channel::<io::Result<Update>>(2);
    let io_cancel = Cancel::default();
    let reader_cancel = io_cancel.clone();
    let acknowledged = Arc::new(AtomicBool::new(false));
    let reader_acknowledged = acknowledged.clone();
    let reader = thread::spawn(move || {
        let mut last = 0;
        loop {
            let frame = receive_frame(&mut output, nonce, &mut last);
            if frame
                .as_ref()
                .is_ok_and(|f| f.stopped && f.status.error.is_none())
            {
                reader_acknowledged.store(true, Ordering::Release);
            }
            let terminal = frame.is_err();
            if !send_bounded(&reader_tx, frame, &reader_cancel) || terminal {
                break;
            }
        }
    });
    let shutdown = Arc::new(AtomicBool::new(false));
    let writer_shutdown = shutdown.clone();
    let writer = thread::spawn(move || -> io::Result<()> {
        write_json(&mut input, &request, REQUEST_LIMIT)?;
        loop {
            if writer_shutdown.load(Ordering::Acquire) {
                write_json(
                    &mut input,
                    &CommandPacket {
                        schema: SCHEMA,
                        nonce,
                        sequence: u64::MAX,
                        command: MediaCommand::Stop,
                    },
                    HEADER_LIMIT,
                )?;
                break; // Closing stdin is a second stop signal, independent of the command queue.
            }
            match writer_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(cmd) => write_json(&mut input, &cmd, HEADER_LIMIT)?,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    });
    let mut metrics = crate::decoder::Metrics {
        pid: child.0.id(),
        kind: "Windows.Media.Playback",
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
    let mut opened = false;
    let mut pending = None;
    let outcome = (|| -> io::Result<()> {
        loop {
            let (cpu, private, working, available) =
                fm_platform_windows::pdf_preview::counters(handle);
            metrics.cpu_ms = metrics.cpu_ms.max(cpu);
            if available {
                metrics.memory_samples += 1;
                metrics.observed_private_max = metrics.observed_private_max.max(private);
                metrics.observed_working_set_max = metrics.observed_working_set_max.max(working);
            }
            if cancel.is_cancelled() {
                metrics.cancelled = true;
                return Ok(());
            }
            if !opened && started.elapsed() > Duration::from_secs(3) {
                metrics.timed_out = true;
                return Err(io::Error::other("原生媒体打开超过 3 秒期限"));
            }
            if pending.is_none() {
                match commands.0.try_recv() {
                    Ok(QueuedCommand { sequence, command }) => {
                        pending = Some(CommandPacket {
                            schema: SCHEMA,
                            nonce,
                            sequence,
                            command,
                        });
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        metrics.cancelled = true;
                        return Ok(());
                    }
                    Err(_) => {}
                }
            }
            if let Some(packet) = pending.take() {
                match writer_tx.try_send(packet) {
                    Ok(()) => {}
                    Err(TrySendError::Full(p)) => pending = Some(p),
                    Err(_) => return Err(io::Error::other("Media command pipe closed")),
                }
            }
            match reader_rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(frame)) => {
                    if frame.stopped {
                        metrics.close_acknowledged = frame.status.error.is_none();
                        return Ok(());
                    }
                    opened |= frame.status.phase != MediaPhase::Opening;
                    let failed = frame.status.phase == MediaPhase::Failed;
                    let error = frame.status.error.clone();
                    if !update(frame) {
                        metrics.cancelled = true;
                        return Ok(());
                    }
                    if failed {
                        return Err(io::Error::other(
                            error.unwrap_or_else(|| "原生媒体播放失败".into()),
                        ));
                    }
                }
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("Media child response closed"));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if let Some(status) = child.0.try_wait()? {
                metrics.exit = status.code();
                return Err(io::Error::other("原生媒体进程已退出"));
            }
        }
    })();
    // Stop bypasses queued controls. Drain output until native close acknowledgement and exit.
    // A blocked codec is bounded by a 1s broker deadline; forced exit is measured separately.
    let closing = Instant::now();
    shutdown.store(true, Ordering::Release);
    let mut exited = None;
    loop {
        while let Ok(frame) = reader_rx.try_recv() {
            if let Ok(frame) = frame {
                metrics.close_acknowledged |= frame.stopped && frame.status.error.is_none();
            }
        }
        if let Some(status) = child.0.try_wait()? {
            exited = Some(status);
            break;
        }
        if closing.elapsed() >= Duration::from_secs(1) {
            break;
        }
        thread::park_timeout(Duration::from_millis(10));
    }
    metrics.shutdown_ms = closing.elapsed().as_millis() as u64;
    io_cancel.cancel();
    drop(writer_tx);
    let status = if let Some(status) = exited {
        status
    } else {
        metrics.forced_termination = true;
        let _ = child.0.kill();
        child.0.wait()?
    };
    metrics.exit = status.code();
    metrics.elapsed_ms = started.elapsed().as_millis() as u64;
    metrics.cpu_ms = metrics
        .cpu_ms
        .max(fm_platform_windows::pdf_preview::counters(handle).0);
    let _ = writer.join();
    let _ = reader.join();
    metrics.close_acknowledged |= acknowledged.load(Ordering::Acquire);
    observe(metrics);
    outcome
}
fn initial(volume: f64, muted: bool) -> MediaStatus {
    MediaStatus {
        phase: MediaPhase::Opening,
        command_sequence: 0,
        position_ms: 0,
        duration_ms: 0,
        width: 0,
        height: 0,
        has_audio: false,
        encoding: None,
        can_seek: false,
        volume,
        muted,
        error: None,
    }
}
fn publish(
    output: &mut impl Write,
    nonce: u64,
    sequence: u64,
    status: MediaStatus,
    frame: Option<fm_platform_windows::media_preview::Frame>,
    stopped: bool,
) -> io::Result<()> {
    let (width, height, bgra) =
        frame
            .map(|f| (f.width, f.height, f.bgra))
            .unwrap_or((0, 0, vec![]));
    if bgra.len() > FRAME_LIMIT {
        return Err(io::Error::other("Native frame exceeds budget"));
    }
    output.write_all(MAGIC)?;
    write_json(
        output,
        &Header {
            schema: SCHEMA,
            nonce,
            sequence,
            status,
            width,
            height,
            length: bgra.len(),
            stopped,
        },
        HEADER_LIMIT,
    )?;
    output.write_all(&bgra)?;
    output.flush()
}
pub fn worker() -> i32 {
    let mut input = std::io::stdin();
    let mut output = std::io::stdout();
    let request: Open = match read_json(&mut input, REQUEST_LIMIT) {
        Ok(r) => r,
        Err(_) => return 2,
    };
    if request.schema != SCHEMA
        || !request.volume.is_finite()
        || !(0.0..=1.0).contains(&request.volume)
    {
        return 2;
    }
    let mut sequence = 1;
    let mut applied = 0;
    if publish(
        &mut output,
        request.nonce,
        sequence,
        initial(request.volume, request.muted),
        None,
        false,
    )
    .is_err()
    {
        return 4;
    }
    let mut player = match fm_platform_windows::media_preview::Player::open(
        &request.file,
        request.volume,
        request.muted,
    ) {
        Ok(p) => p,
        Err(e) => {
            let mut s = initial(request.volume, request.muted);
            s.phase = MediaPhase::Failed;
            s.error = Some(e.to_string().chars().take(512).collect());
            let _ = publish(&mut output, request.nonce, sequence + 1, s, None, false);
            return 3;
        }
    };
    if request.play_on_open && player.play().is_err() {
        return 3;
    }
    let (tx, rx) = mpsc::sync_channel(8);
    let stopped = Arc::new(AtomicBool::new(false));
    let reader_stop = stopped.clone();
    let nonce = request.nonce;
    thread::spawn(move || {
        let mut last = 0;
        loop {
            let cmd: CommandPacket = match read_json(&mut input, HEADER_LIMIT) {
                Ok(c) => c,
                Err(_) => break,
            };
            if cmd.schema != SCHEMA
                || cmd.nonce != nonce
                || cmd.sequence <= last
                || !cmd.command.valid()
            {
                break;
            }
            last = cmd.sequence;
            if matches!(cmd.command, MediaCommand::Stop) {
                reader_stop.store(true, Ordering::Release);
                break;
            }
            if tx.send(cmd).is_err() {
                break;
            }
        }
        reader_stop.store(true, Ordering::Release);
    });
    let mut last_status = Instant::now() - Duration::from_secs(1);
    let mut command_error = None;
    loop {
        if stopped.load(Ordering::Acquire) {
            let result = player.shutdown();
            drop(player); // COM objects, stream leases and apartment are released before acknowledgement.
            let mut status = initial(request.volume, request.muted);
            status.phase = MediaPhase::Paused;
            status.command_sequence = u64::MAX;
            if let Err(e) = result {
                status.error = Some(e.to_string().chars().take(512).collect());
            }
            return if publish(&mut output, nonce, sequence + 1, status, None, true).is_ok() {
                0
            } else {
                4
            };
        }
        for _ in 0..8 {
            let Ok(cmd) = rx.try_recv() else {
                break;
            };
            let result = match cmd.command {
                MediaCommand::Play => player.play(),
                MediaCommand::Pause => player.pause(),
                MediaCommand::Seek(ms) => player.seek(ms),
                MediaCommand::Volume(v) => player.volume(v),
                MediaCommand::Mute(v) => player.muted(v),
                MediaCommand::Stop => return 0,
            };
            applied = cmd.sequence;
            command_error = result
                .err()
                .map(|e| e.to_string().chars().take(512).collect::<String>());
            last_status = Instant::now() - Duration::from_secs(1);
        }
        let state = match player.state() {
            Ok(s) => s,
            Err(_) => return 3,
        };
        let fatal = state.error.is_some();
        let error = command_error.clone().or(state.error);
        let phase = if fatal {
            MediaPhase::Failed
        } else if !state.opened {
            MediaPhase::Opening
        } else if state.ended {
            MediaPhase::Ended
        } else if state.playing {
            MediaPhase::Playing
        } else {
            MediaPhase::Paused
        };
        let frame = match if request.play_on_open { player.frame() } else { Ok(None) } {
            Ok(f) => f,
            Err(e) => {
                let mut s = initial(state.volume, state.muted);
                s.phase = MediaPhase::Failed;
                s.error = Some(e.to_string().chars().take(512).collect());
                let _ = publish(&mut output, nonce, sequence + 1, s, None, false);
                return 3;
            }
        };
        if frame.is_some() || last_status.elapsed() >= Duration::from_millis(100) || fatal {
            sequence += 1;
            let status = MediaStatus {
                phase,
                command_sequence: applied,
                position_ms: state.position_ms,
                duration_ms: state.duration_ms,
                width: state.width,
                height: state.height,
                has_audio: state.has_audio,
                encoding: state.encoding,
                can_seek: state.can_seek,
                volume: state.volume,
                muted: state.muted,
                error,
            };
            if publish(&mut output, nonce, sequence, status, frame, false).is_err() {
                return 4;
            }
            last_status = Instant::now();
            if phase == MediaPhase::Failed {
                return 3;
            }
        }
        thread::park_timeout(Duration::from_millis(33));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeks_acknowledge_their_accepted_queue_position() {
        let (handle, commands) = channel(Cancel::default());
        handle.command(MediaCommand::Pause).unwrap();
        assert_eq!(handle.seek(2000).unwrap(), 2);
        for position in 3..=8 {
            assert_eq!(handle.seek(position * 1000).unwrap(), position);
        }
        assert!(handle.seek(9000).is_err());
        assert_eq!(commands.0.try_recv().unwrap().sequence, 1);
        assert_eq!(handle.seek(10000).unwrap(), 9);
        for expected in 2..=9 {
            let command = commands.0.try_recv().unwrap();
            assert_eq!(command.sequence, expected);
            assert!(matches!(command.command, MediaCommand::Seek(_)));
        }
    }
    fn bytes(nonce: u64, length: usize) -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        write_json(
            &mut bytes,
            &Header {
                schema: SCHEMA,
                nonce,
                sequence: 1,
                status: initial(0.5, true),
                width: if length == 0 { 0 } else { 500 },
                height: if length == 0 { 0 } else { 500 },
                length,
                stopped: false,
            },
            HEADER_LIMIT,
        )
        .unwrap();
        bytes
    }
    #[test]
    fn validates_close_acknowledgement_and_stop_bypasses_full_controls() {
        let (handle, _commands) = channel(Cancel::default());
        for _ in 0..8 {
            handle.command(MediaCommand::Pause).unwrap();
        }
        assert!(handle.command(MediaCommand::Pause).is_err());
        handle.command(MediaCommand::Stop).unwrap();
        assert!(handle.cancel.is_cancelled());
        assert!(handle.command(MediaCommand::Play).is_err());
        let mut status = initial(0.5, true);
        status.phase = MediaPhase::Paused;
        status.command_sequence = u64::MAX;
        let mut packet = MAGIC.to_vec();
        write_json(
            &mut packet,
            &Header {
                schema: SCHEMA,
                nonce: 9,
                sequence: 1,
                status: status.clone(),
                width: 0,
                height: 0,
                length: 0,
                stopped: true,
            },
            HEADER_LIMIT,
        )
        .unwrap();
        assert!(
            receive_frame(&mut packet.as_slice(), 9, &mut 0)
                .unwrap()
                .stopped
        );
        status.command_sequence = 1;
        let mut packet = MAGIC.to_vec();
        write_json(
            &mut packet,
            &Header {
                schema: SCHEMA,
                nonce: 9,
                sequence: 1,
                status,
                width: 0,
                height: 0,
                length: 0,
                stopped: true,
            },
            HEADER_LIMIT,
        )
        .unwrap();
        assert!(receive_frame(&mut packet.as_slice(), 9, &mut 0).is_err());
    }
    #[test]
    fn rejects_stale_and_oversized_native_packets_before_pixels() {
        let mut last = 0;
        let stale = receive_frame(&mut &bytes(7, 0)[..], 8, &mut last)
            .err()
            .unwrap();
        assert!(stale.to_string().contains("Stale"));
        assert_eq!(last, 0);
        let oversized = receive_frame(&mut &bytes(8, FRAME_LIMIT + 1)[..], 8, &mut last)
            .err()
            .unwrap();
        assert!(oversized.to_string().contains("budget"));
        assert_eq!(last, 0);
        let accepted = receive_frame(&mut &bytes(8, 0)[..], 8, &mut last).unwrap();
        assert_eq!(accepted.status.phase, MediaPhase::Opening);
        assert_eq!(last, 1);
        assert!(receive_frame(&mut &bytes(8, 0)[..], 8, &mut last).is_err());
    }
}
