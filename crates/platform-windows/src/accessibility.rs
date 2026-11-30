//! Native accessibility boundary. COM callbacks never borrow GPUI or execute IO.
pub use accesskit::{Action, ActionData, Node, NodeId, Rect, Role, TreeId, TreeInfo, TreeUpdate};
use accesskit::{ActionHandler, ActionRequest, ActivationHandler};
use accesskit_windows::{HWND, QueuedEvents, SubclassingAdapter};
use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
};
pub const MAX_NODES: usize = 512;
pub const MAX_VALUE_BYTES: usize = 64 * 1024;
pub const ACTION_QUEUE: usize = 16;
#[derive(Clone)]
struct Snapshot {
    tree: TreeUpdate,
    epoch: u64,
}
pub struct Request {
    pub epoch: u64,
    pub request: ActionRequest,
}
struct Initial(Arc<RwLock<Option<Snapshot>>>);
impl ActivationHandler for Initial {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.read().ok()?.as_ref().map(|s| s.tree.clone())
    }
}
type WakeCallback = Arc<dyn Fn() + Send + Sync>;
type WakeSlot = Arc<RwLock<Option<WakeCallback>>>;
struct Actions {
    wake: WakeSlot,
    snapshot: Arc<RwLock<Option<Snapshot>>>,
    tx: SyncSender<Request>,
    rejected: Arc<AtomicU64>,
}
impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let Some(epoch) = self.snapshot.read().ok().and_then(|guard| {
            let s = guard.as_ref()?;
            if request.target_tree != TreeId::ROOT {
                return None;
            }
            let (_, node) = s
                .tree
                .nodes
                .iter()
                .find(|(id, _)| *id == request.target_node)?;
            if node.is_disabled() || !node.supports_action(request.action) {
                return None;
            }
            if let Some(ActionData::Value(v)) = &request.data {
                if v.len() > MAX_VALUE_BYTES {
                    return None;
                }
            }
            Some(s.epoch)
        }) else {
            self.rejected.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if self.tx.try_send(Request { epoch, request }).is_err() {
            self.rejected.fetch_add(1, Ordering::Relaxed);
        } else {
            let callback = self.wake.read().ok().and_then(|slot| slot.clone());
            if let Some(callback) = callback { callback(); }
        }
    }
}
pub struct Bridge {
    max_nodes: usize,
    wake: WakeSlot,
    adapter: SubclassingAdapter,
    snapshot: Arc<RwLock<Option<Snapshot>>>,
    pub rx: Receiver<Request>,
    pub rejected: Arc<AtomicU64>,
}
impl Bridge {
    /// Must be called on the HWND's owning thread before it is shown.
    pub fn new(hwnd: isize) -> Self {
        let snapshot = Arc::new(RwLock::new(None));
        let wake: WakeSlot = Default::default();
        let rejected = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::sync_channel(ACTION_QUEUE);
        let adapter = SubclassingAdapter::new(
            HWND(hwnd as *mut _),
            Initial(snapshot.clone()),
            Actions {
                wake: wake.clone(),
                snapshot: snapshot.clone(),
                tx,
                rejected: rejected.clone(),
            },
        );
        Self {
            // A regular Browser may embed three independently bounded pane frames.
            max_nodes: MAX_NODES * 3 + 16,
            wake,
            adapter,
            snapshot,
            rx,
            rejected,
        }
    }
    pub fn workspace(hwnd: isize) -> Self {let mut bridge=Self::new(hwnd);bridge.max_nodes=MAX_NODES*3+16;bridge}
    /// Wake a consumer after accepted UIA input. The callback runs outside all bridge locks.
    /// Installation also wakes once so requests queued before installation cannot be stranded.
    pub fn set_wake_callback(&mut self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.wake.write() { *slot = Some(callback.clone()); }
        callback();
    }
    /// Caller raises returned events only after releasing all GPUI/bridge borrows.
    pub fn publish(
        &mut self,
        epoch: u64,
        tree: TreeUpdate,
    ) -> Result<Option<QueuedEvents>, &'static str> {
        if tree.nodes.len() > self.max_nodes {
            return Err("accessibility snapshot exceeds node budget");
        }
        validate(&tree)?;
        let mut current = self
            .snapshot
            .write()
            .map_err(|_| "accessibility snapshot poisoned")?;
        if current
            .as_ref()
            .is_some_and(|s| s.tree == tree && s.epoch == epoch)
        {
            return Ok(None);
        }
        *current = Some(Snapshot {
            tree: tree.clone(),
            epoch,
        });
        drop(current);
        Ok(self.adapter.update_if_active(|| tree))
    }
}
fn validate(tree: &TreeUpdate) -> Result<(), &'static str> {
    let root = tree.tree.as_ref().ok_or("missing tree info")?.root;
    let nodes: HashMap<_, _> = tree.nodes.iter().map(|(id, node)| (*id, node)).collect();
    if nodes.len() != tree.nodes.len() || !nodes.contains_key(&tree.focus) {
        return Err("duplicate node or invalid focus");
    }
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            return Err("accessibility tree cycle or duplicate parent");
        }
        let node = nodes.get(&id).ok_or("missing accessibility child")?;
        stack.extend_from_slice(node.children());
    }
    if seen.len() != nodes.len() {
        return Err("unreachable accessibility node");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tree() -> TreeUpdate {
        TreeUpdate {
            nodes: vec![(NodeId(1), Node::new(Role::Window))],
            tree: Some(TreeInfo::new(NodeId(1))),
            tree_id: TreeId::ROOT,
            focus: NodeId(1),
        }
    }
    #[test]
    fn rejects_unreachable_cycles_and_bad_focus() {
        assert!(validate(&tree()).is_ok());
        let mut t = tree();
        t.nodes.push((NodeId(2), Node::new(Role::Button)));
        assert!(validate(&t).is_err());
        t.nodes[0].1.set_children([NodeId(2)]);
        t.nodes[1].1.set_children([NodeId(1)]);
        assert!(validate(&t).is_err());
        let mut t = tree();
        t.focus = NodeId(3);
        assert!(validate(&t).is_err());
    }
    #[test]
    fn rejects_oversized_values_unsupported_actions_and_full_queue() {
        let mut t = tree();
        t.nodes[0].1.add_action(Action::Focus);
        t.nodes[0].1.add_action(Action::SetValue);
        let snapshot = Arc::new(RwLock::new(Some(Snapshot { tree: t, epoch: 42 })));
        let rejected = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::sync_channel(ACTION_QUEUE);
        let wakes = Arc::new(AtomicU64::new(0));
        let count = wakes.clone();
        let wake: WakeSlot = Arc::new(RwLock::new(Some(Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }))));
        let mut handler = Actions {
            wake,
            snapshot,
            tx,
            rejected: rejected.clone(),
        };
        let request = |action, data| ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: NodeId(1),
            data,
        };
        handler.do_action(request(
            Action::SetValue,
            Some(ActionData::Value(
                "x".repeat(MAX_VALUE_BYTES + 1).into_boxed_str(),
            )),
        ));
        handler.do_action(request(Action::Click, None));
        for _ in 0..ACTION_QUEUE + 1 {
            handler.do_action(request(Action::Focus, None));
        }
        assert_eq!(rejected.load(Ordering::Relaxed), 3);
        let received: Vec<_> = rx.try_iter().collect();
        assert_eq!(received.len(), ACTION_QUEUE);
        assert_eq!(wakes.load(Ordering::Relaxed), ACTION_QUEUE as u64);
        assert!(received.iter().all(|item| item.epoch == 42));
    }
}


/// A cached semantic frame can paint more than once. Keep original ordering and
/// any explicitly supplied children; never append the same edge twice.
pub fn append_semantic_child_once(node:&mut Node,child:NodeId){
    if !node.children().contains(&child){node.push_child(child);}
}
#[cfg(test)]mod idempotent_semantic_edges_tests {
 use super::*;
 fn frame()->TreeUpdate{
  TreeUpdate{nodes:vec![(NodeId(1),Node::new(Role::Window)),(NodeId(2),Node::new(Role::Group)),(NodeId(3),Node::new(Role::Button))],tree:Some(TreeInfo::new(NodeId(1))),tree_id:TreeId::ROOT,focus:NodeId(3)}
 }
 #[test]fn repeated_old_paint_edges_reproduce_validation_rejection(){
  let mut t=frame();for _ in 0..2{t.nodes[0].1.push_child(NodeId(2));t.nodes[1].1.push_child(NodeId(3));}
  assert_eq!(validate(&t),Err("accessibility tree cycle or duplicate parent"));
 }
 #[test]fn repeated_paint_edges_are_idempotent_and_remain_reachable(){
  let mut t=frame();for _ in 0..3{append_semantic_child_once(&mut t.nodes[0].1,NodeId(2));append_semantic_child_once(&mut t.nodes[1].1,NodeId(3));assert!(validate(&t).is_ok());}
  assert_eq!(t.nodes[0].1.children(),&[NodeId(2)]);assert_eq!(t.nodes[1].1.children(),&[NodeId(3)]);
 }
 #[test]fn explicit_children_and_order_are_preserved_not_cleared(){
  let mut n=Node::new(Role::Group);n.set_children([NodeId(9),NodeId(4)]);
  append_semantic_child_once(&mut n,NodeId(4));append_semantic_child_once(&mut n,NodeId(7));append_semantic_child_once(&mut n,NodeId(9));
  assert_eq!(n.children(),&[NodeId(9),NodeId(4),NodeId(7)]);
 }
}

#[cfg(test)]mod semantic_multiple_parent_rejection_tests {
 use super::*;
 #[test]fn idempotence_does_not_hide_real_multiple_parents(){
  let mut root=Node::new(Role::Window);let mut group=Node::new(Role::Group);
  append_semantic_child_once(&mut root,NodeId(2));append_semantic_child_once(&mut root,NodeId(3));append_semantic_child_once(&mut group,NodeId(3));
  let t=TreeUpdate{nodes:vec![(NodeId(1),root),(NodeId(2),group),(NodeId(3),Node::new(Role::Button))],tree:Some(TreeInfo::new(NodeId(1))),tree_id:TreeId::ROOT,focus:NodeId(3)};
  assert_eq!(validate(&t),Err("accessibility tree cycle or duplicate parent"));
 }
}
