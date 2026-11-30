//! Manifest-only, one-shot consumer of the reviewed backend; no recovery algorithm here.
use fm_contracts::*;
use fm_operations::coordinator::{Coordinator,history::RecoveryStatus};
use fm_platform_windows as platform;
use serde_json::{Value,json};
use sha2::{Digest,Sha256};
use std::{fs::{self,File,OpenOptions},io::{self,Read,Write},path::{Path,PathBuf}};
use std::os::windows::fs::{OpenOptionsExt,MetadataExt};
fn err(s:&str)->io::Error{io::Error::other(s)}
fn need(ok:bool,s:&str)->io::Result<()>{if ok{Ok(())}else{Err(err(s))}}
fn hash(b:&[u8])->String{format!("{:x}",Sha256::digest(b))}
fn load(p:&Path)->io::Result<Value>{serde_json::from_slice(&fs::read(p)?).map_err(io::Error::other)}
fn path(v:&Value)->io::Result<PathBuf>{v.as_str().map(PathBuf::from).ok_or_else(||err("path missing"))}
fn leaf()->PathBuf{Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap().to_path_buf()}
fn owned(p:&Path)->io::Result<()>{need(fs::canonicalize(p)?.starts_with(fs::canonicalize(leaf().join("fixtures"))?),"fixture outside owned leaf")}
fn locked(p:&Path,directory:bool)->io::Result<File>{OpenOptions::new().read(true).share_mode(if directory{3}else{1}).custom_flags(0x00200000|if directory{0x02000000}else{0}).open(p)}
fn checked(v:&Value)->io::Result<File>{
 let p=path(&v["path"])?;let mut f=locked(&p,false)?;let m=f.metadata()?;
 need(m.is_file()&&m.file_attributes()&0x400==0&&m.len()==v["bytes"].as_u64().ok_or_else(||err("length missing"))?,"bound input length/type differs")?;
 need(json!(platform::identity(&f)?)==v["id"],"bound input identity differs")?;
 let mut b=Vec::new();f.read_to_end(&mut b)?;need(hash(&b)==v["sha256"],"bound input SHA differs")?;Ok(f)
}
fn verify_location(v:&Value)->io::Result<()> {let p=path(&v["path"])?;need(json!(platform::locate(&p)?.id)==v["id"],"bound root/bin/parent identity differs")}
fn tree(root:&Path)->io::Result<Value>{
 fn visit(root:&Path,p:&Path,rows:&mut Vec<Value>)->io::Result<()> {
  need(rows.len()<65536,"tree bound exceeded")?;let m=fs::symlink_metadata(p)?;need(m.file_attributes()&0x400==0,"tree reparse refused")?;
  let dir=m.is_dir();need(dir||m.is_file(),"nonordinary tree entry")?;
  let relative=p.strip_prefix(root).map_err(io::Error::other)?.to_string_lossy().replace('\\',"/");
  rows.push(json!({"relative":relative,"id":platform::locate(p)?.id,"directory":dir,"bytes":if dir{0}else{m.len()},"sha256":if dir{String::new()}else{hash(&fs::read(p)?)}}));
  if dir{for e in fs::read_dir(p)?{visit(root,&e?.path(),rows)?;}}Ok(())
 }
 let mut rows=vec![];visit(root,root,&mut rows)?;rows.sort_by(|a,b|a["relative"].as_str().cmp(&b["relative"].as_str()));Ok(json!(rows))
}
fn request(root:&Path,id:u64,command:FileCommand,sources:Vec<LocatedFile>)->io::Result<FileRequest>{Ok(FileRequest{schema:OPERATION_SCHEMA,command,captured:OperationIntent{id,origin:CommandOrigin::Keyboard,kind:OperationKind::Move,sources,target:platform::locate(root)?}})}
fn complete(r:&FileReport)->io::Result<()>{need(r.items.len()==1&&r.items.iter().all(|i|matches!(i.state,ItemState::Complete)),"product terminal is not exactly Complete; stop, no retry")}
fn save(p:&Path,v:&Value)->io::Result<()>{let mut f=OpenOptions::new().write(true).create_new(true).open(p)?;f.write_all(&serde_json::to_vec_pretty(v).map_err(io::Error::other)?)?;f.sync_all()}
fn suffix(p:&Path,s:&str)->PathBuf{let mut n=p.file_name().unwrap().to_os_string();n.push(s);p.with_file_name(n)}
fn state(p:&Path)->io::Result<(Value,String)>{
 let b=fs::read(p)?;need(b.len()<=16*1024*1024&&b.ends_with(b"\n"),"source journal bound/torn")?;
 let mut last=None;for l in b.split(|b|*b==b'\n').filter(|l|!l.is_empty()) {let v:Value=serde_json::from_slice(l).map_err(io::Error::other)?;if v["event"]=="history_commit"{last=Some((v["state"].clone(),v["sha256"].as_str().ok_or_else(||err("checkpoint digest missing"))?.to_owned()));}}
 last.ok_or_else(||err("checkpoint missing"))
}
fn admission(m:&Value,manifest_bytes:&[u8],a:&str)->io::Result<()> {
 let source=path(&m["source"]["path"])?;
 if m["scope"]=="fixture" {
  owned(&source)?;need(a=="owned-fixture","explicit owned fixture admission required")?;
  let evidence=path(&m["evidence_root"])?;
  need(evidence.parent()==source.parent()&&evidence.file_name().is_some_and(|v|v=="evidence"),"fixture evidence root differs")?;
  for root in m["roots"].as_array().ok_or_else(||err("roots missing"))?{owned(&path(&root["path"])?)?;}
 }else{
  need(m["scope"]=="original","unknown scope")?;
  let expected=path(&m["evidence_root"])?.join("LEAD.ADMISSION.json");
  need(Path::new(a)==expected&&expected.is_file(),"exact lead admission required")?;
  let exact=json!({"issuer":"lead","task_id":"t_8a1c6531","scope":"one-original-product-restore","manifest_sha256":hash(manifest_bytes),"exe_sha256":hash(&fs::read(std::env::current_exe()?)?),"new_operation_id":m["new_operation_id"],"evidence_root":m["evidence_root"],"allow_prepare_and_restore_once":true});
  need(load(&expected)?==exact,"exact lead admission differs")?;
 }
 Ok(())
}
// This function only opens read handles, hashes exact inputs and invokes the read-only reader.
// It never calls new/resume/prepare/run, creates a claim, or rotates any history.
fn preflight(m:&Value)->io::Result<Vec<File>>{
 need(m["version"]==1,"manifest version differs")?;
 let mut locks=vec![checked(&m["source"])?,checked(&m["backup"])?,checked(&m["consumer"])?,checked(&m["consumer_source"])?];
 need(hash(&fs::read(std::env::current_exe()?)?)==m["consumer"]["sha256"],"consumer executable differs")?;
 need(hash(include_bytes!("bound_restore_consumer.rs"))==m["consumer_source"]["sha256"],"compiled consumer source differs")?;
 need(m["core_baseline_sha256"]=="169790a7341596b09114c9eb0f76952470c3efbdc37647f2088a2aee0c1fadbc","reviewed core baseline differs")?;
 let source=path(&m["source"]["path"])?;let(s,digest)=state(&source)?;
 need(digest==m["source_checkpoint_sha256"]&&s["seen"]==m["source_seen"]&&s["uncertain"]==false,"checkpoint/seen/unknown binding differs")?;
 let seen=s["seen"].as_array().ok_or_else(||err("seen missing"))?;
 let max=seen.iter().map(|v|v.as_u64().ok_or_else(||err("invalid seen"))).collect::<io::Result<Vec<_>>>()?.into_iter().max().unwrap_or(0);
 need(max.checked_add(1)==m["new_operation_id"].as_u64(),"checked new operation id differs")?;
 need(s["undo"].as_array().is_some_and(|v|v.len()==1)&&s["redo"]==json!([])&&s["preserved"]==json!([]),"complete inventory is not a single Restore")?;
 let tx=&s["undo"][0];let saved=&tx["inverse"][0]["Restore"];
 need(tx["id"]==m["source_transaction_id"]&&tx["command"]=="Recycle"&&tx["blocked"]==false&&tx["completed"]==json!([])&&tx["inverse"].as_array().is_some_and(|v|v.len()==1)&&!saved.is_null(),"bound transaction differs")?;
 let bin=path(&m["bin"]["path"])?;
 need(saved["shell"]["file"]["id"]==m["bin"]["id"]&&fs::canonicalize(path(&saved["shell"]["file"]["path"])?)?==fs::canonicalize(&bin)?,"typed exact bin binding differs")?;
 need(saved["original"]==m["original"]&&saved["parent"]==m["parent"],"typed destination binding differs")?;
 need(!path(&m["original"])?.try_exists()?,"restore target occupied")?;
 verify_location(&m["parent"])?;locks.push(locked(&path(&m["parent"]["path"])?,true)?);
 let roots=m["roots"].as_array().ok_or_else(||err("roots missing"))?;
 need(s["roots"]==m["roots"]&&!roots.is_empty()&&roots.len()<=2,"exact root authorization differs")?;
 for r in roots {verify_location(r)?;locks.push(locked(&path(&r["path"])?,true)?);}
 verify_location(&m["bin"])?;need(tree(&bin)?==m["tree"],"full bin identity/bytes/SHA differs")?;
 let records=m["records"].as_array().ok_or_else(||err("records missing"))?;
 let dir=suffix(&source,".shell-recovery-v1");locks.push(locked(&dir,true)?);locks.push(locked(source.parent().ok_or_else(||err("source parent missing"))?,true)?);
 let mut actual=fs::read_dir(&dir)?.map(|e|fs::canonicalize(e?.path())).collect::<io::Result<Vec<_>>>()?;actual.sort();
 let mut expected=records.iter().map(|r|fs::canonicalize(path(&r["path"])?)).collect::<io::Result<Vec<_>>>()?;expected.sort();
 need(actual==expected&&records.len()==2,"complete independent inventory differs")?;
 for r in records{locks.push(checked(r)?);}
 let root=roots.iter().min_by_key(|r|(r["id"]["volume"].as_u64(),r["id"]["object"].as_u64())).unwrap();
 let id=&m["source"]["id"];let domain=path(&root["path"])?.join(format!(".fm-successor-retired-v1-{:x}-{:x}",id["volume"].as_u64().ok_or_else(||err("volume missing"))?,id["object"].as_u64().ok_or_else(||err("FileID missing"))?));
 for (key,p) in [("retirement",domain.clone()),("claim",domain.join("claim.json")),("staging",suffix(&source,".successor-v1.staging")),("successor",suffix(&source,".successor-v1.jsonl"))] {
  need(path(&m["outputs"][key])?==p&&!p.try_exists()?,"derived output occupied or differs")?;
 }
 let review=Coordinator::review_journal(&source)?;
 need(review.status==RecoveryStatus::Ready&&review.snapshot.as_ref().is_some_and(|s|s.can_undo&&!s.outcome_unknown&&s.next_operation_id==m["new_operation_id"].as_u64()),"fresh typed source reader is not Ready/undoable")?;
 Ok(locks)
}
fn execute(m:&Value)->io::Result<()> {
 let _locks=preflight(m)?; // Retained source/record/root leases survive prepare -> drop -> resume -> terminal.
 let evidence=path(&m["evidence_root"])?;
 if !evidence.try_exists()?{fs::create_dir(&evidence)?;}
 let attempt=evidence.join("ATTEMPT.json");
 save(&attempt,&json!({"manifest":m,"state":"one-attempt-consumed-before-prepare","retry":false}))?;
 let result=(||->io::Result<Value>{
  let source=path(&m["source"]["path"])?;
  let roots=m["roots"].as_array().unwrap().iter().map(|r|path(&r["path"])).collect::<io::Result<Vec<_>>>()?;
  let prepared=Coordinator::prepare_isolated_successor(roots.clone(),&source)?;
  drop(prepared);
  let active=path(&m["outputs"]["successor"])?;
  let mut next=Coordinator::resume(roots.clone(),&active)?;
  let snapshot=next.history_snapshot();
  need(snapshot.can_undo&&!snapshot.outcome_unknown&&snapshot.next_operation_id==m["new_operation_id"].as_u64(),"resumed typed snapshot differs; no Undo")?;
  let r=next.run(&request(&roots[0],m["new_operation_id"].as_u64().unwrap(),FileCommand::Undo,vec![])?,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
  save(&evidence.join("PRODUCT.REPORT.json"),&json!(r))?;complete(&r)?;
  let terminal=next.history_snapshot();drop(next);
  need(terminal.undo.is_empty()&&terminal.redo.len()==1&&!terminal.outcome_unknown,"typed terminal inventory differs")?;
  let reviewed=Coordinator::review_journal(&active)?;
  need(reviewed.status==RecoveryStatus::Ready,"fresh typed terminal reader is not Ready")?;
  need(!path(&m["bin"]["path"])?.try_exists()?,"exact bin not consumed")?;
  need(tree(&path(&m["original"])?)?==m["tree"],"restored full identity/bytes/SHA differs")?;
  let _source=checked(&m["source"])?;for r in m["records"].as_array().unwrap(){let _record=checked(r)?;}
  Ok(json!({"result":"Complete","operation":m["new_operation_id"],"source_unchanged":true,"exact_bin_consumed":true,"tree_identity_bytes_SHA_equal":true,"typed_terminal":terminal,"fresh_review":reviewed,"active":active}))
 })();
 match result {
  Ok(v)=>{save(&evidence.join("TERMINAL.json"),&v)?;println!("{}",v);Ok(())},
  Err(e)=>{let _=save(&evidence.join("FAILURE.json"),&json!({"result":"STOP","error":e.to_string(),"retry":false,"source_preserved":"check exact reader","residues":"retained at manifest-derived paths"}));Err(e)}
 }
}
fn seed(v:&Value)->io::Result<()> {
 let root=path(&v["root"])?;owned(&root)?;let sample=path(&v["sample"])?;owned(&sample)?;
 need(sample.parent()==Some(root.as_path()),"seed sample not exact child")?;
 let source=path(&v["source"])?;need(source.parent()==root.parent(),"seed journal outside fixture")?;
 let mut c=Coordinator::new(vec![root.clone()],&source)?;
 let r=c.run(&request(&root,v["operation_id"].as_u64().ok_or_else(||err("explicit seed id missing"))?,FileCommand::Recycle,vec![platform::locate(&sample)?])?,&Cancel::default(),|_|{},|_|ConflictChoice::Cancel);
 save(&source.with_file_name("SEED.REPORT.json"),&json!(r))?;complete(&r)?;drop(c);println!("seed real Recycle complete");Ok(())
}
fn main()->io::Result<()> {
 let args=std::env::args().skip(1).collect::<Vec<_>>();need(args.len()>=2,"explicit mode and manifest required")?;
 let p=Path::new(&args[1]);let b=fs::read(p)?;let m:Value=serde_json::from_slice(&b).map_err(io::Error::other)?;
 match args[0].as_str(){
  "seed"=>{need(args.len()==2,"seed arguments differ")?;seed(&m)},
  "inspect"=>{need(args.len()==2,"inspect arguments differ")?;let _locks=preflight(&m)?;println!("{}",json!({"status":"Ready","read_only":true,"prepare_calls":0,"Shell_calls":0}));Ok(())},
  "execute"=>{need(args.len()==3,"explicit exact admission required")?;admission(&m,&b,&args[2])?;execute(&m)},
  _=>Err(err("unknown mode; no default execution"))
 }
}
