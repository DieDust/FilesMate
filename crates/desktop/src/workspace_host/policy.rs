//! Pure adapter gates, shared by live UI and headless tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct DetachState {
    pub captures: bool,
    pub native_drag: bool,
    pub editing: bool,
    pub closing: bool,
    pub transfer: bool,
    pub memory_pending: bool,
    pub rebinding: bool,
}
impl DetachState {
    pub fn ready_for_session_close(mut self) -> bool {
        self.memory_pending=false;
        self.idle()
    }
    pub fn idle(self) -> bool {
        !self.captures
            && !self.native_drag
            && !self.editing
            && !self.closing
            && !self.transfer
            && !self.memory_pending
            && !self.rebinding
    }
}
pub fn movable_tab(bound: bool, sleeping: bool, backend_open: bool) -> Result<(), &'static str> {
    if !bound {
        return Err("Directory identity is not yet bound");
    }
    if sleeping && !backend_open {
        return Err("Wake the restored dormant tab before moving it; its saved view is retained");
    }
    Ok(())
}
pub fn close_window(
    eligible_hosts: usize,
    shared_busy: bool,
    panels_idle: bool,
) -> Result<(), &'static str> {
    if !panels_idle {
        return Err("A capture, edit or tab transfer is pending; complete it before closing");
    }
    if eligible_hosts <= 1 && shared_busy {
        return Err("Keep the final window open until the shared operation completes");
    }
    Ok(())
}
pub fn merged_active(source: u64, destination: u64, source_sleeping: bool) -> u64 {
    if source_sleeping { destination } else { source }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_pending_local_owner_blocks_detach() {
        assert!(DetachState::default().idle());
        for state in [
            DetachState {
                captures: true,
                ..Default::default()
            },
            DetachState {
                native_drag: true,
                ..Default::default()
            },
            DetachState {
                editing: true,
                ..Default::default()
            },
            DetachState {
                closing: true,
                ..Default::default()
            },
            DetachState {
                transfer: true,
                ..Default::default()
            },
            DetachState {
                rebinding: true,
                ..Default::default()
            },
            DetachState {
                memory_pending: true,
                ..Default::default()
            },
        ] {
            assert!(!state.idle());
        }
    }
    #[test]
    fn dormant_snapshot_cannot_be_discarded_by_transfer() {
        assert!(movable_tab(true, true, false).is_err());
        assert!(movable_tab(true, true, true).is_ok());
        assert!(movable_tab(false, false, true).is_err());
    }
    #[test]
    fn sleeping_move_preserves_existing_active_tab() {
        assert_eq!(merged_active(10, 20, true), 20);
        assert_eq!(merged_active(10, 20, false), 10);
    }
    #[test]
    fn close_counts_operation_hosts_and_shared_progress_survives_other_closes() {
        assert!(close_window(1, true, true).is_err()); // Preview windows are excluded by the adapter.
        assert!(close_window(2, true, true).is_ok());
        assert!(close_window(2, false, false).is_err());
        assert!(close_window(1, false, true).is_ok());
    }
}

// Reserve two of the legacy mailbox owners for the primary and Quick hosts.
const HOST_PANEL_LIMIT: usize = 6;
static HOST_PANELS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub struct PanelLease;
impl PanelLease {
    pub fn acquire() -> Result<std::sync::Arc<Self>, &'static str> {
        use std::sync::atomic::Ordering;
        HOST_PANELS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < HOST_PANEL_LIMIT).then_some(n + 1)
            })
            .map_err(|_| "File workspace panel capacity reached; close an unused tab or window")?;
        Ok(std::sync::Arc::new(Self))
    }
}
impl Drop for PanelLease {
    fn drop(&mut self) {
        HOST_PANELS.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}
#[cfg(test)]
mod capacity_tests {
    use super::*;
    #[test]
    fn capacity_failure_and_dropped_clone_recover_the_panel_slot() {
        let mut leases = (0..HOST_PANEL_LIMIT)
            .map(|_| PanelLease::acquire().unwrap())
            .collect::<Vec<_>>();
        assert!(PanelLease::acquire().is_err());
        let clone = leases[0].clone();
        leases.remove(0);
        assert!(PanelLease::acquire().is_err());
        drop(clone);
        leases.push(PanelLease::acquire().unwrap());
        assert!(PanelLease::acquire().is_err());
        drop(leases);
        assert!(PanelLease::acquire().is_ok());
    }
}
