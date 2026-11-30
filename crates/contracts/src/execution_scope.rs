//! Application session policy, independent of Windows and tool permissions.
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionScope {
    /// Explicit development/acceptance roots. Failure never falls back to user mode.
    Isolated(Vec<PathBuf>),
    /// Selected once by the trusted application's captured-action entry path.
    UserCaptured,
}
