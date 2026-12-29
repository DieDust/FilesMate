//! Read-only WIC fit/visible-region service over the existing bounded child.
use crate::{Pixels,decoder};
use fm_contracts::{Cancel,LocatedFile};
use serde::{Serialize,Deserialize};
use std::io::{self,Read,Seek,SeekFrom,Cursor};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};
pub mod model;
mod png_integrity;
mod orientation;
const MAGIC:&[u8;8]=b"FMREG004";
const HEADER:usize=8192;
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct Source{pub file:LocatedFile,pub width:u32,pub height:u32,pub bytes:u64,pub modified:u64,pub changed:i64}
impl Source{pub fn validate(&self)->io::Result<()>{model::source(self.width,self.height)}}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct Region{pub x:u32,pub y:u32,pub width:u32,pub height:u32}
impl From<model::Rect>for Region{fn from(r:model::Rect)->Self{Self{x:r.x,y:r.y,width:r.width,height:r.height}}}
impl Region{fn model(self)->model::Rect{model::Rect{x:self.x,y:self.y,width:self.width,height:self.height}}}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct View{pub source:Source,pub region:Region,pub width:u32,pub height:u32}
impl View{pub fn validate(&self)->io::Result<()>{self.source.validate()?;model::region(self.region.model(),self.source.width,self.source.height)?;model::output_bytes(self.width,self.height)?;Ok(())}}
impl View {
    /// Only an uncropped, sufficiently dense fit raster can replace a region.
    /// Compare both physical axes after orientation and DPI rounding.
    pub fn covered_by_fit(&self, width: u32, height: u32) -> bool {
        self.region.x == 0 && self.region.y == 0
            && self.region.width == self.source.width && self.region.height == self.source.height
            && width >= self.width && height >= self.height
    }
}
#[cfg(test)]
mod fit_tests;
#[derive(Debug)]pub struct Frame{pub source:Source,pub region:Region,pub pixels:Pixels,pub process_read_bytes:u64}
#[derive(Serialize,Deserialize)]enum Operation{Fit{edge:u32},Region(View)}
#[derive(Serialize,Deserialize)]struct Request{schema:u32,nonce:u64,file:LocatedFile,operation:Operation}
#[derive(Serialize,Deserialize)]struct Response{schema:u32,nonce:u64,file:LocatedFile,source:Option<Source>,region:Option<Region>,width:u32,height:u32,length:usize,error:Option<String>,raw_os_error:Option<i32>,source_changed:bool,process_read_bytes:u64}
#[derive(Debug)]struct SourceChanged;
impl std::fmt::Display for SourceChanged{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str("图片源文件已变化，旧区域结果已作废")}}
impl std::error::Error for SourceChanged{}
pub fn source_changed(error:&io::Error)->bool{error.get_ref().is_some_and(|e|e.is::<SourceChanged>())}
fn changed()->io::Error{io::Error::new(io::ErrorKind::Interrupted,SourceChanged)}
fn invalid(message:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,message)}
pub fn visible(source:&Source,viewport:[f32;2],origin:[f32;2],zoom:f32,dpi:f32)->io::Result<View>{let p=model::visible(source.width,source.height,viewport,origin,zoom,dpi)?;Ok(View{source:source.clone(),region:p.rect.into(),width:p.width,height:p.height})}
const PREFETCH_BYTES: usize = 32 * 1024 * 1024;
const PREFETCH_TTL: Duration = Duration::from_secs(20);

struct PrefetchedFit {
    edge: u32,
    prepared_at: Instant,
    frame: Frame,
}

impl PrefetchedFit {
    fn matches(&self, file: &LocatedFile, edge: u32) -> bool {
        self.edge == edge && &self.frame.source.file == file && self.prepared_at.elapsed() < PREFETCH_TTL
    }
}

static PREFETCHED: Mutex<VecDeque<PrefetchedFit>> = Mutex::new(VecDeque::new());

pub fn fit_is_prefetched(file: &LocatedFile, edge: u32) -> bool {
    PREFETCHED.lock().is_ok_and(|cache| cache.iter().any(|item| item.matches(file, edge)))
}

pub fn clear_prefetched_fits() {
    if let Ok(mut cache) = PREFETCHED.lock() {
        cache.clear();
    }
}

pub fn prefetch_fit(
    file: &LocatedFile,
    edge: u32,
    cancel: &Cancel,
    observe: &mut impl FnMut(decoder::Metrics),
) -> io::Result<()> {
    if cancel.is_cancelled() || fit_is_prefetched(file, edge)
        || !fm_platform_windows::source_snapshot::local_fixed_path(&file.path)
    {
        return Ok(());
    }
    let frame = exchange(file, Operation::Fit { edge }, cancel, observe)?;
    let bytes = frame.pixels.bgra.capacity();
    if bytes > PREFETCH_BYTES || cancel.is_cancelled() {
        return Ok(());
    }
    if let Ok(mut cache) = PREFETCHED.lock() {
        cache.retain(|item| item.prepared_at.elapsed() < PREFETCH_TTL && item.frame.source.file != *file);
        while cache.len() >= 2
            || cache.iter().map(|item| item.frame.pixels.bgra.capacity()).sum::<usize>() + bytes > PREFETCH_BYTES
        {
            cache.pop_front();
        }
        cache.push_back(PrefetchedFit { edge, prepared_at: Instant::now(), frame });
    }
    Ok(())
}

pub fn fit(file: &LocatedFile, edge: u32, cancel: &Cancel, observe: &mut impl FnMut(decoder::Metrics)) -> io::Result<Frame> {
    let cached = PREFETCHED.lock().ok().and_then(|mut cache| {
        let index = cache.iter().position(|item| item.matches(file, edge))?;
        cache.remove(index)
    });
    if let Some(item) = cached {
        let lease = fm_platform_windows::source_lease(&file.path, false)?;
        if fm_platform_windows::identity(&lease)? != file.id {
            return Err(changed());
        }
        let source = &item.frame.source;
        if !cancel.is_cancelled() && describe(file, &lease, source.width, source.height)? == *source {
            return Ok(item.frame);
        }
    }
    exchange(file, Operation::Fit { edge }, cancel, observe)
}
pub fn render(view:&View,cancel:&Cancel,observe:&mut impl FnMut(decoder::Metrics))->io::Result<Frame>{view.validate()?;exchange(&view.source.file,Operation::Region(view.clone()),cancel,observe)}
fn exchange(file:&LocatedFile,operation:Operation,cancel:&Cancel,observe:&mut impl FnMut(decoder::Metrics))->io::Result<Frame>{
 let request=Request{schema:4,nonce:std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()as u64,file:file.clone(),operation};
 validate_request(&request)?;
 let (bytes,success)=decoder::exchange(serde_json::to_vec(&request).map_err(io::Error::other)?,(model::MAX_OUTPUT_BYTES+HEADER+12)as u64,false,"WIC image region",cancel,observe)?;
 response(bytes,&request,success)
}
fn validate_request(r:&Request)->io::Result<()>{
 if r.schema!=4{return Err(invalid("invalid image region request version"));}
 match &r.operation{Operation::Fit{edge}=>{if !(1..=model::MAX_OUTPUT_EDGE).contains(edge){return Err(invalid("invalid fit raster budget"));}},Operation::Region(view)=>{view.validate()?;if view.source.file!=r.file{return Err(invalid("image region source binding differs"));}}}Ok(())
}
fn response(mut bytes: Vec<u8>,request:&Request,success:bool)->io::Result<Frame>{
 if !success{return Err(crate::decoder_failure::process_exit(None,None));}
 if bytes.len()>model::MAX_OUTPUT_BYTES+HEADER+12{return Err(invalid("image region response exceeds budget"));}
 let mut input=Cursor::new(bytes.as_slice());let mut magic=[0;8];let mut len=[0;4];crate::decoder_failure::read_exact(&mut input,&mut magic,"区域消息标识")?;crate::decoder_failure::read_exact(&mut input,&mut len,"区域消息头长度")?;
 if &magic!=MAGIC{return Err(invalid("invalid image region frame"));}let len=u32::from_le_bytes(len)as usize;if len>HEADER{return Err(invalid("image region header exceeds budget"));}
 let mut header=vec![0;len];crate::decoder_failure::read_exact(&mut input,&mut header,"区域消息头")?;let r:Response=serde_json::from_slice(&header).map_err(|_|invalid("invalid image region metadata"))?;
 if r.schema!=4||r.nonce!=request.nonce||r.file!=request.file{return Err(invalid("obsolete or unbound image region response"));}
 if let Some(error)=r.error{if error.len()>4096||r.length!=0||r.width!=0||r.height!=0||r.source.is_some()||r.region.is_some()||input.position()as usize!=bytes.len(){return Err(invalid("invalid image region error response"));}return Err(if r.source_changed{changed()}else if let Some(code)=r.raw_os_error{io::Error::from_raw_os_error(code)}else{io::Error::other(error)});}
 let source=r.source.ok_or_else(||invalid("image source metadata missing"))?;source.validate()?;if source.file!=request.file{return Err(invalid("image response source differs"));}
 let region=r.region.ok_or_else(||invalid("image response region missing"))?;model::region(region.model(),source.width,source.height)?;
 match &request.operation{
  Operation::Fit{edge}=>{let expected=model::fit(source.width,source.height,*edge)?;if region.model()!=expected.rect||(r.width,r.height)!=(expected.width,expected.height){return Err(invalid("unexpected fit geometry"));}},
  Operation::Region(view)=>{if source!=view.source||region!=view.region||(r.width,r.height)!=(view.width,view.height){return Err(invalid("obsolete image source or region"));}}
 }
 let count=model::output_bytes(r.width,r.height)?;if r.length!=count||input.position()as usize+count!=bytes.len(){return Err(invalid("image region pixel length differs"));}
 // Keep the bounded pipe allocation. Never allocate a second full raster on
 // the UI side. All metadata and exact pixel length checks precede the move.
 let offset = input.position() as usize;
 bytes.copy_within(offset.., 0);
 bytes.truncate(count);
 Ok(Frame{source,region,pixels:Pixels{width:r.width,height:r.height,bgra:bytes},process_read_bytes:r.process_read_bytes})
}
#[repr(C)]struct Basic{created:i64,accessed:i64,written:i64,changed:i64,attributes:u32}
#[repr(C)]#[derive(Default)]struct Io{reads:u64,writes:u64,other:u64,read_bytes:u64,write_bytes:u64,other_bytes:u64}
#[link(name="kernel32")]unsafe extern "system"{
 fn GetFileInformationByHandleEx(handle:*mut std::ffi::c_void,class:i32,data:*mut std::ffi::c_void,size:u32)->i32;
 fn GetProcessIoCounters(handle:*mut std::ffi::c_void,io:*mut Io)->i32;
}
fn read_bytes()->u64{let mut io=Io::default();unsafe{GetProcessIoCounters((-1isize)as*mut _,&mut io)};io.read_bytes}
fn describe(file:&LocatedFile,lease:&std::fs::File,width:u32,height:u32)->io::Result<Source>{
 use std::os::windows::{io::AsRawHandle,fs::MetadataExt};let meta=lease.metadata()?;let mut basic=Basic{created:0,accessed:0,written:0,changed:0,attributes:0};
 if unsafe{GetFileInformationByHandleEx(lease.as_raw_handle(),0,(&mut basic as*mut Basic).cast(),std::mem::size_of::<Basic>()as u32)}==0{return Err(io::Error::last_os_error());}
 let source=Source{file:file.clone(),width,height,bytes:meta.len(),modified:meta.last_write_time(),changed:basic.changed};source.validate()?;Ok(source)
}
pub(crate)fn native_fit(file:&LocatedFile,edge:u32)->io::Result<Frame>{native(&Request{schema:4,nonce:0,file:file.clone(),operation:Operation::Fit{edge}})}
fn native(request:&Request)->io::Result<Frame>{
 use std::os::windows::io::AsRawHandle;use windows::{core::Interface,Win32::{Graphics::Imaging::*,System::Com::*}};
 validate_request(request)?;let io_before=read_bytes();unsafe{CoInitializeEx(None,COINIT_MULTITHREADED).ok()}.map_err(io::Error::other)?;
 struct Apartment;impl Drop for Apartment{fn drop(&mut self){unsafe{CoUninitialize();}}}let _apartment=Apartment;
 let mut lease=fm_platform_windows::source_lease(&request.file.path,false)?;if fm_platform_windows::identity(&lease)?!=request.file.id{return Err(changed());}
 // A stale request must rebind before classifying its now-different bytes.
 if let Operation::Region(view)=&request.operation{
  if describe(&request.file,&lease,view.source.width,view.source.height)?!=view.source{return Err(changed());}
 }
 // Strict encoded integrity precedes WIC, which can return S_OK for broken IDAT.
 // Fixed128KiB buffers; same existing child deadline/memory/cancellation job.
 png_integrity::verify(&mut lease)?;
 unsafe{
  let factory:IWICImagingFactory=CoCreateInstance(&CLSID_WICImagingFactory,None,CLSCTX_INPROC_SERVER).map_err(io::Error::other)?;
  let decoder=factory.CreateDecoderFromFileHandle(lease.as_raw_handle()as usize,std::ptr::null(),WICDecodeMetadataCacheOnDemand).map_err(io::Error::other)?;
  let frame=decoder.GetFrame(0).map_err(io::Error::other)?;let(mut width,mut height)=(0,0);frame.GetSize(&mut width,&mut height).map_err(io::Error::other)?;
  let rotation = if decoder.GetContainerFormat().ok() == Some(GUID_ContainerFormatJpeg) {
      crate::thumbnails::jpeg::orientation(&frame)
  } else { None };
  let original = (width, height);
  let (width, height) = orientation::dimensions(original, rotation);
  let source=describe(&request.file,&lease,width,height)?;
  let display=match &request.operation{Operation::Fit{edge}=>model::fit(width,height,*edge)?,Operation::Region(view)=>{if source!=view.source{return Err(changed());}model::Plan{rect:view.region.model(),width:view.width,height:view.height}}};
  let plan = orientation::source_plan(display, original, rotation)?;
  let bytes=model::output_bytes(plan.width,plan.height)?;
  let bitmap: IWICBitmapSource = if (plan.rect.width, plan.rect.height) == original {
      frame.cast().map_err(io::Error::other)?
  } else {
      let clip = factory.CreateBitmapClipper().map_err(io::Error::other)?;
      let rect = WICRect { X: plan.rect.x as i32, Y: plan.rect.y as i32,
          Width: plan.rect.width as i32, Height: plan.rect.height as i32 };
      clip.Initialize(&frame, &rect).map_err(io::Error::other)?;
      clip.cast().map_err(io::Error::other)?
  };
  let bitmap = if (plan.width, plan.height) == (plan.rect.width, plan.rect.height) {
      bitmap
  } else {
      let scaler = factory.CreateBitmapScaler().map_err(io::Error::other)?;
      scaler.Initialize(&bitmap, plan.width, plan.height, WICBitmapInterpolationModeFant).map_err(io::Error::other)?;
      scaler.cast().map_err(io::Error::other)?
  };
  let converter=factory.CreateFormatConverter().map_err(io::Error::other)?;converter.Initialize(&bitmap,&GUID_WICPixelFormat32bppBGRA,WICBitmapDitherTypeNone,None,0.,WICBitmapPaletteTypeCustom).map_err(io::Error::other)?;
  let mut bgra=vec![0;bytes];let output:IWICBitmapSource=converter.cast().map_err(io::Error::other)?;
  let returned=(Interface::vtable(&output).CopyPixels)(Interface::as_raw(&output),std::ptr::null(),plan.width*4,bytes as u32,bgra.as_mut_ptr());
  returned.ok().map_err(io::Error::other)?;
  if returned.0!=0{return Err(invalid(&format!("图像区域解码未确认完整：0x{:08X}",returned.0 as u32)));}
  if source!=describe(&request.file,&lease,width,height)?{return Err(changed());}
  let pixels = crate::thumbnails::jpeg::orient(Pixels{width:plan.width,height:plan.height,bgra}, rotation);
  Ok(Frame{source,region:display.rect.into(),pixels,process_read_bytes:read_bytes().saturating_sub(io_before)})
 }
}
pub(crate) fn worker_frame(input: &[u8]) -> io::Result<Vec<u8>> {
 let request: Request = serde_json::from_slice(input).map_err(io::Error::other)?;
 validate_request(&request)?;
 let frame=native(&request);let mut pixels=None;
 let response=match frame{
  Ok(frame)=>{let width=frame.pixels.width;let height=frame.pixels.height;let length=frame.pixels.bgra.len();pixels=Some(frame.pixels.bgra);Response{schema:4,nonce:request.nonce,file:request.file,source:Some(frame.source),region:Some(frame.region),width,height,length,error:None,raw_os_error:None,source_changed:false,process_read_bytes:frame.process_read_bytes}},
  Err(error)=>Response{schema:4,nonce:request.nonce,file:request.file,source:None,region:None,width:0,height:0,length:0,error:Some(error.to_string().chars().take(1024).collect()),raw_os_error:error.raw_os_error(),source_changed:source_changed(&error),process_read_bytes:0},
 };
 decoder::pixel_frame(MAGIC, &response, HEADER, pixels.as_deref())
}
/// APNG acTL must precede IDAT. Skip compressed chunks; never read the whole PNG.
pub(crate)fn animated_png(source:&mut std::fs::File)->io::Result<bool>{
 let result=(||{let length=source.metadata()?.len();source.seek(SeekFrom::Start(0))?;let mut signature=[0;8];if source.read_exact(&mut signature).is_err()||signature!=*b"\x89PNG\r\n\x1a\n"{return Ok(false);}
  for _ in 0..4096{let mut header=[0;8];if source.read_exact(&mut header).is_err(){return Ok(false);}let n=u32::from_be_bytes(header[..4].try_into().unwrap());let kind=&header[4..];if kind==b"acTL"{return Ok(true);}if kind==b"IDAT"||kind==b"IEND"{return Ok(false);}let offset=source.stream_position()?.checked_add(u64::from(n)+4).ok_or_else(||invalid("invalid PNG chunk offset"))?;if offset>length{return Ok(false);}source.seek(SeekFrom::Start(offset))?;}
  Err(io::Error::other("PNG头部检索超过受控工作预算"))})();source.seek(SeekFrom::Start(0))?;result
}
