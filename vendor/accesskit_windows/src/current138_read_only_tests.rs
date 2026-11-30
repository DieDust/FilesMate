//! Actual Windows NodeWrapper property tests; no HWND, COM call, GUI or IO.
use super::*;
use accesskit::{Node, TreeInfo, TreeUpdate};

fn properties(node: Node) -> (bool, bool, UIA_CONTROLTYPE_ID, bool) {
    let mut root = Node::new(Role::Window);
    root.push_child(NodeId(2));
    let tree = Tree::new(TreeUpdate {
        nodes: vec![(NodeId(1), root), (NodeId(2), node)],
        tree: Some(TreeInfo::new(NodeId(1))),
        tree_id: TreeId::ROOT,
        focus: NodeId(1),
    }, true);
    let node = tree.state().node_by_tree_local_id(NodeId(2), TreeId::ROOT).unwrap();
    let original_consumer_read_only = node.is_read_only();
    let mut buffer = Vec::new();
    let wrapper = NodeWrapper { node: &node, string_buffer: &mut buffer };
    (wrapper.is_read_only(), wrapper.is_range_value_pattern_supported(),
        wrapper.control_type(), original_consumer_read_only)
}

fn scrollbar(set_value: bool) -> Node {
    let mut node = Node::new(Role::ScrollBar);
    node.set_numeric_value(20.);
    node.set_min_numeric_value(0.);
    node.set_max_numeric_value(100.);
    node.set_numeric_value_step(1.);
    node.set_numeric_value_jump(30.);
    if set_value { node.add_action(Action::SetValue); }
    node
}

#[test]
fn writable_scrollbar_advertises_writable_without_changing_control_type() {
    let (read_only, range, role, original) = properties(scrollbar(true));
    assert!(original, "red evidence: consumer 0.39.1 treats ScrollBar as read-only");
    assert!(!read_only, "Windows RangeValue must reflect the real supported SetValue action");
    assert!(range);
    assert_eq!(role, UIA_ScrollBarControlTypeId);
}

#[test]
fn scrollbar_without_set_value_action_stays_read_only() {
    let (read_only, range, role, _) = properties(scrollbar(false));
    assert!(read_only); assert!(range); assert_eq!(role, UIA_ScrollBarControlTypeId);
}

#[test]
fn explicit_read_only_is_preserved_even_when_set_value_is_advertised() {
    let mut node = scrollbar(true); node.set_read_only();
    let (read_only, range, _, _) = properties(node);
    assert!(read_only); assert!(range);
}

#[test]
fn disabled_scrollbar_is_not_advertised_as_writable() {
    let mut node = scrollbar(true); node.set_disabled();
    assert!(properties(node).0);
}

#[test]
fn zero_range_markdown_policy_with_actions_cleared_remains_read_only() {
    let mut node = scrollbar(true); node.set_numeric_value(0.);
    node.set_max_numeric_value(0.); node.set_disabled(); node.clear_actions();
    let (read_only, range, role, _) = properties(node);
    assert!(read_only); assert!(range); assert_eq!(role, UIA_ScrollBarControlTypeId);
}

#[test]
fn no_numeric_value_does_not_gain_range_value_pattern() {
    let mut node = Node::new(Role::ScrollBar); node.add_action(Action::SetValue);
    let (_, range, role, _) = properties(node);
    assert!(!range); assert_eq!(role, UIA_ScrollBarControlTypeId);
}

#[test]
fn all_other_representative_roles_keep_original_consumer_read_only_policy() {
    for role in [Role::Slider, Role::ProgressIndicator, Role::TextInput,
        Role::Button, Role::TreeItem, Role::ComboBox] {
        for set_value in [false, true] {
            for explicit_read_only in [false, true] {
                for disabled in [false, true] {
                    let mut node = Node::new(role); node.set_numeric_value(20.);
                    if set_value { node.add_action(Action::SetValue); }
                    if explicit_read_only { node.set_read_only(); }
                    if disabled { node.set_disabled(); }
                    let (actual, _, _, original) = properties(node);
                    assert_eq!(actual, original,
                        "role={role:?} set_value={set_value} explicit_read_only={explicit_read_only} disabled={disabled}");
                }
            }
        }
    }
}
