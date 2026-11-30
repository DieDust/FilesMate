//! The receipt model has no completion timestamp. Never assign "now" to restored history.
use std::collections::{BTreeMap,BTreeSet};
pub(super) type Key=(u64,u8);
#[derive(Default)]pub(super) struct ObservedTimes{initialized:bool,seen:BTreeSet<Key>,received:BTreeMap<Key,u64>}
impl ObservedTimes{
    pub fn observe(&mut self,keys:impl IntoIterator<Item=Key>,now:u64){
        for key in keys{
            if self.seen.insert(key)&&self.initialized{self.received.insert(key,now);}
        }
        self.initialized=true;
        while self.seen.len()>1024{if let Some(key)=self.seen.pop_first(){self.received.remove(&key);}}
    }
    pub fn received_at(&self,key:Key)->Option<u64>{self.received.get(&key).copied()}
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn restored_rows_are_not_given_a_fabricated_completion_time(){let mut t=ObservedTimes::default();t.observe([(1,0)],100);t.observe([(1,0)],200);assert_eq!(t.received_at((1,0)),None);}
    #[test]fn newly_received_rows_keep_their_first_observation_time(){let mut t=ObservedTimes::default();t.observe([],100);t.observe([(1,0)],110);t.observe([(1,0)],200);assert_eq!(t.received_at((1,0)),Some(110));}
    #[test]fn undo_and_redo_receipts_have_distinct_observations(){let mut t=ObservedTimes::default();t.observe([(1,0)],100);t.observe([(1,0),(1,1)],110);t.observe([(1,0),(1,1),(1,2)],120);assert_eq!(t.received_at((1,0)),None);assert_eq!(t.received_at((1,1)),Some(110));assert_eq!(t.received_at((1,2)),Some(120));}
    #[test]fn clock_rollback_and_retention_are_bounded(){let mut t=ObservedTimes::default();t.observe([],100);t.observe((0..2000).map(|id|(id,0)),200);t.observe([(1999,0)],100);assert_eq!(t.seen.len(),1024);assert_eq!(t.received_at((0,0)),None);assert_eq!(t.received_at((1999,0)),Some(200));}
}
