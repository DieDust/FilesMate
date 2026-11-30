//! Admission and RAII release used by the actual native preview window.
//! Counts retained content conservatively, including static BGRA pixels. Shared
//! documents may be charged twice. GPUI textures, media frames and process memory
//! are separate resources and are not claimed to fit this 32 MiB model budget.
use fm_contracts::UiText;
use std::rc::Rc;

pub struct CardRetention {
    id: u64,
    pinned: bool,
    bytes: usize,
    admit: Rc<dyn Fn(u64, bool, usize) -> bool>,
    release: Rc<dyn Fn(u64)>,
}
impl CardRetention {
    pub fn new(id: u64, admit: Rc<dyn Fn(u64, bool, usize) -> bool>, release: Rc<dyn Fn(u64)>) -> Self {
        Self { id, pinned: false, bytes: 0, admit, release }
    }
    pub fn retain(&mut self, pinned: bool, bytes: usize) -> bool {
        if !(self.admit)(self.id, pinned, bytes) { return false; }
        self.pinned = pinned;
        self.bytes = bytes;
        true
    }
    pub fn bytes(&self) -> usize { self.bytes }
    pub fn clear(&mut self) {
        // Keep the pin reservation while the card has no payload or is loading.
        let _ = self.retain(self.pinned, 0);
    }
}
impl Drop for CardRetention {
    fn drop(&mut self) { (self.release)(self.id); }
}

pub fn text_bytes(text: &UiText) -> usize {
    match text {
        UiText::Verbatim(value) => value.capacity(),
        UiText::Message { args, .. } => args.capacity() * std::mem::size_of::<(&str, UiText)>()
            + args.iter().map(|(_, value)| text_bytes(value)).sum::<usize>(),
        UiText::Sequence(values) => values.capacity() * std::mem::size_of::<UiText>()
            + values.iter().map(text_bytes).sum::<usize>(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_host::selected_file::Shared;
    use fm_application::preview_model as model;

    fn card(owner: &Shared, id: u64) -> CardRetention {
        super::super::native_retention(owner, id)
    }

    #[test]
    fn r5_native_four_pins_are_shared_by_panes_and_released_on_drop() {
        let owner: Shared = Default::default();
        let peer = owner.clone();
        let mut cards = (1..=4).map(|id| {
            let mut card = card(if id % 2 == 0 { &peer } else { &owner }, id);
            assert!(card.retain(true, 1024));
            card
        }).collect::<Vec<_>>();
        assert_eq!(owner.borrow().model.pinned_count(), 4);
        let mut following = card(&peer, 5);
        assert!(following.retain(false, 2048));
        assert!(!following.retain(true, 2048));
        assert_eq!(owner.borrow().model.pinned_count(), 4);
        // Refreshing the same card is a replacement, not a fifth pin.
        assert!(cards[0].retain(true, 2048));
        drop(cards.pop());
        assert!(following.retain(true, 2048));
        assert_eq!(owner.borrow().model.pinned_count(), 4);
        drop(cards);
        drop(following);
        assert_eq!(owner.borrow().model.pinned_count(), 0);
        assert_eq!(owner.borrow().model.native_count(), 0);
        assert_eq!(owner.borrow().model.retained_bytes(), 0);
    }

    #[test]
    fn r5_native_budget_rejects_late_growth_atomically_and_reopens_after_close() {
        let owner: Shared = Default::default();
        let mut cards = (1..=4).map(|id| {
            let mut card = card(&owner, id);
            assert!(card.retain(true, 0)); // Pinned before decode completion.
            card
        }).collect::<Vec<_>>();
        for card in &mut cards { assert!(card.retain(true, (model::MAX_HOST_BYTES / 4))); }
        assert_eq!(owner.borrow().model.retained_bytes(), model::MAX_HOST_BYTES);
        assert!(!cards[0].retain(true, (model::MAX_HOST_BYTES / 4) + 1));
        assert_eq!(cards[0].bytes(), (model::MAX_HOST_BYTES / 4));
        assert_eq!(owner.borrow().model.retained_bytes(), model::MAX_HOST_BYTES);
        let mut next = card(&owner, 5);
        assert!(!next.retain(false, 1));
        drop(cards.pop());
        assert!(next.retain(false, (model::MAX_HOST_BYTES / 4)));
        assert!(next.retain(true, next.bytes()));
        next.clear();
        assert_eq!(owner.borrow().model.pinned_count(), 4);
        assert_eq!(next.bytes(), 0);
        assert!(next.retain(false, 0)); // Unpin releases the slot while following.
        assert_eq!(owner.borrow().model.pinned_count(), 3);
        drop(next);
        drop(cards);
        assert_eq!(owner.borrow().model.retained_bytes(), 0);
    }

    #[test]
    fn r5_native_payload_measure_counts_nested_text_capacity() {
        let mut content = String::with_capacity(4096);
        content.push_str("fixture");
        let text = UiText::Sequence(vec![UiText::Message { key: "fixture", args: vec![("body", UiText::Verbatim(content))] }]);
        assert!(text_bytes(&text) >= 4096);
        // Translatable static budget notices need no retained dynamic content.
        assert_eq!(text_bytes(&UiText::message("preview.retention_budget")), 0);
    }

    #[test]
    fn r5_native_close_wakes_the_other_card_without_polling_or_queue_events() {
        use std::{future::Future, sync::{Arc, atomic::{AtomicUsize, Ordering}}, task::{Context, Poll, Wake, Waker}};
        struct Count(AtomicUsize);
        impl Wake for Count { fn wake(self: Arc<Self>) { self.0.fetch_add(1, Ordering::SeqCst); } }
        let owner: Shared = Default::default();
        let runtime = fm_application::Runtime::new();
        owner.borrow_mut().register_native_wake(2, runtime.wake_handle());
        let mut first = card(&owner, 1);
        assert!(first.retain(true, 1024));
        let mut listener = runtime.event_listener();
        let count = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(count.clone());
        let mut context = Context::from_waker(&waker);
        // Consume the allocation wake, then register the actual sleeping listener.
        assert_eq!(Box::pin(listener.wait()).as_mut().poll(&mut context), Poll::Ready(fm_application::RuntimeWake::Activity));
        let mut wait = Box::pin(listener.wait());
        assert!(wait.as_mut().poll(&mut context).is_pending());
        drop(first);
        assert_eq!(count.0.load(Ordering::SeqCst), 1);
        assert_eq!(wait.as_mut().poll(&mut context), Poll::Ready(fm_application::RuntimeWake::Activity));
        assert_eq!(owner.borrow().preview_budget(), (0, 0));
        assert!(matches!(runtime.rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        owner.borrow_mut().release_native(2);
    }
}
