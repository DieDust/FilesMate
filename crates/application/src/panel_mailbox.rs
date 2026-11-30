//! Bounded main-panel delivery follows the current window owner, without copying a catalog.
//! Explicit capture replies retain their original request destination.
use fm_contracts::{DirectoryUpdate, RESPONSE_QUEUE};
use crate::RuntimeWakeHandle;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
};

const OWNERS: usize = 8;
const SESSIONS: usize = 2 * fm_contracts::DIRECTORY_PANELS; // Bounded directory plus index actor sessions.
struct State {
    owners: HashMap<u64, RuntimeWakeHandle>,
    routes: HashMap<u64, u64>,
    pending: VecDeque<DirectoryUpdate>,
    incoming: Receiver<DirectoryUpdate>,
    next: u64,
}
pub(crate) struct Mailbox {
    state: Mutex<State>,
    pub(crate) reply: SyncSender<DirectoryUpdate>,
}
fn session(update: &DirectoryUpdate) -> u64 {
    match update {
        DirectoryUpdate::View(v) => v.ticket.session,
        DirectoryUpdate::ScanProgress(p) => p.ticket.session,
        DirectoryUpdate::ProvisionalRows { ticket, .. } => ticket.session,
        DirectoryUpdate::OrderingPending { ticket, .. }
        | DirectoryUpdate::Diagnostics { ticket, .. }
        | DirectoryUpdate::Metadata { ticket, .. }
        | DirectoryUpdate::PageDeferred { ticket, .. }
        | DirectoryUpdate::IndexBackend { ticket, .. }
        | DirectoryUpdate::Page { ticket, .. }
        | DirectoryUpdate::MemoryCaptured { ticket, .. }
        | DirectoryUpdate::MemoryRestored { ticket, .. }
        | DirectoryUpdate::Captured { ticket, .. }
        | DirectoryUpdate::Details { ticket, .. }
        | DirectoryUpdate::Rejected { ticket, .. }
        | DirectoryUpdate::Error { ticket, .. } => ticket.session,
    }
}
impl Mailbox {
    pub(crate) fn new() -> Arc<Self> {
        let (reply, incoming) = mpsc::sync_channel(RESPONSE_QUEUE);
        Arc::new(Self {
            reply,
            state: Mutex::new(State {
                owners: HashMap::new(),
                routes: HashMap::new(),
                pending: VecDeque::new(),
                incoming,
                next: 1,
            }),
        })
    }
    pub(crate) fn owner(self: &Arc<Self>) -> Result<Owner, String> {
        let mut s = self.state.lock().map_err(|_| "会话邮箱不可用")?;
        if s.owners.len() >= OWNERS {
            return Err("窗口会话邮箱已达8个上限".into());
        }
        let id = s.next;
        s.next = s.next.checked_add(1).ok_or("窗口会话编号已用尽")?;
        let wake = RuntimeWakeHandle::default();
        s.owners.insert(id, wake.clone());
        Ok(Owner {
            id,
            mailbox: self.clone(),
            wake,
        })
    }
    /// The actor publishes into the existing bounded mailbox before waking its
    /// current recipient, including when a pane has transferred between windows.
    pub(crate) fn notify_first_page(&self, session: u64) {
        let wake = self.state.lock().ok().and_then(|state| {
            state.routes.get(&session).and_then(|id| state.owners.get(id)).cloned()
        });
        if let Some(wake) = wake {
            wake.notify();
        }
    }
    pub(crate) fn register(&self, id: u64, owner: u64) -> Result<(), String> {
        let mut s = self.state.lock().map_err(|_| "会话邮箱不可用")?;
        if !s.owners.contains_key(&owner) {
            return Err("来源窗口已关闭".into());
        }
        if s.routes.get(&id).is_some_and(|old| *old != owner) {
            return Err("目录会话已转移到另一个窗口".into());
        }
        if !s.routes.contains_key(&id) && s.routes.len() >= SESSIONS {
            return Err("Directory/search session mailbox capacity exhausted".into());
        }
        s.routes.insert(id, owner);
        Ok(())
    }
    /// Publish ownership before an immediate actor reply, but undo only a new
    /// reservation if enqueue fails. The callback must be a nonblocking enqueue.
    pub(crate) fn register_admitted(&self, id: u64, owner: u64,
        enqueue: impl FnOnce() -> Result<bool, String>) -> Result<bool, String> {
        let mut s = self.state.lock().map_err(|_| "Session mailbox is unavailable")?;
        if !s.owners.contains_key(&owner) { return Err("Source window closed".into()); }
        if s.routes.get(&id).is_some_and(|old| *old != owner) {
            return Err("Directory session transferred to another window".into());
        }
        let new_route = !s.routes.contains_key(&id);
        if new_route && s.routes.len() >= SESSIONS {
            return Err("Directory/search session mailbox capacity exhausted".into());
        }
        s.routes.insert(id, owner);
        let result = enqueue();
        if !matches!(&result, Ok(true)) && new_route { s.routes.remove(&id); }
        result
    }
    pub(crate) fn owns(&self, id: u64, owner: u64) -> bool {
        self.state
            .lock()
            .is_ok_and(|s| s.routes.get(&id) == Some(&owner))
    }
    pub(crate) fn close(&self, id: u64, owner: u64) -> Result<(), String> {
        let mut s = self.state.lock().map_err(|_| "会话邮箱不可用")?;
        if s.routes.get(&id).is_some_and(|old| *old != owner) {
            return Err("旧窗口不能关闭已转移会话".into());
        }
        s.routes.remove(&id);
        s.pending.retain(|u| session(u) != id);
        Ok(())
    }
    pub(crate) fn transfer(&self, id: u64, from: u64, to: u64) -> Result<(), String> {
        let mut s = self.state.lock().map_err(|_| "会话邮箱不可用")?;
        if !s.owners.contains_key(&from) || !s.owners.contains_key(&to) {
            return Err("转移窗口已关闭；来源保持".into());
        }
        if s.routes.get(&id) != Some(&from) {
            return Err("来源会话归属已变化；未转移".into());
        }
        s.routes.insert(id, to); // Pending rows stay in their original per-session order.
        Ok(())
    }
    pub(crate) fn transfer_many(&self, ids: &[u64], from: u64, to: u64) -> Result<(), String> {
        if ids.len() > SESSIONS {
            return Err("Session handoff exceeds the bounded session limit".into());
        }
        let mut unique = HashSet::new();
        if ids.iter().any(|id| !unique.insert(*id)) {
            return Err("Duplicate session in handoff".into());
        }
        let mut s = self.state.lock().map_err(|_| "Session mailbox is unavailable")?;
        if !s.owners.contains_key(&from) || !s.owners.contains_key(&to) {
            return Err("A handoff owner has closed; source retained".into());
        }
        if ids.iter().any(|id| s.routes.get(id) != Some(&from)) {
            return Err("Source session ownership changed; no sessions moved".into());
        }
        for id in ids {
            s.routes.insert(*id, to);
        }
        Ok(())
    }
    fn take(&self, owner: u64) -> Option<DirectoryUpdate> {
        let mut s = self.state.lock().ok()?;
        // pending contains only registered sessions: incoming is filtered below,
        // and close()/Owner::drop() purge it under this same lock. Transfers only
        // change owners. Do not rebuild a live-set and rescan the whole bounded
        // queue on every receive (including empty 25 ms maintenance polls).
        while s.pending.len() < RESPONSE_QUEUE {
            match s.incoming.try_recv() {
                Ok(u) if s.routes.contains_key(&session(&u)) => s.pending.push_back(u),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let i = s
            .pending
            .iter()
            .position(|u| s.routes.get(&session(u)) == Some(&owner))?;
        s.pending.remove(i)
    }
}
pub(crate) struct Owner {
    pub(crate) id: u64,
    mailbox: Arc<Mailbox>,
    pub(crate) wake: RuntimeWakeHandle,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.wake.close();
        if let Ok(mut s) = self.mailbox.state.lock() {
            s.owners.remove(&self.id);
            s.routes.retain(|_, owner| *owner != self.id);
            let live = s.routes.keys().copied().collect::<HashSet<_>>();
            s.pending.retain(|u| live.contains(&session(u)));
        }
    }
}
pub struct PanelReceiver {
    mailbox: Arc<Mailbox>,
    owner: u64,
    direct: Receiver<DirectoryUpdate>,
    direct_first: Cell<bool>,
}
impl PanelReceiver {
    pub(crate) fn new(
        mailbox: Arc<Mailbox>,
        owner: u64,
        direct: Receiver<DirectoryUpdate>,
    ) -> Self {
        Self {
            mailbox,
            owner,
            direct,
            direct_first: Cell::new(true),
        }
    }
    pub fn try_recv(&self) -> Result<DirectoryUpdate, TryRecvError> {
        let first = self.direct_first.replace(!self.direct_first.get());
        if first {
            if let Ok(u) = self.direct.try_recv() {
                return Ok(u);
            }
            self.mailbox.take(self.owner).ok_or(TryRecvError::Empty)
        } else {
            if let Some(u) = self.mailbox.take(self.owner) {
                return Ok(u);
            }
            self.direct.try_recv()
        }
    }
    pub fn try_iter(&self) -> impl Iterator<Item = DirectoryUpdate> + '_ {
        std::iter::from_fn(|| self.try_recv().ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{Lane, Ticket};
    fn event(session: u64, text: &str) -> DirectoryUpdate {
        DirectoryUpdate::Error {
            ticket: Ticket {
                session,
                lane: Lane::Directory,
                generation: 1,
            },
            message: text.into(),
        }
    }
    fn text(u: DirectoryUpdate) -> String {
        let DirectoryUpdate::Error { message, .. } = u else {
            panic!()
        };
        message
    }
    #[test]
    fn first_page_wakes_only_the_current_owner_and_keeps_the_existing_queue() {
        use std::{future::Future, task::{Context, Poll, Waker}};
        let mailbox = Mailbox::new();
        let before = mailbox.owner().unwrap();
        let after = mailbox.owner().unwrap();
        mailbox.register(10, before.id).unwrap();
        mailbox.transfer(10, before.id, after.id).unwrap();
        let mut before_events = before.wake.listener();
        let mut after_events = after.wake.listener();
        mailbox.reply.send(event(10, "first page")).unwrap();
        mailbox.notify_first_page(10);
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(std::pin::pin!(before_events.wait()).poll(&mut cx), Poll::Pending);
        assert_eq!(std::pin::pin!(after_events.wait()).poll(&mut cx), Poll::Ready(crate::RuntimeWake::Activity));
        assert_eq!(text(mailbox.take(after.id).unwrap()), "first page");
    }

    #[test]
    fn m14_queued_and_future_updates_follow_one_owner_without_reordering() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        m.register(10, a.id).unwrap();
        m.register(20, b.id).unwrap();
        m.reply.send(event(10, "old-1")).unwrap();
        m.reply.send(event(20, "other")).unwrap();
        assert_eq!(text(m.take(b.id).unwrap()), "other"); // old-1 is already privately queued.
        m.reply.send(event(10, "old-2")).unwrap();
        m.transfer(10, a.id, b.id).unwrap();
        assert!(m.take(a.id).is_none());
        m.reply.send(event(10, "new-3")).unwrap();
        assert_eq!(text(m.take(b.id).unwrap()), "old-1");
        assert_eq!(text(m.take(b.id).unwrap()), "old-2");
        assert_eq!(text(m.take(b.id).unwrap()), "new-3");
        assert!(m.close(10, a.id).is_err());
        assert!(m.register(10, a.id).is_err());
        drop(a);
        assert!(m.owns(10, b.id));
    }
    #[test]
    fn m14_closed_target_and_stale_second_transfer_preserve_current_owner() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        let c = m.owner().unwrap();
        m.register(10, a.id).unwrap();
        let dead = b.id;
        drop(b);
        assert!(m.transfer(10, a.id, dead).is_err());
        assert!(m.owns(10, a.id));
        m.transfer(10, a.id, c.id).unwrap();
        assert!(m.transfer(10, a.id, c.id).is_err());
        assert!(m.owns(10, c.id));
        drop(c);
        m.reply.send(event(10, "orphan")).unwrap();
        assert!(m.take(a.id).is_none());
    }
    #[test]
    fn m14_slow_window_backpressures_bounded_main_queue_and_explicit_capture_stays_private() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        m.register(10, a.id).unwrap();
        m.register(20, b.id).unwrap();
        for _ in 0..RESPONSE_QUEUE {
            m.reply.send(event(10, "pending")).unwrap();
        }
        assert!(m.take(b.id).is_none());
        assert_eq!(m.state.lock().unwrap().pending.len(), RESPONSE_QUEUE);
        for _ in 0..RESPONSE_QUEUE {
            m.reply.try_send(event(10, "incoming")).unwrap();
        }
        assert!(matches!(
            m.reply.try_send(event(20, "full")),
            Err(mpsc::TrySendError::Full(_))
        ));
        let (tx, rx) = mpsc::sync_channel(1);
        let receiver = PanelReceiver::new(m.clone(), b.id, rx);
        tx.send(event(10, "explicit-destination")).unwrap();
        assert_eq!(text(receiver.try_recv().unwrap()), "explicit-destination");
        m.transfer(10, a.id, b.id).unwrap();
        for _ in 0..RESPONSE_QUEUE * 2 {
            receiver.try_recv().unwrap();
        }
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn batch_handoff_moves_queued_and_future_updates_in_order() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        m.register(10, a.id).unwrap();
        m.register(11, a.id).unwrap();
        m.reply.send(event(10, "10-old")).unwrap();
        m.reply.send(event(11, "11-old")).unwrap();
        assert!(m.take(b.id).is_none()); // Both updates are already privately queued.
        m.transfer_many(&[10, 11], a.id, b.id).unwrap();
        m.reply.send(event(10, "10-new")).unwrap();
        m.reply.send(event(11, "11-new")).unwrap();
        assert!(m.take(a.id).is_none());
        for expected in ["10-old", "11-old", "10-new", "11-new"] {
            assert_eq!(text(m.take(b.id).unwrap()), expected);
        }
        assert!(m.owns(10, b.id) && m.owns(11, b.id));
        assert!(m.close(10, a.id).is_err());
        drop(a);
        assert!(m.owns(10, b.id) && m.owns(11, b.id));
    }
    #[test]
    fn batch_handoff_rejects_absent_and_foreign_sessions_atomically() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        let c = m.owner().unwrap();
        m.register(10, a.id).unwrap();
        m.register(11, c.id).unwrap();
        m.reply.send(event(10, "retained")).unwrap();
        assert!(m.transfer_many(&[10, 99], a.id, b.id).is_err());
        assert!(m.owns(10, a.id));
        assert!(m.transfer_many(&[10, 11], a.id, b.id).is_err());
        assert!(m.owns(10, a.id) && m.owns(11, c.id));
        assert_eq!(text(m.take(a.id).unwrap()), "retained");
        assert!(m.take(b.id).is_none());
    }
    #[test]
    fn batch_handoff_rejects_closed_owners_without_route_changes() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        let dead_destination = b.id;
        m.register(10, a.id).unwrap();
        drop(b);
        assert!(m.transfer_many(&[10], a.id, dead_destination).is_err());
        assert!(m.owns(10, a.id));
        let c = m.owner().unwrap();
        m.transfer_many(&[10], a.id, c.id).unwrap();
        let dead_source = a.id;
        drop(a);
        assert!(m.transfer_many(&[10], dead_source, c.id).is_err());
        assert!(m.owns(10, c.id));
        assert!(m.transfer_many(&[], dead_source, c.id).is_err());
    }
    #[test]
    fn batch_handoff_validates_duplicates_and_limit_before_mutation() {
        let m = Mailbox::new();
        let a = m.owner().unwrap();
        let b = m.owner().unwrap();
        m.transfer_many(&[], a.id, b.id).unwrap();
        for id in 0..SESSIONS as u64 { m.register(id, a.id).unwrap(); }
        assert!(m.transfer_many(&[0, 0], a.id, b.id).is_err());
        let too_many: Vec<_> = (0..=SESSIONS as u64).collect();
        assert!(m.transfer_many(&too_many, a.id, b.id).is_err());
        assert!((0..SESSIONS as u64).all(|id| m.owns(id, a.id)));
        let maximum: Vec<_> = (0..SESSIONS as u64).collect();
        m.transfer_many(&maximum, a.id, b.id).unwrap();
        assert!((0..SESSIONS as u64).all(|id| m.owns(id, b.id)));
    }
    #[test]
    fn closed_session_is_purged_before_receive_and_late_incoming_is_discarded() {
        let m=Mailbox::new();let a=m.owner().unwrap();let b=m.owner().unwrap();
        m.register(10,a.id).unwrap();m.register(20,b.id).unwrap();
        m.reply.send(event(10,"dead-pending")).unwrap();
        m.reply.send(event(20,"live-pending")).unwrap();
        assert!(m.take(999).is_none());
        m.close(10,a.id).unwrap();
        assert_eq!(m.state.lock().unwrap().pending.len(),1);
        m.reply.send(event(10,"dead-late")).unwrap();
        m.reply.send(event(20,"live-next")).unwrap();
        assert_eq!(text(m.take(b.id).unwrap()),"live-pending");
        assert_eq!(text(m.take(b.id).unwrap()),"live-next");
        assert!(m.take(a.id).is_none());
        assert!(m.state.lock().unwrap().pending.is_empty());
    }
    #[test]
    fn dropping_owner_purges_only_its_sessions_and_keeps_transferred_messages() {
        let m=Mailbox::new();let a=m.owner().unwrap();let b=m.owner().unwrap();
        m.register(10,a.id).unwrap();m.register(11,a.id).unwrap();m.register(20,b.id).unwrap();
        for (id,label) in [(10,"transfer"),(11,"closed"),(20,"other")] {
            m.reply.send(event(id,label)).unwrap();
        }
        assert!(m.take(999).is_none());
        m.transfer(10,a.id,b.id).unwrap();drop(a);
        assert_eq!(m.state.lock().unwrap().pending.len(),2);
        m.reply.send(event(11,"late-closed")).unwrap();
        assert_eq!(text(m.take(b.id).unwrap()),"transfer");
        assert_eq!(text(m.take(b.id).unwrap()),"other");
        assert!(m.take(b.id).is_none());
    }
    #[test]
    fn mailbox_live_invariant_survives_repeated_close_transfer_and_reopen_cycles() {
        let m=Mailbox::new();let a=m.owner().unwrap();let b=m.owner().unwrap();
        for id in 100..200 {
            m.register(id,a.id).unwrap();m.reply.send(event(id,"before-transfer")).unwrap();
            assert!(m.take(b.id).is_none());
            m.transfer(id,a.id,b.id).unwrap();
            m.reply.send(event(id,"after-transfer")).unwrap();
            assert_eq!(text(m.take(b.id).unwrap()),"before-transfer");
            m.close(id,b.id).unwrap();
            assert!(m.take(a.id).is_none());assert!(m.take(b.id).is_none());
            let state=m.state.lock().unwrap();
            assert!(state.pending.iter().all(|u|state.routes.contains_key(&session(u))));
            assert!(state.pending.is_empty());
        }
    }

}

#[cfg(test)]
mod configured_admission_tests {
    use super::*;
    #[test]
    fn full_and_disconnect_preserve_route_reservations() {
        let m = Mailbox::new(); let owner = m.owner().unwrap();
        let (tx, rx) = mpsc::sync_channel(1); tx.send(()).unwrap();
        assert!(!m.register_admitted(101, owner.id, || match tx.try_send(()) {
            Err(mpsc::TrySendError::Full(_)) => Ok(false), _ => panic!(),
        }).unwrap());
        assert!(!m.owns(101, owner.id));
        m.register(102, owner.id).unwrap();
        assert!(!m.register_admitted(102, owner.id, || Ok(false)).unwrap());
        assert!(m.owns(102, owner.id));
        drop(rx);
        assert!(m.register_admitted(103, owner.id, || Err("disconnected".into())).is_err());
        assert!(!m.owns(103, owner.id));
        assert!(m.register_admitted(101, owner.id, || Ok(true)).unwrap());
        assert!(m.owns(101, owner.id));
    }
    #[test]
    fn transferred_or_closed_owner_never_runs_enqueue() {
        let m = Mailbox::new(); let a = m.owner().unwrap(); let b = m.owner().unwrap();
        m.register(101, a.id).unwrap(); m.transfer(101, a.id, b.id).unwrap();
        assert!(m.register_admitted(101, a.id, || panic!("stale enqueue")).is_err());
        assert!(m.owns(101, b.id));
        let dead = a.id; drop(a);
        assert!(m.register_admitted(102, dead, || panic!("closed enqueue")).is_err());
    }
}

#[cfg(test)]
mod configured_capacity_tests {
    use super::*;
    #[test]
    fn both_actor_budgets_fit_and_overflow_never_enqueues() {
        let m = Mailbox::new(); let a = m.owner().unwrap(); let b = m.owner().unwrap();
        assert_eq!(SESSIONS, 2 * fm_contracts::DIRECTORY_PANELS);
        for id in 1..=SESSIONS as u64 {
            assert!(m.register_admitted(id, a.id, || Ok(true)).unwrap());
        }
        assert!(m.register_admitted(SESSIONS as u64 + 1, a.id,
            || panic!("over capacity enqueue")).is_err());
        assert!(!m.register_admitted(1, a.id, || Ok(false)).unwrap());
        assert_eq!(m.state.lock().unwrap().routes.len(), SESSIONS);
        m.transfer(1, a.id, b.id).unwrap();
        assert!(m.register_admitted(1, a.id, || panic!("stale owner")).is_err());
        assert!(m.owns(1, b.id));
        m.close(1, b.id).unwrap();
        assert!(m.register_admitted(SESSIONS as u64 + 1, a.id, || Ok(true)).unwrap());
    }
    #[test]
    fn existing_route_full_and_error_preserve_pending_bytes_and_owner() {
        let m = Mailbox::new(); let a = m.owner().unwrap();
        m.register(7, a.id).unwrap();
        m.state.lock().unwrap().pending.push_back(DirectoryUpdate::Error {
            ticket: fm_contracts::Ticket {session:7,lane:fm_contracts::Lane::Directory,generation:3},
            message: "preserved-old-reply".into(),
        });
        assert!(!m.register_admitted(7, a.id, || Ok(false)).unwrap());
        assert!(m.register_admitted(7, a.id, || Err("disconnected".into())).is_err());
        assert!(m.owns(7, a.id));
        let DirectoryUpdate::Error {ticket,message} = m.take(a.id).unwrap() else { panic!() };
        assert_eq!(ticket.generation,3); assert_eq!(message,"preserved-old-reply");
    }
}
