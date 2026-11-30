//! Management-only startup before schema growth. Same storage lease, owner and
//! guarded connection are retained; no scanner/watch/root publication runs.
use super::*;
use management::{Action,Status,Reply};

pub(super) fn allowed(command:&Command)->bool {
 matches!(command,Command::Manage{action:Action::Inspect|Action::UseAutomaticCapacity{..}|Action::KeepQuotaAndRetry{..},..})
}
fn status(opening:&StartupStorage,message:&str)->Result<Status,String>{
 if opening.db.must_close(){return Err("索引事务结果未确认；请重启索引后台后核对".into())}
 let review=startup_quota::inspect(&opening.db).map_err(error)?.ok_or("索引恢复状态已变化，请重新打开后台")?;
 let budget=review.budget;let page=budget.revision.page_size;
 let configured_budget_bytes=budget.revision.configured_pages.map(|n|n.checked_mul(page).ok_or("容量数值溢出")).transpose()?;
 let storage=storage_budget::sample_space(&opening.cache).ok().map(|s|management::DiskUsage{main_file_bytes:s.main_bytes,wal_bytes:s.wal_bytes,shm_bytes:s.shm_bytes,available_bytes:s.available_bytes});
 Ok(Status{schema:review.schema,database_bytes:budget.main_bytes().ok_or("容量数值溢出")?,budget_bytes:budget.budget_bytes().ok_or("容量数值溢出")?,
  automatic_capacity:opening.db.automatic_growth_ready()&&configured_budget_bytes.is_none(),configured_budget_bytes,
  startup_recovery:Some(message.into()),storage,roots:vec![],exclusions:Default::default()})
}
fn notice(review:&startup_quota::Review)->String {
 match review.reason {
  startup_quota::Reason::ExplicitReview=>"旧索引保存了自定义容量上限。升级前请选择自动增长，或保留上限并尝试升级；原文件与索引记录均保留。",
  startup_quota::Reason::Exhausted=>"旧索引已达到自定义容量上限。可改为自动增长后继续升级；真实磁盘空间不足仍会暂停写入。",
  startup_quota::Reason::AutoMigrationPending=>"自动容量设置已保存，但索引升级尚未完成。请选择重试；已提交记录保留。",
 }.into()
}
pub(super) fn serve(mut opening:StartupStorage,tag_root:Option<PathBuf>,rx:Receiver<Command>,ready:SyncSender<Result<(),String>>,flag:Arc<AtomicBool>){
 // Private memory actors do not inspect persistent quota metadata or gain disk
 // mutation permission. InspectStore keeps its existing read-only command rule.
 let review=if opening.storage_lease.is_some()&&opening.db.automatic_growth_ready(){
  match startup_quota::inspect(&opening.db){Ok(value)=>value,Err(e)=>{let _=ready.send(Err(error(e)));return;}}
 }else{None};
 let Some(review)=review else {
  match Store::initialize(opening){
   Ok(mut store)=>{store.tags=std::cell::RefCell::new(tag_projection::Catalog::new(tag_root));flag.store(false,Ordering::Release);if ready.send(Ok(())).is_ok(){run(store,rx);}},
   Err((_opening,message))=>{let _=ready.send(Err(message));}
  }return;
 };
 // Recovery status is read-only. Its CAS token is the connection ceiling;
 // the saved user quota is displayed separately. Do not set a cap in DELETE mode.
 let mut message=notice(&review);
 if ready.send(Ok(())).is_err(){return;}
 while let Ok(command)=rx.recv(){
  let Command::Manage{request,action,reply}=command else {continue;};
  // Revalidate here as well as Client::send: tests/internal senders cannot use
  // an InspectStore binding as a write-capable recovery shortcut.
  let _lease=match opening.read_scope.management(&action){Ok(lease)=>lease,Err(e)=>{let _=reply.try_send(Reply{request,result:Err(e)});continue;}};
  if matches!(action,Action::Inspect){let result=status(&opening,&message);let terminal=opening.db.must_close();let _=reply.try_send(Reply{request,result});if terminal{return;}continue;}
  let permit=match action {
   Action::UseAutomaticCapacity{expected_budget_bytes}=>startup_quota::prepare_automatic(&mut opening.db,expected_budget_bytes),
   Action::KeepQuotaAndRetry{expected_budget_bytes}=>startup_quota::keep_quota_and_retry(&opening.db,expected_budget_bytes),
   _=>{let _=reply.try_send(Reply{request,result:Err("请先完成索引容量确认，暂不执行索引任务".into())});continue;}
  };
  let permit=match permit{Ok(permit)=>permit,Err(e)=>{let terminal=e.close_writer||opening.db.must_close();let _=reply.try_send(Reply{request,result:Err(error(e))});if terminal{return;}continue;}};
  // Both choices are explicit. Auto's audit+pending marker has committed before
  // migration; failed migration never pretends this accepted policy rolled back.
  let (next,failure)=match Store::initialize(opening){
   Ok(mut store)=>match startup_quota::finish(&mut store.db,permit){
    Ok(())=>{
     let result=management::inspect_with_work(&store,&HashMap::new(),None,false);
     if result.is_err()||store.db.must_close(){let _=reply.try_send(Reply{request,result});return;}
     store.tags=std::cell::RefCell::new(tag_projection::Catalog::new(tag_root));
     flag.store(false,Ordering::Release);let _=reply.try_send(Reply{request,result});run(store,rx);return;
    },
    Err(e)=>{if e.close_writer {let _=reply.try_send(Reply{request,result:Err(error(e))});return;}let text=error(e);(store.into_startup(),text)}
   },
   Err((next,text))=>(next,text)
  };
  opening=next;
  if opening.db.must_close(){let _=reply.try_send(Reply{request,result:Err(format!("索引升级事务结果未确认，请重启后台核对；停止后续写入：{failure}"))});return;}
  opening=match opening.reopen(){Ok(value)=>value,Err(e)=>{let _=reply.try_send(Reply{request,result:Err(e)});return;}};
  // A fresh owned connection removes partially-created TEMP views/tables. The
  // persisted pending/review markers, not transient TEMP state, govern retries.
  message=format!("索引升级未完成，原记录保留。容量设置以当前显示为准，可重试；错误：{failure}");
  let result=status(&opening,&message);let terminal=opening.db.must_close();let _=reply.try_send(Reply{request,result});if terminal{return;}
 }
}
