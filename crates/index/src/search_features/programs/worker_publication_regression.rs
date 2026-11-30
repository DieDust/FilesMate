//! Baseline-compatible tests: same source runs before and after the candidate.
//! Exercise actual Worker mpsc receive + TEMP publication, not an extracted replace.
use super::*;
use fm_platform_windows::program_catalog::{self as catalog,Candidate,Source,Provider,Node,Plan};
use fm_contracts::{Entry,LocatedFile,FileId};
fn db()->Connection {let db=Connection::open_in_memory().unwrap();db.execute_batch("PRAGMA temp_store=MEMORY;CREATE TABLE entry(id INTEGER PRIMARY KEY,path BLOB,parent BLOB,root BLOB,epoch INTEGER,json TEXT,namekey TEXT,pathkey TEXT,scopepath TEXT,ext TEXT,dir INTEGER,size INTEGER,modified INTEGER,identity TEXT,refresh INTEGER,pathtext TEXT);CREATE TABLE roots(path BLOB,epoch INTEGER);").unwrap();install(&db).unwrap();db}
fn candidate(n:u64)->Candidate{Candidate{entry:Entry{file:LocatedFile{id:FileId{volume:7,object:n},path:format!("synthetic/{n}.exe").into()},name:format!("{n}.exe"),is_dir:false,is_link:false,size:1,modified_ms:1,details:Default::default()},source:Source::UserPrograms,launch:None,aliases:vec![],hidden_parent:false}}
fn count(db:&Connection)->usize{db.query_row("SELECT COUNT(*) FROM program_entry",[],|r|r.get(0)).unwrap()}
struct NoIo;
impl Provider for NoIo {
 fn children(&self,_:&std::path::Path,_:usize,_:&Cancel)->Result<Vec<Node>,String>{panic!("cancelled fixture must not enumerate")}
 fn candidate(&self,_:&std::path::Path,_:Source,_:&str,_:&Cancel)->Result<Candidate,String>{panic!("cancelled fixture must not verify")}
}
#[test]fn unfinished_generation_preserves_previously_published_rows(){
 let db=db();let mut w=Worker::default();let mut old=Report::default();old.entries=vec![candidate(1),candidate(2)];w.publish_test_report(&db,old);
 let cancel=Cancel::default();cancel.cancel();let mut partial=catalog::collect(Plan{direct:vec![("synthetic/unvisited.exe".into(),Source::UserPrograms,String::new())],..Default::default()},&NoIo,&cancel);
 // Represents a verified prefix accumulated before the unvisited/cancelled tail.
 partial.entries.push(candidate(1));assert!(partial.incomplete);w.publish_test_report(&db,partial);
 assert_eq!(count(&db),2);assert!(matches!(w.state(LoadState::Complete,0,true,2).0,LoadState::Partial(_)));
}
#[test]fn complete_enumeration_with_per_entry_error_removes_absent_row(){
 let db=db();let mut w=Worker::default();let mut old=Report::default();old.entries=vec![candidate(1),candidate(2)];w.publish_test_report(&db,old);
 let mut new=Report::default();new.entries.push(candidate(1));new.issue("Synthetic invalid_quotes in fully enumerated source");w.publish_test_report(&db,new);
 assert_eq!(count(&db),1);assert!(matches!(w.state(LoadState::Complete,0,true,1).0,LoadState::Partial(_)));
}
