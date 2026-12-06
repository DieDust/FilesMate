//! Pure boundaries used by the actual reader, not test-only UI substitutes.
pub(crate) fn is_markdown(path: &std::path::Path) -> bool {
    path.extension().and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md")
            || extension.eq_ignore_ascii_case("markdown") || extension.eq_ignore_ascii_case("mdown"))
}

/// A Markdown document may consist of a single fenced or indented code block.
/// Its block shape must not hide the rendered/source controls in either host.
pub(crate) fn is_standalone_code(path: &std::path::Path, single_code_block: bool) -> bool {
    single_code_block && !is_markdown(path)
}

#[cfg(test)]
mod document_kind_tests {
    use super::is_standalone_code;
    use std::path::Path;

    #[test]
    fn a_single_code_block_keeps_markdown_modes() {
        for name in ["only-fence.md", "only-indent.markdown", "empty-fence.md"] {
            assert!(!is_standalone_code(Path::new(name), true), "{name}");
        }
    }
    #[test]
    fn markdown_extensions_are_case_insensitive_in_both_hosts() {
        for name in ["README.MD", "Readme.MarkDown", "nested.md/notes.mD", "notes.MDOWn"] {
            assert!(!is_standalone_code(Path::new(name), true), "{name}");
        }
    }
    #[test]
    fn existing_plain_text_json_and_code_readers_are_preserved() {
        for name in ["a.txt", "a.log", "a.json", "a.jsonc", "a.rs", "a.py", "a.ps1", "a.xlsx"] {
            assert!(is_standalone_code(Path::new(name), true), "{name}");
        }
    }
    #[test]
    fn a_non_code_document_never_becomes_standalone() {
        for name in ["a.md", "a.markdown", "a.rs", "a.txt", "a.json", "no-extension"] {
            assert!(!is_standalone_code(Path::new(name), false), "{name}");
        }
    }
    #[test]
    fn only_the_final_extension_changes_the_existing_classification() {
        for name in ["a.md.rs", "a.markdown.txt", "folder.md/a.py", "no-extension"] {
            assert!(is_standalone_code(Path::new(name), true), "{name}");
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Line {
    start: u32,
    end: u32,
}

impl Line {
    pub(crate) fn start(self) -> usize { self.start as usize }
    pub(crate) fn text(self, source: &str) -> &str { &source[self.start()..self.end as usize] }
}

pub(crate) fn lines(source: &str) -> Vec<Line> {
    // Keep individual GPUI text runs bounded even for minified, one-line files.
    // Native selection and search still use the original UTF-8 byte positions.
    const RUN_BYTES: usize = 8192;
    let mut rows = Vec::new();
    let mut offset = 0;
    for raw in source.split_inclusive('\n') {
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        let mut start = 0;
        loop {
            let mut end = (start + RUN_BYTES).min(trimmed.len());
            while !trimmed.is_char_boundary(end) { end -= 1; }
            rows.push(Line { start: (offset + start) as u32, end: (offset + end) as u32 });
            if end == trimmed.len() { break; }
            start = end;
        }
        offset += raw.len();
    }
    if rows.is_empty() { rows.push(Line { start: 0, end: 0 }); }
    rows
}
pub(crate) fn offset(value:f64,maximum:f32,wrap:bool)->Option<f32> {
    if wrap||!value.is_finite()||!maximum.is_finite(){return None;}
    Some(-(value as f32).clamp(0.,maximum.max(0.)))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum WheelAxis { Horizontal, Vertical }
pub(crate) fn wheel_axis(dx:f32,dy:f32,shift:bool)->Option<WheelAxis>{
 if !dx.is_finite()||!dy.is_finite()||(dx==0.&&dy==0.){return None;}
 if shift&&dy!=0.||dx.abs()>dy.abs(){Some(WheelAxis::Horizontal)}else{Some(WheelAxis::Vertical)}
}
pub(crate) fn selected_range(source:&str,anchor:usize,focus:usize)->Option<std::ops::Range<usize>>{
 let start=clamp_byte(source,anchor.min(focus));let end=clamp_byte(source,anchor.max(focus));
 (start<end).then_some(start..end)
}
pub(crate) fn selected_text(source:&str,anchor:usize,focus:usize)->Option<&str>{
 let range=selected_range(source,anchor,focus)?;source.get(range)
}
pub(crate) fn estimated_width(line:&str,font_size:f32)->f32{
 let unit=if font_size.is_finite(){font_size.max(0.)}else{0.};
 let columns=line.chars().map(|c|if c=='\t'{4.}else if c.is_ascii(){0.60}else{1.0}).sum::<f32>();columns*unit
}
pub(crate) fn clamp_byte(source:&str,index:usize)->usize{
 let mut index=index.min(source.len());while !source.is_char_boundary(index){index-=1;}index
}
pub(crate) fn http_links(line:&str)->Vec<std::ops::Range<usize>>{
 let mut links=Vec::new();let mut cursor=0;
 while cursor<line.len(){
  let bytes=line.as_bytes();
  let Some(start)=(cursor..bytes.len()).find(|&at|{
   (bytes.get(at..at+7).is_some_and(|s|s.eq_ignore_ascii_case(b"http://")))
    ||(bytes.get(at..at+8).is_some_and(|s|s.eq_ignore_ascii_case(b"https://")))
  })else{break;};
  if start>0&&line[..start].chars().next_back().is_some_and(|c|c.is_ascii_alphanumeric()||matches!(c,'_'|'.'|':')){
   cursor=start+1;continue;
  }
  let scheme_end=start+if line[start..].get(..8).is_some_and(|s|s.eq_ignore_ascii_case("https://")){8}else{7};
  let mut end=scheme_end;
  for (relative,c) in line[scheme_end..].char_indices(){
   if c.is_whitespace()||c.is_control()||matches!(c,'<'|'>'|'"'|'\''){break;}
   end=scheme_end+relative+c.len_utf8();
  }
  while end>scheme_end{
   let Some(c)=line[..end].chars().next_back()else{break;};
   let unbalanced=match c{
    ')'=>line[start..end].chars().filter(|x|*x=='(').count()<line[start..end].chars().filter(|x|*x==')').count(),
    ']'=>line[start..end].chars().filter(|x|*x=='[').count()<line[start..end].chars().filter(|x|*x==']').count(),
    '}'=>line[start..end].chars().filter(|x|*x=='{').count()<line[start..end].chars().filter(|x|*x=='}').count(),
    _=>false,
   };
   if unbalanced||matches!(c,'.'|','|';'|':'|'!'|'?'){end-=c.len_utf8();}else{break;}
  }
  if end>scheme_end&&safe_http_url(&line[start..end]){links.push(start..end);cursor=end;}else{cursor=scheme_end;}
 }
 links
}
pub(crate) fn safe_http_url(value:&str)->bool{
 if value.len()>2048||value.chars().any(|c|c.is_whitespace()||c.is_control()||c=='\\'){return false;}
 let Some((scheme,rest))=value.split_once("://")else{return false;};
 if !(scheme.eq_ignore_ascii_case("http")||scheme.eq_ignore_ascii_case("https")){return false;}
 let authority=rest.split(['/' ,'?','#']).next().unwrap_or("");
 if authority.is_empty()||authority.contains('@'){return false;}
 let valid_port=|port:&str|port.is_empty()||port.parse::<u16>().is_ok_and(|p|p>0);
 if let Some(ipv6)=authority.strip_prefix('['){
  let Some((host,suffix))=ipv6.split_once(']')else{return false;};
  if host.is_empty()||!host.contains(':')||!host.chars().all(|c|c.is_ascii_hexdigit()||matches!(c,':'|'.')){return false;}
  return suffix.is_empty()||(suffix.starts_with(':')&&valid_port(&suffix[1..]));
 }
 let (host,port)=match authority.rsplit_once(':'){
  Some((host,port))if !host.contains(':')=>(host,port),
  Some(_)=>return false,
  None=>(authority,""),
 };
 if host.is_empty()||!valid_port(port){return false;}
 let labels=host.strip_suffix('.').unwrap_or(host).split('.');
 labels.into_iter().all(|label|!label.is_empty()&&label.len()<=63
  &&!label.starts_with('-')&&!label.ends_with('-')
  &&label.chars().all(|c|c.is_alphanumeric()||c=='-'))
}
/// The `.url` file format is an INI section; only the explicit URL key in an
/// `[InternetShortcut]` section becomes an actionable range. Source stays intact.
pub(crate) fn internet_shortcut_url(source:&str)->Option<std::ops::Range<usize>>{
 let mut in_shortcut=false;let mut offset=0usize;
 for raw in source.split_inclusive('\n'){
  let line=raw.trim_end_matches(['\r','\n']);let trimmed=line.trim();
  if trimmed.starts_with('[')&&trimmed.ends_with(']')&&trimmed.len()>=2{
   in_shortcut=trimmed[1..trimmed.len()-1].trim().eq_ignore_ascii_case("InternetShortcut");
  }else if in_shortcut{
   if let Some((key,value))=line.split_once('='){
    if key.trim().eq_ignore_ascii_case("URL"){
     let leading=value.len()-value.trim_start().len();let url=value.trim();
     if safe_http_url(url){let start=offset+key.len()+1+leading;return Some(start..start+url.len());}
     return None;
    }
   }
  }
  offset+=raw.len();
 }
 None
}
pub(crate) fn line_height_prefix(widths:&[f32],wrap_width:f32,line_height:f32,wrap:bool)->Vec<f32>{
 let wrap_width=if wrap_width.is_finite(){wrap_width.max(1.)}else{1.};
 let line_height=if line_height.is_finite(){line_height.max(1.)}else{1.};
 let mut prefix=Vec::with_capacity(widths.len()+1);prefix.push(0.);
 for width in widths{
  let rows=if wrap&&width.is_finite(){(width.max(0.)/wrap_width).ceil().max(1.)}else{1.};
  prefix.push(prefix.last().copied().unwrap_or(0.)+rows*line_height);
 }
 prefix
}
pub(crate) fn visible_rows(prefix:&[f32],offset:f32,viewport:f32,overscan:usize)->std::ops::Range<usize>{
 let count=prefix.len().saturating_sub(1);if count==0{return 0..0;}
 let total=prefix.last().copied().unwrap_or(0.).max(0.);
 let offset=if offset.is_finite(){offset.clamp(0.,total)}else{0.};
 let viewport=if viewport.is_finite(){viewport.max(0.)}else{0.};
 let start=prefix.partition_point(|edge|*edge<=offset).saturating_sub(1).min(count);
 let mut end=prefix.partition_point(|edge|*edge<offset+viewport).min(count);
 if end<=start{end=(start+1).min(count);}
 start.saturating_sub(overscan)..(end+overscan).min(count)
}
#[cfg(test)]mod tests {
 use super::*;
 fn row_data(source: &str) -> Vec<(&str, usize)> {
     lines(source).into_iter().map(|line| (line.text(source), line.start())).collect()
 }
 #[test]fn utf8_offsets_are_bytes_not_characters(){assert_eq!(row_data("\u{4e2d}\u{6587}\nEND"),vec![("\u{4e2d}\u{6587}",0),("END",7)]);}
 #[test]fn crlf_blank_and_last_line_stay_logical(){assert_eq!(row_data("a\r\n\r\nb"),vec![("a",0),("",3),("b",5)]);}
 #[test]fn empty_and_terminated_sources_have_no_invented_extra_line(){assert_eq!(lines("").len(),1);assert_eq!(lines("a\n").len(),1);}
 #[test]fn all_bounded_lines_retained(){let s="x\n".repeat(32768);let lines=lines(&s);assert_eq!(lines.len(),32768);assert_eq!(lines.last().unwrap().start(),65534);}
 #[test]fn long_cjk_line_is_not_truncated() {
     let source = "甲😀乙".repeat(20_000);
     let rows = lines(&source);
     assert!(rows.len() > 1);
     let reassembled: String = rows.into_iter().map(|line| line.text(&source)).collect();
     assert_eq!(reassembled, source);
 }
 #[test]fn wrapping_rejects_stale_horizontal_actions(){assert_eq!(offset(40.,200.,true),None);}
 #[test]fn nonfinite_input_is_rejected(){for x in [f64::NAN,f64::INFINITY,f64::NEG_INFINITY]{assert_eq!(offset(x,200.,false),None);}}
 #[test]fn real_maximum_clamps_both_ends(){assert_eq!(offset(-10.,200.,false),Some(-0.));assert_eq!(offset(300.,200.,false),Some(-200.));assert_eq!(offset(40.,200.,false),Some(-40.));}
 #[test]fn read_only_selection_copies_unicode_without_splitting_utf8(){let source="A中文😀Z";assert_eq!(selected_text(source,1,11),Some("中文😀"));assert_eq!(selected_text(source,2,4),Some("中"));assert_eq!(selected_text(source,4,4),None);}
 #[test]fn only_safe_absolute_http_schemes_are_linkable(){for url in ["http://example.com/a?q=1","HTTPS://例子.测试/path","https://[2001:db8::1]:443/x"]{assert!(safe_http_url(url),"{url}");}for url in ["javascript:alert(1)","file:///C:/secret","data:text/plain,x","https://user@example.com","https://example.com:bad","https://example.com/a b","https://","https://[::1"]{assert!(!safe_http_url(url),"{url}");}}
 #[test]fn links_ignore_embedded_tokens_and_trim_sentence_punctuation(){assert_eq!(http_links("Open https://example.com/a(b). and http://example.net/x, ok"),vec![5..29,35..55]);assert!(http_links("xhttps://example.com javascript:http://example.com file:///C:/x").is_empty());assert_eq!(http_links("中文 https://example.cn/路径"),vec![7..32]);}
 #[test]fn scrolling_keeps_vertical_and_horizontal_axes_separate(){assert_eq!(wheel_axis(0.,120.,false),Some(WheelAxis::Vertical));assert_eq!(wheel_axis(1.,120.,false),Some(WheelAxis::Vertical));assert_eq!(wheel_axis(120.,1.,false),Some(WheelAxis::Horizontal));assert_eq!(wheel_axis(120.,0.,false),Some(WheelAxis::Horizontal));assert_eq!(wheel_axis(0.,120.,true),Some(WheelAxis::Horizontal));assert_eq!(wheel_axis(0.,0.,false),None);}
 #[test]fn internet_shortcut_links_only_the_safe_url_key_and_preserves_byte_ranges(){let source="[InternetShortcut]\r\nHotKey=Ctrl+Alt+S\r\nURL=https://例子.cn/a?q=1\r\n";let range=internet_shortcut_url(source).unwrap();assert_eq!(&source[range],"https://例子.cn/a?q=1");}
 #[test]fn internet_shortcut_requires_section_key_and_safe_http_scheme(){assert_eq!(internet_shortcut_url("URL=https://example.com\n"),None);assert_eq!(internet_shortcut_url("[Other]\nURL=https://example.com\n"),None);assert_eq!(internet_shortcut_url("[InternetShortcut]\nURL=javascript:alert(1)\n"),None);assert_eq!(internet_shortcut_url("[internETshortcut]\nurl =  https://example.com  \n"),Some(26..45));}
 #[test]fn reversed_cross_line_selection_keeps_utf8_boundaries_and_copy_bytes(){let source="before\n你好 👋 line\nafter";let anchor=source.find("after").unwrap()+2;let focus=source.find("你好").unwrap()+1;let range=selected_range(source,anchor,focus).unwrap();assert!(source.is_char_boundary(range.start)&&source.is_char_boundary(range.end));assert_eq!(&source[range],"你好 👋 line\naf");}
 #[test]fn wrapped_row_prefix_and_visible_window_are_bounded(){let widths=vec![10.;100_000];let prefix=line_height_prefix(&widths,100.,20.,true);assert_eq!(prefix.len(),100_001);let visible=visible_rows(&prefix,2_000_000.,600.,8);assert!(visible.start>=99_900&&visible.end<=100_000);assert!(visible.len()<=48);}
 #[test]fn width_estimate_counts_tabs_and_wide_characters(){assert_eq!(estimated_width("ab",10.),12.);assert_eq!(estimated_width("中",10.),10.);assert_eq!(estimated_width("\t",10.),40.);}
}


pub(crate) fn type_label(path:&std::path::Path,source:bool)->&'static str {
    match path.extension().and_then(|s|s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "xlsx"|"xlsm"|"xltx"|"xltm"=>"工作表摘要",
        "csv"=>if source{"\u{6e90}\u{7801}"}else{"CSV \u{8868}\u{683c}"},
        "txt"|"log"|"json"|"jsonc"=>"",
        "md"|"markdown"=>if source{"Markdown \u{6e90}\u{7801}"}else{"Markdown"}, _=>"\u{4ee3}\u{7801}",
    }
}
#[cfg(test)]mod label_tests {
    use super::*;use std::path::Path;
    #[test]fn plain_text_and_data_files_do_not_add_a_redundant_header_tag(){for ext in ["txt","log","json","jsonc"]{assert_eq!(type_label(Path::new(&format!("a.{ext}")),false),"");}}
    #[test]fn markdown_label_tracks_actual_mode(){assert_eq!(type_label(Path::new("a.md"),true),"Markdown \u{6e90}\u{7801}");assert_eq!(type_label(Path::new("a.markdown"),false),"Markdown");}
    #[test]fn code_stays_code(){for ext in ["py","rs","cmd"]{assert_eq!(type_label(Path::new(&format!("a.{ext}")),false),"\u{4ee3}\u{7801}");}}
}

#[cfg(test)]mod csv_label_revision03_tests {
 use super::type_label;use std::path::Path;
 #[test]fn csv_rendered_label_is_a_table_in_both_extension_cases(){
  for path in ["sample.csv","sample.CSV","sample.CsV"]{assert_eq!(type_label(Path::new(path),false),"CSV \u{8868}\u{683c}");}
 }
 #[test]fn csv_source_mode_is_explicitly_source_not_code(){
  for path in ["sample.csv","sample.CSV"]{assert_eq!(type_label(Path::new(path),true),"\u{6e90}\u{7801}");}
 }
 #[test]fn csv_must_be_the_actual_extension(){
  assert_eq!(type_label(Path::new("sample.csv.rs"),false),"\u{4ee3}\u{7801}");
  assert_eq!(type_label(Path::new("sample.csv.txt"),false),"");
 }
}
