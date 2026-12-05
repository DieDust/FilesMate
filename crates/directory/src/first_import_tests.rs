//! Same native payload, full old reconciliation vs first-import path.
use super::*;
struct Mode(bool);
impl Mode{fn new(on:bool)->Self{Self(FIRST_IMPORT_TEST_MODE.with(|m|m.replace(on)))}}
impl Drop for Mode{fn drop(&mut self){FIRST_IMPORT_TEST_MODE.with(|m|m.set(self.0));}}
fn pair_stage(s:&tests::Sample,root:&Path,name:&str)->(ScanStage,ScanStage){
 let a=prepare_scan_for_view(fm_platform_windows::inspect(root).unwrap(),s.0.join(format!("{name}-a.sqlite")),&Cancel::default(),true).unwrap();
 let file=s.0.join(format!("{name}-b.sqlite"));fs::copy(&a.file,&file).unwrap();
 let b=ScanStage{entry:a.entry.clone(),file,terminal:a.terminal.clone(),unknown:a.unknown.clone(),unknown_count:a.unknown_count,_lease:a._lease.as_ref().map(|f|f.try_clone().unwrap()),_pool:None,_keep_file:false,inline:None,#[cfg(windows)] packed:None};(a,b)
}
fn pair(s:&tests::Sample,root:&Path)->(Catalog,RowId,Catalog,RowId){let a=Catalog::open(&s.0.join("left.sqlite")).unwrap();let b=Catalog::open(&s.0.join("right.sqlite")).unwrap();let ar=a.open_panel(197,root).unwrap();let br=b.open_panel(197,root).unwrap();(a,ar,b,br)}
fn rows(c:&Catalog,sql:&str)->Vec<Vec<rusqlite::types::Value>>{let mut q=c.db.prepare(sql).unwrap();let n=q.column_count();q.query_map([],|r|(0..n).map(|i|r.get(i)).collect()).unwrap().map(|r|r.unwrap()).collect()}
fn equal(a:&mut Catalog,b:&mut Catalog){
 for sql in ["SELECT * FROM node ORDER BY id","SELECT * FROM issue ORDER BY parent,name,message","SELECT * FROM stale_access ORDER BY node","SELECT * FROM work ORDER BY panel,node","SELECT * FROM selection ORDER BY panel,node","SELECT * FROM expanded ORDER BY panel,node"]{assert_eq!(rows(a,sql),rows(b,sql),"{sql}");}
 assert_eq!(a.project(197,&ViewOptions::default(),None,0).unwrap(),b.project(197,&ViewOptions::default(),None,0).unwrap());
 assert_eq!(rows(a,"SELECT * FROM visible ORDER BY panel,seq"),rows(b,"SELECT * FROM visible ORDER BY panel,seq"));
}
fn consume(c:&mut Catalog,row:RowId,stage:ScanStage,on:bool,cancel:&Cancel)->Result<ScanPublication>{let _mode=Mode::new(on);c.apply_scan_publication(row,stage,cancel,true)}
#[test]fn first197_cold_then_changed_membership_matches_full_reconciliation(){
 let s=tests::Sample::new();let root=s.root();fs::write(root.join("a2.txt"),b"two").unwrap();fs::write(root.join("a10.txt"),b"ten").unwrap();fs::create_dir(root.join("branch")).unwrap();let(mut a,ar,mut b,br)=pair(&s,&root);
 let(x,y)=pair_stage(&s,&root,"cold");assert_eq!(consume(&mut a,ar,x,true,&Cancel::default()).unwrap(),consume(&mut b,br,y,false,&Cancel::default()).unwrap());equal(&mut a,&mut b);
 let selected=a.db.query_row("SELECT id FROM node WHERE name='a2.txt'",[],|r|r.get::<_,i64>(0)).unwrap();a.db.execute("INSERT INTO selection VALUES(197,?)",[selected]).unwrap();b.db.execute("INSERT INTO selection VALUES(197,?)",[selected]).unwrap();
 fs::rename(root.join("a2.txt"),root.join("renamed.txt")).unwrap();fs::remove_file(root.join("a10.txt")).unwrap();fs::write(root.join("new.txt"),b"new").unwrap();let(x,y)=pair_stage(&s,&root,"changed");assert_eq!(consume(&mut a,ar,x,true,&Cancel::default()).unwrap(),consume(&mut b,br,y,false,&Cancel::default()).unwrap());equal(&mut a,&mut b);
 assert_eq!(a.db.query_row("SELECT count(*) FROM selection WHERE node=?",[selected],|r|r.get::<_,usize>(0)).unwrap(),1);
}
#[test]fn first197_partial_errors_are_not_hidden_by_first_import(){
 let s=tests::Sample::new();let root=s.root();fs::write(root.join("valid.txt"),b"valid").unwrap();let(mut a,ar,mut b,br)=pair(&s,&root);let(mut x,mut y)=pair_stage(&s,&root,"partial");
 for stage in [&mut x,&mut y]{let db=Connection::open(&stage.file).unwrap();db.execute("INSERT INTO bad VALUES(?,?,?)",params![raw(Path::new("denied.txt")),"denied.txt","controlled read failure"]).unwrap();stage.unknown.push("controlled iterator gap".into());stage.unknown_count=1;}
 assert_eq!(consume(&mut a,ar,x,true,&Cancel::default()).unwrap(),consume(&mut b,br,y,false,&Cancel::default()).unwrap());equal(&mut a,&mut b);assert!(matches!(a.state(ar).unwrap(),LoadState::Partial(_)));assert_eq!(a.db.query_row("SELECT count(*) FROM issue",[],|r|r.get::<_,usize>(0)).unwrap(),2);
}
#[test]fn first197_real_sql_failure_rolls_back_and_cancel_stays_typed(){
 let s=tests::Sample::new();let root=s.root();fs::write(root.join("valid.txt"),b"valid").unwrap();let(mut a,ar,mut b,br)=pair(&s,&root);let(x,y)=pair_stage(&s,&root,"failure");
 for c in [&mut a,&mut b]{c.db.execute_batch("CREATE TRIGGER reject_import BEFORE INSERT ON node BEGIN SELECT RAISE(ABORT,'owned import failure');END;").unwrap();}
 for(c,row,stage,on)in [(&mut a,ar,x,true),(&mut b,br,y,false)]{assert!(consume(c,row,stage,on,&Cancel::default()).unwrap_err().contains("owned import failure"));assert_eq!(c.db.query_row("SELECT count(*) FROM node WHERE parent=?",[row.0],|r|r.get::<_,usize>(0)).unwrap(),0);c.db.execute_batch("DROP TRIGGER reject_import;").unwrap();}
 equal(&mut a,&mut b);let(x,y)=pair_stage(&s,&root,"cancel");let cancel=Cancel::default();cancel.cancel();assert_eq!(consume(&mut a,ar,x,true,&cancel).unwrap(),ScanPublication::Cancelled);assert_eq!(consume(&mut b,br,y,false,&cancel).unwrap(),ScanPublication::Cancelled);equal(&mut a,&mut b);
}
