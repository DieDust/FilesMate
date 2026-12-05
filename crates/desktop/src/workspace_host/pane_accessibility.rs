//! Merge pane frames into the existing HWND bridge; never registers another native root.
use crate::*;
use fm_platform_windows::accessibility::{
    Node, NodeId, Request, Role, TreeId, TreeInfo, TreeUpdate,
};
use std::collections::BTreeMap;
#[derive(Default)]
pub(crate) struct State {
    ids: BTreeMap<(usize, NodeId), NodeId>,
    routes: BTreeMap<NodeId, (WeakEntity<Browser>, u64, NodeId)>,
    epoch: u64,
    parent_epoch: u64,
    previous: Option<TreeUpdate>,
}
pub(crate) fn publish(
    s: &mut Browser,
    session: u64,
    frame: &semantic::Frame,
    cx: &mut Context<Browser>,
) -> Option<Box<dyn FnOnce()>> {
    if s.tabs[s.active].session.id != session {
        return None;
    }
    let bridge = s.accessibility.clone()?;
    let peers: Vec<_> = s.tabs[s.active].panes.model.visible().cloned().collect();
    let f = frame.borrow();
    let a = &mut s.tabs[s.active].panes.accessibility;
    let mut nodes: Vec<_> = f
        .nodes
        .iter()
        .map(|(id, (node, _))| (*id, node.clone()))
        .collect();
    // Splitters paint after the primary page's semantic root. Rebuild its links
    // from the completed frame so every control is reachable in the shared tree.
    for (id, node) in &mut nodes {
        node.set_children(
            f.nodes
                .iter()
                .filter(|(child, (_, parent))| **child != *id && *parent == *id)
                .map(|(child, _)| *child)
                .collect::<Vec<_>>(),
        );
    }
    let mut focus = f.focus;
    let mut roots = Vec::new();
    let mut routes = BTreeMap::new();
    let mut keep = std::collections::BTreeSet::new();
    for (index, peer) in peers.iter().enumerate() {
        let Some(frame) = peer.read(cx).accessibility_frame.clone() else {
            continue;
        };
        let child = frame.borrow();
        let mut id_for = |local: NodeId| {
            keep.insert((index, local));
            *a.ids
                .entry((index, local))
                .or_insert_with(|| NodeId((1u64 << 60) | next()))
        };
        for (local, (node, _)) in &child.nodes {
            let id = id_for(*local);
            let mut node = node.clone();
            if *local == NodeId(1) {
                let mut group = Node::new(Role::Group);
                group.set_label(fm_settings::localization::format(
                    "第 {} 栏",
                    &[("0", format!("{}", index + 2))],
                ));
                if let Some(bounds) = node.bounds() {
                    group.set_bounds(bounds);
                }
                group.set_children(node.children().to_vec());
                node = group;
                roots.push(id);
            }
            node.set_children(
                node.children()
                    .iter()
                    .copied()
                    .map(&mut id_for)
                    .collect::<Vec<_>>(),
            );
            let author=crate::preview_window::markdown_view::outline_a11y::scoped_author(&format!("fm-tab-{session}-pane-{}",index+1),node.author_id(),local.0);
            node.set_author_id(author);
            if child.routes.contains_key(local) {
                routes.insert(id, (peer.downgrade(), child.epoch, *local));
            }
            if child.focus != NodeId(1) && child.focus == *local {
                focus = id;
            }
            nodes.push((id, node));
        }
    }
    a.ids.retain(|key, _| keep.contains(key));
    for (id, node) in &mut nodes {
        if *id == NodeId(1) {
            let mut children = node.children().to_vec();
            children.extend(roots);
            node.set_children(children);
            break;
        }
    }
    let tree = TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus,
    };
    // Routing epochs include child frame epochs, even if the painted tree is identical.
    let routing_changed = a.routes.len() != routes.len()
        || routes.iter().any(|(id, (owner, epoch, local))| {
            a.routes.get(id).is_none_or(|(old, old_epoch, old_local)| {
                old.entity_id() != owner.entity_id() || old_epoch != epoch || old_local != local
            })
        });
    if a.previous.as_ref() != Some(&tree) || a.parent_epoch != f.epoch || routing_changed {
        a.epoch = next();
        a.previous = Some(tree.clone());
    }
    a.parent_epoch = f.epoch;
    a.routes = routes;
    match bridge.borrow_mut().publish(a.epoch, tree) {
        Ok(events) => Some(Box::new(move || {
            if let Some(events) = events {
                events.raise();
            }
        })),
        Err(error) => {
            record(serde_json::json!({"event":"tab_pane_accessibility_error","error":error}));
            None
        }
    }
}
/// Called before Browser's ordinary epoch gate. Parent commands retain their original frame epoch.
pub(crate) fn route(
    s: &mut Browser,
    item: &mut Request,
    w: &mut Window,
    cx: &mut Context<Browser>,
) -> bool {
    if s.accessibility.is_none() {
        return false;
    }
    let tab = &s.tabs[s.active];
    if tab.panes.model.geometry.layout == super::pane_geometry::Layout::Single {
        return false;
    }
    let a = &tab.panes.accessibility;
    if let Some((peer, epoch, local)) = a.routes.get(&item.request.target_node).cloned() {
        // A primary modal must not route actions into an obscured peer pane.
        if s.operation_decision_open(cx) { return true; }
        if item.epoch != a.epoch && !peer.upgrade().is_some_and(|peer| {
            peer.read(cx).accepts_file_menu_click(local, item.request.action)
        }) {
            return true;
        }
        let mut request = Request {
            epoch,
            request: item.request.clone(),
        };
        request.request.target_node = local;
        let _ = peer.update(cx, |peer, cx| {
            peer.accessibility_pending.push(request);
            peer.accessibility_actions(w, cx);
        });
        true
    } else {
        if item.epoch != a.epoch && !s.accepts_file_menu_click(item.request.target_node, item.request.action) {
            return true;
        }
        item.epoch = a.parent_epoch;
        false
    }
}
