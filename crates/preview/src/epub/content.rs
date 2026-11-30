//! EPUB is XHTML. Only visible text becomes native Text spans, never Markdown,
//! HTML, link, image, or executable nodes. CSS layout is intentionally ignored.
use super::{Error, Result, check};
use crate::model::markdown::{Block,BlockKind,Document,InlineStyle,Span,SpanKind};
use fm_contracts::Cancel;
use roxmltree::Node;
use std::sync::Arc;
pub(super) const XHTML:&str="http://www.w3.org/1999/xhtml";
const CHAPTER_TEXT:usize=12*1024;
const DOC_TEXT:usize=60*1024;
const BLOCKS:usize=480;
pub(super) fn visible_char(c:char)->bool {
    !(c.is_control() || matches!(c,'\u{061C}'|'\u{200E}'|'\u{200F}'|'\u{202A}'..='\u{202E}'|'\u{2066}'..='\u{2069}'))
}
pub(super) fn label(node:Node<'_, '_>)->String{
    let mut out=String::new();let mut blank=false;
    for text in node.descendants().filter(Node::is_text).filter_map(|n|n.text()) {
        for c in text.chars(){
            if c.is_whitespace(){blank=!out.is_empty();continue}
            if !visible_char(c){continue} if out.len()+c.len_utf8()+usize::from(blank)>256{return out}
            if blank{out.push(' ');blank=false}out.push(c);
        }
    }
    out
}
pub(super) struct Chapter {pub title:String,pub lines:Vec<String>,pub limited:bool, pending:String,gap:bool,bytes:usize}
impl Chapter {
    fn flush(&mut self) {
        if !self.pending.is_empty(){self.lines.push(std::mem::take(&mut self.pending));}
        self.gap=false;
    }
    fn text(&mut self,s:&str) {
        for c in s.chars() {
            if c.is_whitespace(){self.gap=!self.pending.is_empty();continue} if !visible_char(c){continue}
            let added=c.len_utf8()+usize::from(self.gap);
            if self.bytes+added>CHAPTER_TEXT||self.lines.len()>=140 {self.limited=true;break}
            if self.gap{self.pending.push(' ');self.gap=false}self.pending.push(c);self.bytes+=added;
        }
    }
    fn walk(&mut self,n:Node<'_, '_>,depth:u8,cancel:&Cancel)->Result<()> {
        if self.limited{return Ok(())} check(cancel)?;if depth>=64{return Err(Error::Limit)}
        if n.is_text(){self.text(n.text().unwrap_or(""));return Ok(())}
        if !n.is_element(){return Ok(())}
        let tag=n.tag_name();let name=tag.name();
        if tag.namespace().is_some_and(|ns|ns!=XHTML)||n.has_attribute("hidden")||n.attribute("aria-hidden")==Some("true")
            ||matches!(name,"head"|"script"|"style"|"template"|"noscript"|"iframe"|"frame"|"object"|"embed"|"svg"|"math"|"canvas"|"audio"|"video"|"img"|"input"|"button"|"select"|"textarea"|"rt"|"rp"){return Ok(())}
        let block=matches!(name,"p"|"div"|"section"|"article"|"li"|"ul"|"ol"|"br"|"hr"|"pre"|"blockquote"|"figcaption"|"dt"|"dd"|"tr"|"td"|"th"|"h1"|"h2"|"h3"|"h4"|"h5"|"h6");
        if block{self.flush()}
        let heading=self.title.is_empty()&&matches!(name,"h1"|"h2"|"h3");let mark=self.lines.len();
        for node in n.children(){self.walk(node,depth+1,cancel)?;if self.limited{break}}
        if block{self.flush()}
        if heading&&let Some(s)=self.lines.get(mark) {
            self.title=s.chars().take(96).collect();
            if &self.title==s{self.lines.remove(mark);}
        }
        Ok(())
    }
}
pub(super) fn chapter(doc:&roxmltree::Document<'_>,cancel:&Cancel)->Result<Chapter>{
    let html=doc.root_element();
    if html.tag_name().name()!="html"||html.tag_name().namespace().is_some_and(|ns|ns!=XHTML){return Err(Error::Unsupported)}
    let body=html.children().find(|n|n.has_tag_name("body")).ok_or(Error::Invalid)?;
    let mut c=Chapter{title:String::new(),lines:Vec::new(),limited:false,pending:String::new(),gap:false,bytes:0};
    c.walk(body,0,cancel)?;c.flush();
    if c.title.is_empty()&&let Some(t)=html.children().find(|n|n.has_tag_name("head")).and_then(|h|h.children().find(|n|n.has_tag_name("title"))){c.title=label(t)}
    Ok(c)
}
pub(super) struct Builder {source:String,blocks:Vec<Block>,pub limited:bool,pub chapters:usize}
impl Builder {
    pub fn new()->Self{Self{source:String::new(),blocks:Vec::new(),limited:false,chapters:0}}
    pub fn full(&self)->bool{self.source.len()+512>DOC_TEXT||self.blocks.len()+3>=BLOCKS}
    fn add(&mut self,text:&str,kind:BlockKind,anchor:Option<String>){
        let start=self.source.len();self.source.push_str(text);let range=start..self.source.len();self.source.push('\n');
        self.blocks.push(Block{range:range.clone(),kind,spans:vec![Span{range,text:Arc::from(text),kind:SpanKind::Text,style:InlineStyle::default()}],quote_depth:0,indent:0,anchor});
    }
    pub fn title(&mut self,text:&str){self.add(text,BlockKind::Heading(1),Some("book".into()))}
    pub fn append(&mut self,c:Chapter,position:usize){
        if self.full(){self.limited=true;return}
        let title=if c.title.is_empty(){format!("§ {position}")}else{c.title};
        self.add(&title,BlockKind::Heading(2),Some(format!("chapter-{position}")));
        self.chapters+=1;let mut cut=c.limited;
        for line in c.lines{
            let capacity=DOC_TEXT.saturating_sub(self.source.len()+2);
            if self.blocks.len()+2>=BLOCKS||capacity==0{cut=true;break}
            if line.len()>capacity{
                let mut end=capacity;while !line.is_char_boundary(end){end-=1}
                if end>0{self.add(&line[..end],BlockKind::Paragraph,None)}cut=true;break
            }
            self.add(&line,BlockKind::Paragraph,None);
        }
        if cut{self.limited=true;self.add("…",BlockKind::Paragraph,None);}
    }
    pub fn finish(mut self)->Document{
        if self.limited {self.add("…",BlockKind::Paragraph,None)}
        Document{source:self.source.into(),blocks:self.blocks,images:vec![],source_truncated:self.limited,render_truncated:self.limited}
    }
}
