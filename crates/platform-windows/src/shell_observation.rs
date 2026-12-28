//! Preserve per-item Shell facts independently of aggregate cancellation/failure.
use super::*;

#[derive(Clone)]
pub struct ShellObservation {
    pub observed: Option<(String, PathBuf)>,
    pub completed: Option<Recycled>,
    pub failure: Option<String>,
    pub recycle_refusal: Option<RecycleRefusal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleRefusal {
    AccessDenied,
    InUse,
    Unavailable,
    Unspecified,
    RemovableBin,
    Aborted,
    Cancelled,
}

impl RecycleRefusal {
    pub fn retained_error(self) -> io::Error {
        match self {
            Self::AccessDenied => io::Error::new(io::ErrorKind::PermissionDenied, RECYCLE_ACCESS_DENIED),
            Self::InUse => io::Error::new(io::ErrorKind::WouldBlock, RECYCLE_IN_USE),
            Self::Unavailable => io::Error::new(io::ErrorKind::Unsupported, RECYCLE_UNAVAILABLE),
            Self::RemovableBin => io::Error::new(io::ErrorKind::Unsupported, RECYCLE_REMOVABLE),
            Self::Unspecified => io::Error::other(RECYCLE_FAILED),
            Self::Aborted => io::Error::other(RECYCLE_ABORTED),
            Self::Cancelled => io::ErrorKind::Interrupted.into(),
        }
    }
}

// Emitted only after the coordinator verifies the original at the captured location.
pub const RECYCLE_ACCESS_DENIED: &str = "Windows refused recycle access; original retained";
pub const RECYCLE_IN_USE: &str = "Windows reported a sharing violation while recycling; original retained";
pub const RECYCLE_UNAVAILABLE: &str = "Windows did not offer recycling for this item; original retained";
pub const RECYCLE_REMOVABLE: &str = "Windows could not recycle or query the removable drive bin; original retained";
pub const RECYCLE_FAILED: &str = "Windows could not recycle this item (0x80004005); original retained";
pub const RECYCLE_ABORTED: &str = "Windows aborted recycling this item (0x80004004); original retained";
impl ShellObservation {
    pub fn into_result(self) -> io::Result<Recycled> {
        if let Some(message) = self.failure {
            return Err(io::Error::other(format!("{message}; observed item: {:?}", self.observed)));
        }
        self.completed.ok_or_else(|| io::Error::other("Shell omitted a resolved item receipt"))
    }
}

pub(super) fn resolve_observation(
    aggregate: windows::core::Result<()>,
    received: Option<Result<(String, PathBuf), String>>,
    resolve: impl FnOnce(&Path) -> io::Result<LocatedFile>,
) -> ShellObservation {
    let mut messages = Vec::new();
    if let Err(error) = aggregate { messages.push(format!("Shell aggregate outcome: {error}")); }
    let observed = match received {
        Some(Ok(value)) => Some(value),
        Some(Err(error)) => { messages.push(error); None },
        None => { messages.push("Shell omitted the per-item receipt".into()); None },
    };
    let completed = observed.as_ref().and_then(|(parsing, path)| match resolve(path) {
        Ok(file) => Some(Recycled { parsing: parsing.clone(), file }),
        Err(error) => { messages.push(format!("Observed item could not be resolved: {error}")); None },
    });
    ShellObservation { observed, completed, failure: (!messages.is_empty()).then(|| messages.join("; ")), recycle_refusal: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn receipt() -> Option<Result<(String, PathBuf), String>> {
        Some(Ok(("owned-receipt".into(), PathBuf::from("owned-result"))))
    }
    fn resolve(path: &Path) -> io::Result<LocatedFile> {
        Ok(LocatedFile { id: FileId { volume: 17, object: 31 }, path: path.into() })
    }
    #[test]
    fn aggregate_failure_never_discards_a_resolved_per_item_receipt() {
        let outcome = resolve_observation(Err(aborted()), receipt(), resolve);
        assert_eq!(outcome.completed.as_ref().unwrap().file.id.object, 31);
        assert_eq!(outcome.observed.as_ref().unwrap().0, "owned-receipt");
        assert!(outcome.failure.is_some());
        assert!(outcome.into_result().is_err());
    }
    #[test]
    fn success_requires_a_resolved_per_item_receipt() {
        assert!(resolve_observation(Ok(()), receipt(), resolve).into_result().is_ok());
        assert!(resolve_observation(Ok(()), None, resolve).into_result().is_err());
        assert!(resolve_observation(Ok(()), Some(Err("item failed".into())), resolve).into_result().is_err());
    }
    #[test]
    fn unresolved_receipt_keeps_raw_recovery_location() {
        let outcome = resolve_observation(Ok(()), receipt(), |_| Err(io::Error::other("controlled")));
        assert!(outcome.completed.is_none());
        assert_eq!(outcome.observed.unwrap().1, PathBuf::from("owned-result"));
        assert!(outcome.failure.unwrap().contains("controlled"));
    }
}
