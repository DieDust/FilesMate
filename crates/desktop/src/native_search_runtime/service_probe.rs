//! The installer receipt is a UX hint only. Only a live probe can indicate readiness.
use super::{Duration, NTFS_PROBE_INTERVAL, NtfsServiceMode, NtfsServiceView, Path};
use serde::{Deserialize, Serialize};
use std::io::Read;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetupOutcome {
    #[default]
    Unknown,
    Ready,
    Cancelled,
    Pending,
    Failed,
}

#[derive(Deserialize)]
struct Receipt {
    version: String,
    exit_code: Option<i32>,
}

impl SetupOutcome {
    fn load(data: &Path) -> Option<Self> {
        let path = data.join("updates-v1").join("ntfs-service.json");
        let file = fm_platform_windows::source_lease(&path, false).ok()?;
        let mut bytes = Vec::new();
        file.take(1025).read_to_end(&mut bytes).ok()?;
        Self::parse(&bytes, crate::diagnostics::VERSION)
    }

    fn parse(bytes: &[u8], current: &str) -> Option<Self> {
        if bytes.len() > 1024 {
            return None;
        }
        let receipt: Receipt = serde_json::from_slice(bytes).ok()?;
        if receipt.version != current {
            return None;
        }
        Some(match receipt.exit_code {
            Some(0) => Self::Ready,
            Some(3) => Self::Cancelled,
            Some(4) => Self::Pending,
            _ => Self::Failed,
        })
    }
}

impl NtfsServiceView {
    pub(crate) fn should_prompt(&self) -> bool {
        self.mode == NtfsServiceMode::NotInstalled
            && self.setup == SetupOutcome::Unknown
            && self.error.is_none()
            && !self.busy
    }
}

pub(super) struct ServiceProbe {
    outcome: SetupOutcome,
    misses: u8,
}

impl ServiceProbe {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            outcome: SetupOutcome::load(data).unwrap_or_default(),
            misses: 0,
        }
    }

    pub(super) fn restart(&mut self) {
        self.misses = 0;
    }

    pub(super) fn sample(&mut self, mut view: NtfsServiceView) -> NtfsServiceView {
        if matches!(
            view.mode,
            NtfsServiceMode::DirectAdmin | NtfsServiceMode::Running
        ) {
            self.misses = 0;
            // Never describe an old failed attempt after recovery.
            self.outcome = SetupOutcome::Ready;
        } else {
            self.misses = self.misses.saturating_add(1);
            if self.misses <= 2 && view.error.is_none() {
                view.mode = NtfsServiceMode::Checking;
            }
        }
        view.setup = self.outcome;
        view
    }

    pub(super) fn interval(&self) -> Duration {
        match self.misses {
            1..=7 => Duration::from_millis(500 << (self.misses - 1)),
            _ => NTFS_PROBE_INTERVAL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NtfsServiceMode::*;

    fn observed(mode: NtfsServiceMode) -> NtfsServiceView {
        NtfsServiceView {
            mode,
            ..Default::default()
        }
    }

    #[test]
    fn ntfs_installer_receipt_is_bounded_versioned_and_never_proves_readiness() {
        for (code, outcome) in [
            ("0", SetupOutcome::Ready),
            ("3", SetupOutcome::Cancelled),
            ("4", SetupOutcome::Pending),
            ("null", SetupOutcome::Failed),
            ("1", SetupOutcome::Failed),
        ] {
            let bytes = format!(r#"{{"version":"462","exit_code":{code}}}"#);
            assert_eq!(SetupOutcome::parse(bytes.as_bytes(), "461"), None);
            assert_eq!(SetupOutcome::parse(bytes.as_bytes(), "462"), Some(outcome));
            let mut probe = ServiceProbe { outcome, misses: 0 };
            for _ in 0..10 {
                let v = probe.sample(observed(NotInstalled));
                assert!(!v.should_prompt());
                assert_ne!(v.mode, Running);
            }
            assert_eq!(probe.interval(), NTFS_PROBE_INTERVAL);
        }
        assert_eq!(SetupOutcome::parse(&[0; 1025], "462"), None);
        assert_eq!(SetupOutcome::parse(b"{", "462"), None);
    }

    #[test]
    fn ntfs_waits_for_startup_and_only_prompts_for_confirmed_absence() {
        let mut probe = ServiceProbe {
            outcome: SetupOutcome::Unknown,
            misses: 0,
        };
        assert!(!NtfsServiceView::new().should_prompt());
        assert_eq!(probe.sample(observed(NotInstalled)).mode, Checking);
        assert_eq!(probe.interval(), Duration::from_millis(500));
        assert_eq!(probe.sample(observed(Unavailable)).mode, Checking);
        assert!(!probe.sample(observed(Stopped)).should_prompt());
        assert!(!probe.sample(observed(Unavailable)).should_prompt());
        assert!(probe.sample(observed(NotInstalled)).should_prompt());
        assert_eq!(probe.sample(observed(Running)).mode, Running);
        assert_eq!(probe.interval(), NTFS_PROBE_INTERVAL);
        for _ in 0..5 {
            assert!(!probe.sample(observed(NotInstalled)).should_prompt());
        }
    }
}
