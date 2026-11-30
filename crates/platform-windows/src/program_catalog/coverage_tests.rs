//! Pure collector coverage boundaries, no registry/filesystem discovery or sleeps.
use super::*;
use std::cell::Cell;
fn item(path:&std::path::Path)->Candidate {Candidate{entry:Entry{file:fm_contracts::LocatedFile{id:FileId{volume:7,object:1},path:path.into()},name:"synthetic.exe".into(),is_dir:false,is_link:false,size:1,modified_ms:1,details:Default::default()},source:Source::UserPrograms,launch:None,aliases:vec![],hidden_parent:false}}
struct Fake {directory_error:bool,candidate_error:bool,cancel_on_candidate:bool,children_calls:Cell<usize>,candidate_calls:Cell<usize>}
impl Fake {fn new()->Self{Self{directory_error:false,candidate_error:false,cancel_on_candidate:false,children_calls:Cell::new(0),candidate_calls:Cell::new(0)}}}
impl Provider for Fake {
    fn children(&self,_:&std::path::Path,_:usize,_:&Cancel)->Result<Vec<Node>,String>{self.children_calls.set(self.children_calls.get()+1);if self.directory_error{return Err("synthetic source denied".into());}Ok(vec![Node{path:"synthetic/queued.exe".into(),directory:false,reparse:false},Node{path:"synthetic/next".into(),directory:true,reparse:false}])}
    fn candidate(&self,path:&std::path::Path,_:Source,_:&str,cancel:&Cancel)->Result<Candidate,String>{self.candidate_calls.set(self.candidate_calls.get()+1);if self.cancel_on_candidate{cancel.cancel();}if self.candidate_error{Err("synthetic target missing".into())}else{Ok(item(path))}}
}
fn direct(count:usize)->Plan {Plan{direct:(0..count).map(|n|(format!("synthetic/{n}.exe").into(),Source::UserPrograms,String::new())).collect(),..Default::default()}}
#[test]fn directory_deadline_marks_unvisited_frontier_without_verifying_after_deadline(){
    let f=Fake::new();let base=Instant::now();let calls=Cell::new(0);let plan=Plan{directories:vec![("synthetic".into(),Source::UserPrograms)],..direct(1)};
    let r=collect_until_with_clock(plan,&f,&Cancel::default(),base+DISCOVERY_BUDGET,||{let n=calls.get();calls.set(n+1);if n==0{base}else{base+DISCOVERY_BUDGET+Duration::from_secs(1)}});
    assert!(r.scan_incomplete&&r.incomplete);assert!(r.entries.is_empty());assert_eq!(f.children_calls.get(),1);assert_eq!(f.candidate_calls.get(),0);
}
#[test]fn candidate_deadline_retains_verified_prefix_but_not_authoritative_coverage(){let f=Fake::new();let base=Instant::now();let calls=Cell::new(0);let r=collect_until_with_clock(direct(2),&f,&Cancel::default(),base+DISCOVERY_BUDGET,||{let n=calls.get();calls.set(n+1);if n==0{base}else{base+DISCOVERY_BUDGET+Duration::from_secs(1)}});assert_eq!(r.entries.len(),1);assert!(r.scan_incomplete&&r.incomplete);}
#[test]fn source_plan_failure_propagates_even_without_entries(){let mut plan=Plan::default();plan.scan_incomplete=true;plan.issues.push("synthetic source enumeration failed".into());let r=collect(plan,&Fake::new(),&Cancel::default());assert!(r.scan_incomplete&&r.incomplete);}
#[test]fn directory_failure_is_unfinished_but_visited_target_failure_is_not(){let mut f=Fake::new();f.directory_error=true;let r=collect(Plan{directories:vec![("synthetic".into(),Source::UserPrograms)],..Default::default()},&f,&Cancel::default());assert!(r.scan_incomplete&&r.incomplete);let mut f=Fake::new();f.candidate_error=true;let r=collect(direct(1),&f,&Cancel::default());assert!(r.incomplete);assert!(!r.scan_incomplete);}
#[test]fn cancellation_on_last_candidate_is_still_unfinished(){let mut f=Fake::new();f.cancel_on_candidate=true;let r=collect(direct(1),&f,&Cancel::default());assert!(r.incomplete&&r.scan_incomplete);}
#[test]fn cancellation_before_collection_never_visits_provider(){let cancel=Cancel::default();cancel.cancel();let f=Fake::new();let r=collect(direct(1),&f,&cancel);assert!(r.scan_incomplete&&r.incomplete);assert_eq!(f.candidate_calls.get(),0);}
#[test]fn plan_and_entry_budget_cutoffs_are_unfinished(){let r=collect(Plan{directories:(0..17).map(|n|(format!("synthetic/{n}").into(),Source::UserPrograms)).collect(),..Default::default()},&Fake::new(),&Cancel::default());assert!(r.scan_incomplete);let now=Instant::now();let r=collect_until_with_clock(direct(MAX_ENTRIES+1),&Fake::new(),&Cancel::default(),now+DISCOVERY_BUDGET,||now);assert_eq!(r.entries.len(),MAX_ENTRIES);assert!(r.scan_incomplete);}
#[test]fn visited_entry_issue_does_not_implicitly_mark_source_unvisited(){let mut r=Report::default();r.issue("synthetic invalid_quotes");assert!(r.incomplete);assert!(!r.scan_incomplete);r.scan_issue("synthetic budget");assert!(r.scan_incomplete);}

struct BudgetFixture(&'static str);
impl Provider for BudgetFixture {
 fn children(&self,_:&std::path::Path,remaining:usize,_:&Cancel)->Result<Vec<Node>,String>{match self.0{
  "nodes"=>Ok((0..=remaining).map(|_|Node{path:"synthetic.exe".into(),directory:false,reparse:false}).collect()),
  "depth"=>Ok(vec![Node{path:"synthetic/next".into(),directory:true,reparse:false}]),
  "reparse"=>Ok(vec![Node{path:"synthetic/reparse".into(),directory:true,reparse:true}]),
  _=>panic!("direct fixture does not enumerate"),
 }}
 fn candidate(&self,path:&std::path::Path,_:Source,_:&str,_:&Cancel)->Result<Candidate,String>{let mut candidate=item(path);candidate.aliases.push("x".repeat(MAX_SOURCE_BYTES+1));Ok(candidate)}
}
#[test]fn node_depth_and_reparse_directory_skips_leave_coverage_unfinished(){let now=Instant::now();for kind in ["nodes","depth","reparse"]{let r=collect_until_with_clock(Plan{directories:vec![("synthetic".into(),Source::UserPrograms)],..Default::default()},&BudgetFixture(kind),&Cancel::default(),now+DISCOVERY_BUDGET,||now);assert!(r.incomplete&&r.scan_incomplete,"{kind}");}}
#[test]fn source_and_entry_byte_cutoffs_leave_coverage_unfinished(){let now=Instant::now();let mut plan=direct(1);plan.direct[0].2="x".repeat(MAX_SOURCE_BYTES+1);let r=collect_until_with_clock(plan,&Fake::new(),&Cancel::default(),now+DISCOVERY_BUDGET,||now);assert!(r.scan_incomplete);let r=collect_until_with_clock(direct(1),&BudgetFixture("entry_bytes"),&Cancel::default(),now+DISCOVERY_BUDGET,||now);assert!(r.scan_incomplete&&r.entries.is_empty());}
