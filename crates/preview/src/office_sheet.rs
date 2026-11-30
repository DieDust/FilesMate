//! Coordinate-preserving, inert worksheet summary. No formula or format evaluation.
use super::*;
const LAST_ROW:u32=1_048_576;
const LAST_COLUMN:u32=16_384;

fn address(s:&str)->io::Result<(u32,u32)>{
    let n=s.bytes().take_while(|b|b.is_ascii_uppercase()).count();
    if n==0||n>3||n==s.len(){return Err(invalid("Invalid worksheet cell reference"));}
    let mut column=0u32;
    for b in s[..n].bytes(){column=column*26+u32::from(b-b'A'+1);}
    let row=s[n..].parse::<u32>().map_err(|_|invalid("Invalid worksheet row"))?;
    if !(1..=LAST_ROW).contains(&row)||!(1..=LAST_COLUMN).contains(&column){return Err(invalid("Worksheet reference out of bounds"));}
    Ok((row,column))
}
fn column_name(mut n:u32)->String{
    let mut name=Vec::new();while n>0{n-=1;name.push(b'A'+(n%26)as u8);n/=26;}
    name.reverse();String::from_utf8(name).expect("ASCII column")
}
fn cell(row:u32,column:u32)->String{format!("{}{row}",column_name(column))}
fn area(s:&str)->io::Result<((u32,u32),(u32,u32))>{
    let (a,b)=s.split_once(':').unwrap_or((s,s));let a=address(a)?;let b=address(b)?;
    if a.0>b.0||a.1>b.1{return Err(invalid("Reversed worksheet range"));}Ok((a,b))
}
fn missing(out:&mut Output,row:u32,from:u32,to:u32){
    if from>to{return;}
    let range=if from==to{cell(row,from)}else{format!("{}:{}",cell(row,from),cell(row,to))};
    out.push(&format!(" │ {range} = （未保存值）"));
}

pub(super)fn render(xml:&str,strings:&[String],out:&mut Output,cancel:&Cancel)->io::Result<()>{
    let mut declared=None;let mut last_column=0;let mut merged=Vec::new();
    // Two bounded passes keep merge metadata before the values. Both parse the
    // whole limited XML so a truncated display never turns malformed XML into success.
    tokens(xml,cancel,|token|{
        if let Token::Start(n,a)=token {match local(n){
            "dimension"=>if let Some(r)=attribute(a,"ref"){let bounds=area(r)?;declared=Some((r.to_owned(),bounds));last_column=last_column.max(bounds.1.1);},
            "mergeCell"=>{
                if merged.len()>=2048{return Err(invalid("Worksheet merge budget exceeded"));}
                let r=attribute(a,"ref").ok_or_else(||invalid("Missing merge range"))?;let bounds=area(r)?;
                last_column=last_column.max(bounds.1.1);merged.push(r.to_owned());
            },
            "c"=>if let Some(r)=attribute(a,"r"){last_column=last_column.max(address(r)?.1);},
            _=>{}
        }}Ok(())
    })?;
    out.push("只读工作表摘要；坐标区分各单元格，缺失值不推断；公式仅显示缓存，不重算。\n");
    if let Some((ref name,_))=declared{out.push(&format!("声明范围：{name}\n"));}
    for r in merged {out.push(&format!("合并范围：{r}（仅标注，保留各坐标已保存值，不复制左上角）\n"));}
    let mut row=0;let mut previous_row=0;let mut previous_column=0;let mut current_column=0;
    let mut in_row=false;let mut in_cell=false;let mut value=String::new();let mut kind=String::new();
    let mut style=None;let mut capture=false;let mut formula=false;
    tokens(xml,cancel,|token|{
        match token {
            Token::Start(n,a)if local(n)=="row"=>{
                if in_row{return Err(invalid("Nested worksheet row"));}
                row=match attribute(a,"r"){Some(r)=>r.parse().map_err(|_|invalid("Invalid worksheet row"))?,None=>previous_row+1};
                if row<=previous_row||row>LAST_ROW{return Err(invalid("Unordered worksheet row"));}
                if row>previous_row+1{out.push(&format!("第 {}:{} 行：未保存单元格\n",previous_row+1,row-1));}
                in_row=true;previous_column=0;out.push(&format!("行 {row}"));
            },
            Token::Start(n,a)if local(n)=="c"=>{
                if !in_row||in_cell{return Err(invalid("Worksheet cell outside row or nested cell"));}
                current_column=if let Some(r)=attribute(a,"r"){
                    let (r,c)=address(r)?;if r!=row{return Err(invalid("Worksheet cell/row mismatch"));}c
                }else{previous_column+1};
                if current_column<=previous_column||current_column>LAST_COLUMN{return Err(invalid("Duplicate or unordered worksheet cell"));}
                missing(out,row,previous_column+1,current_column-1);
                kind=attribute(a,"t").unwrap_or("n").into();style=attribute(a,"s").map(str::to_owned);
                if let Some(s)=style.as_ref(){s.parse::<u32>().map_err(|_|invalid("Invalid worksheet style index"))?;}
                value.clear();capture=false;formula=false;in_cell=true;
            },
            Token::Start(n,_)if in_cell&&local(n)=="f"=>{formula=true;capture=false;},
            Token::Start(n,_)if in_cell&&matches!(local(n),"v"|"t")=>capture=true,
            Token::End(n)if matches!(local(n),"v"|"t")=>capture=false,
            Token::Text(s)if in_cell&&capture=>value.push_str(&s),
            Token::End(n)if local(n)=="c"=>{
                if !in_cell{return Err(invalid("Worksheet cell close without cell"));}
                let resolved=if kind=="s"{
                    let index=value.parse::<usize>().map_err(|_|invalid("Invalid shared string index"))?;
                    strings.get(index).ok_or_else(||invalid("Shared string index out of range"))?.as_str()
                }else{&value};
                out.push(&format!(" │ {} = ",cell(row,current_column)));
                if resolved.is_empty(){out.push(if formula{"（无缓存值；公式不计算）"}else{"（空值）"});}
                else{out.push(&format!("{resolved:?}"));}
                if formula&&!resolved.is_empty(){out.push("〔公式缓存值，不重算〕");}
                match kind.as_str(){"d"=>out.push("〔ISO 日期原值〕"),"n" if !resolved.is_empty()=>out.push("〔原始数值〕"),"b"=>out.push("〔布尔原值〕"),"e"=>out.push("〔已保存错误值〕"),_=>{}}
                if let Some(s)=style.as_ref(){out.push(&format!("〔样式 {s}：未套用日期/数值显示格式〕"));}
                previous_column=current_column;in_cell=false;capture=false;
            },
            Token::End(n)if local(n)=="row"=>{
                if !in_row||in_cell{return Err(invalid("Incomplete worksheet row"));}
                missing(out,row,previous_column+1,last_column);
                if previous_column==0&&last_column==0{out.push(" │ （未保存单元格）");}
                out.push("\n");previous_row=row;in_row=false;
            },_=>{}
        }Ok(())
    })?;
    if let Some((_,(_,end)))=declared {if previous_row<end.0{out.push(&format!("第 {}:{} 行：未保存单元格\n",previous_row+1,end.0));}}
    if previous_row==0&&declared.is_none(){out.push("（未保存单元格）\n");}
    Ok(())
}

#[cfg(test)]mod tests{
 use super::*;
 fn summary(xml:&str)->io::Result<String>{let mut out=Output{text:String::new(),truncated:false};render(xml,&["中文共享值".into()],&mut out,&Cancel::default())?;Ok(out.text)}
 #[test]fn preserves_coordinates_gaps_empty_cells_and_merges(){
  let s=summary(r#"<worksheet><dimension ref="A1:D4"/><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1"/><c r="D1"><v>12.50</v></c></row><row r="3"/></sheetData><mergeCells><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#).unwrap();
  for expected in ["A1 = \"中文共享值\"","B1 = （未保存值）","C1 = （空值）","D1 = \"12.50\"","第 2:2 行","第 4:4 行","合并范围：A1:B1"]{assert!(s.contains(expected),"{expected}: {s}");}assert!(!s.contains('\t'));
 }
 #[test]fn preserves_formula_cache_and_raw_date_values_without_evaluation(){
  let s=summary(r#"<row><c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>NOW()</f></c><c r="C1" s="14"><v>45986</v></c><c r="D1" t="d"><v>2026-10-21</v></c></row>"#).unwrap();
  assert!(s.contains("A1 = \"2\"〔公式缓存值，不重算〕"));assert!(s.contains("B1 = （无缓存值；公式不计算）"));assert!(s.contains("45986")&&s.contains("样式 14"));assert!(s.contains("ISO 日期原值"));assert!(!s.contains("NOW()"));
 }
 #[test]fn quotes_embedded_delimiters_newlines_and_literal_formula_strings(){let s=summary("<row><c t=\"inlineStr\"><is><t>=HYPERLINK(&quot;https://example.invalid&quot;) │ 行&#10;二</t></is></c></row>").unwrap();assert!(s.contains("\\n"));assert!(s.contains("=HYPERLINK"));assert!(!s.contains('\t'));}
 #[test]fn rejects_invalid_or_duplicate_coordinates(){for xml in ["<row><c r=\"A2\"/></row>","<row><c r=\"XFE1\"/></row>","<row><c r=\"A1\"/><c r=\"A1\"/></row>","<worksheet><mergeCell ref=\"B1:A1\"/></worksheet>","<c r=\"A1\"/>"]{assert!(summary(xml).is_err(),"{xml}");}}
 #[test]fn sparse_maximum_range_remains_compact(){let s=summary("<worksheet><dimension ref=\"A1:XFD1048576\"/><row><c r=\"A1\"><v>1</v></c></row></worksheet>").unwrap();assert!(s.len()<1000);assert!(s.contains("B1:XFD1")&&s.contains("1048576"));}
}
