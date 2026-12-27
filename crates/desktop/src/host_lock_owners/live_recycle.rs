//! Watch only the files from the current interactive recycle conflict.
//! A change in the PID set is a wake-up hint, never proof of release.
use super::*;
use fm_settings::localization::tr;
use std::time::{Duration, Instant};

pub(super) fn released(report: &native::Report, files: &[LocatedFile]) -> bool {
    !files.is_empty() && report.targets == files
        && !report.cancelled && !report.partial && !report.coverage.truncated
        && !report.coverage.references_limited && report.coverage.unresolved_handles == 0
        && report.owners.is_empty() && report.notices.is_empty()
}

fn hint(watch: &(u64, String), id: u64, current: &str, busy: bool, clear: bool) -> Option<String> {
    // Even a newer failure with identical text belongs to a different operation.
    let ready = tr("lock.recycle.released");
    if busy || watch.0 != id || (current != watch.1 && current != ready) {
        return None;
    }
    let next = if clear { ready } else { &watch.1 };
    (current != next).then(|| next.to_owned())
}

impl OperationHub {
    fn show_recycle_lock(&mut self, id: u64, clear: bool, cx: &mut Context<Self>) {
        let Some(watch) = &self.delete_feedback.recycle_status else { return; };
        if let Some(text) = hint(watch, id, &self.message, self.busy, clear) {
            self.message = text;
            self.terminal_message = None;
            cx.notify();
        }
    }

    fn watching_recycle(&self, id: u64) -> bool {
        !self.busy && self.delete_feedback.recycle_status.as_ref().is_some_and(|(operation, original)| {
            *operation == id && (self.message == *original || self.message == tr("lock.recycle.released"))
        })
    }
}

impl State {
    fn matches_recycle(&self, id: u64) -> bool {
        self.recycle.as_ref().is_some_and(|r| r.captured.id == id)
    }

    fn watchable(&self) -> bool {
        !self.busy && !self.acting && self.confirm_end.is_none() && !self.lifetime.0.is_cancelled()
    }
}

#[derive(Clone, Copy)]
enum Watch {
    Panel(u64, u64),
    Dismissed,
    Wait,
    Stop,
}

impl Browser {
    pub(super) fn sync_recycle_lock(&self, cx: &mut Context<Self>) {
        let Some(state) = &self.lock_owners else { return; };
        let Some(request) = &state.recycle else { return; };
        let Some(report) = state.report.as_ref().filter(|r| !r.cancelled) else { return; };
        let clear = released(report, &request.captured.sources);
        self.operations.update(cx, |hub, cx| hub.show_recycle_lock(request.captured.id, clear, cx));
    }

    pub(super) fn watch_recycle_lock(&self, id: u64, files: Vec<LocatedFile>, cx: &mut Context<Self>) {
        let files = std::sync::Arc::new(files);
        cx.spawn(async move |host, cx| {
            let mut last_full = Instant::now();
            let mut dismissed = None;
            let mut known = BTreeSet::new();
            let mut confirmed_free = false;
            let mut initial = true;
            loop {
                Timer::after(Duration::from_millis(800)).await;
                let Ok(keep) = host.update(cx, |host, cx| {
                    if let Some(s) = host.lock_owners.as_ref().filter(|s| s.matches_recycle(id)) {
                        if !s.watchable() { return Watch::Wait; }
                        initial = false;
                        confirmed_free = s.report.as_ref().is_some_and(|r| released(r, &files));
                        known = s.owners().iter().map(|p| p.pid).collect();
                        return Watch::Panel(s.generation, s.report_serial);
                    }
                    // The status bar outlives the dialog. Stop after release, a new
                    // message or a short grace period. Never reopen a dismissed dialog.
                    let hub = host.operations.read(cx);
                    if !hub.watching_recycle(id) || hub.message == tr("lock.recycle.released")
                        || dismissed.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(300)
                    {
                        return Watch::Stop;
                    }
                    Watch::Dismissed
                }) else { break; };
                match keep {
                    Watch::Stop => break,
                    Watch::Wait => continue,
                    _ => {}
                }
                let targets = files.clone();
                let mut expected = known.clone();
                let fallback = initial || last_full.elapsed() >= Duration::from_secs(6);
                initial = false;
                // Our own probe handle is filtered from the local snapshot.
                // Only the isolated query can distinguish other app-owned handles.
                let local_owner = expected.remove(&std::process::id());
                let check = cx.background_executor().spawn(async move {
                    // Cheap, read-only file checks. Folders and unsupported probes
                    // use the bounded worker at a lower frequency.
                    match native::file_pids(&targets) {
                        Some(pids) if pids == expected && (confirmed_free || (!local_owner && !expected.is_empty()) || !fallback) => return None,
                        None if !fallback => return None,
                        _ => {}
                    }
                    Some(worker::query(&targets, &Cancel::default()))
                }).await;
                let Some(result) = check else { continue; };
                last_full = Instant::now();
                let Ok(report) = result else { continue; };
                if report.cancelled || report.targets != *files { continue; }
                let clear = released(&report, &files);
                if !clear && report.owners.is_empty() { continue; }
                let owners: BTreeSet<_> = report.owners.iter().map(|p| p.pid).collect();
                if owners == known && confirmed_free == clear && !owners.is_empty() { continue; }
                let applied = host.update(cx, |host, cx| {
                    known = owners;
                    if let Watch::Panel(generation, serial) = keep {
                        let Some(s) = host.lock_owners.as_mut().filter(|s| s.matches_recycle(id)
                            && s.watchable() && (s.generation, s.report_serial) == (generation, serial))
                        else { return; };
                        s.action_note.clear();
                        s.set_report(report);
                        cx.notify();
                    }
                    host.operations.update(cx, |hub, cx| hub.show_recycle_lock(id, clear, cx));
                });
                if applied.is_err() { break; }
            }
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycle_access_live_hint_does_not_replace_newer_feedback_or_claim_success() {
        let watch = (17, String::from("0/1 · busy"));
        let ready = tr("lock.recycle.released");
        assert_eq!(hint(&watch, 17, &watch.1, false, true).as_deref(), Some(ready));
        assert_eq!(hint(&watch, 17, ready, false, false), Some(watch.1.clone()));
        assert!(hint(&watch, 18, &watch.1, false, true).is_none());
        assert!(hint(&watch, 17, "new", false, true).is_none());
        assert!(hint(&watch, 17, &watch.1, true, true).is_none());
        assert!(hint(&watch, 17, ready, false, true).is_none());
        let feedback = operation_feedback_model::feedback(ready, None, false, true, "history");
        assert_eq!(feedback.kind, operation_feedback_model::Kind::Prepared);
        assert_eq!(feedback.label, ready);
        assert!(feedback.details.is_none());
    }
}
