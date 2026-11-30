//! An actor-local snapshot. Drop before applying results or changing catalog work.
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct FrontierSnapshot<T> {
    heads: HashMap<u64, Option<T>>,
}

impl<T: Copy> FrontierSnapshot<T> {
    pub(crate) fn new() -> Self { Self { heads: HashMap::new() } }
    pub(crate) fn head<E>(&mut self, session: u64, load: impl FnOnce() -> Result<Option<T>, E>) -> Result<Option<T>, E> {
        if let Some(head) = self.heads.get(&session) { return Ok(*head); }
        let head = load()?; // Errors must retain the caller's existing retry behavior.
        self.heads.insert(session, head);
        Ok(head)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speculative_and_four_ready_checks_query_once() {
        let mut s = FrontierSnapshot::new();
        let mut calls = 0;
        for _ in 0..5 { assert_eq!(s.head(7, || {calls += 1; Ok::<_, ()>(Some(10))}), Ok(Some(10))); }
        assert_eq!(calls, 1);
    }
    #[test]
    fn owners_do_not_share_frontiers() {
        let mut s = FrontierSnapshot::new();
        assert_eq!(s.head(7, || Ok::<_, ()>(Some(10))), Ok(Some(10)));
        assert_eq!(s.head(8, || Ok::<_, ()>(Some(11))), Ok(Some(11)));
        assert_eq!(s.head::<()>(7, || panic!("cached")), Ok(Some(10)));
    }
    #[test]
    fn missing_or_failed_lookup_retains_original_admit_behavior() {
        let mut s = FrontierSnapshot::<i64>::new();
        assert_eq!(s.head(7, || Err("busy")), Err("busy"));
        assert_eq!(s.head(7, || Ok::<_, ()>(None)), Ok(None));
        assert!(s.head::<()>(7, || panic!("cached")).unwrap().is_none_or(|head| head == 12));
    }
    #[test]
    fn new_pass_observes_changed_head_and_retries_failure() {
        let mut s = FrontierSnapshot::new();
        assert_eq!(s.head(7, || Ok::<_, ()>(Some(10))), Ok(Some(10)));
        assert_eq!(s.head(8, || Ok::<_, ()>(None)), Ok(None));
        drop(s);
        let mut s = FrontierSnapshot::new();
        assert_eq!(s.head(7, || Ok::<_, ()>(Some(11))), Ok(Some(11)));
        assert_eq!(s.head(8, || Ok::<_, ()>(Some(20))), Ok(Some(20)));
    }
}
