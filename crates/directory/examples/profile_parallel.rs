#[path = "../src/catalog.rs"] mod catalog;
#[path = "../src/view_projection/mod.rs"] mod view_projection;
use fm_contracts::*;
use std::{path::PathBuf,time::Instant,hash::{Hash,Hasher},collections::hash_map::DefaultHasher};
fn main() {
 let args:Vec<_>=std::env::args_os().collect();assert_eq!(args.len(),3);
 let output=PathBuf::from(&args[1]);let root=PathBuf::from(&args[2]);std::fs::create_dir_all(&output).unwrap();
 let mut records=Vec::new();let mut hashes=Vec::new();
 for workers in [1,2] {
  let mut c=catalog::Catalog::open(&output.join(format!("w{workers}.sqlite"))).unwrap();let begin=Instant::now();let id=c.open_panel(1,&root).unwrap();
  let entry=c.entry(id).unwrap();let start=Instant::now();let mut observed=0;
  let stage=catalog::prepare_scan_with_workers(entry,output.join(format!("stage-w{workers}.sqlite")),&Cancel::default(),workers,||observed+=1).unwrap();let scan=start.elapsed().as_secs_f64()*1000.;
  let start=Instant::now();c.apply_scan(id,stage,&Cancel::default()).unwrap();let apply=start.elapsed().as_secs_f64()*1000.;
  let start=Instant::now();let counts=c.project(1,&ViewOptions::default(),None,0).unwrap();let sort=start.elapsed().as_secs_f64()*1000.;let total=begin.elapsed().as_secs_f64()*1000.;
  let mut hash=DefaultHasher::new();let mut cursor=0;
  while cursor<counts.0 {let page=c.page(1,cursor).unwrap();assert!(!page.is_empty());cursor+=page.len();for row in page {serde_json::to_vec(&row).unwrap().hash(&mut hash);}}
  hashes.push(hash.finish());assert_eq!(cursor,observed);
  records.push(serde_json::json!({"workers":workers,"scan_ms":scan,"apply_ms":apply,"sort_ms":sort,"total_ms":total,"rows":cursor,"full_row_hash":hash.finish()}));
 }
 assert_eq!(hashes[0],hashes[1],"every sorted row and metadata field must remain equivalent");
 println!("{}",serde_json::to_string_pretty(&records).unwrap());
}
