//! Character boundaries are always byte offsets into the original displayed name/line.
use std::{borrow::Cow, cell::RefCell, ops::Range};
use fm_contracts::ViewOptions;
use fm_query::syntax::{Expr, Field, Flags, Term};

fn folded_ascii(s: &str) -> Cow<'_, str> {
    if s.bytes().any(|b| b.is_ascii_uppercase()) { Cow::Owned(s.to_ascii_lowercase()) } else { Cow::Borrowed(s) }
}
pub(crate) fn literal_ascii(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {return vec![]}
    let text = folded_ascii(text);
    let needle = folded_ascii(needle);
    text.match_indices(needle.as_ref()).map(|(i,s)| i..i+s.len()).collect()
}
fn literal_name(text: &str, term: &str, case: bool) -> Vec<Range<usize>> {
    if term.is_empty() {return vec![]}
    if case {return text.match_indices(term).map(|(i,s)|i..i+s.len()).collect();}
    if term.chars().chain(text.chars()).all(|c|c.is_ascii() || c.to_lowercase().eq(std::iter::once(c))) {
        return literal_ascii(text,term);
    }
    // Never index the original text with offsets from a differently sized lowercase string.
    let fold = |ch:char| match ch { 'K' => "K".into(), 'ς' => "σ".into(), _ => ch.to_lowercase().collect::<String>() };
    let mut hay = String::new();
    let mut offsets = Vec::new();
    for (source,ch) in text.char_indices() { offsets.push((hay.len(),source)); hay.push_str(&fold(ch)); }
    offsets.push((hay.len(),text.len()));
    let term:String = term.chars().map(fold).collect();
    let original = |i:usize| offsets.binary_search_by_key(&i,|p|p.0).ok().map(|p|offsets[p].1);
    hay.match_indices(&term).filter_map(|(i,s)|Some(original(i)?..original(i+s.len())?)).collect()
}
fn collect(expr:&Expr, negated:bool, out:&mut Vec<String>) {
    match expr {
        Expr::And(a,b)|Expr::Or(a,b)=>{collect(a,negated,out);collect(b,negated,out);}
        Expr::Not(a)=>collect(a,!negated,out),
        Expr::Term(Term::Text{field:Field::Name|Field::Path, value, wildcard:false,..}) if !negated && !value.is_empty()=>out.push(value.clone()),
        _=>{}
    }
}
// One bounded UI-thread plan for successive visible rows. Never compile a regex per filename
// or read a directory/document at paint time. Nonliteral/metadata clauses don't invent text.
thread_local! { static PLAN: RefCell<Option<(String,bool,bool,Vec<String>)>> = const {RefCell::new(None)}; }
pub(crate) fn filename(name:&str,options:&ViewOptions) -> Vec<Range<usize>> {
    let Some(q)=options.query.as_deref().filter(|q|!q.trim().is_empty() && !options.query_regex) else{return vec![]};
    PLAN.with_borrow_mut(|last|{
        if !last.as_ref().is_some_and(|p|p.0==q && p.1==options.query_extended && p.2==options.query_path){
            let mut terms=Vec::new();
            // Keep source spelling; the painter handles case comparison while preserving offsets.
            if let Ok(tree)=fm_query::syntax::parse_with(q,Flags{match_case:true,match_path:options.query_path,
                    extended:options.query_extended,regex:false}){collect(&tree,false,&mut terms);}
            *last=Some((q.into(),options.query_extended,options.query_path,terms));
        }
        let mut hits:Vec<_>=last.as_ref().unwrap().3.iter().flat_map(|q|literal_name(name,q,options.query_case)).collect();
        hits.sort_unstable_by_key(|r|r.start);
        let mut merged:Vec<Range<usize>>=Vec::with_capacity(hits.len());
        for r in hits { if let Some(t)=merged.last_mut().filter(|t|r.start<t.end){t.end=t.end.max(r.end)}else{merged.push(r)} }
        merged
    })
}
/// Map only surviving source bytes. A synthetic ellipsis is never search evidence.
pub(crate) fn project(ranges:&[Range<usize>], pieces:&[(Range<usize>,usize)]) -> Vec<Range<usize>> {
    let mut out=Vec::new();
    for (src,dst) in pieces {
        for r in ranges {let a=src.start.max(r.start);let b=src.end.min(r.end);
            if a<b {out.push(dst+(a-src.start)..dst+(b-src.start))}
        }
    }out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn original_cjk_positions_and_case() {
        let name="📚册子-第二册子.TXT";
        let q=ViewOptions{query:Some("册子".into()),..Default::default()};
        assert_eq!(filename(name,&q),vec![4..10,17..23]);
        assert_eq!(literal_name("İ-测","测",false),vec![3..6]);
        assert_eq!(literal_name("📚ÉTÉ", "été", false),vec![4..9]);
        assert!(literal_name("Test", "test", true).is_empty());
    }
    #[test] fn elision_and_status_are_not_hits() {
        let h=vec![1..8,10..12];
        assert_eq!(project(&h,&[(0..3,0),(7..11,6)]),vec![1..3,6..7,9..10]);
        assert_eq!(project(&[3..7],&[(0..3,0),(7..11,6)]),Vec::<Range<usize>>::new());
        let q=ViewOptions{query:Some("测试".into()),..Default::default()};
        assert!(filename("独有内容.docx",&q).is_empty());
    }
    #[test] fn excluded_and_metadata_terms_never_color_a_name() {
        let q=ViewOptions{query:Some("册子 !草稿 ext:txt".into()),..Default::default()};
        let s="册子草稿.txt";
        assert_eq!(filename(s,&q).iter().map(|r|&s[r.clone()]).collect::<Vec<_>>(),vec!["册子"]);
    }
}
