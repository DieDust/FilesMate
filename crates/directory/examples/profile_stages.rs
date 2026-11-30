#[path = "../src/catalog.rs"] mod catalog;
#[path = "../src/view_projection/mod.rs"] mod view_projection;
use fm_contracts::*;
use std::{path::PathBuf,time::Instant};
fn main() {
 let args:Vec<_>=std::env::args_os().collect();assert_eq!(args.len(),4);
 let output=PathBuf::from(&args[1]);std::fs::create_dir_all(&output).unwrap();
 let mut c=catalog::Catalog::open(&output.join("profile.sqlite")).unwrap();
 let mut records=Vec::new();
 for (i,arg) in [2,3,2].into_iter().enumerate() {
  let root=PathBuf::from(&args[arg]);let begin=Instant::now();let id=c.open_panel(1,&root).unwrap();let bind=begin.elapsed().as_secs_f64()*1000.;
  let entry=c.entry(id).unwrap();let start=Instant::now();
  let stage=catalog::prepare_scan(entry,output.join(format!("stage-{i}.sqlite")),&Cancel::default(),||{}).unwrap();let scan=start.elapsed().as_secs_f64()*1000.;
  let start=Instant::now();c.apply_scan(id,stage,&Cancel::default()).unwrap();let apply=start.elapsed().as_secs_f64()*1000.;
  let start=Instant::now();let counts=c.project(1,&ViewOptions::default(),None,0).unwrap();let project=start.elapsed().as_secs_f64()*1000.;
  let start=Instant::now();let page=c.page(1,0).unwrap();let page_ms=start.elapsed().as_secs_f64()*1000.;
  records.push(serde_json::json!({"root":root,"bind_ms":bind,"scan_ms":scan,"apply_ms":apply,"project_sort_ms":project,"page_ms":page_ms,"total_ms":begin.elapsed().as_secs_f64()*1000.,"counts":counts,"first_page_rows":page.len(),"first":page.first().map(|r|&r.entry.name)}));
 }
 println!("{}",serde_json::to_string_pretty(&records).unwrap());
}
