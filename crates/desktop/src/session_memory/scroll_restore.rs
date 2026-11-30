//! A saved partial-row offset belongs to the acknowledged restored view, not a loading frame.
pub struct ScrollRestore<T> {
    ticket: T,
    request: u64,
    ratio: f32,
    ready: bool,
    revoked: bool,
}
impl<T: Copy + PartialEq> ScrollRestore<T> {
    pub fn new(ticket: T, request: u64, ratio: f32, viewport_control: Option<T>) -> Self {
        Self {
            ticket,
            request,
            ratio: if ratio.is_finite() {
                ratio.clamp(0., 0.999999)
            } else {
                0.
            },
            ready: false,
            revoked: viewport_control == Some(ticket),
        }
    }
    pub fn acknowledge(&mut self, ticket: T, request: u64) {
        if ticket == self.ticket && request == self.request {
            self.ready = true;
        }
    }
    pub fn revoke(&mut self, ticket: T) {
        if ticket == self.ticket { self.revoked = true; }
    }
    pub fn owner(&self) -> T { self.ticket }
    /// Keep the revoked request through its matching acknowledgement and View.
    /// Clearing it at pointer release would allow a late actor anchor to win.
    pub fn blocks_actor_anchor(&self, ticket: T) -> bool {
        self.ticket == ticket && self.revoked
    }
    pub fn take_for(pending: &mut Option<Self>, ticket: T) -> Option<f32> {
        let restore = pending.as_ref()?;
        if restore.ticket != ticket {
            *pending = None;
            return None;
        }
        if !restore.ready {
            return None;
        }
        pending.take().and_then(|restore| (!restore.revoked).then_some(restore.ratio))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loading_frames_and_early_views_cannot_consume_the_saved_fraction() {
        let ticket = (7u64, 3u64);
        let mut restore = Some(ScrollRestore::new(ticket, 17, 0.625, None));
        // Old-anchor views can render any number of times before actor completion.
        for _ in 0..4 {
            assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
        }
        restore.as_mut().unwrap().acknowledge((7, 2), 17);
        assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
        restore.as_mut().unwrap().acknowledge(ticket, 17);
        assert_eq!(ScrollRestore::take_for(&mut restore, ticket), Some(0.625));
        assert!(restore.is_none());
        assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
    }
    #[test]
    fn a_new_directory_generation_discards_an_old_restore() {
        let mut restore = Some(ScrollRestore::new((7u64, 3u64), 17, 0.625, None));
        restore.as_mut().unwrap().acknowledge((7, 3), 17);
        assert_eq!(ScrollRestore::take_for(&mut restore, (7, 4)), None);
        assert!(restore.is_none());
    }
    #[test]
    fn user_control_survives_release_and_the_matching_late_acknowledgement() {
        let ticket = (7u64, 3u64);
        let mut restore = Some(ScrollRestore::new(ticket, 17, 0.625, None));
        restore.as_mut().unwrap().revoke(ticket);
        // More progress Views and pointer release cannot clear the barrier.
        for _ in 0..4 {
            assert!(restore.as_ref().unwrap().blocks_actor_anchor(ticket));
            assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
            assert!(restore.is_some());
        }
        restore.as_mut().unwrap().acknowledge(ticket, 16);
        assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
        assert!(restore.is_some(), "an old request must not consume the barrier");
        restore.as_mut().unwrap().acknowledge(ticket, 17);
        assert!(restore.as_ref().unwrap().blocks_actor_anchor(ticket));
        assert_eq!(ScrollRestore::take_for(&mut restore, ticket), None);
        assert!(restore.is_none(), "consume only the acknowledged final View");
    }
    #[test]
    fn a_late_loaded_snapshot_inherits_user_control_but_new_navigation_does_not() {
        let ticket = (7u64, 3u64);
        let mut late = Some(ScrollRestore::new(ticket, 18, 0.5, Some(ticket)));
        assert!(late.as_ref().unwrap().blocks_actor_anchor(ticket));
        late.as_mut().unwrap().acknowledge(ticket, 18);
        assert_eq!(ScrollRestore::take_for(&mut late, ticket), None);
        let next = (7, 4);
        let mut navigation = Some(ScrollRestore::new(next, 19, 0.5, Some(ticket)));
        assert!(!navigation.as_ref().unwrap().blocks_actor_anchor(next));
        navigation.as_mut().unwrap().acknowledge(ticket, 18);
        assert_eq!(ScrollRestore::take_for(&mut navigation, next), None);
        navigation.as_mut().unwrap().acknowledge(next, 19);
        assert_eq!(ScrollRestore::take_for(&mut navigation, next), Some(0.5));
    }
}
