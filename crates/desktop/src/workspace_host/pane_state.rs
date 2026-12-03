//! State owned by one Tab and moved with that Tab during existing actor handoffs.
use super::pane_geometry::{Layout, State as GeometryState};
pub struct State<T> {
    pub geometry: GeometryState,
    pub peers: Vec<T>,
}
impl<T> Default for State<T> {
    fn default() -> Self {
        Self {
            geometry: Default::default(),
            peers: Vec::new(),
        }
    }
}
impl<T> State<T> {
    /// The shared chrome always addresses one visible slot, including the primary at zero.
    pub fn active_index(&self) -> usize {
        self.geometry
            .active
            .min(self.geometry.layout.count() - 1)
            .min(self.peers.len())
    }
    pub fn missing(&self, layout: Layout) -> usize {
        layout.count().saturating_sub(self.peers.len() + 1)
    }
    /// A complete visible pane group may move to an otherwise empty Home tab.
    pub fn can_transfer_to(&self, target: &Self) -> bool {
        self.geometry.layout != Layout::Single
            && self.peers.len() >= self.geometry.layout.count().saturating_sub(1)
            && target.geometry.layout == Layout::Single
            && target.peers.is_empty()
    }
    /// Consume a validated source model and make its primary pane the active focus.
    pub fn take_for_transfer(&mut self) -> Self {
        let mut moved = std::mem::take(self);
        moved.geometry.active = 0;
        moved
    }
    /// The adapter prepares all fallible resources before committing a new layout.
    /// Hidden peers remain owned, preserving navigation, selection and ongoing operations.
    pub fn commit(&mut self, layout: Layout, prepared: Vec<T>) -> Result<(), Vec<T>> {
        if prepared.len() != self.missing(layout) {
            return Err(prepared);
        }
        self.peers.extend(prepared);
        self.geometry.set_layout(layout);
        Ok(())
    }
    pub fn visible(&self) -> impl Iterator<Item = &T> {
        self.peers.iter().take(self.geometry.layout.count() - 1)
    }

    /// Park the closed peer immediately after the remaining visible panes.
    /// When a peer takes over the primary host, its old host now parks the
    /// former primary's logical folder slot.
    pub fn park_peer(&mut self, slot: usize, promoted: bool, physical_slots: &mut [usize; 4]) {
        let visible = self.geometry.layout.count();
        park_slot_order(physical_slots, slot, visible, promoted);
        self.peers[slot - 1..visible - 1].rotate_left(1);
    }

    pub fn order_by_folder_slot(&mut self, physical_slots: &[usize; 4]) {
        self.geometry.order[..self.geometry.layout.count()].sort_unstable_by_key(|&p| physical_slots[p]);
    }
}

pub(super) fn park_slot_order(
    physical_slots: &mut [usize; 4],
    slot: usize,
    visible: usize,
    promoted: bool,
) {
    if promoted {
        physical_slots.swap(0, slot);
    }
    physical_slots[slot..visible].rotate_left(1);
}
/// A resize belongs to the tab and layout that supplied its painted control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResizeScope {
    pub session: u64,
    pub layout: Layout,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResizeDecision { Keep, Commit, Rollback }
pub(crate) fn resize_decision(captured: ResizeScope, current: Option<ResizeScope>,
    dragging: bool, released: bool) -> ResizeDecision {
    if current != Some(captured) { ResizeDecision::Rollback }
    else if dragging { ResizeDecision::Keep }
    else if released { ResizeDecision::Commit }
    else { ResizeDecision::Rollback }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_tab_or_layout_rolls_back_even_while_the_old_drag_is_held() {
        for layout in [Layout::Single, Layout::LeftRight, Layout::TopBottom,
            Layout::LeftOneRightTwo, Layout::TopOneBottomTwo, Layout::ThreeColumns] {
            let captured=ResizeScope {session:11,layout};
            for dragging in [false,true] {
                for released in [false,true] {
                    assert_eq!(resize_decision(captured,Some(ResizeScope {session:22,layout}),dragging,released),ResizeDecision::Rollback);
                    assert_eq!(resize_decision(captured,None,dragging,released),ResizeDecision::Rollback,
                        "hidden controls and inactive panes cannot commit a captured width");
                    let changed=if layout==Layout::Single {Layout::ThreeColumns}else{Layout::Single};
                    assert_eq!(resize_decision(captured,Some(ResizeScope {session:11,layout:changed}),dragging,released),ResizeDecision::Rollback);
                }
            }
        }
    }
    #[test]
    fn an_observed_scope_change_consumes_the_transaction_before_a_late_release() {
        let scope=ResizeScope {session:11,layout:Layout::ThreeColumns};
        let mut transaction=Some(scope);
        let current=Some(ResizeScope {session:22,layout:Layout::Single});
        if transaction.is_some_and(|captured|resize_decision(captured,current,true,false)==ResizeDecision::Rollback) {
            transaction=None;
        }
        assert!(transaction.is_none());
        // Returning to the original tab does not recreate its canceled preview.
        let released=true;
        assert!(!transaction.is_some_and(|captured|resize_decision(captured,Some(scope),false,released)==ResizeDecision::Commit));
    }
    #[test]
    fn only_a_current_owner_release_commits_and_escape_rolls_back() {
        let scope=ResizeScope {session:11,layout:Layout::LeftRight};
        assert_eq!(resize_decision(scope,Some(scope),true,false),ResizeDecision::Keep);
        assert_eq!(resize_decision(scope,Some(scope),false,true),ResizeDecision::Commit);
        assert_eq!(resize_decision(scope,Some(scope),false,false),ResizeDecision::Rollback);
    }
    #[derive(Debug, PartialEq)]
    struct Session {
        directory: String,
        selected: Vec<u64>,
        back: Vec<String>,
        scroll: usize,
    }
    #[test]
    fn shared_command_target_changes_without_moving_or_replacing_sessions() {
        let mut state = State::default();
        state
            .commit(Layout::LeftOneRightTwo, vec![101u64, 202])
            .unwrap();
        for active in [0, 2, 1, 0, 2] {
            state.geometry.active = active;
            assert_eq!(state.active_index(), active);
            assert_eq!(state.peers, vec![101, 202]);
        }
        state.commit(Layout::LeftRight, vec![]).unwrap();
        assert_eq!(state.active_index(), 1);
        state.commit(Layout::Single, vec![]).unwrap();
        assert_eq!(state.active_index(), 0);
        state.commit(Layout::TopOneBottomTwo, vec![]).unwrap();
        state.geometry.active = 2;
        assert_eq!(state.active_index(), 2);
        assert_eq!(state.peers, vec![101, 202]);
    }
    #[test]
    fn tab_switch_move_and_layout_changes_preserve_each_owned_session() {
        let mut one = State::default();
        one.commit(
            Layout::LeftOneRightTwo,
            vec![
                Session {
                    directory: "right-top".into(),
                    selected: vec![11],
                    back: vec!["a".into()],
                    scroll: 42,
                },
                Session {
                    directory: "right-bottom".into(),
                    selected: vec![22],
                    back: vec!["b".into()],
                    scroll: 73,
                },
            ],
        )
        .unwrap();
        let mut two: State<Session> = State::default();
        one.geometry.ratios = [0.35, 0.65];
        one.commit(Layout::Single, vec![]).unwrap();
        one.commit(Layout::TopOneBottomTwo, vec![]).unwrap();
        assert_eq!(one.visible().count(), 2);
        assert_eq!(one.peers[0].selected, vec![11]);
        assert_eq!(one.peers[1].directory, "right-bottom");
        assert_eq!(one.peers[1].scroll, 73);
        assert_eq!(one.peers[0].back, vec!["a"]);
        assert_eq!(two.geometry.layout, Layout::Single);
        std::mem::swap(&mut one, &mut two);
        assert_eq!(two.geometry.ratios, [0.35, 0.65]);
        assert_eq!(two.peers[1].selected, vec![22]);
        assert!(one.peers.is_empty());
    }
    #[test]
    fn pane_groups_transfer_all_layouts_without_replacing_sessions() {
        for layout in [Layout::LeftRight, Layout::TopBottom, Layout::LeftOneRightTwo,
            Layout::TopOneBottomTwo, Layout::ThreeColumns] {
            let mut source = State::default();
            let mut sessions = (0..layout.count() - 1).map(|index| Session {
                directory: format!("peer-{index}"),
                selected: vec![index as u64 + 10],
                back: vec![format!("back-{index}")],
                scroll: index + 31,
            }).collect::<Vec<_>>();
            source.commit(layout, sessions.drain(..).collect()).unwrap();
            source.geometry.active = layout.count() - 1;
            source.geometry.ratios = [0.37, 0.63];
            let target: State<Session> = State::default();
            assert!(source.can_transfer_to(&target), "{layout:?}");
            let moved = source.take_for_transfer();
            assert_eq!(source.geometry.layout, Layout::Single);
            assert!(source.peers.is_empty());
            assert_eq!(moved.geometry.layout, layout);
            assert_eq!(moved.geometry.active, 0);
            assert_eq!(moved.geometry.ratios, [0.37, 0.63]);
            assert_eq!(moved.peers.len(), layout.count() - 1);
            for (index, peer) in moved.peers.iter().enumerate() {
                assert_eq!(peer.directory, format!("peer-{index}"));
                assert_eq!(peer.selected, vec![index as u64 + 10]);
                assert_eq!(peer.back, vec![format!("back-{index}")]);
                assert_eq!(peer.scroll, index + 31);
            }
        }
    }
    #[test]
    fn pane_transfer_rejects_partial_or_occupied_destinations() {
        let mut source = State::default();
        source.commit(Layout::LeftRight, vec![Session { directory: "peer".into(), selected: vec![], back: vec![], scroll: 0 }]).unwrap();
        let mut occupied: State<Session> = State::default();
        occupied.commit(Layout::LeftRight, vec![Session { directory: "occupied".into(), selected: vec![], back: vec![], scroll: 0 }]).unwrap();
        assert!(!source.can_transfer_to(&occupied));
        let mut partial = State::default();
        partial.commit(Layout::LeftRight, vec![Session { directory: "one".into(), selected: vec![], back: vec![], scroll: 0 }]).unwrap();
        partial.geometry.set_layout(Layout::ThreeColumns);
        assert!(!partial.can_transfer_to(&State::<Session>::default()));
        assert!(!State::<Session>::default().can_transfer_to(&State::<Session>::default()));
    }
    #[test]
    fn failed_preparation_never_publishes_partial_layout() {
        let mut state: State<u64> = State::default();
        assert_eq!(state.commit(Layout::LeftOneRightTwo, vec![1]), Err(vec![1]));
        assert_eq!(state.geometry.layout, Layout::Single);
        assert!(state.peers.is_empty());
        state.commit(Layout::LeftRight, vec![3]).unwrap();
        assert!(state.commit(Layout::LeftOneRightTwo, vec![]).is_err());
        assert_eq!(state.geometry.layout, Layout::LeftRight);
        assert_eq!(state.peers, vec![3]);
    }

    #[test]
    fn closing_the_primary_parks_its_slot_for_the_next_expansion() {
        for layout in [Layout::LeftRight, Layout::ThreeColumns, Layout::FourGrid] {
            for promoted in 1..layout.count() {
                let mut state = State::default();
                let mut logical = [0, 1, 2, 3];
                state.commit(Layout::FourGrid, vec![1, 2, 3]).unwrap();
                // Cover the case where another peer is already parked.
                state.commit(layout, vec![]).unwrap();
                state.geometry.active = promoted;
                let plan = state.geometry.close_plan(0).unwrap();
                assert_eq!(plan.promoted, Some(promoted));

                // The promoted directory is now the primary. Its emptied peer
                // host has taken the parked former primary's data.
                state.peers[promoted - 1] = 0;
                state.park_peer(promoted, true, &mut logical);
                state.geometry = plan.geometry;
                assert_eq!(logical[0], promoted);
                assert_eq!(logical[layout.count() - 1], 0);
                assert_eq!(state.peers, logical[1..]);
                assert_eq!(state.visible().count(), layout.count() - 2);

                assert_eq!(state.missing(layout), 0);
                state.commit(layout, vec![]).unwrap();
                state.order_by_folder_slot(&logical);
                assert_eq!(state.geometry.order[..layout.count()].iter()
                    .map(|&p| logical[p]).collect::<Vec<_>>(), (0..layout.count()).collect::<Vec<_>>());
                assert_eq!(state.active_index(), 0);
            }
        }
    }

    #[test]
    fn closing_a_right_peer_keeps_its_host_and_the_previously_parked_hosts() {
        let mut state = State::default();
        let mut logical = [0, 1, 2, 3];
        state.commit(Layout::FourGrid, vec![1, 2, 3]).unwrap();
        state.commit(Layout::ThreeColumns, vec![]).unwrap();
        let plan = state.geometry.close_plan(1).unwrap();
        assert!(plan.promoted.is_none());
        state.park_peer(1, false, &mut logical);
        state.geometry = plan.geometry;
        assert_eq!(logical, [0, 2, 1, 3]);
        assert_eq!(state.peers, [2, 1, 3]);
        assert_eq!(state.visible().copied().collect::<Vec<_>>(), vec![2]);

        state.commit(Layout::ThreeColumns, vec![]).unwrap();
        state.order_by_folder_slot(&logical);
        assert_eq!(state.geometry.order, [0, 2, 1, 3]);
    }
}
