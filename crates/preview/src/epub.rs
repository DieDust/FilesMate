//! Read-only EPUB 2/3 excerpts. Everything, including URI resolution, stays
//! inside one verified file handle; no browser, filesystem expansion or external resolver.
#[path="epub/zip.rs"] mod zip;
#[path="epub/content.rs"] mod content;
#[cfg(test)] #[path="epub/tests.rs"] mod tests;
use crate::{Payload, model::markdown::Document};
use fm_contracts::{Cancel,UiText};
use std::{collections::{HashMap,HashSet},io::{self, Read,Seek}};
use roxmltree::{Node,ParsingOptions};
#[derive(Debug)] enum Error { Invalid, Protected, Unsupported, Limit, Empty, Io(io::Error) }
type Result<T>=std::result::Result<T,Error>;
impl From<io::Error> for Error {fn from(e:io::Error)->Self{if matches!(e.kind(),io::ErrorKind::InvalidData|io::ErrorKind::UnexpectedEof|io::ErrorKind::InvalidInput){Self::Invalid}else{Self::Io(e)}}}
fn check(c:&Cancel)->Result<()>{if c.is_cancelled(){Err(Error::Io(io::ErrorKind::Interrupted.into()))}else{Ok(())}}
const OPF:&str="http://www.idpf.org/2007/opf";
const DC:&str="http://purl.org/dc/elements/1.1/";
const CONTAINER:&str="urn:oasis:names:tc:opendocument:xmlns:container";
const ENC:&str="http://www.w3.org/2001/04/xmlenc#";
const XML_PART:usize=1024*1024;
const MAX_CHAPTERS:usize=8;
const MAX_VISITED:usize=24;
fn decoded(data:Vec<u8>,xhtml:bool)->Result<String>{
    let mut s=if data.starts_with(&[255,254])||data.starts_with(&[254,255]){
        if data.len()%2!=0{return Err(Error::Invalid)}
        let le=data[0]==255; let words:Vec<_>=data[2..].chunks_exact(2).map(|s| if le{u16::from_le_bytes([s[0],s[1]])}else{u16::from_be_bytes([s[0],s[1]])}).collect();
        String::from_utf16(&words).map_err(|_|Error::Invalid)?
    }else{String::from_utf8(data).map_err(|_|Error::Unsupported)?};
    // XML external/internal subsets are never parsed. A common EPUB2 XHTML
    // public doctype or HTML5 doctype in the prolog is harmless to strip.
    let mut offset=usize::from(s.starts_with('\u{feff}'))*3;
    loop{let tail=&s[offset..];let t=tail.trim_start();offset+=tail.len()-t.len();
        if t.starts_with("<?"){offset+=t.find("?>").ok_or(Error::Invalid)?+2}
        else if t.starts_with("<!--"){offset+=t.find("-->").ok_or(Error::Invalid)?+3}
        else{break}
    }
    if let Some(d)=s[offset..].strip_prefix("<!DOCTYPE"){
        let e=d.find('>').ok_or(Error::Invalid)?;let decl=d[..e].trim();
        let html=decl.split_whitespace().next()==Some("html");
        if !xhtml||!html||e>1024||decl.contains(['[',']','<']){return Err(Error::Unsupported)}
        s.replace_range(offset..offset+9+e+1,"");
    }
    // No general HTML entity table or user-defined substitutions.
    if xhtml && s.contains("&nbsp;"){s=s.replace("&nbsp;","&#160;")}
    Ok(s)
}
// Before the DOM sees input, cap nesting, individual tags and namespace/attribute work.
// Skip comments/CDATA/PIs as indivisible chunks; quoted '>' does not close a tag.
fn xml(s:&str)->Result<roxmltree::Document<'_>>{
    let mut rest=s;let mut depth=0usize;
    while let Some(p)=rest.find('<'){
        rest=&rest[p..];
        let skip=if rest.starts_with("<!--"){Some("-->")}else if rest.starts_with("<![CDATA["){Some("]]>")}else if rest.starts_with("<?"){Some("?>")}else{None};
        if let Some(term)=skip{let e=rest.find(term).ok_or(Error::Invalid)?;rest=&rest[e+term.len()..];continue}
        if rest.starts_with("<!"){return Err(Error::Unsupported)}
        let mut q=0u8;let mut e=None;let mut attrs=0;
        for (i,b) in rest.bytes().enumerate().skip(1).take(8193){
            if q!=0 {if b==q{q=0}}
            else if matches!(b,b'"'|b'\''){q=b}
            else if b==b'='{attrs+=1;if attrs>64{return Err(Error::Limit)}}
            else if b==b'>'{e=Some(i);break}
        }
        let e=e.ok_or(Error::Limit)?;
        if rest.starts_with("</"){depth=depth.checked_sub(1).ok_or(Error::Invalid)?}
        else if !rest[..e].ends_with('/'){depth+=1;if depth>64{return Err(Error::Limit)}}
        rest=&rest[e+1..];
    }
    roxmltree::Document::parse_with_options(s,ParsingOptions{allow_dtd:false,nodes_limit:32768}).map_err(|e|match e {roxmltree::Error::NodesLimitReached=>Error::Limit,_=>Error::Invalid})
}
fn child<'a,'s>(node:Node<'a,'s>,ns:&str,tag:&str)->Result<Node<'a,'s>>{node.children().find(|n|n.has_tag_name((ns,tag))).ok_or(Error::Invalid)}
// URI references can walk back within the archive, never across the archive root.
// Reject encoded slashes/backslashes, scheme/drive forms, controls and double-decoding.
fn resolve(base:&str,href:&str)->Result<String>{
    let href=href.split('#').next().unwrap_or("");if href.is_empty()||href.len()>1024||href.contains(['?',':','\\'])||href.starts_with('/'){return Err(Error::Invalid)}
    let mut pieces:Vec<String>=base.rsplit_once('/').map_or_else(Vec::new,|(d,_)|d.split('/').map(str::to_string).collect());
    for raw in href.split('/') {
        if raw.is_empty(){return Err(Error::Invalid)}
        let mut decoded=Vec::with_capacity(raw.len());let mut it=raw.bytes();
        while let Some(b)=it.next(){if b!=b'%'{decoded.push(b);continue}
            let h=(it.next().ok_or(Error::Invalid)? as char).to_digit(16).ok_or(Error::Invalid)?;
            let l=(it.next().ok_or(Error::Invalid)? as char).to_digit(16).ok_or(Error::Invalid)?;
            let b=(h*16+l) as u8;if matches!(b,b'/'|b'\\'|b'%'|b':'){return Err(Error::Invalid)}decoded.push(b);
        }
        let part=String::from_utf8(decoded).map_err(|_|Error::Invalid)?;
        match part.as_str(){"."=>continue,".."=>{pieces.pop().ok_or(Error::Invalid)?;},s if zip::safe(s)=>pieces.push(part),_=>return Err(Error::Invalid)}
    }
    let path=pieces.join("/");if zip::safe(&path){Ok(path)}else{Err(Error::Invalid)}
}
#[path="epub/thumbnail.rs"]
mod thumbnail;
pub(crate) use thumbnail::package_thumbnail;

struct Package {
    path: String,
    manifest: String,
    encrypted: HashSet<String>,
}

fn package<R:Read+Seek>(a:&mut zip::Archive<'_,R>,c:&Cancel)->Result<Package>{
    if a.read("mimetype",64,c)?!=b"application/epub+zip"{return Err(Error::Invalid)}
    let cont=decoded(a.read("META-INF/container.xml",64*1024,c)?,false)?;let root=xml(&cont)?;let root=root.root_element();
    if !root.has_tag_name((CONTAINER,"container")){return Err(Error::Invalid)}
    let opf_path=child(root,CONTAINER,"rootfiles")?.children().find(|n|n.has_tag_name((CONTAINER,"rootfile"))&&n.attribute("media-type")==Some("application/oebps-package+xml")).and_then(|n|n.attribute("full-path")).ok_or(Error::Invalid)?;
    // container.xml names the UTF-8 archive entry (not a filesystem path).
    if !zip::safe(opf_path){return Err(Error::Invalid)}
    let mut encrypted=HashSet::new();
    if a.contains("META-INF/encryption.xml"){
        let s=decoded(a.read("META-INF/encryption.xml",128*1024,c)?,false)?;
        let d=xml(&s)?;
        for n in d.descendants().filter(|n|n.has_tag_name((ENC,"CipherReference"))){
            if encrypted.len()>=1024{return Err(Error::Limit)}
            encrypted.insert(resolve("",n.attribute("URI").ok_or(Error::Invalid)?)?);
        }
    }
    if encrypted.contains(opf_path){return Err(Error::Protected)}
    let manifest=decoded(a.read(opf_path,512*1024,c)?,false)?;
    Ok(Package{path:opf_path.to_owned(),manifest,encrypted})
}

fn preview(input:&mut(impl Read+Seek),c:&Cancel)->Result<Document>{
    let mut a=zip::Archive::new(input,c)?;
    let book=package(&mut a,c)?;
    let opf_path=book.path.as_str();
    let encrypted=&book.encrypted;
    let d=xml(&book.manifest)?;let pkg=d.root_element();
    if !pkg.has_tag_name((OPF,"package")){return Err(Error::Invalid)}
    if !matches!(pkg.attribute("version").and_then(|v|v.split('.').next()),Some("2"|"3")){return Err(Error::Unsupported)}
    let title=child(pkg,OPF,"metadata")?.children().find(|n|n.has_tag_name((DC,"title"))).map(content::label).filter(|s|!s.is_empty()).unwrap_or("EPUB".into());
    let mut b=content::Builder::new();b.title(&title);
    let mut items=HashMap::new();
    for n in child(pkg,OPF,"manifest")?.children().filter(|n|n.has_tag_name((OPF,"item"))){
        if items.len()>=4096{return Err(Error::Limit)}
        let id=n.attribute("id").ok_or(Error::Invalid)?;
        if items.insert(id,n).is_some(){return Err(Error::Invalid)}
    }
    let mut visited=0;let mut seen=HashSet::new();
    for (i,n) in child(pkg,OPF,"spine")?.children().filter(|n|n.has_tag_name((OPF,"itemref"))).enumerate(){
        check(c)?;if n.attribute("linear")==Some("no"){continue}
        if b.full()||b.chapters>=MAX_CHAPTERS||visited>=MAX_VISITED{b.limited=true;break}
        visited+=1;
        let item=items.get(n.attribute("idref").ok_or(Error::Invalid)?).ok_or(Error::Invalid)?;
        if item.attribute("properties").unwrap_or("").split_whitespace().any(|p|p=="nav"){continue}
        if !matches!(item.attribute("media-type"),Some("application/xhtml+xml"|"text/html")){continue}
        let path=resolve(opf_path,item.attribute("href").ok_or(Error::Invalid)?)?;
        if !seen.insert(path.clone()){continue}
        if encrypted.contains(&path){return Err(Error::Protected)}
        let data=match a.read(&path,XML_PART,c){
            Err(Error::Limit) if b.chapters>0=>{b.limited=true;break},v=>v?,
        };
        let s=decoded(data,true)?;let doc=xml(&s)?;let chapter=content::chapter(&doc,c)?;
        if !chapter.lines.is_empty(){b.append(chapter,i+1)}
    }
    if b.chapters==0 {return Err(if b.limited{Error::Limit}else{Error::Empty})}
    check(c)?;Ok(b.finish())
}
pub(crate) fn read(input:&mut(impl Read+Seek),cancel:&Cancel)->io::Result<Payload>{
    let (document,text)=match preview(input,cancel){
        Ok(doc)=>{let title=doc.source.lines().next().unwrap_or("EPUB").to_owned();(Some(std::sync::Arc::new(doc)),UiText::from(title))},
        Err(Error::Io(e))=>return Err(e),
        Err(e)=>(None,UiText::message(match e{
            Error::Protected=>"preview.epub.protected",Error::Unsupported=>"preview.epub.unsupported",Error::Limit=>"preview.epub.limit",Error::Empty=>"preview.epub.empty",_=>"preview.epub.invalid"
        })),
    };
    Ok(Payload{document,text,image_source:None,catalog:None,animation:None,pdf_page_size:None,pixels:None,pages:None,page:0})
}
