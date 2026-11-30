//! Isolated source-equivalent Catalog comparison. Not a GUI candidate.
#![allow(dead_code)]
mod baseline {
    include!("enumeration_probe/b168_catalog_body.rs");
    include!("enumeration_probe/stage_snapshot.rs");
}
#[path="../src/catalog.rs"] mod parallel;
#[path="../src/view_projection/mod.rs"] mod view_projection;
#[path="enumeration_probe/native.rs"] mod native;
use fm_contracts::*;
use std::{collections::BTreeMap,path::{Path,PathBuf},time::Instant};
use serde_json::{json,Value};
fn ms(start:Instant)->f64 {start.elapsed().as_secs_f64()*1000.}
fn record_diff(a:&Entry,b:&Entry)->Vec<&'static str>{
    let mut d=Vec::new();
    if a.file.id!=b.file.id {d.push("identity");}
    if a.file.path!=b.file.path || a.name!=b.name {d.push("name_or_path");}
    if a.is_dir!=b.is_dir {d.push("is_dir");}
    if a.is_link!=b.is_link {d.push("is_link");}
    if a.size!=b.size {d.push("size");}
    if a.modified_ms!=b.modified_ms {d.push("modified_ms");}
    if a.details.created_ms!=b.details.created_ms {d.push("created_ms");}
    if a.details.accessed_ms!=b.details.accessed_ms {d.push("accessed_ms");}
    if a.details.attributes!=b.details.attributes {d.push("attributes");}
    d
}
macro_rules! collect {
    ($catalog:ident,$count:expr)=>{{
        let mut all=BTreeMap::new();let mut cursor=0;
        while cursor<$count {let page=$catalog.page(1,cursor).unwrap();assert!(!page.is_empty());cursor+=page.len();for row in page{assert!(all.insert(row.entry.file.path.clone(),row.entry).is_none());}}
        assert_eq!(all.len(),$count);all
    }};
}
fn compare(expected:&BTreeMap<PathBuf,Entry>,actual:&BTreeMap<PathBuf,Entry>)->Value{
    assert_eq!(expected.len(),actual.len());
    let mut counts=BTreeMap::<&str,usize>::new();let mut samples=Vec::new();
    for (path,a) in expected {let b=actual.get(path).expect("native enumeration changed membership");let differences=record_diff(a,b);for key in &differences{*counts.entry(key).or_default()+=1;}
        if !differences.is_empty()&&samples.len()<16 {samples.push(json!({"name":a.name,"differences":differences,"exact_accessed_ms":a.details.accessed_ms,"snapshot_accessed_ms":b.details.accessed_ms}));}}
    assert_eq!(counts.get("identity"),None);assert_eq!(counts.get("name_or_path"),None);
    json!({"rows":expected.len(),"field_difference_counts":counts,"samples":samples})
}
fn sort_paths(c:&mut baseline::Catalog,options:&ViewOptions)->Vec<PathBuf>{
    let (n,_,_,_)=c.project(1,options,None,0).unwrap();let mut paths=Vec::new();
    while paths.len()<n {let rows=c.page(1,paths.len()).unwrap();assert!(!rows.is_empty());paths.extend(rows.into_iter().map(|r|r.entry.file.path));}paths
}
fn main(){
    let args=std::env::args_os().collect::<Vec<_>>();assert_eq!(args.len(),3,"private output directory and existing fixture path required");
    let output=PathBuf::from(&args[1]);let root=Path::new(&args[2]);
    assert!(!output.exists(),"use a new private output directory; never overwrite an earlier comparison");std::fs::create_dir_all(&output).unwrap();
    let cancel=Cancel::default();let mut results=Vec::new();

    let cpu=native::process_cpu_ms();let begin=Instant::now();
    let mut a=baseline::Catalog::open(&output.join("b168.sqlite")).unwrap();let id=a.open_panel(1,root).unwrap();let entry=a.entry(id).unwrap();
    let start=Instant::now();let mut inspections=0;
    let stage=baseline::prepare_scan(entry,output.join("stage-b168.sqlite"),&cancel,||inspections+=1).unwrap();let scan=ms(start);
    let start=Instant::now();a.apply_scan(id,stage,&cancel).unwrap();let apply=ms(start);
    let start=Instant::now();let (count,_,_,_)=a.project(1,&ViewOptions::default(),None,0).unwrap();let sort=ms(start);
    let page=a.page(1,0).unwrap();let total=ms(begin);let used=native::process_cpu_ms()-cpu;
    results.push(json!({"mode":"b168 serial exact Catalog","source":"b168b906c9102ecfb5045336e9a15bc194835b81","scan_ms":scan,"apply_ms":apply,"sort_ms":sort,"catalog_first_page_ms":total,"cpu_ms":used,"rows":count,"page_rows":page.len(),"per_item_handle_inspections":inspections}));
    let exact=collect!(a,count);

    let cpu=native::process_cpu_ms();let begin=Instant::now();
    let mut b=parallel::Catalog::open(&output.join("d49.sqlite")).unwrap();let id=b.open_panel(1,root).unwrap();let entry=b.entry(id).unwrap();
    let start=Instant::now();let mut inspections=0;
    let stage=parallel::prepare_scan_with_workers(entry,output.join("stage-d49.sqlite"),&cancel,2,||inspections+=1).unwrap();let scan=ms(start);
    let start=Instant::now();b.apply_scan(id,stage,&cancel).unwrap();let apply=ms(start);
    let start=Instant::now();let (count,_,_,_)=b.project(1,&ViewOptions::default(),None,0).unwrap();let sort=ms(start);
    let page=b.page(1,0).unwrap();let total=ms(begin);let used=native::process_cpu_ms()-cpu;
    results.push(json!({"mode":"d49 two-reader exact Catalog","source":"d49c8c3efae2331a9276ed3ef5d69f9df088a5e6","scan_ms":scan,"apply_ms":apply,"sort_ms":sort,"catalog_first_page_ms":total,"cpu_ms":used,"rows":count,"page_rows":page.len(),"per_item_handle_inspections":inspections}));
    let parallel_rows=collect!(b,count);let exact_comparison=compare(&exact,&parallel_rows);

    let cpu=native::process_cpu_ms();let begin=Instant::now();
    let mut c=baseline::Catalog::open(&output.join("snapshot.sqlite")).unwrap();let id=c.open_panel(1,root).unwrap();let entry=c.entry(id).unwrap();
    let start=Instant::now();let (stage,stats)=baseline::prepare_snapshot_probe(entry.clone(),output.join("stage-snapshot.sqlite"),&cancel).unwrap();let scan=ms(start);
    let start=Instant::now();c.apply_scan(id,stage,&cancel).unwrap();let apply=ms(start);
    let start=Instant::now();let (count,_,_,_)=c.project(1,&ViewOptions::default(),None,0).unwrap();let sort=ms(start);
    let page=c.page(1,0).unwrap();let snapshot_page=ms(begin);let start=Instant::now();
    let mut verified=Vec::new();
    for row in &page {verified.push(native::verify_current(&row.entry.file.path,row.entry.file.id,&cancel).unwrap());}
    let hydrate=ms(start);let total=ms(begin);let used=native::process_cpu_ms()-cpu;
    results.push(json!({"mode":"prototype snapshot Catalog + one serial verified page","source":"experimental, not connected to desktop","scan_ms":scan,"apply_ms":apply,"sort_ms":sort,"snapshot_first_page_ms":snapshot_page,"verified_first_page_ms":total,"hydrate_page_ms":hydrate,"cpu_ms":used,"rows":count,"page_rows":page.len(),"per_item_handle_inspections":page.len(),"native_directory_calls":stats.calls,"native_buffer_bytes":stats.max_buffer_bytes}));
    let snapshot=collect!(c,count);let snapshot_comparison=compare(&exact,&snapshot);
    let mut verified_changes=BTreeMap::<&str,usize>::new();
    for row in &verified {assert_eq!(row.file.id,exact[&row.file.path].file.id);for field in record_diff(&snapshot[&row.file.path],row){*verified_changes.entry(field).or_default()+=1;}}
    let mut sorts=Vec::new();
    for key in [SortKey::Name,SortKey::Size,SortKey::Modified,SortKey::Type] {for descending in [false,true]{let options=ViewOptions{sort:key,descending,..Default::default()};let same=sort_paths(&mut a,&options)==sort_paths(&mut c,&options);sorts.push(json!({"sort":format!("{key:?}"),"descending":descending,"same_order":same}));}}
    assert!(!verified.is_empty());let first=&verified[0];
    let wrong=FileId{volume:first.file.id.volume,object:first.file.id.object^0x8000000000000000};
    assert!(native::verify_current(&first.file.path,wrong,&cancel).is_err());
    let cancelled=Cancel::default();cancelled.cancel();assert!(native::Reader::open(&entry,&cancelled).is_err());assert!(native::verify_current(&first.file.path,first.file.id,&cancelled).is_err());
    let mut stale=entry.clone();stale.file.id.object^=0x8000000000000000;assert!(native::Reader::open(&stale,&cancel).is_err());
    let mut reader=native::Reader::open(&entry,&cancel).unwrap();let token=cancel.clone();assert!(reader.next().unwrap().is_some());token.cancel();assert!(reader.next().is_err());
    let result=json!({"fixture":root,"conditions":"Same process, b168 then d49 then prototype; warm existing local NTFS fixture; entire Catalog scan/apply/sort/first-page included, no GUI; full equality checks outside timing; no more threads in prototype","measurements":results,"exact_comparison":exact_comparison,"snapshot_comparison":snapshot_comparison,"verified_page_field_corrections":verified_changes,"sort_checks":sorts,"safety_checks":{"wrong_file_id_rejected":true,"stale_root_rejected":true,"cancelled_before_read_rejected":true,"cancelled_between_records_rejected":true},"limitation":"Snapshot rows are not approved as production Entry. GUI, asynchronous page delivery, metadata provenance, demand refinement, and sort invalidation are not implemented by this prototype."});
    std::fs::write(output.join("RESULT.json"),serde_json::to_vec_pretty(&result).unwrap()).unwrap();println!("{}",serde_json::to_string_pretty(&result).unwrap());
}
