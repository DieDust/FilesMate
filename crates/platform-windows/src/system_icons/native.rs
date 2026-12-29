//! Private helper-only Win32 extraction. No actual user path is accepted.
use super::model::{IconKey, MAX_EDGE, Pixels, recover_alpha, resample_bgra};
use std::{ffi::c_void, io, mem::size_of, ptr};
type Handle = *mut c_void;

#[repr(C)]
struct FileInfo {
    icon: Handle,
    index: i32,
    attributes: u32,
    display: [u16; 260],
    kind: [u16; 80],
}
#[repr(C)]
struct BitmapHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x_pixels: i32,
    y_pixels: i32,
    used: u32,
    important: u32,
}
#[repr(C)]
struct BitmapInfo {
    header: BitmapHeader,
    colors: [u32; 1],
}
impl BitmapInfo {
    fn bgra(edge: u16) -> Self {
        Self {
            header: BitmapHeader {
                size: size_of::<BitmapHeader>() as u32,
                width: edge as i32,
                height: -(edge as i32),
                planes: 1,
                bits: 32,
                compression: 0,
                image_size: 0,
                x_pixels: 0,
                y_pixels: 0,
                used: 0,
                important: 0,
            },
            colors: [0],
        }
    }
}

#[repr(C)]
struct IconInfo {
    is_icon: i32,
    x: u32,
    y: u32,
    mask: Handle,
    color: Handle,
}
impl Drop for IconInfo {
    fn drop(&mut self) {
        for bitmap in [self.mask, self.color] {
            if !bitmap.is_null() { unsafe { DeleteObject(bitmap) }; }
        }
    }
}
#[repr(C)]
struct Bitmap {
    kind: i32,
    width: i32,
    height: i32,
    stride: i32,
    planes: u16,
    bits: u16,
    pixels: Handle,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFileInfoW(path: *const u16, attributes: u32, info: *mut FileInfo, bytes: u32, flags: u32) -> usize;
    fn SHGetImageList(kind: i32, iid: *const windows_core::GUID, list: *mut Handle) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn DrawIconEx(
        dc: Handle,
        x: i32,
        y: i32,
        icon: Handle,
        width: i32,
        height: i32,
        step: u32,
        brush: Handle,
        flags: u32,
    ) -> i32;
    fn DestroyIcon(icon: Handle) -> i32;
    fn GetIconInfo(icon: Handle, info: *mut IconInfo) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn CreateDIBSection(
        dc: Handle,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut Handle,
        section: Handle,
        offset: u32,
    ) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn DeleteDC(dc: Handle) -> i32;
    fn GdiFlush() -> i32;
    fn GetObjectW(object: Handle, size: i32, output: *mut Bitmap) -> i32;
    fn GetDIBits(dc: Handle, bitmap: Handle, start: u32, rows: u32, pixels: *mut u8,
        info: *mut BitmapInfo, usage: u32) -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: Handle, flags: u32) -> i32;
    fn CoUninitialize();
}

struct Icon(Handle);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}
// IImageList is used only in this disposable helper apartment. The existing
// broker, cancellation, frame protocol and cache budgets remain unchanged.
#[repr(C)]
struct ImageListVTable {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(Handle) -> u32,
    before_get_icon: [usize; 7],
    get_icon: unsafe extern "system" fn(Handle, i32, u32, *mut Handle) -> i32,
    before_get_size: [usize; 5],
    get_icon_size: unsafe extern "system" fn(Handle, *mut i32, *mut i32) -> i32,
}
struct ImageList(Handle);
impl ImageList {
    fn table(&self) -> &ImageListVTable { unsafe { &**(self.0 as *const *const ImageListVTable) } }
}
impl Drop for ImageList {
    fn drop(&mut self) { unsafe { (self.table().release)(self.0); } }
}
fn system_list_icon(index: i32, requested: u16) -> Option<(Icon, u16)> {
    const IID: windows_core::GUID = windows_core::GUID::from_u128(0x46eb5926_582e_4017_9fdf_e8998daa0950);
    // Extra-large is normally 48 px; jumbo supplies native 256 px artwork.
    // Never enlarge the ordinary SHGetFileInfo icon when a larger list is available.
    let choices: &[i32] = if requested <= 48 { &[2, 4] } else { &[4] };
    for &kind in choices {
        let mut pointer = ptr::null_mut();
        if unsafe { SHGetImageList(kind, &IID, &mut pointer) } < 0 || pointer.is_null() { continue; }
        let list = ImageList(pointer);
        let (mut width, mut height) = (0, 0);
        if unsafe { (list.table().get_icon_size)(list.0, &mut width, &mut height) } < 0
            || width < requested as i32 || height < requested as i32 { continue; }
        let mut icon = ptr::null_mut();
        let result = unsafe { (list.table().get_icon)(list.0, index, 1, &mut icon) };
        if !icon.is_null() {
            let icon = Icon(icon);
            if result >= 0 { return Some((icon, width.min(height).min(u16::MAX as i32) as u16)); }
        }
    }
    None
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
struct Surface {
    dc: Handle,
    bitmap: Handle,
    previous: Handle,
    bits: Handle,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
impl Surface {
    fn new(edge: u16) -> io::Result<Self> {
        let dc = unsafe { CreateCompatibleDC(ptr::null_mut()) };
        if dc.is_null() {
            return Err(io::Error::last_os_error());
        }
        let info = BitmapInfo::bgra(edge);
        let mut bits = ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(dc, &info, 0, &mut bits, ptr::null_mut(), 0) };
        if bitmap.is_null() || bits.is_null() {
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
            }
            return Err(io::Error::last_os_error());
        }
        let previous = unsafe { SelectObject(dc, bitmap) };
        if previous.is_null() || previous as isize == -1 {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            dc,
            bitmap,
            previous,
            bits,
        })
    }
    fn draw(&mut self, icon: &Icon, edge: u16, matte: u8) -> io::Result<Vec<u8>> {
        let length = edge as usize * edge as usize * 4;
        // Top-down 32-bpp DIB: each row is already DWORD aligned.
        let bytes = unsafe { std::slice::from_raw_parts_mut(self.bits as *mut u8, length) };
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[matte, matte, matte, 0]);
        }
        if unsafe { DrawIconEx(self.dc, 0, 0, icon.0, edge as i32, edge as i32, 0, ptr::null_mut(), 3) } == 0
            || unsafe { GdiFlush() } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { std::slice::from_raw_parts(self.bits as *const u8, length) }.to_vec())
    }

    fn color_bitmap(&self, icon: &Icon, edge: u16) -> Option<Vec<u8>> {
        let mut info: IconInfo = unsafe { std::mem::zeroed() };
        if unsafe { GetIconInfo(icon.0, &mut info) } == 0 || info.color.is_null() {
            return None;
        }
        let mut bitmap: Bitmap = unsafe { std::mem::zeroed() };
        if unsafe { GetObjectW(info.color, size_of::<Bitmap>() as i32, &mut bitmap) } == 0
            || bitmap.width != bitmap.height
            || !(i32::from(edge)..=i32::from(MAX_EDGE)).contains(&bitmap.width)
        {
            return None;
        }
        let width = bitmap.width as usize;
        let mut data = vec![0; width * width * 4];
        let mut layout = BitmapInfo::bgra(width as u16);
        if unsafe { GetDIBits(self.dc, info.color, 0, width as u32, data.as_mut_ptr(), &mut layout, 0) }
            != width as i32
        {
            return None;
        }
        if bitmap.bits != 32 || data.chunks_exact(4).all(|pixel| pixel[3] == 0) {
            // Indexed icons can have nonzero palette entries underneath their AND
            // mask. Drawing onto two mattes interprets those pixels as XOR. Read
            // the mask directly so the hidden colors never enter the resampler.
            let mut mask: Bitmap = unsafe { std::mem::zeroed() };
            if info.mask.is_null()
                || unsafe { GetObjectW(info.mask, size_of::<Bitmap>() as i32, &mut mask) } == 0
                || mask.bits != 1 || mask.width != bitmap.width || mask.height != bitmap.height
            {
                return None;
            }
            let mut coverage = vec![0; data.len()];
            let mut layout = BitmapInfo::bgra(width as u16);
            if unsafe { GetDIBits(self.dc, info.mask, 0, width as u32, coverage.as_mut_ptr(), &mut layout, 0) }
                != width as i32
            {
                return None;
            }
            for (pixel, mask) in data.chunks_exact_mut(4).zip(coverage.chunks_exact(4)) {
                if mask[0] == 0 {
                    pixel[3] = 255;
                } else {
                    pixel.fill(0);
                }
            }
        }
        let (_, _, mut pixels) = resample_bgra(&data, width, width, edge as usize)?;
        for pixel in pixels.chunks_exact_mut(4).filter(|pixel| pixel[3] == 0) {
            pixel[..3].fill(0);
        }
        Some(pixels)
    }
}

pub(super) fn extract(key: &IconKey) -> io::Result<Pixels> {
    key.validate()?;
    if let Some(location) = &key.location {
        return location_icon(location, key.pixels);
    }
    if let Some(id) = &key.packaged {
        return packaged_icon(id, key.pixels).ok_or_else(|| io::Error::other("AppsFolder icon unavailable"));
    }
    if let Some(file)=&key.file {
        return match key.extension.as_str() {
            "lnk" => shortcut_frame(file, key.pixels),
            "ico" => icon_file_frame(file, key.pixels),
            _ => {
                let _lease = open_identified_file(file)?;
                executable_frame(&file.path, key.pixels)
            }
        };
    }
    extract_frame(key).map(|(pixels, _)| pixels)
}

// Only well-known Shell locations cross the helper boundary. Do not open user
// paths or probe mapped volumes to draw navigation controls.
fn location_icon(location: &super::ShellLocation, edge: u16) -> io::Result<Pixels> {
    use super::ShellLocation::*;
    use windows::Win32::{System::Com::CoTaskMemFree, UI::Shell::*};
    if unsafe { CoInitializeEx(ptr::null_mut(), 0) } < 0 {
        return Err(io::Error::other("Shell icon COM initialization failed"));
    }
    let _apartment = Apartment;
    let small = edge <= 20;
    let unavailable = || io::Error::other("Shell location icon unavailable");
    let icon = match location {
        Drive | SystemDrive | NetworkDrive | RecycleBin => {
            let id = match location {
                NetworkDrive => SIID_DRIVENET,
                // Windows supplies the system volume artwork at stock index 107.
                SystemDrive => SHSTOCKICONID(107),
                RecycleBin => SIID_RECYCLER,
                _ => SIID_DRIVEFIXED,
            };
            let flags = SHGSI_ICON | if small { SHGSI_SMALLICON } else { SHGSI_LARGEICON };
            let mut info = SHSTOCKICONINFO {
                cbSize: size_of::<SHSTOCKICONINFO>() as u32, ..Default::default()
            };
            unsafe { SHGetStockIconInfo(id, flags, &mut info) }.map_err(|_| unavailable())?;
            info.hIcon.0
        }
        _ => {
            let pidl = if matches!(location, Home) {
                unsafe { ILCreateFromPathW(windows::core::w!("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}")) }
            } else {
                let id = match location {
                    Desktop => FOLDERID_Desktop,
                    Downloads => FOLDERID_Downloads,
                    Documents => FOLDERID_Documents,
                    Pictures => FOLDERID_Pictures,
                    Music => FOLDERID_Music,
                    Videos => FOLDERID_Videos,
                    Computer => FOLDERID_ComputerFolder,
                    _ => unreachable!(),
                };
                unsafe { SHGetKnownFolderIDList(&id, KF_FLAG_DONT_VERIFY.0 as u32, None) }
                    .map_err(|_| unavailable())?
            };
            if pidl.is_null() { return Err(unavailable()); }
            let mut info: FileInfo = unsafe { std::mem::zeroed() };
            let flags = SHGFI_ICON.0 | SHGFI_PIDL.0 | if small { SHGFI_SMALLICON.0 } else { 0 };
            unsafe {
                self::SHGetFileInfoW(pidl.cast(), 0, &mut info, size_of::<FileInfo>() as u32, flags);
                CoTaskMemFree(Some(pidl.cast()));
            }
            info.icon
        }
    };
    if icon.is_null() { return Err(unavailable()); }
    icon_pixels(Icon(icon), edge)
}

fn packaged_icon(id: &str, edge: u16) -> Option<Pixels> {
    use windows::{
        core::Interface,
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::{DeleteObject, HGDIOBJ},
            UI::Shell::{IShellItemImageFactory, SIIGBF_ICONONLY},
        },
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
    if unsafe { CoInitializeEx(ptr::null_mut(), flags.0 as u32) } < 0 { return None; }
    let _sta = Apartment;
    let item = crate::program_catalog::packaged::item_for_id(id)?;
    let factory: IShellItemImageFactory = item.cast().ok()?;
    let side = i32::from(edge.min(48));
    let bitmap = unsafe { factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY) }.ok()?;
    let copy = crate::shell_menu::read_bitmap(bitmap);
    let _ = unsafe { DeleteObject(HGDIOBJ(bitmap.0)) };
    let copy = copy?;
    let n = usize::from(edge);
    let (w, h, pixels) = resample_bgra(&copy.bgra, copy.width as usize, copy.height as usize, n)?;
    let mut bgra = vec![0; n * n * 4];
    for (y, row) in pixels.chunks_exact(w * 4).enumerate() {
        let start = (((n - h) / 2 + y) * n + (n - w) / 2) * 4;
        bgra[start..start + row.len()].copy_from_slice(row);
    }
    Some(Pixels { edge, bgra })
}

fn extract_frame(key: &IconKey) -> io::Result<(Pixels, u16)> {
    key.validate()?;
    if unsafe { CoInitializeEx(ptr::null_mut(), 0) } < 0 {
        return Err(io::Error::other("Icon helper COM initialization failed"));
    }
    let _apartment = Apartment;
    // USEFILEATTRIBUTES consults the association for a synthetic name. No user
    // file, shortcut target or desktop.ini is passed to Shell.
    let synthetic = if key.directory {
        "fm-folder".into()
    } else if key.extension.is_empty() {
        "fm-file".into()
    } else {
        format!("fm-file.{}", key.extension)
    };
    let wide: Vec<u16> = synthetic.encode_utf16().chain([0]).collect();
    let mut info: FileInfo = unsafe { std::mem::zeroed() };
    let flags = 0x100 | 0x4000 | 0x10 | if key.pixels <= 20 { 1 } else { 0 }; // ICON | SYSICONINDEX | USEFILEATTRIBUTES | SMALLICON
    if unsafe {
        SHGetFileInfoW(
            wide.as_ptr(),
            if key.directory { 0x10 } else { 0x80 },
            &mut info,
            size_of::<FileInfo>() as u32,
            flags,
        )
    } == 0
        || info.icon.is_null()
    {
        return Err(io::Error::other("System association icon unavailable"));
    }
    let fallback = Icon(info.icon);
    if crate::thumbnail_preview::cad_kind(&key.extension).is_some() {
        // Without an association SHGetFileInfo still succeeds, returning the
        // generic document. Compare system indices in this same helper process.
        let unknown: Vec<u16> = "fm-file.filesmate-unassociated-4c296a".encode_utf16().chain([0]).collect();
        let mut generic: FileInfo = unsafe { std::mem::zeroed() };
        let found = unsafe {
            SHGetFileInfoW(unknown.as_ptr(), 0x80, &mut generic, size_of::<FileInfo>() as u32,
                flags & !0x100)
        };
        if found != 0 && info.index == generic.index {
            return Err(io::Error::other("No distinct CAD file icon"));
        }
    }
    if key.pixels > 32 && let Some((icon, native_edge)) = system_list_icon(info.index, key.pixels) {
        let pixels = icon_pixels(icon, key.pixels)?;
        if !pixels.has_jumbo_padding() { return Ok((pixels, native_edge)); }
        // Prefer the original extra-large art to upscaling the tiny corner of
        // an already downsampled image. Reuse this helper and its Shell index.
        if let Some((icon, edge)) = system_list_icon(info.index, 48)
            && edge < native_edge && let Ok(pixels) = icon_pixels(icon, key.pixels)
        {
            return Ok((pixels, edge));
        }
    }
    Ok((icon_pixels(fallback, key.pixels)?, if key.pixels <= 20 { 16 } else { 32 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn indexed_icon_uses_and_mask_even_with_color_under_transparent_pixels() {
        // Synthetic 4-bit icon. A masked pixel with a nonzero palette index
        // produces XOR on a GDI surface, but must not discard the whole icon.
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateIconFromResourceEx(data: *mut u8, len: u32, icon: i32, version: u32,
                width: i32, height: i32, flags: u32) -> Handle;
        }
        let mut dib = vec![0u8; 40 + 16 * 4 + 16 * 8 + 16 * 4];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&16i32.to_le_bytes());
        dib[8..12].copy_from_slice(&32i32.to_le_bytes()); // color and mask
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&4u16.to_le_bytes());
        dib[44..48].copy_from_slice(&[255, 255, 255, 0]);
        dib[48..52].copy_from_slice(&[0, 0, 255, 0]);
        for y in 0..16 {
            let row = 104 + 8 * y;
            dib[row..row + 4].fill(0x11);
            dib[row + 4..row + 8].fill(0x22);
            dib[232 + y * 4] = 0xff;
        }
        let raw = unsafe { CreateIconFromResourceEx(dib.as_mut_ptr(), dib.len() as u32, 1, 0x30000, 16, 16, 0) };
        assert!(!raw.is_null());
        let icon = Icon(raw);
        let surface = Surface::new(16).unwrap();
        let rgba = surface.color_bitmap(&icon, 16).expect("indexed icon with a mask");
        for row in rgba.chunks_exact(16 * 4) {
            assert!(row[..32].iter().all(|byte| *byte == 0));
            assert!(row[32..].chunks_exact(4).all(|px| px == [0, 0, 255, 255]));
        }
    }

    #[test]
    fn native_large_folder_uses_real_jumbo_source_with_transparent_edges() {
        for edge in [64, 128, 192] {
            let key = IconKey::for_name("", true, f32::from(edge), 1.);
            let (pixels, native) = extract_frame(&key).unwrap();
            assert!(native >= edge, "{native}px source was enlarged to {edge}px");
            assert_eq!(pixels.bgra.len(), edge as usize * edge as usize * 4);
            assert!(pixels.bgra.chunks_exact(4).any(|p| p[3] == 0));
            assert!(pixels.bgra.chunks_exact(4).any(|p| p[3] == 255));
            assert!(pixels.bgra.chunks_exact(4).filter(|p| p[3] == 0).all(|p| p[..3] == [0, 0, 0]));
            println!("generic folder native={native}px rendered={edge}px; alpha transparent and opaque pixels preserved");
        }
    }
}

#[link(name="kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path:*const u16,file:*mut std::ffi::c_void,flags:u32)->*mut std::ffi::c_void;
    fn FreeLibrary(module:*mut std::ffi::c_void)->i32;
    fn GetDriveTypeW(root:*const u16)->u32;
    fn EnumResourceNamesW(module:*mut std::ffi::c_void,kind:*const u16,
        callback:Option<unsafe extern "system" fn(*mut std::ffi::c_void,*const u16,*const u16,isize)->i32>,
        parameter:isize)->i32;
}
#[link(name="user32")]
unsafe extern "system" {
    fn LoadImageW(module:*mut std::ffi::c_void,name:*const u16,kind:u32,width:i32,height:i32,flags:u32)
        ->*mut std::ffi::c_void;
}

fn open_regular_file(path: &std::path::Path) -> io::Result<(std::fs::File,std::fs::Metadata)> {
    use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
    // Reject a redirect on the parent before touching a child supplied by a shortcut.
    for path in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if std::fs::symlink_metadata(path)?.file_attributes() & (0x400|0x1000|0x40000|0x400000)!=0 {
            return Err(io::Error::other("Icon source is not a regular local path"));
        }
    }
    let file=std::fs::OpenOptions::new().read(true).share_mode(1).custom_flags(0x00200000).open(path)?;
    let metadata=file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & (0x400|0x1000|0x40000|0x400000)!=0 {
        return Err(io::Error::other("Icon source is not a regular local file"));
    }
    Ok((file,metadata))
}

fn open_identified_file(request: &super::model::IconFile) -> io::Result<std::fs::File> {
    let (file,metadata)=open_regular_file(&request.path)?;
    let modified=metadata.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_millis() as u64;
    if crate::identity(&file)?!=request.id || request.stamp.is_some_and(|stamp|stamp!=(metadata.len(),modified)) {
        return Err(io::Error::other("File changed before icon lookup"));
    }
    Ok(file)
}

fn fixed_path(path: &std::path::Path) -> bool {
    use std::path::{Component,Prefix};
    let mut parts=path.components();
    let Some(Component::Prefix(prefix))=parts.next() else {return false;};
    let Prefix::Disk(letter)=prefix.kind() else {return false;};
    if parts.next()!=Some(Component::RootDir) || !parts.all(|part|
        matches!(part,Component::Normal(text) if text.to_str().is_some_and(|text|
            !text.chars().any(|c| c.is_control() || c==':')))) {
        return false;
    }
    let root=[u16::from(letter),58,92,0];
    unsafe { GetDriveTypeW(root.as_ptr())==3 }
}

/// Decode only the image referenced by an installed classic verb.
pub(crate) fn registered_menu_icon(location: &str) -> Option<Pixels> {
    let (path, index) = location.rsplit_once(',')
        .and_then(|(path, index)| Some((path.trim(), index.trim().parse::<i32>().ok()?)))
        .unwrap_or((location.trim(), 0));
    let path = path.trim_matches('"');
    resource_icon(std::path::Path::new(path), index, 32)
}

fn resource_icon(file: &std::path::Path, index: i32, edge: u16) -> Option<Pixels> {
    use windows::{Win32::UI::{Shell::ExtractIconExW, WindowsAndMessaging::HICON}, core::PCWSTR};
    if !fixed_path(file) || !file.extension().and_then(|ext| ext.to_str()).is_some_and(|ext|
        matches!(ext.to_ascii_lowercase().as_str(), "exe" | "dll" | "ico" | "icl"))
    {
        return None;
    }
    let (_lease, _) = open_regular_file(file).ok()?;
    let path: Vec<_> = file.to_str()?.encode_utf16().chain([0]).collect();
    let mut raw = HICON::default();
    let count = unsafe { ExtractIconExW(PCWSTR(path.as_ptr()), index, Some(&mut raw), None, 1) };
    if raw.0.is_null() { return None; }
    let icon = Icon(raw.0);
    if count != 1 { return None; }
    let mut surface = Surface::new(edge).ok()?;
    let black = surface.draw(&icon, edge, 0).ok()?;
    let white = surface.draw(&icon, edge, 255).ok()?;
    let bgra = recover_alpha(&black, &white).ok()?;
    bgra.chunks_exact(4).any(|pixel| pixel[3] != 0).then_some(Pixels { edge, bgra })
}

fn shortcut_art(source: &std::path::Path, bytes: &[u8], edge: u16) -> Option<Pixels> {
    let (location, index) = crate::program_catalog::icon_location(bytes)?;
    let literal = location.trim_matches('"');
    let file = if literal.starts_with('%') {
        if !crate::program_catalog::application_shortcut_path(source) { return None; }
        let (base, rest) = literal.split_once('\\')?;
        let key = match base.to_ascii_lowercase().as_str() {
            "%windir%" | "%systemroot%" => "SystemRoot",
            "%programfiles%" => "ProgramFiles",
            "%programfiles(x86)%" => "ProgramFiles(x86)",
            _ => return None,
        };
        let rest = std::path::Path::new(rest);
        if !rest.components().all(|c| matches!(c, std::path::Component::Normal(_))) { return None; }
        std::path::PathBuf::from(std::env::var_os(key)?).join(rest)
    } else { std::path::PathBuf::from(literal) };
    if !fixed_path(&file) { return None; }
    if index == 0 && file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
        let (_lease, _) = open_regular_file(&file).ok()?;
        return executable_frame(&file, edge).ok();
    }
    resource_icon(&file, index, edge)
}

fn shortcut_frame(shortcut: &super::model::IconFile,edge:u16) -> io::Result<Pixels> {
    use std::io::Read;
    use super::model::MAX_REQUEST;
    if !fixed_path(&shortcut.path) {
        return Err(io::Error::other("Shortcut is not on a fixed local drive"));
    }
    let link=open_identified_file(shortcut)?;
    let mut bytes=Vec::new();
    (&link).take(MAX_REQUEST as u64+1).read_to_end(&mut bytes)?;
    if let Some(pixels) = shortcut_art(&shortcut.path, &bytes, edge) { return Ok(pixels); }
    let target=crate::program_catalog::icon_target(&bytes)
        .or_else(|| crate::program_catalog::relative_icon_target(&shortcut.path, &bytes))
        .filter(|path|fixed_path(path))
        .ok_or_else(||io::Error::other("Shortcut has no supported local executable target"))?;
    let (_lease,_metadata)=open_regular_file(&target)?;
    executable_frame(&target,edge)
}

fn executable_frame(path: &std::path::Path,edge:u16)->io::Result<Pixels> {
    // Some PE icon groups can be read by the Windows file extractor even
    // when LoadImageW cannot materialize a frame from the data-file mapping.
    // Keep both reads in the icon worker and never execute or resolve a link.
    embedded_frame(path, edge).or_else(|error| resource_icon(path, 0, edge).ok_or(error))
}

/// Only the isolated icon worker reads ICO data. Keep the verified lease
/// through frame selection so a replacement cannot supply another icon.
fn icon_file_frame(file: &super::model::IconFile, edge: u16) -> io::Result<Pixels> {
    use std::{io::Read, os::windows::ffi::OsStrExt};
    const IMAGE_ICON: u32 = 1;
    const LR_LOADFROMFILE: u32 = 0x0010;
    if !fixed_path(&file.path) {
        return Err(io::Error::other("Icon source is not a fixed local file"));
    }
    let mut lease = open_identified_file(file)?;
    let mut header = [0; 6];
    lease.read_exact(&mut header)?;
    let frames = u16::from_le_bytes([header[4], header[5]]);
    let bytes = lease.metadata()?.len();
    if header[..4] != [0, 0, 1, 0] || !(1..=256).contains(&frames)
        || !(6 + u64::from(frames) * 16..=32 * 1024 * 1024).contains(&bytes)
    {
        return Err(io::Error::other("Invalid icon directory"));
    }
    let path: Vec<u16> = file.path.as_os_str().encode_wide().chain([0]).collect();
    let mut entries = vec![0; usize::from(frames) * 16];
    lease.read_exact(&mut entries)?;
    let preferred = super::model::ico_load_edge(&entries, edge);
    let load = |size: u16| {
        let size = i32::from(size);
        let raw = unsafe { LoadImageW(ptr::null_mut(), path.as_ptr(), IMAGE_ICON, size, size, LR_LOADFROMFILE) };
        if raw.is_null() { return Err(io::Error::last_os_error()); }
        icon_pixels(Icon(raw), edge)
    };
    match load(preferred) {
        Err(_) if preferred != edge => load(edge),
        result => result,
    }
}

fn embedded_frame(path: &std::path::Path,edge:u16)->io::Result<Pixels> {
    use std::os::windows::ffi::OsStrExt;
    struct Module(*mut std::ffi::c_void);
    impl Drop for Module {
        fn drop(&mut self) {unsafe{FreeLibrary(self.0);}}
    }
    struct Selection {edge:i32,icon:*mut std::ffi::c_void}
    unsafe extern "system" fn load_first(module:*mut std::ffi::c_void,_:*const u16,
        resource:*const u16,value:isize)->i32 {
        let selection=unsafe{&mut(*(value as *mut Selection))};
        selection.icon=unsafe{LoadImageW(module,resource,1,selection.edge,selection.edge,0)};
        i32::from(selection.icon.is_null())
    }
    let path:Vec<u16>=path.as_os_str().encode_wide().chain([0]).collect();
    // Data-file and image-resource mappings never run the target's entry point.
    let module=unsafe{LoadLibraryExW(path.as_ptr(),ptr::null_mut(),0x40|0x20)};
    if module.is_null(){return Err(io::Error::last_os_error());}
    let module=Module(module);
    let mut selection=Selection{edge:i32::from(edge),icon:ptr::null_mut()};
    unsafe{EnumResourceNamesW(module.0,14usize as *const u16,Some(load_first),&mut selection as *mut _ as isize);}
    if selection.icon.is_null(){return Err(io::Error::other("Executable contains no usable embedded icon"));}
    icon_pixels(Icon(selection.icon), edge)
}

fn icon_pixels(icon: Icon, edge: u16) -> io::Result<Pixels> {
    let mut surface=Surface::new(edge)?;
    let bgra = match surface.color_bitmap(&icon, edge) {
        Some(pixels) => pixels,
        None => {
            let black=surface.draw(&icon,edge,0)?;
            let white=surface.draw(&icon,edge,255)?;
            recover_alpha(&black,&white)?
        }
    };
    if !bgra.chunks_exact(4).any(|px|px[3]!=0){return Err(io::Error::other("Icon is transparent"));}
    Ok(Pixels {edge,bgra})
}
