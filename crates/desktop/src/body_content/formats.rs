//! No extension fallback or shell conversion. Only admitted, leased files reach this point.
use super::*;
use fm_preview::pdf_content::{self,Content,Operation};
pub(super) fn supported(ext:&str)->bool {matches!(ext,"txt"|"md"|"docx"|"xlsx"|"pptx"|"pdf")}
pub(super) fn source_limit(ext:&str)->u64 {if matches!(ext,"txt"|"md") {MAX_BYTES as u64} else {4*1024*1024}}
pub(super) fn read(f:&mut File, file:&LocatedFile, ext:&str, cancel:&Cancel, pdf_pages:&mut usize)->io::Result<String>{
    match ext {
        "txt"|"md"=>{
            let mut bytes=Vec::new();
            f.take((MAX_BYTES+1)as u64).read_to_end(&mut bytes)?;
            if bytes.len()>MAX_BYTES {return Err(io::Error::new(io::ErrorKind::FileTooLarge,"Text too large"));}
            let mut text = String::from_utf8(bytes)
                .map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"Not UTF-8"))?;
            if text.starts_with('\u{feff}') { text.drain(..3); }
            Ok(text)
        }
        "docx"|"xlsx"|"pptx"=>fm_preview::office::read_body_package(f,ext,cancel),
        "pdf"=>{
            let max_pages = (*pdf_pages).min(pdf_content::MAX_BODY_PAGES as usize) as u32;
            if max_pages == 0 {
                return Err(io::Error::new(io::ErrorKind::FileTooLarge,"PDF scan budget"));
            }
            *pdf_pages -= 1;
            let Content::Body(body) = pdf_content::read(file, 0, Operation::Body { max_pages }, cancel, &mut |_| {})?
                else { return Err(io::Error::other("Invalid PDF body result")); };
            *pdf_pages -= body.pages_read as usize - 1;
            body.text.map_err(io::Error::other)
        }
        _=>Err(io::Error::other("Unsupported body format")),
    }
}
