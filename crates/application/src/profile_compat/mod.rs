//! Optional migration core. Export and UI/worker wiring are owned by integration.
//! No startup hook, automatic rebinding, GUI or file mutation is installed here.
mod lease;
mod health;
pub use health::admit;
mod repository;
mod review;
mod state;
#[cfg(windows)]
mod import_gate;
#[cfg(windows)]
pub mod isolated_import;

pub use lease::{IdentityLease, Witness};
pub use repository::{Prepared, Reference, Repository};
pub use review::{Confirmed, Review, Subject, TagReceipt};
pub use state::{Bookmark, Origin, PendingTag, State, TagDefinition, TagOutcome};

pub const PREFERENCE_KEY: &str = "migration_compat_v1";
pub const STATE_LIMIT: usize = 16 * 1024 * 1024;
type Result<T> = std::result::Result<T, String>;
fn error(value: impl std::fmt::Display) -> String {
    value.to_string()
}
fn digest(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(data))
}
fn valid_key(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
