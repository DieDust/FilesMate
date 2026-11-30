//! Data-only FIFO. A slot covers preparation, permission and initial indexing.
#[derive(Default)]pub(super) struct Queue{next:u64,items:std::collections::VecDeque<u64>}
impl Queue{
 pub fn enqueue(&mut self)->Result<u64,String>{if self.items.len()>=26{return Err("索引启动队列已满".into())}self.next=self.next.checked_add(1).ok_or("启动队列编号已耗尽")?;self.items.push_back(self.next);Ok(self.next)}
 pub fn ready(&self,id:u64)->bool{self.items.front()==Some(&id)}
 pub fn finish(&mut self,id:u64){self.items.retain(|v|*v!=id);}
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn three_drives_are_accepted_and_started_one_at_a_time(){let mut q=Queue::default();let a=q.enqueue().unwrap();let b=q.enqueue().unwrap();let c=q.enqueue().unwrap();assert!(q.ready(a));assert!(!q.ready(b)&&!q.ready(c));q.finish(a);assert!(q.ready(b)&&!q.ready(c));q.finish(b);assert!(q.ready(c));}
 #[test]fn cancel_queued_disk_does_not_release_active_or_launch_cancelled(){let mut q=Queue::default();let a=q.enqueue().unwrap();let b=q.enqueue().unwrap();let c=q.enqueue().unwrap();q.finish(b);assert!(q.ready(a)&&!q.ready(c)&&!q.ready(b));q.finish(a);assert!(q.ready(c));q.finish(a);assert!(q.ready(c));}
 #[test]fn admission_is_bounded_and_failed_admission_preserves_order(){let mut q=Queue::default();let first=q.enqueue().unwrap();for _ in 1..26{q.enqueue().unwrap();}assert!(q.enqueue().is_err());assert!(q.ready(first));}
}
