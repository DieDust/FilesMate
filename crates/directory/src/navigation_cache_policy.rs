//! Bounded inactive-directory payload accounting, not a process-RSS limit.
use std::collections::VecDeque;
pub(crate) const MAX_ROOTS:usize=16;
pub(crate) const MAX_BYTES:usize=24*1024*1024;
pub(crate) const NODE_CHARGE:usize=512;
#[derive(Clone,Debug)]
pub(crate) struct Roots {order:VecDeque<(i64,usize)>,bytes:usize,roots_limit:usize,bytes_limit:usize}
impl Default for Roots {fn default()->Self{Self{order:VecDeque::new(),bytes:0,roots_limit:MAX_ROOTS,bytes_limit:MAX_BYTES}}}
impl Roots {
    pub(crate) fn activate(&mut self,id:i64)->bool {
        if let Some(at)=self.order.iter().position(|(root,_)|*root==id) {
            let(_,bytes)=self.order.remove(at).unwrap();self.bytes-=bytes;true
        } else {false}
    }
    /// IDs returned must be deleted only when they have no active panels.
    pub(crate) fn retain(&mut self,id:i64,bytes:usize)->Vec<i64> {
        self.activate(id);let mut evicted=Vec::new();
        if bytes==0||bytes>self.bytes_limit||self.roots_limit==0 {evicted.push(id);return evicted;}
        while self.order.len()>=self.roots_limit||self.bytes>self.bytes_limit-bytes {
            let(root,cost)=self.order.pop_front().unwrap();self.bytes-=cost;evicted.push(root);
        }
        self.order.push_back((id,bytes));self.bytes+=bytes;evicted
    }
    pub(crate) fn bytes_limit(&self)->usize{self.bytes_limit}
    pub(crate) fn measure_nodes(&self)->usize{self.bytes_limit/NODE_CHARGE+1}
    pub(crate) fn charge(&self, id: i64) -> Option<usize> {
        self.order.iter().find(|(root, _)| *root == id).map(|(_, bytes)| *bytes)
    }
    #[cfg(test)]pub(crate) fn with_limits(roots:usize,bytes:usize)->Self{Self{roots_limit:roots,bytes_limit:bytes,..Default::default()}}
    #[cfg(test)]pub(crate) fn usage(&self)->(usize,usize){(self.order.len(),self.bytes)}
    #[cfg(test)]pub(crate) fn ids(&self)->Vec<i64>{self.order.iter().map(|r|r.0).collect()}
}
#[cfg(test)]mod tests {
    use super::*;
    #[test]fn nav176_root_count_evicts_lru(){let mut r=Roots::default();for id in 1..=16{assert!(r.retain(id,100).is_empty());}assert_eq!(r.retain(17,100),vec![1]);assert_eq!(r.usage(),(16,1600));}
    #[test]fn nav176_reopen_then_close_touches_recency(){let mut r=Roots::with_limits(2,1000);r.retain(1,100);r.retain(2,100);assert!(r.activate(1));r.retain(1,100);assert_eq!(r.retain(3,100),vec![2]);assert_eq!(r.ids(),vec![1,3]);}
    #[test]fn nav176_byte_limit_and_oversize(){let mut r=Roots::with_limits(16,1000);r.retain(1,600);assert_eq!(r.retain(2,500),vec![1]);assert_eq!(r.retain(3,1001),vec![3]);assert_eq!(r.ids(),vec![2]);assert_eq!(r.usage(),(1,500));}
    #[test]fn nav176_replacement_does_not_double_charge(){let mut r=Roots::default();r.retain(1,100);r.retain(1,200);assert_eq!(r.usage(),(1,200));assert!(r.activate(1));assert!(!r.activate(1));assert_eq!(r.usage(),(0,0));}
    #[test]fn nav176_zero_limits_and_zero_cost_are_not_cache_hits(){let mut r=Roots::with_limits(0,0);assert_eq!(r.retain(1,0),vec![1]);assert_eq!(r.retain(2,1),vec![2]);assert!(!r.activate(2));}
    #[test]fn nav176_huge_cost_cannot_wrap_accounting(){let mut r=Roots::default();assert_eq!(r.retain(1,usize::MAX),vec![1]);assert_eq!(r.usage(),(0,0));}
    #[test]fn nav176_measurement_is_bounded(){assert_eq!(Roots::default().measure_nodes(),49153);let mut r=Roots::with_limits(3,4096);for id in 0..1000{r.retain(id,1024);let(n,b)=r.usage();assert!(n<=3&&b<=4096);}assert_eq!(r.ids(),vec![997,998,999]);}
}
