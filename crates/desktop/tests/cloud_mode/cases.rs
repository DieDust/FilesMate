// Additional tracer bullet: the same private-mode invariant at every dispatch entrance.
#[test]fn private_dispatch_entries_do_not_touch_cloud_io_or_preferences(){
 let actions:[(&str,fn(&mut Browser,&mut Context<Browser>));8]=[
  ("sync",|b,cx|b.sync_cloud_locations(cx)),
  ("picker",|b,cx|b.pick_cloud_location(cx)),
  ("open",|b,cx|b.open_cloud_location("cloud:OneDrive",1,cx)),
  ("custom",|b,cx|b.open_custom_cloud_location(1,1,cx)),
  ("save",|b,cx|b.save_cloud_location(catalog::file(3),cx)),
  ("remove",|b,cx|b.remove_cloud_location(1,cx)),
  ("pump",|b,cx|b.pump_cloud_locations(cx)),
  ("queued_pump",|b,cx|{b.workspace_policy.cloud.catalog.refresh();b.pump_cloud_locations(cx)}),
 ];
 let mut violations=Vec::new();
 for (name,action) in actions{
  PROMPTS.with(|n|n.set(0));let(h,mut cx,spy)=fixture(false,true);invoke(&h,&mut cx,action);
  let queued=cx.tasks.borrow().len();drive(&mut cx);let b=h.0.borrow();
  let io=spy.scans.load(std::sync::atomic::Ordering::SeqCst)+spy.verifies.load(std::sync::atomic::Ordering::SeqCst)+spy.inspections.load(std::sync::atomic::Ordering::SeqCst);
  let wrote=b.preferences.0.borrow().writes;let prompted=PROMPTS.with(|n|n.get());
  if queued!=0||io!=0||wrote!=0||prompted!=0||!b.workspace_policy.cloud.message.is_empty(){violations.push((name,queued,io,wrote,prompted));}
 }
 assert!(violations.is_empty(),"private dispatch admitted side effects: {violations:?}");
}
#[test]fn normal_picker_reply_is_discarded_after_owner_closes(){
 let(h,mut cx,spy)=fixture(true,true);invoke(&h,&mut cx,|b,cx|{b.pick_cloud_location(cx);b.session_closing=Some(())});drive(&mut cx);assert_eq!(spy.inspections.load(std::sync::atomic::Ordering::SeqCst),0);assert_eq!(h.0.borrow().preferences.0.borrow().writes,0);
}
// Exact real sync/refresh methods with actual Catalog; no native data access.
#[test]fn private_refresh_does_not_configure_or_schedule_personal_discovery(){
 let (h,mut cx,spy)=fixture(false,true);
 invoke(&h,&mut cx,|b,cx|b.refresh_cloud_locations(cx));
 assert_eq!(catalog::state(&h.0.borrow().workspace_policy.cloud.catalog),(0,0,false),"private refresh must stop before real Catalog.configure/refresh");
 drive(&mut cx);
 assert_eq!(spy.scans.load(std::sync::atomic::Ordering::SeqCst),0);
 assert_eq!(spy.verifies.load(std::sync::atomic::Ordering::SeqCst),0);
}
#[test]fn normal_refresh_keeps_discovery_and_saved_folder_verification(){
 let(h,mut cx,spy)=fixture(true,true);invoke(&h,&mut cx,|b,cx|b.refresh_cloud_locations(cx));drive(&mut cx);
 let b=h.0.borrow();assert_eq!(spy.scans.load(std::sync::atomic::Ordering::SeqCst),1);assert_eq!(spy.verifies.load(std::sync::atomic::Ordering::SeqCst),1);assert_eq!(b.cloud_locations_snapshot().roots.len(),1);assert_eq!(b.cloud_locations_snapshot().custom.len(),1);
}
#[test]fn secondary_refresh_keeps_catalog_idle(){
 let(h,mut cx,spy)=fixture(true,false);invoke(&h,&mut cx,|b,cx|b.refresh_cloud_locations(cx));drive(&mut cx);assert_eq!(catalog::state(&h.0.borrow().workspace_policy.cloud.catalog),(0,0,false));assert_eq!(spy.scans.load(std::sync::atomic::Ordering::SeqCst),0);
}
#[test]fn normal_cancel_before_pump_prevents_scan(){
 let(h,mut cx,spy)=fixture(true,true);invoke(&h,&mut cx,|b,cx|{b.refresh_cloud_locations(cx);b.cancel_cloud_locations(cx)});drive(&mut cx);assert_eq!(spy.scans.load(std::sync::atomic::Ordering::SeqCst),0);assert!(!h.0.borrow().workspace_policy.cloud.catalog.busy());
}
#[test]fn normal_unchanged_sync_does_not_rescan(){
 let(h,mut cx,spy)=fixture(true,true);invoke(&h,&mut cx,|b,cx|b.sync_cloud_locations(cx));drive(&mut cx);invoke(&h,&mut cx,|b,cx|b.sync_cloud_locations(cx));drive(&mut cx);assert_eq!(spy.scans.load(std::sync::atomic::Ordering::SeqCst),1);
}
#[test]fn normal_open_preserves_owner_and_revision(){
 let(h,mut cx,_)=fixture(true,true);invoke(&h,&mut cx,|b,cx|b.refresh_cloud_locations(cx));drive(&mut cx);
 let revision=h.0.borrow().cloud_locations_snapshot().revision;
 invoke(&h,&mut cx,|b,cx|b.open_cloud_location("cloud:OneDrive",revision,cx));drive(&mut cx);assert_eq!(h.0.borrow().navigations,1);
 invoke(&h,&mut cx,|b,cx|{b.open_cloud_location("cloud:OneDrive",revision,cx);b.tabs[0].session.id+=1});drive(&mut cx);assert_eq!(h.0.borrow().navigations,1);
}
