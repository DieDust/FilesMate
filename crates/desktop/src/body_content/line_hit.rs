//! The worker receives the entire already-indexed document; the UI gets one bounded line.
use std::{borrow::Cow, ops::Range};
#[derive(Debug, Clone)]
pub(crate) struct Excerpt {
    pub text: String,
    pub ranges: Vec<Range<usize>>,
}
pub(super) struct LineHit {
    pub following: Vec<Excerpt>,
    pub text: String,
    pub ranges: Vec<Range<usize>>,
    pub additional: usize,
}
fn safe(c:char)->char {
    if c.is_control() || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {' '}else{c}
}
pub(super) fn summarize(text:&str, term:&str)->Option<LineHit> {
    if term.is_empty() || term.chars().any(|c|safe(c)!=c){return None}
    // ASCII folding is length-preserving, matching the Body64 literal filter exactly.
    let fold = term.bytes().any(|byte| byte.is_ascii_alphabetic());
    let lower = if fold { Cow::Owned(text.to_ascii_lowercase()) } else { Cow::Borrowed(text) };
    let needle = term.to_ascii_lowercase();
    if !lower.contains(&needle) { return None; }
    let mut result:Option<LineHit>=None;let mut offset=0;
    // A CRLF pair contributes an empty segment; never a second matching line.
    for segment in text.split_inclusive(['\r','\n']) {
        let line=segment.trim_end_matches(['\r','\n']);
        let range=offset..offset+line.len();offset+=segment.len();
        let Some(hit)=lower[range].find(&needle) else{continue};
        if let Some(previous)=&mut result {
            previous.additional+=1;
            if previous.following.len()==9 {continue;}
        }
        let end=hit+needle.len();
        let left=line[..hit].char_indices().rev().nth(11).map_or(0,|(i,_)|i);
        let right=line[end..].char_indices().nth(56).map_or(line.len(),|(i,_)|end+i);
        let mut excerpt=String::new();
        if left>0{excerpt.push('…')}
        let raw=&line[left..right];
        let mut offsets=Vec::new();
        for (i,c) in raw.char_indices(){offsets.push((i,excerpt.len()));excerpt.push(safe(c));}
        offsets.push((raw.len(),excerpt.len()));
        let shown=|i:usize|offsets[offsets.binary_search_by_key(&i,|p|p.0).expect("UTF-8 match boundary")].1;
        let matched = if fold { Cow::Owned(raw.to_ascii_lowercase()) } else { Cow::Borrowed(raw) };
        let marks=matched.match_indices(&needle)
            .map(|(i,s)|shown(i)..shown(i+s.len())).collect();
        if right<line.len(){excerpt.push('…')}
        if let Some(previous)=&mut result {
            previous.following.push(Excerpt{text:excerpt,ranges:marks});
        } else {
            result=Some(LineHit{text:excerpt,ranges:marks,additional:0,following:Vec::new()});
        }
    }result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn counts_distinct_lines_not_occurrences() {
        let h=summarize("前言\r\n📚册子、册子。\r\n旁白\n另一本册子\r册子结尾","册子").unwrap();
        assert_eq!(h.additional,2);assert_eq!(h.text,"📚册子、册子。");
        assert_eq!(h.ranges.iter().map(|r|&h.text[r.clone()]).collect::<Vec<_>>(),["册子","册子"]);
        assert_eq!(summarize("AB ab Ab\r\nNONE","ab").unwrap().additional,0);
    }
    #[test] fn scans_beyond_original_sql_snippet_and_keeps_one_bounded_line() {
        let t=format!("{}测试{}\r\n{}\r\n末尾测试","甲".repeat(400),"乙".repeat(450),"丙".repeat(900));
        let h=summarize(&t,"测试").unwrap();assert_eq!(h.additional,1);assert!(h.text.starts_with('…')&&h.text.ends_with('…'));
        assert!(h.text.chars().count()<80);assert_eq!(&h.text[h.ranges[0].clone()],"测试");
    }
    #[test] fn normalizing_a_tab_does_not_manufacture_phrase_evidence(){
        let h=summarize("a\tb；正文 a b","a b").unwrap();
        assert_eq!(h.ranges.len(),1);assert_eq!(h.ranges[0].start,h.text.rfind("a b").unwrap());
    }
    #[test] fn retains_at_most_ten_distinct_real_lines_and_counts_the_rest() {
        let text=(0..17).map(|n|format!("{n} 🧪甲珀岑乙 珀岑")).collect::<Vec<_>>().join("\r\n");
        let h=summarize(&text,"珀岑").unwrap();
        assert_eq!(h.additional,16);assert_eq!(h.following.len(),9);
        for (i,line) in h.following.iter().enumerate() {
            assert!(line.text.starts_with(&(i+1).to_string()));
            assert_eq!(line.ranges.iter().map(|r|&line.text[r.clone()]).collect::<Vec<_>>(),["珀岑","珀岑"]);
        }
    }
    #[test] fn literal_ellipsis_and_sanitized_offsets_are_real() {
        let h=summarize(&format!("{}\u{202e}….a后","字".repeat(100)),"…").unwrap();
        assert!(h.text.starts_with('…'));assert_eq!(h.ranges.len(),1);assert!(h.ranges[0].start>0);
        assert_eq!(&h.text[h.ranges[0].clone()],"…");assert!(!h.text.contains('\u{202e}'));
        assert!(summarize("正文","").is_none());assert!(summarize("册\n子","册子").is_none());
    }
}
