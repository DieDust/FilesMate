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
            String::from_utf8(bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes).to_vec())
                .map_err(|_|io::Error::new(io::ErrorKind::InvalidData,"Not UTF-8"))
        }
        "docx"|"xlsx"|"pptx"=>fm_preview::office::read_body_package(f,ext,cancel),
        "pdf"=>{
            let mut text=String::new(); let mut i=0;
            // Each request is an existing identity-checked, kill-on-close decoder
            // child with its own timeout. No DLL loads on the UI/FTS worker.
            loop {
                if cancel.is_cancelled(){return Err(io::Error::new(io::ErrorKind::Interrupted,"cancelled"));}
                if *pdf_pages==0{return Err(io::Error::new(io::ErrorKind::FileTooLarge,"PDF scan budget"));}
                *pdf_pages-=1;
                let Content::Page(p)=pdf_content::read(file,0,Operation::Page(i),cancel,&mut |_|{})? else{return Err(io::Error::other("Not a text page"));};
                if !p.complete{return Err(io::Error::other("Incomplete PDF text"));}
                if p.pages>6 || p.pages-i-1>*pdf_pages as u32 || text.len()+p.text.len()+1>MAX_BYTES {
                    return Err(io::Error::new(io::ErrorKind::FileTooLarge,"PDF text budget"));
                }
                if i>0{text.push('\n');} text.push_str(&p.text);
                i+=1; if i>=p.pages{break;}
            }
            Ok(text)
        }
        _=>Err(io::Error::other("Unsupported body format")),
    }
}
