// Exact AST block IDs/source bytes; no title matching or character/ASCII guesses.
use std::{collections::BTreeMap,sync::Arc};
pub(crate) const LIMIT:usize=1024;
pub(crate) struct Landmarks{source:Arc<str>,targets:Vec<(usize,usize)>,generation:u64,frame:u64,lines:BTreeMap<usize,Vec<usize>>,positions:BTreeMap<usize,f32>}
impl Landmarks{
 pub(crate)fn new(source:Arc<str>,targets:&[(usize,usize)])->Self{let targets=targets.iter().copied().take(LIMIT).filter(|(_,byte)|*byte<=source.len()&&source.is_char_boundary(*byte)).collect();Self{source,targets,generation:0,frame:0,lines:BTreeMap::new(),positions:BTreeMap::new()}}
 pub(crate)fn matches(&self,source:&str,targets:&[(usize,usize)])->bool{self.source.as_ref()==source&&self.targets.iter().copied().eq(targets.iter().copied().take(LIMIT).filter(|(_,byte)|*byte<=source.len()&&source.is_char_boundary(*byte)))}
 pub(crate)fn source(&self)->&str{&self.source}
 pub(crate)fn begin(&mut self,generation:u64,starts:&[usize])->u64{if self.generation!=generation{self.lines.clear();for(block,byte)in &self.targets{if let Some(line)=starts.partition_point(|start|*start<=*byte).checked_sub(1){self.lines.entry(line).or_default().push(*block)}}self.generation=generation;}self.positions.clear();self.frame=self.frame.wrapping_add(1);self.frame}
 pub(crate)fn line(&self,line:usize)->Option<&[usize]>{self.lines.get(&line).map(Vec::as_slice)}
 pub(crate)fn record(&mut self,frame:u64,blocks:&[usize],top:f32){if frame!=self.frame||!top.is_finite(){return}for block in blocks{if self.targets.iter().any(|(b,_)|b==block){self.positions.insert(*block,top);}}}
 pub(crate)fn active(&self,top:f32)->Option<usize>{if !top.is_finite(){return None}self.positions.iter().filter(|(_,y)|**y<=top+0.5).max_by(|(a,y),(b,z)|y.total_cmp(z).then(a.cmp(b))).or_else(||self.positions.iter().min_by(|(_,y),(_,z)|y.total_cmp(z))).map(|(block,_)|*block)}
 pub(crate)fn resolve(&self,top:f32,maximum:f32,preferred:Option<usize>)->Option<usize>{if top.is_finite()&&maximum.is_finite()&&maximum>=0. {if let Some(block)=preferred {if self.positions.get(&block).is_some_and(|y|((*y).clamp(0.,maximum)-top).abs()<=1.){return Some(block)}}}self.active(top)}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn duplicate_titles_are_distinct_block_ids(){let mut m=Landmarks::new(Arc::from("# same\n\n# same\n"),&[(0,0),(2,8)]);let f=m.begin(1,&[0,7,8]);assert_eq!(m.line(2),Some(&[2][..]));m.record(f,&[0],10.);m.record(f,&[2],100.);assert_eq!(m.active(100.),Some(2));}
 #[test]fn unicode_byte_offsets_are_not_character_positions(){let mut m=Landmarks::new(Arc::from("# 中文\n\n# 尾\n"),&[(0,0),(2,10)]);let f=m.begin(1,&[0,9,10]);m.record(f,&[2],80.);assert_eq!(m.line(2),Some(&[2][..]));assert_eq!(m.active(81.),Some(2));}
 #[test]fn byte_in_middle_of_utf8_is_rejected(){let m=Landmarks::new(Arc::from("中文"),&[(1,1),(2,3),(3,7)]);assert_eq!(m.targets,vec![(2,3)]);}
 #[test]fn late_old_layout_cannot_overwrite_current_positions(){let mut m=Landmarks::new(Arc::from("a\nb"),&[(0,0),(1,2)]);let old=m.begin(1,&[0,2]);let current=m.begin(1,&[0,2]);m.record(current,&[0],0.);m.record(current,&[1],50.);m.record(old,&[1],0.);assert_eq!(m.active(1.),Some(0));}
 #[test]fn wrap_or_font_generation_rebinds_line_map(){let mut m=Landmarks::new(Arc::from("abc\ndef"),&[(1,4)]);m.begin(1,&[0,4]);assert_eq!(m.line(1),Some(&[1][..]));m.begin(2,&[0,2,4]);assert_eq!(m.line(2),Some(&[1][..]));assert!(m.line(1).is_none());}
 #[test]fn nonfinite_geometry_is_not_used(){let mut m=Landmarks::new(Arc::from("x"),&[(0,0)]);let f=m.begin(1,&[0]);m.record(f,&[0],f32::NAN);assert_eq!(m.active(0.),None);assert_eq!(m.active(f32::INFINITY),None);}
 #[test]fn table_and_code_fences_are_only_offsets_supplied_by_parser(){let source:Arc<str>=Arc::from("```\n# fake\n```\n\nreal\n====\n");let mut m=Landmarks::new(source,&[(4,16)]);m.begin(1,&[0,4,11,15,16,21]);assert_eq!(m.line(4),Some(&[4][..]));assert!(m.line(1).is_none());}
 #[test]fn retained_target_count_is_bounded(){let m=Landmarks::new(Arc::from(""),&(0..10000).map(|i|(i,0)).collect::<Vec<_>>());assert_eq!(m.targets.len(),LIMIT);}
 #[test]fn clamped_last_chapter_keeps_its_semantic_origin(){let mut m=Landmarks::new(Arc::from("a\nb\nc"),&[(0,0),(2,2),(4,4)]);let f=m.begin(1,&[0,2,4]);m.record(f,&[0],0.);m.record(f,&[2],900.);m.record(f,&[4],1200.);assert_eq!(m.active(1000.),Some(2));assert_eq!(m.resolve(1000.,1000.,Some(4)),Some(4));assert_eq!(m.resolve(900.,1000.,Some(4)),Some(2));}
 #[test]fn same_bounded_projection_reuses_measurements(){let source:Arc<str>=Arc::from("x");let targets=(0..2000).map(|i|(i,0)).collect::<Vec<_>>();let m=Landmarks::new(source,&targets);assert!(m.matches("x",&targets));assert!(!m.matches("z",&targets));}
}
