//! A valid newest draft replaces the pending value; edits revoke earlier generations.
//! This gate owns no timers, I/O or UI state.
#[derive(Debug)]
pub(super) struct Latest<T> {
    epoch: u64,
    enabled: bool,
    pending: Option<T>,
}
impl<T> Default for Latest<T> {
    fn default() -> Self { Self { epoch: 0, enabled: true, pending: None } }
}
impl<T> Latest<T> {
    pub(super) fn invalidate(&mut self) {
        self.pending = None;
        match self.epoch.checked_add(1) {
            Some(epoch) => self.epoch = epoch,
            None => self.enabled = false,
        }
    }
    pub(super) fn queue(&mut self, value: T) -> bool {
        if !self.enabled { return false; }
        self.pending = Some(value);
        true
    }
    pub(super) fn pending(&self) -> Option<&T> {
        if self.enabled { self.pending.as_ref() } else { None }
    }
    pub(super) fn has_pending(&self) -> bool {
        self.pending().is_some()
    }
    pub(super) fn take(&mut self) -> Option<(u64, T)> {
        if !self.enabled { return None; }
        Some((self.epoch, self.pending.take()?))
    }
    pub(super) fn current(&self, epoch: u64) -> bool {
        self.enabled && self.epoch == epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_completion_uses_latest_valid_draft() {
        let mut gate=Latest::default();
        gate.invalidate();
        gate.queue("first");
        gate.invalidate();
        gate.queue("second");
        assert!(gate.has_pending());
        assert_eq!(gate.take(),Some((2,"second")));
        assert!(!gate.has_pending());
        assert_eq!(gate.take(),None);
    }
    #[test]
    fn incomplete_input_revokes_pending_work_and_restore_generation() {
        let mut gate=Latest::default();
        gate.invalidate();gate.queue("valid");
        let (old,_)=gate.take().unwrap();
        gate.invalidate();
        assert!(!gate.current(old));
        assert_eq!(gate.take(),None);
        gate.queue("repaired");
        let (new,value)=gate.take().unwrap();
        assert!(gate.current(new));
        assert_eq!(value,"repaired");
    }
    #[test]
    fn returning_to_identical_conditions_still_restarts_cancelled_generation() {
        let mut gate=Latest::default();
        gate.invalidate();gate.queue("same");
        let (old,value)=gate.take().unwrap();
        gate.invalidate();gate.queue("same");
        let (new,again)=gate.take().unwrap();
        assert_eq!(value,again);
        assert_ne!(old,new);
        assert!(!gate.current(old));
        assert!(gate.current(new));
    }
    #[test]
    fn queue_replacement_never_replays_intermediate_conditions() {
        let mut gate=Latest::default();
        gate.queue("a");gate.queue("b");gate.queue("c");
        assert_eq!(gate.take(),Some((0,"c")));
    }
    #[test]
    fn epoch_exhaustion_disables_delivery_instead_of_reusing_a_token() {
        let mut gate=Latest {epoch:u64::MAX,enabled:true,pending:Some("old")};
        gate.invalidate();
        assert!(!gate.queue("new"));
        assert_eq!(gate.take(),None);
        assert!(!gate.current(u64::MAX));
    }
}
