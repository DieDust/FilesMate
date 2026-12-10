//! Optional original artwork for the existing, identity-checked OLE source STA.
//! Never opens document contents or invokes file associations/icon providers.
use super::{image_model, IDataObject, LocatedFile, Raw};
use windows::Win32::{
    Foundation::{COLORREF, POINT, SIZE},
    Graphics::Gdi::HBITMAP,
    System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    UI::Shell::{CLSID_DragDropHelper, DSH_ALLOWDROPDESCRIPTIONTEXT, IDragSourceHelper, IDragSourceHelper2, SHDRAGIMAGE},
};
use windows::core::Interface;

#[repr(C)]
struct BitmapHeader {
    size: u32, width: i32, height: i32, planes: u16, bits: u16,
    compression: u32, image_size: u32, x_pixels: i32, y_pixels: i32,
    used: u32, important: u32,
}
#[repr(C)]
struct BitmapInfo { header: BitmapHeader, colors: [u32; 1] }
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDIBSection(dc: Raw, info: *const BitmapInfo, usage: u32,
        bits: *mut Raw, section: Raw, offset: u32) -> Raw;
    fn DeleteObject(object: Raw) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" { fn GetDpiForWindow(window: Raw) -> u32; }

struct Bitmap(Raw);
impl Drop for Bitmap {
    fn drop(&mut self) { if !self.0.is_null() { unsafe { DeleteObject(self.0); } } }
}
// Kept until the OLE handoff/completion scope exits. The helper owns a successfully
// initialized bitmap; Bitmap owns it on every earlier/error return instead.
pub(super) struct DragImage { _helper: IDragSourceHelper }

pub(super) fn initialize(owner: isize, files: &[LocatedFile], object: &IDataObject)
    -> Result<DragImage, String> {
    initialize_with_preview(owner,files,object,None)
}
pub(super) fn initialize_with_preview(owner:isize,files:&[LocatedFile],object:&IDataObject,preview:Option<&super::preview::Preview>)->Result<DragImage,String>{
    if files.is_empty() || files.len() > image_model::MAX_ITEMS {
        return Err("Invalid captured drag image count".into());
    }
    let mut directory = Vec::with_capacity(files.len().min(3));
    for file in files.iter().take(3) {
        let entry = crate::inspect(&file.path).map_err(|e| e.to_string())?;
        if entry.file != *file { return Err("Drag image identity changed".into()); }
        directory.push(entry.is_dir);
    }
    let dpi = unsafe { GetDpiForWindow(owner as Raw) };
    let fallback;
    let (width,height,bgra,hotspot)=if let Some(p)=preview {
        if !p.validate(files.len()){return Err("Invalid captured shared preview".into());}
        (p.width as usize,p.height as usize,p.bgra.as_slice(),p.hotspot)
    }else{
        fallback=image_model::compose(&directory, files.len(), dpi).map_err(str::to_owned)?;
        (fallback.width,fallback.height,fallback.bgra.as_slice(),fallback.hotspot)
    };
    let helper: IDragSourceHelper = unsafe {
        CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)
    }.map_err(|e| e.to_string())?;
    if let Ok(helper2) = helper.cast::<IDragSourceHelper2>() {
        let _ = unsafe { helper2.SetFlags(DSH_ALLOWDROPDESCRIPTIONTEXT.0 as u32) };
    }
    let info = BitmapInfo { header: BitmapHeader {
        size: std::mem::size_of::<BitmapHeader>() as u32,
        width: width as i32, height: -(height as i32), planes: 1, bits: 32,
        compression: 0, image_size: bgra.len() as u32,
        x_pixels: 0, y_pixels: 0, used: 0, important: 0,
    }, colors: [0] };
    let mut pixels = std::ptr::null_mut();
    let mut bitmap = Bitmap(unsafe { CreateDIBSection(std::ptr::null_mut(), &info, 0,
        &mut pixels, std::ptr::null_mut(), 0) });
    if bitmap.0.is_null() || pixels.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    unsafe { std::ptr::copy_nonoverlapping(bgra.as_ptr(), pixels as *mut u8, bgra.len()); }
    let drag = SHDRAGIMAGE {
        sizeDragImage: SIZE { cx: width as i32, cy: height as i32 },
        ptOffset: POINT { x: hotspot.0, y: hotspot.1 },
        hbmpDragImage: HBITMAP(bitmap.0), crColorKey: COLORREF(0xffff_ffff),
    };
    // InitializeFromBitmap expects STRAIGHT alpha and performs premultiplication.
    // Successful initialization transfers the bitmap; failed initialization does
    // not. Do not DeleteObject or premultiply again after successful transfer.
    unsafe { helper.InitializeFromBitmap(&drag, object) }.map_err(|e| e.to_string())?;
    bitmap.0 = std::ptr::null_mut();
    Ok(DragImage { _helper: helper })
}
