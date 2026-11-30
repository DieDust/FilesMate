// Literal filename grammar mirrored by ProductFilenameQuery on static and live endpoints.
// No path/regex fallback and no independent per-word result pages.
pub(super) fn check(input: &str) -> Result<(), String> {
    fn sep(c: char) -> bool { matches!(c,' '|'\t'|'\u{3000}') }
    let error=||"文件名搜索支持空格分词、英文双引号短语和 ext:pdf；不支持此语法".to_string();
    if input.len()>256{return Err("查询超过 256 个 UTF-8 字节".into())}
    let mut chars=input.chars().peekable();
    let mut terms=0;let mut ext=false;
    while let Some(&c)=chars.peek(){
        if sep(c){chars.next();continue}
        let quote=c=='"';if quote{chars.next();}
        let mut word=String::new();
        while let Some(&c)=chars.peek(){if (quote&&c=='"')||(!quote&&sep(c)){break}word.push(c);chars.next();}
        if quote&&(chars.next()!=Some('"')||chars.peek().is_some_and(|c|!sep(*c))){return Err("双引号短语必须闭合，词与词之间用空格分开".into())}
        if !quote&&word.get(..4).is_some_and(|s|s.eq_ignore_ascii_case("ext:")){
            let val=&word[4..];if ext||val.is_empty()||val.len()>16||!val.bytes().all(|v|v.is_ascii_alphanumeric()){return Err("扩展名格式为 ext:pdf，每次查询限一个扩展名".into())}ext=true;continue
        }
        if word.trim().is_empty()||word.chars().any(|c|c.is_control()||"|:*?\\/<>\"!^$`~()[]{}=".contains(c))||(!quote&&(word.starts_with('-')||["AND","OR","NOT"].iter().any(|s|word.eq_ignore_ascii_case(s)))){return Err(error())}
        terms+=1;if terms>8{return Err("最多支持 8 个文件名关键词".into())}
    }
    if terms==0&&!ext{return Err("请输入文件名关键词或扩展名".into())}Ok(())
}
#[cfg(test)]mod tests{use super::*;#[test]fn bounded_filename_syntax(){for q in ["历史 2025","年度 报告","\"年度 报告\" ext:pdf","ext:PDF","历史　2025","2025\t历史"]{assert!(check(q).is_ok(),"{q}");}for q in ["","历史 OR 2025","size:4","ext:","foo*","\"未完","foo ext:pdf ext:txt","a b c d e f g h i","abc/xyz"]{assert!(check(q).is_err(),"{q}");}}}
