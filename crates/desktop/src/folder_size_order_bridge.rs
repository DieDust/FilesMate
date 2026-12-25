//! One bounded pending actor publication per directory tab, with actual receipt.
use super::*;
use fm_application::folder_sizes::{OrderPublication as Publication,OrderValue as Value};
use crate::sort_viewport_intent::{SharedReceipt,ReceiptState};
// The numbers can repaint as soon as they arrive. Rebuilding the ordered
// directory projection is structural and invalidates positional gestures.
const BATCH_INTERVAL: Duration = Duration::from_secs(2);
const RECEIPT_WAIT:Duration=Duration::from_secs(5);
type Signature=(SizeBinding,u64,LocatedFile,bool,fm_contracts::EntryGrouping,Vec<(LocatedFile,i64,Instant)>);
#[derive(Default)]
pub(super) struct Bridge {
    wake:Option<u64>,
    batch_until:Option<Instant>,
    failed:u8,
    desired:Option<Signature>,
    refused:Option<Signature>,
    confirmed:Option<Signature>,
    pending:Option<(Signature,u64,SharedReceipt)>,
    deadline:Option<Instant>,
    retry_at:Option<Instant>,
}
impl Bridge {
    #[cfg(test)]
    pub(super) fn test_confirmed_count(&self,binding:SizeBinding,query:u64)->Option<usize>{self.confirmed.as_ref().filter(|s|s.0==binding&&s.1==query&&self.desired.as_ref()==Some(*s)).map(|s|s.5.len())}
    fn defer_order(&mut self, now: Instant, scanning: bool, interacting: bool) -> bool {
        if !scanning { self.batch_until = None; }
        if interacting {
            // Waiting for input to finish isn't a failed actor submission.
            if self.pending.is_none() && self.deadline.is_some() {
                self.deadline = Some(now + RECEIPT_WAIT);
            }
            return true;
        }
        if !scanning { return false; }
        let until = self.batch_until.get_or_insert(now + BATCH_INTERVAL);
        if now < *until { return true; }
        *until = now + BATCH_INTERVAL;
        false
    }
    fn desire(&mut self,signature:&Signature,now:Instant){
        if self.desired.as_ref()!=Some(signature){self.desired=Some(signature.clone());self.failed=0;self.refused=None;self.deadline=Some(now+RECEIPT_WAIT);}
    }
    /// Called only after successful queue admission. Previous confirmation no
    /// longer proves current actor order: this publication may commit even if
    /// its local receipt times out. A timeout is NOT remote cancellation.
    fn enqueued(&mut self,signature:Signature,sequence:u64,receipt:SharedReceipt){
        self.confirmed=None;
        self.pending=Some((signature,sequence,receipt));
    }
    /// true means the one admitted publication still has no terminal receipt.
    fn poll_receipt(&mut self,now:Instant)->bool {
        let Some((sent,sequence,rx))=&self.pending else{return false;};
        let Some(outcome)=rx.borrow_mut().poll()else{return true;};
        let matched=matches!(outcome,Ok(ref r) if r.ticket==sent.0.ticket&&r.query_generation==sent.1&&r.sequence==*sequence);
        if matched {self.confirmed=Some(sent.clone());self.retry_at=None;self.failed=0;}
        else {self.failed=self.failed.saturating_add(1);self.retry_at=Some(now+Duration::from_millis(250));}
        self.pending=None;false
    }

    // Success is terminal only for THIS desired signature, never an old ACK.
    fn confirmed_current(&mut self,signature:&Signature)->bool {
        if self.confirmed.as_ref()!=Some(signature)||self.desired.as_ref()!=Some(signature){return false;}
        self.deadline=None;self.retry_at=None;self.failed=0;self.refused=None;true
    }
}
impl Browser {
    pub(crate) fn send_size_sort_from_existing_proof(&mut self,ticket:Ticket,query:u64,
        options:&ViewOptions,cx:&mut Context<Self>)->Option<Result<(),String>> {
        let tab=self.tabs.iter().find(|t|t.session.id==ticket.session)?;
        if options.sort!=SortKey::Size || options.query.is_some() || options.search.is_some()
            || options.index_directory.is_some() || options.query_subtree || tab.navigation_frame.is_some(){return None;}
        let binding=self.size_binding(ticket.session)?;
        if binding.ticket!=ticket { return None; }
        let root=tab.view.as_ref()?.root_file.as_ref()?.clone();
        let intent=tab.sort_viewport.as_ref()?;
        if intent.origin!=crate::sort_viewport_intent::Origin::ExplicitSort
            || !intent.matches(ticket,Some(&root),query) || intent.awaiting_query{return None;}
        // The existing controller returns only original proof-bound exact values.
        let values=self.functionality.sizes.ordering_values(binding,&root);
        if values.is_empty(){return None;}
        let signature=(binding,query,root.clone(),options.descending,options.grouping,values.iter().map(Value::signature).collect());
        let sequence=next();let (reply,rx)=std::sync::mpsc::sync_channel(1);
        let publication=Publication{binding,query_generation:query,root,sequence,values};
        let sent=self.directories.client.send_options_with_size_order(options.clone(),publication,reply);
        if sent.is_ok() {
            let bridge=self.functionality.size_order_bridge.entry(ticket.session).or_default();
            *bridge=Bridge::default();
            bridge.desire(&signature,Instant::now());
            let receipt=ReceiptState::new(rx,bridge.deadline.expect("desired publication deadline"));
            bridge.enqueued(signature,sequence,receipt);
            order_wake(bridge,ticket.session,cx);
        }
        Some(sent)
    }
    pub(super) fn synchronize_folder_size_order(&mut self,session:u64,cx:&mut Context<Self>){
        let Some(binding)=self.size_binding(session)else{self.functionality.size_order_bridge.remove(&session);return;};
        let Some(tab)=self.tabs.iter().find(|t|t.session.id==session)else{return;};
        if tab.options.sort!=SortKey::Size{self.functionality.size_order_bridge.remove(&session);return;}
        let query=tab.query_generation;
        if tab.view.as_ref().is_none_or(|v|v.query_generation!=query){return;}
        let Some(root)=tab.view.as_ref().and_then(|v|v.root_file.clone())else{return;};
        let scanning = self.functionality.size_pumps.get(&session).is_some_and(|(b, _)| *b == binding);
        let now = Instant::now();
        let interacting = self.tabs[self.active].session.id == session
            && (self.directory_marquee.defer_size_order(now, tab.click_intent.is_some())
                || fm_platform_windows::native_drag::left_button_down() || cx.has_active_drag());
        let bridge = self.functionality.size_order_bridge.entry(session).or_default();
        if bridge.poll_receipt(now) {
            order_wake(bridge, session, cx);
            return;
        }
        // Coalesce before cloning every path and proof. Never queue a delayed
        // snapshot: the wake re-reads the current epoch and the live proofs.
        if bridge.defer_order(now, scanning, interacting) {
            order_wake(bridge, session, cx);
            return;
        }
        let values:Vec<Value>=self.functionality.sizes.ordering_values(binding,&root);
        let signature=(binding,query,root.clone(),tab.options.descending,tab.options.grouping,values.iter().map(Value::signature).collect());
        bridge.desire(&signature,Instant::now());
        if bridge.refused.as_ref()==Some(&signature){return;}
        if bridge.confirmed_current(&signature){return;}
        if bridge.failed>=3 || bridge.deadline.is_some_and(|d|Instant::now()>=d) {
            bridge.refused=Some(signature);record(serde_json::json!({"event":"folder_size_order_publication_refused","ticket":binding.ticket,"revision":binding.revision,"query_generation":query,"attempts":bridge.failed}));
            self.functionality.size_auto_status.insert(session,format!("{} · {}",fm_settings::localization::tr("排序"),fm_settings::localization::tr("未完成")));
            return;
        }
        if bridge.retry_at.is_some_and(|t|Instant::now()<t){order_wake(bridge,session,cx);return;}
        let(reply,rx)=std::sync::mpsc::sync_channel(1);
        let sequence=next();
        let publication=Publication{binding,query_generation:query,root,sequence,values};
        match self.directories.client.send(DirectoryCommand::FolderSizeOrder{publication,reply}) {
            Ok(())=>{
                let receipt=ReceiptState::new(rx,bridge.deadline.expect("desired publication deadline"));
                bridge.enqueued(signature,sequence,receipt.clone());
                if let Some(tab)=self.tabs.iter_mut().find(|t|t.session.id==session){
                    tab.capture_size_publication(binding.ticket,query,sequence,receipt);
                }
            },
            Err(_)=>{bridge.failed=bridge.failed.saturating_add(1);bridge.retry_at=Some(Instant::now()+Duration::from_millis(250));},
        }
        // Receipt polling is finite and only exists while this exact publication
        // is pending/retrying; it is not an idle worker keepalive.
        order_wake(bridge,session,cx);
    }
}

fn order_wake(bridge:&mut Bridge,session:u64,cx:&mut Context<Browser>){
    if bridge.wake.is_some(){return;}
    let nonce=next();bridge.wake=Some(nonce);
    cx.spawn(async move|owner,cx|{Timer::after(Duration::from_millis(250)).await;let _=owner.update(cx,|s,cx|{
        if let Some(bridge)=s.functionality.size_order_bridge.get_mut(&session) {
            if bridge.wake!=Some(nonce){return;}bridge.wake=None;
        }else{return;}
        // A sibling change may advance the epoch with this wake still armed.
        // Notify only a live session, never publish the captured old binding.
        if s.size_binding(session).is_some(){cx.notify();}
    });}).detach();
}

#[cfg(test)] mod tests {
    use super::*;
    #[test]
    fn live_scan_batches_without_starving_or_delaying_the_final_order() {
        let mut b = Bridge::default();
        let start = Instant::now();
        for i in 0..20 { assert!(b.defer_order(start + Duration::from_millis(i*100), true, false)); }
        assert!(!b.defer_order(start + BATCH_INTERVAL, true, false));
        assert!(b.defer_order(start + BATCH_INTERVAL, true, false));
        assert!(!b.defer_order(start + BATCH_INTERVAL, false, false));
        assert!(b.batch_until.is_none());
    }
    #[test]
    fn input_outlasting_a_receipt_budget_releases_the_latest_order() {
        let mut b = Bridge::default();
        let now = Instant::now();
        b.desire(&signature(1), now);
        assert!(b.defer_order(now, true, false));
        let later = now + RECEIPT_WAIT + BATCH_INTERVAL;
        assert!(b.defer_order(later, true, true));
        assert!(b.defer_order(later, false, true));
        assert!(!b.defer_order(later, false, false));
        assert!(b.deadline.unwrap() > later && b.failed == 0);
    }
    fn signature(query:u64)->Signature{(SizeBinding{ticket:fm_contracts::Ticket{session:1,lane:fm_contracts::Lane::Directory,generation:1},revision:7},query,LocatedFile{id:fm_contracts::FileId{volume:1,object:2},path:"owned/root".into()},false,fm_contracts::EntryGrouping::Mixed,vec![])}
    #[test] fn confirmed_signature_remains_terminal_after_original_deadline(){
        let s=signature(1);let mut b=Bridge{desired:Some(s.clone()),confirmed:Some(s.clone()),deadline:Some(Instant::now()),failed:3,retry_at:Some(Instant::now()),..Default::default()};
        assert!(b.confirmed_current(&s));assert!(b.deadline.is_none());assert!(b.retry_at.is_none());assert_eq!(b.failed,0);
        assert!(b.confirmed_current(&s));assert!(b.refused.is_none());
    }
    #[test] fn old_ack_does_not_retire_new_desired_budget(){
        let old=signature(1);let new=signature(2);let deadline=Instant::now();let mut b=Bridge{desired:Some(new.clone()),confirmed:Some(old.clone()),deadline:Some(deadline),failed:1,..Default::default()};
        assert!(!b.confirmed_current(&new));assert!(!b.confirmed_current(&old));assert_eq!(b.deadline,Some(deadline));assert_eq!(b.failed,1);
    }
    fn receipt(signature:&Signature,sequence:u64,revision:u64)->fm_application::folder_sizes::OrderReceipt {
        fm_application::folder_sizes::OrderReceipt{ticket:signature.0.ticket,query_generation:signature.1,sequence,revision}
    }
    fn admitted(bridge:&mut Bridge,signature:&Signature,sequence:u64,deadline:Instant)->(std::sync::mpsc::SyncSender<Result<fm_application::folder_sizes::OrderReceipt,String>>,SharedReceipt){
        let(tx,rx)=std::sync::mpsc::sync_channel(1);let shared=ReceiptState::new(rx,deadline);
        bridge.enqueued(signature.clone(),sequence,shared.clone());(tx,shared)
    }
    #[test] fn production_events_aba_timeout_and_late_commit_require_fresh_confirmation(){
        let now=Instant::now();let a=signature(1);let mut b=a.clone();
        // Same ticket/query/content epoch: an exact size enters then leaves the
        // producer evidence set, e.g. expiry. Query generation need not rewind.
        b.5.push((a.2.clone(),10,now+RECEIPT_WAIT));
        let mut bridge=Bridge::default();bridge.desire(&a,now);
        let(tx_a,_)=admitted(&mut bridge,&a,1,now+RECEIPT_WAIT);
        tx_a.send(Ok(receipt(&a,1,10))).unwrap();assert!(!bridge.poll_receipt(now));assert!(bridge.confirmed_current(&a));
        bridge.desire(&b,now);let(tx_b,late_b)=admitted(&mut bridge,&b,2,now);
        assert!(bridge.confirmed.is_none(),"successful enqueue immediately revokes actor proof for A");
        bridge.desire(&a,now);assert!(!bridge.poll_receipt(now));
        assert!(!bridge.confirmed_current(&a),"timeout did not cancel B or prove A");
        // A real channel can receive B's successful late commit after local timeout.
        tx_b.send(Ok(receipt(&b,2,11))).unwrap();
        assert!(matches!(late_b.borrow_mut().poll(),Some(Err(_))));
        assert!(!bridge.poll_receipt(now));assert!(!bridge.confirmed_current(&a));
        let(tx_a2,_)=admitted(&mut bridge,&a,3,now+RECEIPT_WAIT);
        tx_a2.send(Ok(receipt(&a,3,12))).unwrap();assert!(!bridge.poll_receipt(now));assert!(bridge.confirmed_current(&a));
    }
    #[test] fn late_old_receipt_cannot_confirm_or_retire_new_inflight_publication(){
        let now=Instant::now();let a=signature(1);let mut b=a.clone();b.5.push((a.2.clone(),10,now+RECEIPT_WAIT));
        let mut bridge=Bridge::default();bridge.desire(&b,now);
        let(tx_b,old_rx)=admitted(&mut bridge,&b,20,now);assert!(!bridge.poll_receipt(now));
        bridge.desire(&a,now);let(tx_a,_)=admitted(&mut bridge,&a,21,now+RECEIPT_WAIT);
        tx_b.send(Ok(receipt(&b,20,30))).unwrap();assert!(matches!(old_rx.borrow_mut().poll(),Some(Err(_))));
        assert!(bridge.poll_receipt(now));assert!(!bridge.confirmed_current(&a));assert_eq!(bridge.pending.as_ref().unwrap().1,21);
        tx_a.send(Ok(receipt(&a,21,31))).unwrap();assert!(!bridge.poll_receipt(now));assert!(bridge.confirmed_current(&a));
    }
    #[test] fn crossed_identity_receipt_is_not_confirmation(){
        for field in 0..3 {let now=Instant::now();let a=signature(1);let mut bridge=Bridge::default();bridge.desire(&a,now);let(tx,_)=admitted(&mut bridge,&a,41,now+RECEIPT_WAIT);let mut wrong=receipt(&a,41,10);match field {0=>wrong.sequence+=1,1=>wrong.ticket.generation+=1,_=>wrong.query_generation+=1};tx.send(Ok(wrong)).unwrap();assert!(!bridge.poll_receipt(now));assert!(!bridge.confirmed_current(&a));assert_eq!(bridge.failed,1);}
    }
    #[test] fn failed_queue_admission_does_not_revoke_unchanged_actor_proof(){
        let now=Instant::now();let a=signature(1);let mut b=a.clone();b.5.push((a.2.clone(),10,now+RECEIPT_WAIT));let mut bridge=Bridge::default();bridge.desire(&a,now);let(tx,_)=admitted(&mut bridge,&a,1,now+RECEIPT_WAIT);tx.send(Ok(receipt(&a,1,10))).unwrap();assert!(!bridge.poll_receipt(now));assert!(bridge.confirmed_current(&a));
        bridge.desire(&b,now);let(queue,_rx)=std::sync::mpsc::sync_channel(1);queue.try_send(()).unwrap();assert!(matches!(queue.try_send(()),Err(std::sync::mpsc::TrySendError::Full(()))));
        // Production calls enqueued only in the send Ok arm. B never entered actor.
        bridge.desire(&a,now);assert!(bridge.confirmed_current(&a));
    }

}
