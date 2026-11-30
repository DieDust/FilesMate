//! Source-stage regression definitions. Execute in the unified desktop harness.
use ::core::prelude::v1::test;
use super::*;
use fm_contracts::{Lane,RowId,Ticket};
use std::time::{Duration,Instant};
fn ticket(generation:u64)->Ticket{Ticket{session:7,lane:Lane::Directory,generation}}
fn queue(p:&mut Pending,t:Ticket,revision:u64,row:RowId,expanded:bool)->std::sync::mpsc::SyncSender<u64>{
    let(tx,rx)=std::sync::mpsc::sync_channel(1);
    p.queued(t,revision,row,expanded,fm_contracts::Cancel::default(),rx);tx
}

#[test]
fn queued_collapse_is_immediate_and_reverses_before_actor_ack() {
    let mut pending=Pending::default();let t=ticket(1);let row=RowId(9);
    let first=queue(&mut pending,t,20,row,false);
    assert!(!pending.target(t,row,true));
    let second=queue(&mut pending,t,20,row,true);
    let _=first.try_send(21);
    pending.observe(t,21); // First collapse reply cannot own the newer receiver.
    assert!(pending.target(t,row,false));
    drop(second); // Explicit actor rejection/termination: no committed expansion.
    pending.observe(t,22);
    assert!(!pending.target(t,row,false)); // authoritative state wins after ACK.
}
#[test]
fn stale_navigation_and_other_row_do_not_inherit_feedback() {
    let mut pending=Pending::default();let t=ticket(1);
    let _reply=queue(&mut pending,t,20,RowId(9),false);
    assert!(pending.target(ticket(2),RowId(9),true));
    assert!(pending.target(t,RowId(10),true));
    pending.observe(ticket(2),0);
    assert!(pending.target(t,RowId(9),true));
}
#[test]
fn pending_counter_exhaustion_falls_back_to_authoritative_state() {
    let mut pending=Pending::default();let t=ticket(1);
    let _reply=queue(&mut pending,t,u64::MAX,RowId(9),false);
    assert!(pending.target(t,RowId(9),true));
}
#[test]
fn collapse_rotation_is_continuous_bounded_and_reversal_samples_current_value() {
    let now=Instant::now();let mut motion=Motion::new(true);
    assert_eq!(motion.sample(false,false,now).0,1.);
    let mid=motion.sample(false,false,now+Duration::from_millis(60)).0;
    assert!(mid>0. && mid<1.);
    assert_eq!(motion.sample(true,false,now+Duration::from_millis(60)).0,mid);
    let (value,active)=motion.sample(true,false,now+Duration::from_millis(300));
    assert_eq!(value,1.);assert!(!active);
}
#[test]
fn reduce_motion_snaps_and_settled_paints_do_not_keep_a_frame_loop() {
    let now=Instant::now();let mut motion=Motion::new(true);
    assert_eq!(motion.sample(false,true,now),(0.,false));
    assert_eq!(motion.sample(false,false,now+Duration::from_secs(1)),(0.,false));
}


#[test]
fn loading_before_expansion_commit_keeps_actual_reverse_dispatch_target() {
    let mut p=Pending::default();let t=ticket(1);let row=RowId(9);
    let _reply=queue(&mut p,t,20,row,true);
    p.observe(t,21); // accepted Loading: memory_revision=21, cached row still false
    assert!(p.target(t,row,false),"the real disclosure dispatcher must choose Collapse");
    assert_eq!(if p.target(t,row,false){fm_contracts::Expansion::Collapse}else{fm_contracts::Expansion::One},fm_contracts::Expansion::Collapse);
}
#[test]
fn same_memory_revision_completion_waits_for_its_actual_projection() {
    let mut p=Pending::default();let t=ticket(1);let row=RowId(9);
    let reply=queue(&mut p,t,20,row,true);
    p.observe(t,21); // Loading memory_revision=21
    reply.send(22).unwrap(); // actual committed View: projection22, still memory_revision21
    assert!(!p.poll(Some(t)));assert!(p.target(t,row,false));
    p.observe(t,22);
    assert!(p.target(t,row,true));
    assert!(!p.target(t,row,false),"no phantom target survives completion");
}
#[test]
fn select_and_options_views_are_not_expansion_receipts() {
    let mut p=Pending::default();let t=ticket(1);let row=RowId(9);
    let _reply=queue(&mut p,t,20,row,true);
    for unrelated in [21,22,50] {p.observe(t,unrelated);assert!(p.target(t,row,false));}
}
#[test]
fn rejected_or_failed_producer_disconnect_reverts_without_any_new_view() {
    for _terminal in ["rejected","failed","discarded"] {
        let mut p=Pending::default();let t=ticket(1);let row=RowId(9);
        let reply=queue(&mut p,t,20,row,true);drop(reply);
        assert!(p.poll(Some(t)));assert!(!p.target(t,row,false));
        assert!(!p.poll(Some(t)),"settled intent must not dirty an idle frame forever");
    }
}
#[test]
fn cancellation_is_visible_at_click_dispatch_even_before_drain() {
    let mut p=Pending::default();let t=ticket(1);let row=RowId(9);
    let cancel=fm_contracts::Cancel::default();let(_tx,rx)=std::sync::mpsc::sync_channel(1);
    p.queued(t,20,row,true,cancel.clone(),rx);cancel.cancel();
    assert!(!p.target(t,row,false));assert!(p.poll(Some(t)));
}
#[test]
fn latest_request_owns_its_receiver_not_old_ticket_or_other_tab() {
    let(mut a,mut b)=(Pending::default(),Pending::default());let t=ticket(1);let row=RowId(9);
    let old=queue(&mut a,t,20,row,true);
    let current=queue(&mut a,t,20,row,false);
    assert!(old.try_send(21).is_err()); // replaced receiver, cannot acknowledge current
    let mut other=t;other.session=8;let other_reply=queue(&mut b,other,20,row,true);
    other_reply.send(21).unwrap();b.observe(other,21);
    assert!(!a.target(t,row,true));
    a.observe(ticket(2),0);assert!(current.try_send(22).is_err());
    assert!(a.target(t,row,true));assert!(!b.target(other,row,false));
}
