//! Read-only retry stays bound to the captured directory and its live owner.
use fm_contracts::Ticket;
use crate::DirectoryCommand;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Scope {pub ticket:Ticket,pub revision:u64,pub query_generation:u64}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Token {pub ticket:Ticket,pub revision:u64,pub query_generation:u64,pub request:u64}
pub fn accepts(open:bool,current:Option<Token>,incoming:Token)->bool {open&&current==Some(incoming)}
pub fn retry(expected:Scope,current:Option<Scope>,owner_visible:bool,request:u64,
    send:impl FnOnce(DirectoryCommand)->Result<(),String>)->Result<Token,String> {
    if !owner_visible||current!=Some(expected){return Err("原目录已关闭、切换或读取代次已改变，请重新打开目录诊断".into());}
    send(DirectoryCommand::Diagnostics{ticket:expected.ticket,revision:expected.revision,query_generation:expected.query_generation,request})?;
    Ok(Token{ticket:expected.ticket,revision:expected.revision,query_generation:expected.query_generation,request})
}
#[cfg(test)]mod tests {
    use super::*;use fm_contracts::Lane;
    fn scope()->Scope {Scope{ticket:Ticket{session:91,lane:Lane::Directory,generation:3},revision:8,query_generation:2}}
    #[test]fn general_retry_dispatches_to_original_directory_and_new_response_replaces_report() {
        let source=scope();let mut sent=Vec::new();
        let first=retry(source,Some(source),true,10,|c|{sent.push(c);Ok(())}).unwrap();
        let second=retry(source,Some(source),true,11,|c|{sent.push(c);Ok(())}).unwrap();
        assert_eq!(sent.len(),2);assert!(matches!(&sent[1],DirectoryCommand::Diagnostics{ticket,revision:8,request:11,..} if *ticket==source.ticket));
        assert!(!accepts(true,Some(second),first));assert!(accepts(true,Some(second),second));assert!(!accepts(false,Some(second),second));
    }
    #[test]fn stale_revision_closed_split_or_transferred_source_never_dispatches() {
        let s=scope();let mut changed=s;changed.revision+=1;
        for current in [None,Some(changed)] {assert!(retry(s,current,true,12,|_|panic!("wrong directory")).is_err());}
        assert!(retry(s,Some(s),false,12,|_|panic!("hidden owner")).is_err());
        let mut switched=s;switched.ticket.session+=1;
        assert!(retry(s,Some(switched),true,12,|_|panic!("different session")).is_err());
    }
    #[cfg(windows)]
    #[test]fn general_retry_reaches_live_private_directory_actor_and_returns_a_new_report() {
        use fm_contracts::{Cancel,DirectoryUpdate,LoadState,RESPONSE_QUEUE};
        use std::{sync::mpsc,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
        let root=std::env::temp_dir().join(format!("fm-review-diagnostic-{}-{}",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let source=root.join("source");std::fs::create_dir_all(&source).unwrap();std::fs::write(source.join("keep.txt"),b"diagnostic source sentinel").unwrap();
        let client=fm_directory::service::Client::start(root.join("cache")).unwrap();let ticket=scope().ticket;
        let(tx,rx)=mpsc::sync_channel(RESPONSE_QUEUE);
        client.send(DirectoryCommand::Open{ticket,path:source.clone(),expected:None,cancel:Cancel::default(),reply:tx}).unwrap();
        let until=Instant::now()+Duration::from_secs(10);
        let captured=loop {
            assert!(Instant::now()<until,"private directory did not open");
            if let Ok(DirectoryUpdate::View(view))=rx.recv_timeout(Duration::from_millis(100)) {
                if view.total==1&&matches!(view.state,LoadState::Complete|LoadState::Empty){break Scope{ticket,revision:view.revision,query_generation:view.query_generation};}
            }
        };
        let first=retry(captured,Some(captured),true,81,|c|client.send(c)).unwrap();
        let second=retry(captured,Some(captured),true,82,|c|client.send(c)).unwrap();
        let mut got_new=false;let until=Instant::now()+Duration::from_secs(10);
        while Instant::now()<until {
            if let Ok(DirectoryUpdate::Diagnostics{ticket,revision,query_generation,request,report})=rx.recv_timeout(Duration::from_millis(100)) {
                let incoming=Token{ticket,revision,query_generation,request};
                if request==81 {assert_eq!(incoming,first);assert!(!accepts(true,Some(second),incoming));}
                if accepts(true,Some(second),incoming) {assert_eq!(report.unwrap().scope,source);got_new=true;break;}
            }
        }
        assert!(got_new,"new diagnostic report did not reach original Directory");
        client.send(DirectoryCommand::Close(ticket.session)).unwrap();
        assert_eq!(std::fs::read(source.join("keep.txt")).unwrap(),b"diagnostic source sentinel");
    }
}
