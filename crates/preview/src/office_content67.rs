//! Bounded content view built in the existing isolated Office decoder.
use super::{Part, package_directory, invalid, raw_part, shared_strings, stopped, xml_part};
use crate::model::markdown::{Block, BlockKind, Document, ImageAsset, InlineStyle, Span, SpanKind, TableCell, TableAlignment};
use fm_contracts::Cancel;
use roxmltree::{Document as Xml, Node};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap,BTreeSet},io::{self,Cursor,Read,Seek},sync::Arc};

pub(crate) const WIRE: usize = 118_000;
const PICTURE_CHARS: usize = 26_000;
const MAX_PAGES: usize = 40;
const MAX_SLIDES: usize = 256;
const MAX_ITEMS: usize = 1_400;
const MAX_ROWS: usize = 500;
const MAX_COLS: usize = 48;
fn family(ext: &str) -> Option<&'static str> {
    match ext {
        "docx" | "docm" | "dotx" | "dotm" => Some("docx"),
        "xlsx" | "xlsm" | "xltx" | "xltm" => Some("xlsx"),
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" => Some("pptx"),
        _ => None,
    }
}
pub fn supported(ext: &str) -> bool { family(ext).is_some() }

#[derive(Serialize,Deserialize)]
enum Item {
    Heading(u8,String), Worksheet(u32,String), Slide(usize, String), Paragraph(String), Row(bool,Vec<String>), Picture(String,String), SharedPicture(String,usize),
}
#[derive(Default,Serialize,Deserialize)]
struct Content { items:Vec<Item>, limited:bool, #[serde(skip)] used:usize, #[serde(skip)] picture_chars:usize, #[serde(skip)] pending:Vec<(usize,String,String)> }
impl Content {
    fn push(&mut self,item:Item) -> bool {
        let n=serde_json::to_vec(&item).map_or(WIRE,|b|b.len()+1);
        if self.items.len()>=MAX_ITEMS || self.used+n>WIRE-128 {self.limited=true;return false;}
        self.used+=n;self.items.push(item);true
    }
}

fn xml(s:&str)->io::Result<Xml<'_>>{
    Xml::parse_with_options(s,roxmltree::ParsingOptions{allow_dtd:false,nodes_limit:90_000,..Default::default()}).map_err(|_|invalid("Invalid or over-limit Office XML"))
}
fn tag<'a>(n:Node<'a,'_>)->&'a str {n.tag_name().name()}
fn attr<'a>(n:Node<'a,'_>,k:&str)->Option<&'a str>{n.attributes().find(|a|a.name()==k).map(|a|a.value())}
fn path_for(owner:&str,target:&str)->Option<String>{
    if target.starts_with("//")||target.contains(['\\',':','?','#','%'])||target.chars().any(char::is_control){return None}
    let mut out:Vec<_>=if target.starts_with('/') {vec![]}else{owner.rsplit_once('/').map(|(dir,_)|dir.split('/').collect()).unwrap_or_default()};
    for c in target.trim_start_matches('/').split('/'){ match c{"."=>{}, ".."=>{out.pop()?;}, ""=>return None, s=>out.push(s)}}
    (!out.is_empty()).then(||out.join("/"))
}
struct Package<'a,R>{input:&'a mut R, parts:BTreeMap<String,Part>, budget:usize, cancel:&'a Cancel}
impl<R:Read+Seek> Package<'_,R>{
    fn has(&self,name:&str)->bool{self.parts.contains_key(name)}
    fn xml(&mut self,name:&str)->io::Result<String>{
        let p=self.parts.get(name).ok_or_else(||invalid("Office content part is missing"))?;
        xml_part(self.input,p,&mut self.budget,self.cancel)
    }
    fn links(&mut self,owner:&str)->io::Result<BTreeMap<String,(String,String)>>{
        let (dir,name)=owner.rsplit_once('/').unwrap_or(("",owner));
        let p=if dir.is_empty(){format!("_rels/{name}.rels")}else{format!("{dir}/_rels/{name}.rels")};
        let mut links=BTreeMap::new();if !self.has(&p){return Ok(links)}
        let s=self.xml(&p)?;let doc=xml(&s)?;
        for n in doc.root_element().children().filter(|n|n.is_element()&&tag(*n)=="Relationship"){
            if n.attribute("TargetMode").is_some_and(|v|v!="Internal"){continue}
            let (Some(id),Some(target),Some(kind))=(n.attribute("Id"),n.attribute("Target"),n.attribute("Type"))else{continue};
            if let Some(path)=path_for(owner,target){
                if links.insert(id.to_owned(),(kind.rsplit('/').next().unwrap_or_default().to_owned(),path)).is_some(){return Err(invalid("Repeated Office relationship"))}
            }
        }Ok(links)
    }
    fn picture(&mut self,path:&str,char_budget:usize)->Option<String>{
        use image::codecs::jpeg::JpegEncoder;
        let format=match path.rsplit('.').next()?.to_ascii_lowercase().as_str(){"png"=>image::ImageFormat::Png,"jpg"|"jpeg"=>image::ImageFormat::Jpeg,_=>return None};
        if char_budget<800 {return None}
        let p=self.parts.get(path)?;
        if p.size>2_000_000{return None}
        let bytes=raw_part(self.input,p,&mut self.budget,self.cancel).ok()?;
        let (w,h)=image::ImageReader::with_format(Cursor::new(&bytes),format).into_dimensions().ok()?;
        if w==0||h==0||u64::from(w)*u64::from(h)>8_000_000{return None}
        let source=image::load_from_memory_with_format(&bytes,format).ok()?;
        // Keep the original total wire budget. Downsample the picture to its
        // page's share so that the first slide cannot exhaust later pages.
        for (width,height,quality) in [(320,220,70),(240,165,60),(180,124,55),(136,94,50),(96,66,46),(64,44,42),(32,22,38)] {
            let thumb=source.thumbnail(width,height).to_rgb8();
            let mut jpeg=Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg,quality).encode_image(&thumb).ok()?;
            if jpeg.len()<=14_000 && jpeg.len()*2<=char_budget {
                return Some(jpeg.iter().map(|b|format!("{b:02x}")).collect());
            }
        }
        None
    }
}
fn paragraph(n:Node<'_,'_>)->String{
    let mut s=String::new();for c in n.descendants().filter(|n|n.is_element()){
        if c.ancestors().any(|p|matches!(tag(p),"del"|"moveFrom"|"instrText"|"Fallback")){continue}
        match tag(c){"t"=>s.push_str(c.text().unwrap_or_default()),"tab"=>s.push('\t'),"br"|"cr"=>s.push('\n'),_=>{}}
    }s
}
fn add_part<R:Read+Seek>(p:&mut Package<'_,R>,part:&str,slide:Option<(usize,usize)>,result:&mut Content)->io::Result<()>{
    let raw=p.xml(part)?;let d=xml(&raw)?;let links=p.links(part)?;
    let docx=slide.is_none();
    if let Some((number,_))=slide {
        let title=d.descendants().find(|n|tag(*n)=="sp" && n.descendants()
            .any(|v|tag(v)=="ph" && matches!(attr(v,"type"),Some("title"|"ctrTitle"))))
            .and_then(|shape|shape.descendants().find(|n|tag(*n)=="p"))
            .map(paragraph).unwrap_or_default();
        let title:String=title.trim().chars().take(80).collect();
        if !result.push(Item::Slide(number,title)){return Ok(())}
    }
    let text_start=result.used;
    let mut img_count=0;
    for n in d.descendants().filter(|n|n.is_element()){
        stopped(p.cancel)?;
        if slide.is_some_and(|(_,cap)|result.used-text_start>=cap){result.limited=true;break}
        if n.ancestors().any(|a|matches!(tag(a),"del"|"moveFrom"|"Fallback")){continue}
        if tag(n)=="p" {
            let mut txt=paragraph(n);if txt.trim().is_empty(){continue}
            if let Some((_,cap))=slide {
                let remaining=cap.saturating_sub(result.used-text_start+28);
                if txt.len()>remaining {
                    let mut end=remaining;
                    while !txt.is_char_boundary(end){end-=1;}
                    txt.truncate(end);
                    result.limited=true;
                }
                if txt.is_empty(){continue;}
            }
            let style=n.children().find(|v|tag(*v)=="pPr").and_then(|v|v.children().find(|v|tag(*v)=="pStyle")).and_then(|v|attr(v,"val")).unwrap_or("");
            let heading=if docx&&style.eq_ignore_ascii_case("title"){Some(1)}else{style.to_ascii_lowercase().strip_prefix("heading").and_then(|v|v.parse::<u8>().ok()).filter(|n|(1..=6).contains(n))};
            let heading=heading.or_else(||(docx && result.items.is_empty() && n.descendants().any(|r|tag(r)=="sz" && attr(r,"val").and_then(|v|v.parse::<u16>().ok()).is_some_and(|sz|sz>=36))).then_some(1));
            let item=heading.map_or_else(||Item::Paragraph(txt.clone()),|h|Item::Heading(h,txt.clone()));
            if !result.push(item){break;}
        }else if tag(n)=="blip"{
            let Some((kind,path))=attr(n,"embed").and_then(|id|links.get(id)) else{continue};if kind!="image"{continue}
            let alt=n.ancestors().find(|v|matches!(tag(*v),"pic"|"drawing")).and_then(|v|v.descendants().find(|v|tag(*v)=="cNvPr"||tag(*v)=="docPr")).and_then(|v|attr(v,"descr").or_else(||attr(v,"name"))).unwrap_or("图片");
            if !docx {
                let index=result.items.len();
                if !result.push(Item::Paragraph(format!("[{alt}]"))){break}
                if img_count<4 {result.pending.push((index,alt.to_owned(),path.clone()));}
                else {result.limited=true;}
                img_count+=1;
                continue;
            }
            let remaining=PICTURE_CHARS.saturating_sub(result.picture_chars);
            let img=if img_count<4 {p.picture(path,remaining)} else {None};
            img_count+=1;
            if let Some(img)=img {
                result.picture_chars+=img.len();
                if !result.push(Item::Picture(alt.to_owned(),img)){break}
            }else{result.limited=true;if !result.push(Item::Paragraph(format!("[{alt}]"))){break}}
        }
    } Ok(())
}
fn letters(mut i:usize)->String{let mut s=Vec::new();while i>0 {i-=1;s.push((b'A'+(i%26) as u8) as char);i/=26;}s.into_iter().rev().collect()}
fn column(name:&str)->Option<usize>{
    let n=name.bytes().take_while(|c|c.is_ascii_uppercase()).try_fold(0usize,|s,c|s.checked_mul(26)?.checked_add((c-b'A'+1)as usize))?;
    (1..=16384).contains(&n).then_some(n)
}
fn sheet<R:Read+Seek>(p:&mut Package<'_,R>,path:&str,shared:&[String],out:&mut Content)->io::Result<()>{
    let raw=p.xml(path)?;let doc=xml(&raw)?;let mut rows=vec![];let mut cols=BTreeSet::new();let mut value_bytes=0usize;
    for row in doc.descendants().filter(|n|tag(*n)=="row"){
        stopped(p.cancel)?;if rows.len()>=MAX_ROWS{out.limited=true;break}
        let row_id=attr(row,"r").and_then(|t|t.parse::<usize>().ok()).unwrap_or(rows.len()+1);
        let mut cells=BTreeMap::new();let mut previous=0;
        for cell in row.children().filter(|c|tag(*c)=="c"){
            let col=attr(cell,"r").and_then(column).unwrap_or(previous+1);previous=col;
            let raw=cell.children().find(|c|tag(*c)=="v").and_then(|n|n.text()).unwrap_or_default();
            let value=match attr(cell,"t"){Some("s")=>raw.parse::<usize>().ok().and_then(|i|shared.get(i)).cloned().ok_or_else(||invalid("Invalid shared cell string"))?,
                Some("inlineStr")=>cell.descendants().filter(|c|tag(*c)=="t"&&!c.ancestors().any(|a|tag(a)=="rPh")).filter_map(|c|c.text()).collect(),
                Some("b")=>if raw=="1"{"TRUE".into()}else{"FALSE".into()}, _=>raw.to_owned()};
            if value.is_empty(){continue}
            value_bytes=value_bytes.saturating_add(value.len());if value_bytes>WIRE{out.limited=true;break}
            if cols.len()>=MAX_COLS&&!cols.contains(&col){out.limited=true;continue}
            cols.insert(col);cells.insert(col,value);
        }
        if !cells.is_empty(){rows.push((row_id,cells))}if value_bytes>WIRE{break}
    }
    if rows.is_empty(){return Ok(())}
    let mut header=vec![String::new()];header.extend(cols.iter().map(|n|letters(*n)));
    if !out.push(Item::Row(true,header)){return Ok(())}
    for (row,mut cells) in rows {let mut v=vec![row.to_string()];v.extend(cols.iter().map(|i|cells.remove(i).unwrap_or_default()));if !out.push(Item::Row(false,v)){break}}
    Ok(())
}
pub fn worker(input:&mut(impl Read+Seek),ext:&str,cancel:&Cancel)->io::Result<String>{
    let ext = family(ext).ok_or_else(|| invalid("Unknown Office content type"))?;
    let parts=package_directory(input,u64::from(u32::MAX),cancel)?.into_iter()
        .map(|part|(part.name.clone(),part)).collect();
    let mut p=Package{input,parts,budget:super::XML_BYTES,cancel};
    let mut out=Content::default();let links=p.links("")?;
    let fallback=match ext{"docx"=>"word/document.xml","xlsx"=>"xl/workbook.xml","pptx"=>"ppt/presentation.xml",_=>return Err(invalid("Unknown Office content type"))};
    let primary=links.values().find(|(t,_)|t=="officeDocument").map_or(fallback,|(_,path)|path.as_str());
    if ext=="docx"{add_part(&mut p,primary,None,&mut out)?;}else{
        let raw=p.xml(primary)?;let doc=xml(&raw)?;let links=p.links(primary)?;
        let (idtag,kind)=if ext=="xlsx"{("sheet","worksheet")}else{("sldId","slide")};
        let strings=if let Some((_,path))=links.values().find(|(k,_)|k=="sharedStrings"){shared_strings(&p.xml(path)?,cancel)?}else{vec![]};
        let ordered:Vec<_>=if ext=="xlsx" {
            let root=doc.root_element();
            let ns=root.tag_name().namespace();
            if tag(root)!="workbook" || !matches!(ns,
                Some("http://schemas.openxmlformats.org/spreadsheetml/2006/main"|"http://purl.oclc.org/ooxml/spreadsheetml/main")) {
                return Err(invalid("Invalid spreadsheet workbook"));
            }
            let sheets=root.children().find(|n|tag(*n)=="sheets" && n.tag_name().namespace()==ns)
                .ok_or_else(||invalid("Missing worksheet collection"))?;
            let mut ids=BTreeSet::new();let mut names=BTreeSet::new();let mut visible=Vec::new();
            for node in sheets.children().filter(|n|tag(*n)=="sheet" && n.tag_name().namespace()==ns){
                let id=node.attribute("sheetId").and_then(|n|n.parse::<u32>().ok()).filter(|n|*n>0).ok_or_else(||invalid("Invalid worksheet ID"))?;
                let name=node.attribute("name").filter(|v|!v.is_empty()).ok_or_else(||invalid("Missing worksheet name"))?;
                if !ids.insert(id)||!names.insert(name.to_lowercase()){return Err(invalid("Duplicate worksheet name or ID"))}
                if visible.len()<=MAX_PAGES && !matches!(node.attribute("state"),Some("hidden"|"veryHidden")){visible.push(node);}
            }
            visible
        } else {
            doc.descendants().filter(|n|tag(*n)==idtag)
                .filter(|n|!matches!(attr(*n,"state"),Some("hidden"|"veryHidden")))
                .take(MAX_SLIDES+1).collect()
        };
        let page_limit=if ext=="xlsx"{MAX_PAGES}else{MAX_SLIDES};
        let page_count=ordered.len().min(page_limit);
        let slide_text_share=(WIRE-PICTURE_CHARS-128)/page_count.max(1);
        let mut pages=0;for n in ordered {
            if pages>=page_limit{out.limited=true;break}stopped(cancel)?;
            let id=n.attributes().find(|a|a.name()=="id"&&a.namespace().is_some_and(|ns|ns.ends_with("/relationships"))).map(|a|a.value()).ok_or_else(||invalid("Office section relationship missing"))?;
            let (t,path)=links.get(id).ok_or_else(||invalid("Office section missing"))?;if t!=kind{return Err(invalid("Unexpected Office section type"))}
            pages+=1;
            if ext=="xlsx" {
                let id=n.attribute("sheetId").and_then(|v|v.parse::<u32>().ok()).ok_or_else(||invalid("Invalid worksheet ID"))?;
                let name=n.attribute("name").ok_or_else(||invalid("Missing worksheet name"))?;
                if !out.push(Item::Worksheet(id,name.to_owned())){break}
                sheet(&mut p,path,&strings,&mut out)?;
            } else {
                // Reserve an order entry for every slide within the read budget.
                // Detailed content has a per-slide share of the frame.
                let cap=slide_text_share.saturating_sub(130).min(16_000);
                let start=out.items.len();
                match add_part(&mut p,path,Some((pages,cap)),&mut out) {
                    Ok(())=>{},
                    Err(error) if error.kind()==io::ErrorKind::Interrupted=>return Err(error),
                    Err(_)=>{out.limited=true;},
                }
                if out.items.len()==start && !out.push(Item::Slide(pages,String::new())){break}
            }
        }
    }
    if !out.pending.is_empty() {
        // Distribute the existing wire budget across distinct embedded pictures.
        // A repeated relationship target borrows the same decoded asset.
        let pending=std::mem::take(&mut out.pending);
        let mut remaining=pending.iter().map(|(_,_,path)|path).collect::<BTreeSet<_>>().len();
        let mut first:BTreeMap<String,Option<usize>>=BTreeMap::new();
        let mut chars=PICTURE_CHARS.min((WIRE-256).saturating_sub(out.used).saturating_sub(pending.len()*48));
        for (at,alt,path) in pending {
            stopped(cancel)?;
            let item=if let Some(index)=first.get(&path) {
                index.map(|i|Item::SharedPicture(alt,i))
            } else {
                let share=chars/remaining.max(1);
                remaining=remaining.saturating_sub(1);
                let picture=p.picture(&path,share);
                let item=picture.map(|data|{ chars-=data.len(); Item::Picture(alt,data) });
                first.insert(path,item.as_ref().map(|_|at));
                item
            };
            if let Some(item)=item {
                let before=serde_json::to_vec(&out.items[at]).map_err(io::Error::other)?.len();
                let after=serde_json::to_vec(&item).map_err(io::Error::other)?.len();
                out.used=out.used+after-before;out.items[at]=item;
            } else {out.limited=true;}
        }
    }
    if out.items.is_empty(){return Err(invalid("文档没有可预览的内容"))}
    serde_json::to_string(&out).map_err(io::Error::other)
}

fn add_span(source:&mut String,text:String,kind:SpanKind)->Span{
    let start=source.len();source.push_str(&text);let range=start..source.len();
    Span{range,text:Arc::from(text),kind,style:InlineStyle::default()}
}
fn image_asset(data:&str,range:std::ops::Range<usize>)->io::Result<ImageAsset>{
    if data.len()>28_000||!data.is_ascii()||!data.len().is_multiple_of(2){return Err(invalid("Invalid Office picture payload"))}
    let byte=|b:u8|->io::Result<u8>{(b as char).to_digit(16).map(|v|v as u8).ok_or_else(||invalid("Invalid Office picture data"))};
    let jpeg=data.as_bytes().chunks_exact(2).map(|s|Ok(byte(s[0])?*16+byte(s[1])?)).collect::<io::Result<Vec<u8>>>()?;
    let (w,h)=image::ImageReader::with_format(Cursor::new(&jpeg),image::ImageFormat::Jpeg).into_dimensions().map_err(io::Error::other)?;
    if w==0||h==0||w>320||h>220{return Err(invalid("Unexpected Office picture dimensions"))}
    let mut bgra=image::load_from_memory_with_format(&jpeg,image::ImageFormat::Jpeg).map_err(io::Error::other)?.to_rgba8().into_raw();
    for p in bgra.chunks_exact_mut(4){p.swap(0,2)}
    Ok(ImageAsset{range,width:w,height:h,bgra:Arc::from(bgra)})
}
pub fn document(wire:&str)->io::Result<Document>{
    if wire.len()>WIRE{return Err(invalid("Office preview exceeds wire budget"))}
    let mut view:Content=serde_json::from_str(wire).map_err(io::Error::other)?;
    if view.items.len()>MAX_ITEMS{return Err(invalid("Too many Office content blocks"))}
    if view.limited{view.items.push(Item::Paragraph("…".into()));}
    let mut source=String::new();let mut blocks=Vec::new();let mut images=vec![];let mut pictures:BTreeMap<usize,ImageAsset>=BTreeMap::new();
    for (i,item) in view.items.into_iter().enumerate(){
        let start=source.len();let mut spans=Vec::new();let mut anchor=None;
        let kind=match item{
            Item::Heading(level,text)=>{spans.push(add_span(&mut source,text,SpanKind::Text));anchor=Some(format!("office-{i}"));BlockKind::Heading(level.clamp(1,6))}
            Item::Worksheet(id,text)=>{spans.push(add_span(&mut source,text,SpanKind::Text));anchor=Some(format!("worksheet-{id}"));BlockKind::Heading(1)}
            Item::Slide(page,title)=>{spans.push(add_span(&mut source,title,SpanKind::Text));anchor=Some(format!("slide-{page}"));BlockKind::Heading(1)}
            Item::Paragraph(text)=>{spans.push(add_span(&mut source,text,SpanKind::Text));BlockKind::Paragraph}
            Item::Row(header,values)=>{
                if values.len()>MAX_COLS+1{return Err(invalid("Office column limit"))}
                let mut cells=vec![];for text in values{if !cells.is_empty(){source.push('\t')}let span=add_span(&mut source,text,SpanKind::Text);
                    cells.push(TableCell{range:span.range.clone(),spans:vec![span]});}
                BlockKind::TableRow{header,alignments:vec![TableAlignment::Left;cells.len()],cells}
            }
            Item::Picture(alt,jpeg)=>{
                let span=add_span(&mut source,alt,SpanKind::ImageAlt{destination:Arc::from("")});
                let asset=image_asset(&jpeg,span.range.clone())?;
                pictures.insert(i,asset.clone());images.push(asset);spans.push(span);BlockKind::Paragraph
            }
            Item::SharedPicture(alt,index)=>{
                let span=add_span(&mut source,alt,SpanKind::ImageAlt{destination:Arc::from("")});
                let mut asset=pictures.get(&index).cloned().ok_or_else(||invalid("Invalid Office image reference"))?;
                asset.range=span.range.clone();images.push(asset);spans.push(span);BlockKind::Paragraph
            }
        };
        blocks.push(Block{range:start..source.len(),kind,spans,quote_depth:0,indent:0,anchor});source.push('\n');
    }
    Ok(Document{source:Arc::from(source),blocks,images,source_truncated:view.limited,render_truncated:view.limited})
}
