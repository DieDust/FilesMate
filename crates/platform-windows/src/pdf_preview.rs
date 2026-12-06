//! Windows PDF adapter; invoked only by the bounded on-demand decoder child.
use fm_contracts::LocatedFile;
use std::io;
#[path = "pdf_render_policy.rs"]
mod policy;
pub use policy::{DEFAULT_EDGE, MAX_EDGE, MAX_PIXELS, MAX_PNG_BYTES, MAX_PAGE_DIP, Quality,
    fit_page, png_dimensions, validate_edge, validate_page_size, validate_png, validate_raster};
use windows::{
    Data::Pdf::{PdfDocument, PdfPage, PdfPageRenderOptions},
    Storage::{
        StorageFile,
        Streams::{DataReader, InMemoryRandomAccessStream},
    },
    Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::{
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            ProcessStatus::{
                GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
            },
            Threading::{BELOW_NORMAL_PRIORITY_CLASS, GetProcessTimes, SetPriorityClass},
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
    },
    core::HSTRING,
};
pub struct DecoderJob(HANDLE);
pub type ProcessHandle = HANDLE;
pub fn process_handle(raw: std::os::windows::io::RawHandle) -> ProcessHandle {
    HANDLE(raw as *mut _)
}
impl DecoderJob {
    pub fn limit(process: HANDLE) -> io::Result<Self> {
        unsafe {
            let job = Self(CreateJobObjectW(None, None).map_err(io::Error::other)?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            limits.BasicLimitInformation.ActiveProcessLimit = 1;
            limits.ProcessMemoryLimit = 192 * 1024 * 1024;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            )
            .map_err(io::Error::other)?;
            AssignProcessToJobObject(job.0, process).map_err(io::Error::other)?;
            let _ = SetPriorityClass(process, BELOW_NORMAL_PRIORITY_CLASS);
            Ok(job)
        }
    }
}
impl Drop for DecoderJob {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
pub fn counters(process: HANDLE) -> (u64, u64, u64, bool) {
    unsafe {
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let cpu =
            if GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user).is_ok() {
                let n = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
                (n(kernel) + n(user)) / 10000
            } else {
                0
            };
        let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
        memory.cb = std::mem::size_of_val(&memory) as u32;
        let available = GetProcessMemoryInfo(
            process,
            &mut memory as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            memory.cb,
        )
        .is_ok();
        (
            cpu,
            memory.PrivateUsage as u64,
            memory.WorkingSetSize as u64,
            available,
        )
    }
}
/// Original PDF page dimensions are DIPs; the PNG is validated in actual pixels.
#[derive(Debug)]
pub struct PdfFrame {
    pub png: Vec<u8>,
    pub pages: u32,
    pub width_dip: f32,
    pub height_dip: f32,
}

/// Compatible entry point for existing callers.
pub fn render(file: &LocatedFile, page_index: u32) -> io::Result<(Vec<u8>, u32)> {
    let frame = render_sized(file, page_index, DEFAULT_EDGE)?;
    Ok((frame.png, frame.pages))
}

/// Render a page with a final encoded-raster edge bound in physical pixels.
/// WinRT documents its DestinationWidth/Height settings as DIPs, so actual PNG
/// dimensions are checked and may cause one measured downscale retry. No browser,
/// JavaScript runtime, link activation or external document action is installed.
pub fn render_sized(file: &LocatedFile, page_index: u32, edge: u32) -> io::Result<PdfFrame> {
    validate_edge(edge)?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { RoUninitialize(); } }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).map_err(io::Error::other)?; }
    let _apartment = Apartment;
    // This lease denies writes and deletion while the WinRT path is opened.
    let lease = crate::source_lease(&file.path, false)?;
    if crate::identity(&lease)? != file.id { return Err(io::Error::other("PDF identity changed")); }
    if lease.metadata()?.len() > 16 * 1024 * 1024 {
        return Err(io::Error::other("PDF input exceeds 16 MiB"));
    }
    use std::os::windows::ffi::OsStrExt;
    let wide = file.path.as_os_str().encode_wide().collect::<Vec<_>>();
    let source = StorageFile::GetFileFromPathAsync(&HSTRING::from_wide(&wide))
        .map_err(io::Error::other)?.get().map_err(io::Error::other)?;
    let document = PdfDocument::LoadFromFileAsync(&source)
        .map_err(io::Error::other)?.get().map_err(io::Error::other)?;
    let pages = document.PageCount().map_err(io::Error::other)?;
    if page_index >= pages { return Err(io::Error::other("PDF page is out of range")); }
    struct Page(PdfPage);
    impl Drop for Page { fn drop(&mut self) { let _ = self.0.Close(); } }
    struct Output(InMemoryRandomAccessStream);
    impl Drop for Output { fn drop(&mut self) { let _ = self.0.Close(); } }
    struct Reader(DataReader);
    impl Drop for Reader { fn drop(&mut self) { let _ = self.0.Close(); } }
    let page = Page(document.GetPage(page_index).map_err(io::Error::other)?);
    let size = page.0.Size().map_err(io::Error::other)?;
    validate_page_size(size.Width, size.Height)?;
    let mut destination = fit_page(size.Width, size.Height, edge)?;
    for attempt in 0..2 {
        let options = PdfPageRenderOptions::new().map_err(io::Error::other)?;
        options.SetDestinationWidth(destination.0).map_err(io::Error::other)?;
        options.SetDestinationHeight(destination.1).map_err(io::Error::other)?;
        let output = Output(InMemoryRandomAccessStream::new().map_err(io::Error::other)?);
        page.0.RenderWithOptionsToStreamAsync(&output.0, &options)
            .map_err(io::Error::other)?.get().map_err(io::Error::other)?;
        let length = output.0.Size().map_err(io::Error::other)?;
        if length < 33 { return Err(io::Error::other("PDF rendered PNG is incomplete")); }
        let input = output.0.GetInputStreamAt(0).map_err(io::Error::other)?;
        let reader = Reader(DataReader::CreateDataReader(&input).map_err(io::Error::other)?);
        if reader.0.LoadAsync(33).map_err(io::Error::other)?.get().map_err(io::Error::other)? != 33 {
            return Err(io::Error::other("PDF rendered PNG header is incomplete"));
        }
        let mut header = [0u8; 33];
        reader.0.ReadBytes(&mut header).map_err(io::Error::other)?;
        let actual = png_dimensions(&header)?;
        if let Err(error) = validate_raster(actual.0, actual.1, edge) {
            if attempt == 0 {
                destination = policy::reduced_destination(destination, actual, edge)?;
                continue;
            }
            return Err(error);
        }
        // Read only a small header before size admission; never allocate a large
        // encoded response merely to discover that its dimensions are invalid.
        if length > MAX_PNG_BYTES as u64 {
            return Err(io::Error::other("PDF rendered frame exceeds message budget"));
        }
        let remaining = length as u32 - 33;
        if reader.0.LoadAsync(remaining).map_err(io::Error::other)?.get().map_err(io::Error::other)? != remaining {
            return Err(io::Error::other("PDF rendered PNG is incomplete"));
        }
        let mut bytes = vec![0; length as usize];
        bytes[..33].copy_from_slice(&header);
        reader.0.ReadBytes(&mut bytes[33..]).map_err(io::Error::other)?;
        validate_png(&bytes, edge)?;
        if crate::identity(&lease)? != file.id { return Err(io::Error::other("PDF identity changed")); }
        return Ok(PdfFrame { png: bytes, pages, width_dip: size.Width, height_dip: size.Height });
    }
    Err(io::Error::other("PDF raster cannot satisfy the requested bounds"))
}
