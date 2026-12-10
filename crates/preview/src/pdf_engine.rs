//! Pinned, script-free PDFium C ABI. Called only inside the bounded decoder child.
//! No forms, document actions, URI handlers, JavaScript or network callbacks are installed.
use fm_contracts::LocatedFile;
use serde::{Deserialize,Serialize};
use std::{cell::RefCell, ffi::{c_void,c_char}, io::{self,Read}, os::windows::ffi::OsStrExt, ptr, rc::Rc, time::{Duration,Instant}};

pub const MAX_DOCUMENT_HITS: usize = 256;
pub const MAX_DOCUMENT_HIT_RECTANGLES: usize = 64;
pub const MAX_DOCUMENT_RECTANGLES: usize = 8192;
pub const MAX_SNIPPET_BYTES: usize = 256;
// Leave room for document loading, response encoding and orderly exit before
// the existing parent-owned 3 second watchdog. This never extends that bound.
const FIND_SCAN_BUDGET: Duration = Duration::from_millis(2100);
type H=*mut c_void;
#[link(name="kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(path:*const u16,file:H,flags:u32)->H;
    fn GetProcAddress(module:H,name:*const c_char)->*mut c_void;
    fn FreeLibrary(module:H)->i32;
}
#[link(name="bcrypt")]
unsafe extern "system" {
    fn BCryptOpenAlgorithmProvider(out:*mut H,id:*const u16,implementation:*const u16,flags:u32)->i32;
    fn BCryptHash(algorithm:H,secret:*const u8,secret_len:u32,input:*const u8,len:u32,out:*mut u8,out_len:u32)->i32;
    fn BCryptCloseAlgorithmProvider(algorithm:H,flags:u32)->i32;
}
fn bad(s:&str)->io::Error {io::Error::new(io::ErrorKind::InvalidData,s)}
const DLL_SHA:[u8;32]=[0xae,0x91,0x3f,0x40,0x7e,0x8d,0x3f,0x5c,0xdb,0xf0,0x8a,0x98,0x69,0x56,0x4d,0x64,0x7b,0x13,0xe1,0x32,0xe0,0x1e,0xb3,0x76,0xc0,0xa5,0xa3,0x3b,0x7a,0x22,0x7a,0x45];
fn sha(bytes:&[u8])->io::Result<[u8;32]> {
    let name:Vec<_>="SHA256".encode_utf16().chain(Some(0)).collect();
    let mut alg=ptr::null_mut();let mut out=[0;32];
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut alg,name.as_ptr(),ptr::null(),0)<0 {return Err(bad("SHA256 provider unavailable"))}
        let status=BCryptHash(alg,ptr::null(),0,bytes.as_ptr(),bytes.len() as u32,out.as_mut_ptr(),32);
        BCryptCloseAlgorithmProvider(alg,0);
        if status<0 {return Err(bad("PDF engine digest unavailable"))}
    }
    Ok(out)
}
macro_rules! api {
    ($($field:ident:$symbol:literal($($arg:ty),*)->$result:ty),* $(,)?)=>{
        struct Api {module:H,$($field:unsafe extern "system" fn($($arg),*)->$result),*}
        impl Api {fn load()->io::Result<Self>{
            let path=std::env::current_exe()?.parent().ok_or_else(||bad("missing executable directory"))?.join("pdf-engine/pdfium.dll");
            // Keep the exact DLL leased against write/delete until LoadLibrary completes.
            let mut lease=fm_platform_windows::source_lease(&path,false)?;let mut bytes=Vec::new();
            if lease.metadata()?.len()!=7_512_064 {return Err(bad("unexpected PDF engine size"))}
            lease.read_to_end(&mut bytes)?;
            if sha(&bytes)?!=DLL_SHA {return Err(bad("PDF engine checksum mismatch"))}
            let wide:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
            let module=unsafe {LoadLibraryExW(wide.as_ptr(),ptr::null_mut(),0x900)};
            if module.is_null(){return Err(io::Error::last_os_error())}
            $(let address=unsafe {GetProcAddress(module,concat!($symbol,"\0").as_ptr().cast())};
              if address.is_null(){unsafe{FreeLibrary(module);} return Err(bad(concat!("missing PDFium export ",$symbol)))}
              let $field=unsafe{std::mem::transmute::<*mut c_void,unsafe extern "system" fn($($arg),*)->$result>(address)};)*
            let api=Self{module,$($field),*};unsafe{(api.init)();} Ok(api)
        }}
        impl Drop for Api {fn drop(&mut self){unsafe{(self.destroy)();FreeLibrary(self.module);}}}
    }
}
api!{
    init:"FPDF_InitLibrary"()->(),destroy:"FPDF_DestroyLibrary"()->(),
    load:"FPDF_LoadCustomDocument"(*mut FileAccess,*const c_char)->H,close:"FPDF_CloseDocument"(H)->(),
    count:"FPDF_GetPageCount"(H)->i32,load_page:"FPDF_LoadPage"(H,i32)->H,close_page:"FPDF_ClosePage"(H)->(),
    width:"FPDF_GetPageWidthF"(H)->f32,height:"FPDF_GetPageHeightF"(H)->f32,
    bitmap:"FPDFBitmap_CreateEx"(i32,i32,i32,*mut c_void,i32)->H,close_bitmap:"FPDFBitmap_Destroy"(H)->(),
    render:"FPDF_RenderPageBitmap"(H,H,i32,i32,i32,i32,i32,i32)->(),
    text_page:"FPDFText_LoadPage"(H)->H,close_text:"FPDFText_ClosePage"(H)->(),
    chars:"FPDFText_CountChars"(H)->i32,unicode:"FPDFText_GetUnicode"(H,i32)->u32,
    char_box:"FPDFText_GetCharBox"(H,i32,*mut f64,*mut f64,*mut f64,*mut f64)->i32,
    to_device:"FPDF_PageToDevice"(H,i32,i32,i32,i32,i32,f64,f64,*mut i32,*mut i32)->i32,
    first:"FPDFBookmark_GetFirstChild"(H,H)->H,next:"FPDFBookmark_GetNextSibling"(H,H)->H,
    title:"FPDFBookmark_GetTitle"(H,*mut c_void,u32)->u32,dest:"FPDFBookmark_GetDest"(H,H)->H,
    action:"FPDFBookmark_GetAction"(H)->H,action_type:"FPDFAction_GetType"(H)->u32,
    action_dest:"FPDFAction_GetDest"(H,H)->H,dest_page:"FPDFDest_GetDestPageIndex"(H,H)->i32
}

// Official FPDF_FILEACCESS ABI. Windows unsigned long is 32-bit even on x64.
#[repr(C)]
struct FileAccess {length:u32,get_block:Option<unsafe extern "C" fn(*mut c_void,u32,*mut u8,u32)->i32>,param:*mut c_void}
struct ReadFailure{kind:io::ErrorKind,raw:Option<i32>,message:String}
struct FileSource{reader:std::sync::Mutex<crate::pdf_source::Source<std::fs::File>>,failure:std::sync::Mutex<Option<ReadFailure>>}
impl FileSource{
    fn fail(&self,error:io::Error){if let Ok(mut slot)=self.failure.lock(){if slot.is_none(){*slot=Some(ReadFailure{kind:error.kind(),raw:error.raw_os_error(),message:error.to_string()});}}}
    fn check(&self)->io::Result<()>{
        let failure=self.failure.lock().map_err(|_|bad("PDF source error lock poisoned"))?;
        if let Some(error)=failure.as_ref(){return Err(if let Some(code)=error.raw{io::Error::from_raw_os_error(code)}else{io::Error::new(error.kind,error.message.clone())});}
        if self.reader.is_poisoned(){return Err(bad("PDF source read lock poisoned"));}Ok(())
    }
}
unsafe extern "C" fn read_block(param:*mut c_void,position:u32,buffer:*mut u8,count:u32)->i32{
    if param.is_null()||buffer.is_null()||count==0{return 0;}
    // Box<FileSource> is stationary until CloseDocument has completed. Native
    // API guarantees a writable count-byte destination; range is checked again.
    let source=unsafe{&*param.cast::<FileSource>()};
    let read=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let mut reader=source.reader.lock().map_err(|_|bad("PDF source read lock poisoned"))?;
        let destination=unsafe{std::slice::from_raw_parts_mut(buffer,count as usize)};
        reader.read_at(u64::from(position),destination)
    }));
    match read{Ok(Ok(()))=>1,Ok(Err(error))=>{source.fail(error);0},Err(_)=>{source.fail(bad("PDF source callback panicked"));0}}
}

thread_local! {
    // Load and SHA-256-verify pdfium.dll at most once per worker process so
    // persistent PDF preview sessions never re-hash 7.5 MiB on every page/tile.
    static SHARED_API: RefCell<Option<Rc<Api>>> = const { RefCell::new(None) };
}

fn shared_api() -> io::Result<Rc<Api>> {
    SHARED_API.with(|slot| {
        if let Some(existing) = slot.borrow().as_ref() {
            return Ok(existing.clone());
        }
        let loaded = Rc::new(Api::load()?);
        *slot.borrow_mut() = Some(loaded.clone());
        Ok(loaded)
    })
}

pub struct Document {api:Rc<Api>,doc:H,source:Box<FileSource>,pub pages:u32}
impl Drop for Document {fn drop(&mut self){unsafe{(self.api.close)(self.doc);}}}
struct Page<'a>{doc:&'a Document,page:H}
impl Drop for Page<'_>{fn drop(&mut self){unsafe{(self.doc.api.close_page)(self.page);}}}
struct TextPage<'a> { api: &'a Api, handle: H, count: i32 }
impl Drop for TextPage<'_> {
    fn drop(&mut self) { unsafe { (self.api.close_text)(self.handle) } }
}
impl Document {
    pub fn open(file:&LocatedFile)->io::Result<Self>{
        Self::open_with_budget(file, Some(Duration::from_millis(2800)))
    }
    pub fn open_for_session(file:&LocatedFile)->io::Result<Self>{
        Self::open_with_budget(file, None)
    }
    fn open_with_budget(file:&LocatedFile, budget: Option<Duration>)->io::Result<Self>{
        let lease=fm_platform_windows::source_lease(&file.path,false)?;
        if fm_platform_windows::identity(&lease)?!=file.id{return Err(bad("PDF identity changed"))}
        let length=lease.metadata()?.len();let address_length=crate::pdf_source::file_length(length)?;
        let deadline = budget.map(|d| Instant::now() + d);
        let source=Box::new(FileSource{reader:std::sync::Mutex::new(crate::pdf_source::Source::new(lease,length,deadline)?),failure:std::sync::Mutex::new(None)});
        let mut access=FileAccess{length:address_length,get_block:Some(read_block),param:source.as_ref()as*const FileSource as*mut c_void};
        let api=shared_api()?;let doc=unsafe{(api.load)(&mut access,ptr::null())};
        if doc.is_null(){source.check()?;return Err(bad("PDFium could not open PDF (encrypted or invalid document)"))}
        if let Err(error)=source.check(){unsafe{(api.close)(doc)};return Err(error);}
        let pages=unsafe{(api.count)(doc)};
        if !(1..=100_000).contains(&pages){unsafe{(api.close)(doc)};return Err(bad("PDF page count exceeds budget"))}
        Ok(Self{api,doc,source,pages:pages as u32})
    }

    pub(crate) fn io_stats(&self)->crate::pdf_source::Stats{self.source.reader.lock().map(|r|r.stats()).unwrap_or_default()}
    fn check_source(&self)->io::Result<()>{self.source.check()}
    fn page(&self,index:u32)->io::Result<Page<'_>>{
        if index>=self.pages{return Err(bad("PDF page out of range"))}
        let page=unsafe{(self.api.load_page)(self.doc,index as i32)};
        if page.is_null(){return Err(bad("PDFium page unavailable"))} Ok(Page{doc:self,page})
    }
    pub fn raster(&self, index: u32, edge: u32, tile: Option<crate::decoder::PdfTile>) -> io::Result<Raster> {
        let page = self.page(index)?;
        let (w, h) = page.size()?;
        let rotation = tile.map_or(0, |clip| i32::from(clip.rotation / 90));
        let (oriented_width, oriented_height) = if rotation % 2 == 0 { (w, h) } else { (h, w) };
        let (column, row, columns, rows, column_span, row_span) = tile.map_or((0, 0, 1, 1, 1, 1), |clip| {
            let region = clip.tile;
            (i32::from(region.column), i32::from(region.row), i32::from(region.columns),
                i32::from(region.rows), i32::from(region.column_span), i32::from(region.row_span))
        });
        let (width, height) = fm_platform_windows::pdf_preview::fit_page(
            oriented_width * column_span as f32 / columns as f32,
            oriented_height * row_span as f32 / rows as f32,
            edge,
        )?;
        let project = |pixels: u32, cells: i32, span: i32| (pixels as i32 * cells + span / 2) / span;
        let x = -project(width, column, column_span);
        let y = -project(height, row, row_span);
        let full_width = project(width, columns, column_span);
        let full_height = project(height, rows, row_span);
        let mut bgra=vec![255;width as usize*height as usize*4];
        let bitmap=unsafe{(self.api.bitmap)(width as i32,height as i32,4,bgra.as_mut_ptr().cast(),width as i32*4)};
        if bitmap.is_null(){return Err(bad("PDFium bitmap unavailable"))}
        // Ordinary page content only. No interactive forms or document actions.
        unsafe {
            (self.api.render)(bitmap, page.page, x, y, full_width, full_height, rotation, 0);
            (self.api.close_bitmap)(bitmap);
        }
        self.check_source()?;
        Ok(Raster{bgra,width,height,pages:self.pages,width_dip:w,height_dip:h})
    }
    pub fn text(&self,index:u32)->io::Result<PageText>{
        let page=self.page(index)?;let (width_dip,height_dip)=page.size()?;
        let t = page.load_text()?;
        let count = t.count;
        let mut text=String::new();let mut glyphs=Vec::new();let mut complete=count<=8192;
        for i in 0..count.min(8192){
            let u=unsafe{(self.api.unicode)(t.handle,i)};
            let scalar=char::from_u32(u).filter(|c|*c!='\0').unwrap_or_else(||{complete=false;'\u{fffd}'});
            let start=text.len() as u32;text.push(scalar);let end=text.len() as u32;
            let(mut l,mut r,mut b,mut top)=(0.,0.,0.,0.);
            let rect=if unsafe{(self.api.char_box)(t.handle,i,&mut l,&mut r,&mut b,&mut top)}!=0 {
                page.box_rect(l,r,b,top)
            }else{None};
            glyphs.push(Glyph{native_index:i as u32,start,end,rect});
        }
        self.check_source()?;
        Ok(PageText{page:index,pages:self.pages,width_dip,height_dip,text,glyphs,complete})
    }
    /// The body reader needs the same scalars as PageText, without glyph geometry.
    pub(crate) fn body_text(&self, max_pages: u32) -> crate::pdf_content::BodyText {
        use crate::pdf_content::{BodyText, MAX_BODY_BYTES, body_character};
        let mut pages_read = 1;
        let text = (|| {
            if self.pages > max_pages { return Err(bad("PDF text budget")); }
            let mut text = String::new();
            for index in 0..self.pages {
                pages_read = index + 1;
                let page = self.page(index)?;
                let source = page.load_text()?;
                if source.count > 8192 { return Err(bad("Incomplete PDF text")); }
                if index > 0 { text.push('\n'); }
                for native in 0..source.count {
                    let scalar = char::from_u32(unsafe { (self.api.unicode)(source.handle, native) })
                        .filter(|c| body_character(*c)).ok_or_else(|| bad("Incomplete PDF text"))?;
                    if text.len() + scalar.len_utf8() > MAX_BODY_BYTES {
                        return Err(bad("PDF text budget"));
                    }
                    text.push(scalar);
                }
                self.check_source()?;
            }
            Ok(text)
        })();
        BodyText { pages_read, text: text.map_err(|error: io::Error| error.to_string()) }
    }
    /// Literal, nonoverlapping native-character scan across the real document.
    /// Unlike text(), this streams every native character and has no 8192-char
    /// page prefix limit. Only KMP state, at most 256 hits, and one page/text
    /// handle are retained; geometry/snippets are read only for retained hits.
    pub fn find(&self,query:&str,case_sensitive:bool,mut cancelled:impl FnMut()->bool)->io::Result<DocumentSearch>{
        let mut matcher=LiteralMatcher::new(query,case_sensitive)?;
        let mut guard=FindGuard{started:Instant::now(),cancelled:&mut cancelled};
        let mut result=DocumentSearch{query:query.into(),case_sensitive,pages:self.pages,scanned_pages:0,
            hits:Vec::new(),complete:false,limited:false,source_complete:true};
        let mut committed_rectangles=0usize;
        'pages: for index in 0..self.pages {
            if !guard.check()?{result.limited=true;break}
            let page=self.page(index)?;
            let text=page.load_text()?;
            let count=text.count;
            let mut page_hits=Vec::new();let mut page_rectangles=0usize;
            let mut offset=0u32;let mut page_complete=true;matcher.reset();
            for native in 0..count {
                if native%256==0&&!guard.check()?{result.limited=true;break 'pages}
                let unicode=unsafe{(self.api.unicode)(text.handle,native)};
                let decoded=char::from_u32(unicode).filter(|c|*c!='\0');
                let scalar=decoded.unwrap_or_else(||{page_complete=false;'\u{fffd}'});
                offset=match offset.checked_add(scalar.len_utf8() as u32){
                    Some(value)=>value,None=>{result.source_complete=false;result.limited=true;break 'pages}
                };
                // Preserve PageText's UTF-8 offset convention for unmapped
                // characters, but never search the replacement as if native.
                if decoded.is_none(){matcher.reset();continue}
                if !matcher.feed(scalar){continue}
                if result.hits.len()+page_hits.len()>=MAX_DOCUMENT_HITS {
                    // Continue the native scan even after the retained-hit cap.
                    // The reported count is explicitly a lower bound, not total.
                    result.limited=true;continue
                }
                let native_start=native+1-matcher.scalars() as i32;
                let mut rectangles=Vec::new();let mut geometry_complete=true;
                let remaining=MAX_DOCUMENT_RECTANGLES.saturating_sub(committed_rectangles+page_rectangles);
                let rectangle_limit=remaining.min(MAX_DOCUMENT_HIT_RECTANGLES);
                for position in native_start..=native {
                    if !guard.check()?{result.limited=true;break 'pages}
                    let(mut l,mut r,mut b,mut top)=(0.,0.,0.,0.);
                    let rect=if unsafe{(self.api.char_box)(text.handle,position,&mut l,&mut r,&mut b,&mut top)}!=0 {
                        page.box_rect(l,r,b,top)
                    }else{None};
                    match rect {
                        Some(rect) if rectangles.len()<rectangle_limit=>rectangles.push(rect),
                        _=>geometry_complete=false,
                    }
                }
                let mut snippet=String::new();
                for position in (native_start-16).max(0)..count.min(native.saturating_add(49)) {
                    if !guard.check()?{result.limited=true;break 'pages}
                    let c=char::from_u32(unsafe{(self.api.unicode)(text.handle,position)})
                        .filter(|c|*c!='\0').unwrap_or('\u{fffd}');
                    if snippet.len()+c.len_utf8()>MAX_SNIPPET_BYTES{break}
                    snippet.push(c);
                }
                page_rectangles+=rectangles.len();
                page_hits.push(DocumentHit{page:index,start:offset-query.len() as u32,end:offset,
                    rectangles,geometry_complete,snippet});
            }
            // Commit only after visiting the entire native stream. A deadline
            // partway through a page cannot inflate scanned_pages or leak its
            // uncommitted hits. RAII closes both handles on every exit path.
            if !guard.check()?{result.limited=true;break}
            result.scanned_pages=index+1;result.source_complete&=page_complete;
            committed_rectangles+=page_rectangles;result.hits.extend(page_hits);
        }
        if result.scanned_pages!=self.pages||!result.source_complete{result.limited=true}
        result.complete=!result.limited&&result.source_complete&&result.scanned_pages==self.pages;
        self.check_source()?;
        Ok(result)
    }
    pub fn outline(&self)->io::Result<Outline>{
        let mut nodes=Vec::new();let mut visited=std::collections::HashSet::new();let mut complete=true;
        let first=unsafe{(self.api.first)(self.doc,ptr::null_mut())};let mut stack=vec![(first,None,0usize)];
        while let Some((mut mark,parent,depth))=stack.pop(){
            while !mark.is_null(){
                if nodes.len()>=2048||depth>=16||!visited.insert(mark as usize){complete=false;break}
                let bytes=unsafe{(self.api.title)(mark,ptr::null_mut(),0)};
                let title=if bytes<=1026&&bytes%2==0&&bytes>=2{
                    let mut buf=vec![0u16;bytes as usize/2];unsafe{(self.api.title)(mark,buf.as_mut_ptr().cast(),bytes);}
                    let end=buf.iter().position(|v|*v==0).unwrap_or(buf.len());
                    let mut title=String::from_utf16_lossy(&buf[..end]);
                    while title.len()>512{title.pop();complete=false;} title
                }else{complete=false;String::from("…")};
                let mut dest=unsafe{(self.api.dest)(self.doc,mark)};
                if dest.is_null(){let action=unsafe{(self.api.action)(mark)};
                    // GOTO=1 is an internal destination. All other actions remain disabled.
                    if !action.is_null()&&unsafe{(self.api.action_type)(action)}==1{dest=unsafe{(self.api.action_dest)(self.doc,action)}}}
                let target=if dest.is_null(){None}else{let p=unsafe{(self.api.dest_page)(self.doc,dest)};(p>=0&&(p as u32)<self.pages).then_some(p as u32)};
                let id=nodes.len() as u32;nodes.push(OutlineNode{id,parent,title,page:target});
                let next=unsafe{(self.api.next)(self.doc,mark)};let child=unsafe{(self.api.first)(self.doc,mark)};
                if !child.is_null(){stack.push((next,parent,depth));stack.push((child,Some(id),depth+1));break}
                mark=next;
            }
        }
        self.check_source()?;
        Ok(Outline{pages:self.pages,nodes,complete})
    }
}
impl Page<'_>{
    fn load_text(&self) -> io::Result<TextPage<'_>> {
        let api = &self.doc.api;
        let handle = unsafe { (api.text_page)(self.page) };
        if handle.is_null() { return Err(bad("PDFium text page unavailable")); }
        let page = TextPage { api, handle, count: unsafe { (api.chars)(handle) } };
        if page.count < 0 { return Err(bad("PDFium text extraction failed")); }
        Ok(page)
    }
    fn size(&self)->io::Result<(f32,f32)>{let w=unsafe{(self.doc.api.width)(self.page)}*4./3.;let h=unsafe{(self.doc.api.height)(self.page)}*4./3.;fm_platform_windows::pdf_preview::validate_page_size(w,h)?;Ok((w,h))}
    fn box_rect(&self,l:f64,r:f64,b:f64,t:f64)->Option<[f32;4]>{
        if ![l,r,b,t].iter().all(|v|v.is_finite()){return None}
        let mut xs=[0;4];let mut ys=[0;4];
        for (i,(x,y)) in [(l,b),(r,b),(l,t),(r,t)].iter().enumerate(){
            if unsafe{(self.doc.api.to_device)(self.page,0,0,100_000,100_000,0,*x,*y,&mut xs[i],&mut ys[i])}==0{return None}
        }
        let minx=*xs.iter().min()? as f32/100_000.;let maxx=*xs.iter().max()? as f32/100_000.;
        let miny=*ys.iter().min()? as f32/100_000.;let maxy=*ys.iter().max()? as f32/100_000.;
        (maxx>minx&&maxy>miny&&maxx>0.&&maxy>0.&&minx<1.&&miny<1.).then_some([minx.clamp(0.,1.),miny.clamp(0.,1.),maxx.clamp(0.,1.),maxy.clamp(0.,1.)])
    }
}
pub struct Raster{pub bgra:Vec<u8>,pub width:u32,pub height:u32,pub pages:u32,pub width_dip:f32,pub height_dip:f32}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Glyph{pub native_index:u32,pub start:u32,pub end:u32,pub rect:Option<[f32;4]>}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct PageText{pub page:u32,pub pages:u32,pub width_dip:f32,pub height_dip:f32,pub text:String,pub glyphs:Vec<Glyph>,pub complete:bool}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct OutlineNode{pub id:u32,pub parent:Option<u32>,pub title:String,pub page:Option<u32>}
#[derive(Clone,Debug,Serialize,Deserialize)]
pub struct Outline{pub pages:u32,pub nodes:Vec<OutlineNode>,pub complete:bool}

#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentHit{pub page:u32,pub start:u32,pub end:u32,pub rectangles:Vec<[f32;4]>,pub geometry_complete:bool,pub snippet:String}
#[derive(Clone,Debug,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentSearch{pub query:String,pub case_sensitive:bool,pub pages:u32,pub scanned_pages:u32,
    pub hits:Vec<DocumentHit>,pub complete:bool,pub limited:bool,pub source_complete:bool}

struct FindGuard<'a,F>{started:Instant,cancelled:&'a mut F}
impl<F:FnMut()->bool> FindGuard<'_,F>{
    fn check(&mut self)->io::Result<bool>{
        if (self.cancelled)(){return Err(io::Error::new(io::ErrorKind::Interrupted,"PDF document search cancelled"))}
        Ok(self.started.elapsed()<FIND_SCAN_BUDGET)
    }
}
/// Scalar KMP keeps the exact existing UTF-8 literal/ASCII-only folding
/// semantics without allocating the page text or invoking Unicode case folding.
struct LiteralMatcher{needle:Vec<char>,prefix:Vec<usize>,matched:usize,case_sensitive:bool}
impl LiteralMatcher{
    fn new(query:&str,case_sensitive:bool)->io::Result<Self>{
        if query.is_empty()||query.len()>1024||query.chars().count()>256||query.contains('\0'){
            return Err(bad("invalid PDF search query"))
        }
        let needle:Vec<_>=query.chars().map(|c|if case_sensitive{c}else{c.to_ascii_lowercase()}).collect();
        let mut prefix=vec![0;needle.len()];let mut matched=0;
        for i in 1..needle.len(){
            while matched>0&&needle[i]!=needle[matched]{matched=prefix[matched-1]}
            if needle[i]==needle[matched]{matched+=1}prefix[i]=matched;
        }
        Ok(Self{needle,prefix,matched:0,case_sensitive})
    }
    fn reset(&mut self){self.matched=0;}
    fn scalars(&self)->usize{self.needle.len()}
    fn feed(&mut self,c:char)->bool{
        let c=if self.case_sensitive{c}else{c.to_ascii_lowercase()};
        while self.matched>0&&c!=self.needle[self.matched]{self.matched=self.prefix[self.matched-1]}
        if c==self.needle[self.matched]{self.matched+=1}
        if self.matched==self.needle.len(){self.matched=0;true}else{false}
    }
}

#[cfg(test)]
mod document_search_tests{
    use super::*;
    fn offsets(text:&str,query:&str,sensitive:bool)->Vec<(usize,usize)>{
        let mut matcher=LiteralMatcher::new(query,sensitive).unwrap();let mut out=Vec::new();
        for (start,c) in text.char_indices(){if matcher.feed(c){let end=start+c.len_utf8();out.push((end-query.len(),end));}}
        out
    }
    #[test]fn streaming_literal_covers_beyond_page_prefix_and_keeps_unicode_offsets(){
        let source=format!("{}\u{8868}\u{683c} AbC \u{8868}\u{683c}","x".repeat(12_000));
        assert_eq!(offsets(&source,"\u{8868}\u{683c}",true),vec![(12000,12006),(12011,12017)]);
        assert_eq!(offsets(&source,"abc",false),vec![(12007,12010)]);
        assert!(offsets("\u{00c4}","\u{00e4}",false).is_empty());
        assert_eq!(offsets("aaaaa","aa",true),vec![(0,2),(2,4)]);
    }
    #[test]fn matcher_reset_prevents_cross_page_false_hits_and_rejects_invalid_query(){
        let mut matcher=LiteralMatcher::new("AB",true).unwrap();assert!(!matcher.feed('A'));
        matcher.reset();assert!(!matcher.feed('B'));
        for invalid in [String::new(),"\0".into(),"a".repeat(257),"\u{1f600}".repeat(257)]{
            assert!(LiteralMatcher::new(&invalid,true).is_err());
        }
    }
    #[test]fn cancellation_and_soft_deadline_have_distinct_truthful_outcomes(){
        let mut yes=||true;let mut cancelled=FindGuard{started:Instant::now(),cancelled:&mut yes};
        assert_eq!(cancelled.check().unwrap_err().kind(),io::ErrorKind::Interrupted);
        let mut no=||false;let mut timed=FindGuard{started:Instant::now()-Duration::from_secs(3),cancelled:&mut no};
        assert!(!timed.check().unwrap());
    }
}
