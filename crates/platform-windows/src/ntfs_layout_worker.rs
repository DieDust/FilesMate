//! Read NTFS names in a one-shot UAC worker. The normal process still owns
//! path access checks, change-journal replay, and all index storage.
use super::{LayoutName, Reader, Volume, volume};
use std::{
    ffi::{OsString, c_void},
    fs::{File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, WAIT_TIMEOUT},
        System::{
            Com::CoCreateGuid,
            Threading::{
                GetCurrentThread, GetProcessId, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetThreadPriority,
                THREAD_MODE_BACKGROUND_BEGIN, WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::SW_HIDE,
        },
    },
    core::{PCWSTR, PWSTR, w},
};

const WORKER_ARG: &str = "--ntfs-index-layout-worker";
const PIPE_ACCESS_DUPLEX: u32 = 3;
const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
const PIPE_NOWAIT: u32 = 1;
const PIPE_REJECT_REMOTE_CLIENTS: u32 = 8;
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
const ERROR_PIPE_CONNECTED: i32 = 535;
const ERROR_PIPE_LISTENING: i32 = 536;
const BUFFER_BYTES: usize = 64 * 1024;
const MAX_NAME_UNITS: usize = 255;
const DIRECTORY_PASS: u8 = 1;
const FILE_PASS: u8 = 2;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        access: u32,
        mode: u32,
        instances: u32,
        out_bytes: u32,
        in_bytes: u32,
        timeout: u32,
        security_attributes: *const c_void,
    ) -> *mut c_void;
    fn ConnectNamedPipe(pipe: *mut c_void, overlapped: *mut c_void) -> i32;
    fn GetNamedPipeClientProcessId(pipe: *mut c_void, pid: *mut u32) -> i32;
    fn GetNamedPipeServerProcessId(pipe: *mut c_void, pid: *mut u32) -> i32;
    fn PeekNamedPipe(
        pipe: *mut c_void,
        buffer: *mut c_void,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        remaining: *mut u32,
    ) -> i32;
}

enum Transport {
    Local(Reader),
    Worker { pipe: File, process: OwnedHandle },
}

pub struct LayoutReader {
    pub volume: Volume,
    transport: Transport,
}

impl LayoutReader {
    pub fn open(
        path: &Path,
        owner: Option<isize>,
        check: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        match Reader::open(path) {
            Ok(reader) => Ok(Self {
                volume: reader.volume.clone(),
                transport: Transport::Local(reader),
            }),
            Err(error) => {
                if let Some(owner) = owner
                    && error.kind() == io::ErrorKind::PermissionDenied
                {
                    launch(path, owner, check)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub fn scan(
        &mut self,
        directories: bool,
        mut check: impl FnMut() -> io::Result<()>,
        mut visit: impl FnMut(LayoutName) -> io::Result<()>,
    ) -> io::Result<()> {
        match &mut self.transport {
            Transport::Local(reader) => reader.file_layout(
                |attributes| physical_directory(attributes) == directories,
                check,
                visit,
            ),
            Transport::Worker { pipe, process } => {
                check()?;
                pipe.write_all(&[if directories {
                    DIRECTORY_PASS
                } else {
                    FILE_PASS
                }])?;
                let mut records = BufReader::with_capacity(
                    BUFFER_BYTES,
                    PipeRead {
                        pipe,
                        process,
                        check,
                    },
                );
                while let Some(entry) = read_name(&mut records)? {
                    if physical_directory(entry.attributes) != directories {
                        return Err(invalid("Unexpected NTFS layout record type"));
                    }
                    visit(entry)?;
                }
                // The helper waits for the next command, so an end marker is
                // always the last byte of the current reply.
                if !records.buffer().is_empty() {
                    return Err(invalid("Trailing NTFS layout data"));
                }
                drop(records);
                if !directories {
                    pipe.write_all(&[0])?;
                }
                Ok(())
            }
        }
    }
}

fn physical_directory(attributes: u32) -> bool {
    attributes & 0x410 == 0x10
}

fn drive_letter(path: &Path) -> Option<u8> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    (parts.next() == Some(Component::RootDir) && parts.next().is_none())
        .then_some(letter.to_ascii_uppercase())
}

fn root(letter: u8) -> PathBuf {
    PathBuf::from(format!("{}:\\", char::from(letter)))
}

fn guid_key(volume: &Volume) -> io::Result<&str> {
    volume
        .guid
        .strip_prefix(r"\\?\Volume{")
        .and_then(|id| id.strip_suffix("}\\"))
        .filter(|id| id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .ok_or_else(|| invalid("Invalid NTFS volume ID"))
}

fn pipe_name(parent: u32, nonce: &str) -> String {
    format!(r"\\.\pipe\FilesMate.NtfsLayout.v1.{parent}.{nonce}")
}

fn launch(
    path: &Path,
    owner: isize,
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<LayoutReader> {
    let letter = drive_letter(path).ok_or_else(|| invalid("NTFS layout requires a drive root"))?;
    let volume = volume(path)?;
    if !volume.filesystem.eq_ignore_ascii_case("NTFS")
        || drive_letter(&volume.mount) != Some(letter)
    {
        return Err(invalid("NTFS layout requires a local NTFS drive"));
    }
    let parent = std::process::id();
    let nonce = format!(
        "{:032x}",
        unsafe { CoCreateGuid() }.map_err(win32)?.to_u128()
    );
    let pipe = create_pipe(&pipe_name(parent, &nonce))?;
    let params = format!(
        "{WORKER_ARG} {} {} {} {parent} {nonce}",
        char::from(letter),
        volume.serial,
        guid_key(&volume)?,
    );
    let params: Vec<u16> = params.encode_utf16().chain(Some(0)).collect();
    let exe: Vec<u16> = std::env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    check()?;
    let (send, pending) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("fm-ntfs-consent".into())
        .spawn(move || {
            let _ = send.send(start_worker(owner, &exe, &params));
        })?;
    let process = loop {
        check()?;
        match pending.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => break result?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("NTFS authorization ended"));
            }
        }
    };
    connect_worker(&pipe, &process, check)?;
    Ok(LayoutReader {
        volume,
        transport: Transport::Worker { pipe, process },
    })
}

fn create_pipe(name: &str) -> io::Result<File> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER_BYTES as u32,
            BUFFER_BYTES as u32,
            0,
            std::ptr::null(),
        )
    };
    if handle as isize == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn start_worker(owner: isize, exe: &[u16], params: &[u16]) -> io::Result<OwnedHandle> {
    let mut shell = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: HWND(owner as *mut c_void),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut shell) }.map_err(win32)?;
    if shell.hProcess.is_invalid() {
        return Err(io::Error::other("NTFS worker did not start"));
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(shell.hProcess.0) })
}

fn connect_worker(
    pipe: &File,
    process: &OwnedHandle,
    mut check: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let handle = pipe.as_raw_handle();
    let expected = unsafe { GetProcessId(HANDLE(process.as_raw_handle())) };
    if expected == 0 {
        return Err(io::Error::last_os_error());
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        check()?;
        let connected = unsafe { ConnectNamedPipe(handle, std::ptr::null_mut()) } != 0;
        if connected {
            break;
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(ERROR_PIPE_CONNECTED) => break,
            Some(ERROR_PIPE_LISTENING) if process_alive(process) && Instant::now() < deadline => {
                thread::park_timeout(Duration::from_millis(20));
            }
            _ => return Err(error),
        }
    }
    let mut client = 0;
    if unsafe { GetNamedPipeClientProcessId(handle, &mut client) } == 0 || client != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unexpected NTFS worker",
        ));
    }
    Ok(())
}

fn process_alive(process: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) == WAIT_TIMEOUT }
}

struct PipeRead<'a, F> {
    pipe: &'a mut File,
    process: &'a OwnedHandle,
    check: F,
}

impl<F: FnMut() -> io::Result<()>> Read for PipeRead<'_, F> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            (self.check)()?;
            let available = available_bytes(self.pipe.as_raw_handle())?;
            if available != 0 {
                let length = bytes.len().min(available as usize);
                return self.pipe.read(&mut bytes[..length]);
            }
            if !process_alive(self.process) {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "NTFS worker ended during the scan",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "NTFS worker did not return data",
                ));
            }
            thread::park_timeout(Duration::from_millis(10));
        }
    }
}

fn available_bytes(pipe: *mut c_void) -> io::Result<u32> {
    let mut available = 0;
    let connected = unsafe {
        PeekNamedPipe(
            pipe,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut available,
            std::ptr::null_mut(),
        )
    };
    if connected == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(available)
}

pub fn run_layout_worker_if_requested() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != WORKER_ARG {
        return None;
    }
    let rest: Vec<_> = args.collect();
    let [drive, serial, guid, parent, nonce] = rest.as_slice() else {
        return Some(2);
    };
    let drive = drive.to_str().map(str::as_bytes);
    let (Some([letter @ b'A'..=b'Z']), Some(serial), Some(guid), Some(parent), Some(nonce)) = (
        drive,
        serial.to_str().and_then(|v| v.parse::<u64>().ok()),
        guid.to_str(),
        parent.to_str().and_then(|v| v.parse::<u32>().ok()),
        nonce.to_str(),
    ) else {
        return Some(2);
    };
    if !crate::elevation::is_elevated()
        || parent == 0
        || nonce.len() != 32
        || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Some(2);
    }
    Some(if serve(*letter, serial, guid, parent, nonce).is_ok() {
        0
    } else {
        1
    })
}

fn serve(letter: u8, serial: u64, guid: &str, parent: u32, nonce: &str) -> io::Result<()> {
    let mut pipe = OpenOptions::new()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe_name(parent, nonce))?;
    let mut server = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0
        || server != parent
    {
        return Err(invalid("Unexpected NTFS request owner"));
    }
    verify_owner(parent)?;

    let reader = Reader::open(&root(letter))?;
    if reader.volume.serial != serial || !guid_key(&reader.volume)?.eq_ignore_ascii_case(guid) {
        return Err(invalid("NTFS volume changed during authorization"));
    }
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
    for (command, directories) in [(DIRECTORY_PASS, true), (FILE_PASS, false)] {
        let mut request = [0];
        pipe.read_exact(&mut request)?;
        if request[0] != command {
            return Err(invalid("Unexpected NTFS layout command"));
        }
        let handle = pipe.as_raw_handle();
        let mut output = BufWriter::with_capacity(BUFFER_BYTES, &mut pipe);
        reader.file_layout(
            |attributes| physical_directory(attributes) == directories,
            || available_bytes(handle).map(|_| ()),
            |entry| write_name(&mut output, &entry),
        )?;
        output.write_all(&0u16.to_le_bytes())?;
        output.flush()?;
    }
    let mut finished = [0];
    pipe.read_exact(&mut finished)?;
    if finished != [0] {
        return Err(invalid("Unexpected NTFS layout completion"));
    }
    Ok(())
}

fn verify_owner(pid: u32) -> io::Result<()> {
    let owner =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map_err(win32)?;
    let owner = unsafe { OwnedHandle::from_raw_handle(owner.0) };
    let mut image = vec![0; 32768];
    let mut size = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            HANDLE(owner.as_raw_handle()),
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut size,
        )
    }
    .map_err(win32)?;
    let path = OsString::from_wide(&image[..size as usize]);
    if !std::fs::canonicalize(path)?
        .as_os_str()
        .eq_ignore_ascii_case(std::fs::canonicalize(std::env::current_exe()?)?.as_os_str())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unexpected NTFS request executable",
        ));
    }
    Ok(())
}

fn write_name(output: &mut impl Write, entry: &LayoutName) -> io::Result<()> {
    let mut name = [0; MAX_NAME_UNITS * 2];
    let mut count = 0;
    for unit in entry.name.encode_wide() {
        if count == MAX_NAME_UNITS {
            return Err(invalid("NTFS filename is too long"));
        }
        name[count * 2..count * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        count += 1;
    }
    if count == 0 {
        return Err(invalid("Empty NTFS filename"));
    }
    let mut header = [0; 22];
    header[..2].copy_from_slice(&(count as u16).to_le_bytes());
    header[2..10].copy_from_slice(&entry.file.to_le_bytes());
    header[10..18].copy_from_slice(&entry.parent.to_le_bytes());
    header[18..22].copy_from_slice(&entry.attributes.to_le_bytes());
    output.write_all(&header)?;
    output.write_all(&name[..count * 2])
}

fn read_name(input: &mut impl Read) -> io::Result<Option<LayoutName>> {
    let mut units = [0; 2];
    input.read_exact(&mut units)?;
    let units = usize::from(u16::from_le_bytes(units));
    if units == 0 {
        return Ok(None);
    }
    if units > MAX_NAME_UNITS {
        return Err(invalid("NTFS filename is too long"));
    }
    let mut header = [0; 20];
    input.read_exact(&mut header)?;
    let mut name = [0; MAX_NAME_UNITS * 2];
    input.read_exact(&mut name[..units * 2])?;
    let mut decoded = [0; MAX_NAME_UNITS];
    for (word, chunk) in decoded.iter_mut().zip(name[..units * 2].chunks_exact(2)) {
        *word = u16::from_le_bytes([chunk[0], chunk[1]]);
    }
    Ok(Some(LayoutName {
        file: u64::from_le_bytes(header[..8].try_into().unwrap()),
        parent: u64::from_le_bytes(header[8..16].try_into().unwrap()),
        attributes: u32::from_le_bytes(header[16..20].try_into().unwrap()),
        name: OsString::from_wide(&decoded[..units]),
    }))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn win32(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_reply_preserves_utf16_and_file_identity() {
        let filename = OsString::from_wide(&[0x6587, 0xd800, 0x002e, 0x0074]);
        let entry = LayoutName {
            file: 0x1234_5678_abcd_ef01,
            parent: 17,
            attributes: 0x20,
            name: filename,
        };
        let mut frame = Vec::new();
        write_name(&mut frame, &entry).unwrap();
        frame.extend_from_slice(&0u16.to_le_bytes());
        let mut input = frame.as_slice();
        let decoded = read_name(&mut input).unwrap().unwrap();
        assert_eq!(
            (decoded.file, decoded.parent, decoded.attributes),
            (entry.file, entry.parent, entry.attributes)
        );
        assert_eq!(decoded.name, entry.name);
        assert!(read_name(&mut input).unwrap().is_none());
        assert!(input.is_empty());
    }

    #[test]
    fn layout_reply_rejects_truncation_and_oversized_names() {
        let too_long = ((MAX_NAME_UNITS + 1) as u16).to_le_bytes();
        assert_eq!(
            read_name(&mut too_long.as_slice()).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            read_name(&mut [1u8, 0, 7].as_slice()).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert!(drive_letter(Path::new("C:\\Windows")).is_none());
        assert_eq!(drive_letter(Path::new("D:\\")), Some(b'D'));
    }

    #[test]
    fn local_pipe_requests_each_scan_pass_and_delivers_the_last_reply() {
        use windows::Win32::System::Threading::PROCESS_ACCESS_RIGHTS;

        let pid = std::process::id();
        let guid = unsafe { CoCreateGuid() }.unwrap();
        let name = pipe_name(pid, &format!("{:032x}", guid.to_u128()));
        let pipe = create_pipe(&name).unwrap();
        let process = unsafe { OpenProcess(PROCESS_ACCESS_RIGHTS(0x10_1000), false, pid) }.unwrap();
        let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
        let producer = thread::spawn(move || -> io::Result<()> {
            let mut client = OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(name)?;
            let mut server = 0;
            assert_ne!(
                unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut server) },
                0
            );
            verify_owner(server)?;
            for (command, attributes) in [(DIRECTORY_PASS, 0x10), (FILE_PASS, 0x20)] {
                let mut request = [0];
                client.read_exact(&mut request)?;
                assert_eq!(request, [command]);
                // Enough records to cross the actual pipe buffer boundary.
                let entry = LayoutName {
                    file: u64::from(command),
                    parent: 17,
                    attributes,
                    name: OsString::from("卷索引样本文件".repeat(6)),
                };
                let mut output = BufWriter::with_capacity(BUFFER_BYTES, &mut client);
                for _ in 0..1024 {
                    write_name(&mut output, &entry)?;
                }
                output.write_all(&0u16.to_le_bytes())?;
                output.flush()?;
            }
            let mut ack = [255];
            client.read_exact(&mut ack)?;
            assert_eq!(ack, [0]);
            Ok(())
        });
        connect_worker(&pipe, &process, || Ok(())).unwrap();
        let mut reader = LayoutReader {
            volume: Volume {
                mount: root(b'C'),
                guid: String::new(),
                serial: 0,
                filesystem: "NTFS".into(),
            },
            transport: Transport::Worker { pipe, process },
        };
        for (pass, directories) in [(DIRECTORY_PASS, true), (FILE_PASS, false)] {
            let mut rows = 0;
            reader
                .scan(
                    directories,
                    || Ok(()),
                    |entry| {
                        assert_eq!(entry.file, u64::from(pass));
                        rows += 1;
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(rows, 1024);
        }
        producer.join().unwrap().unwrap();
    }
}
