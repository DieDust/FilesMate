//! Type association icons. Native lookup is confined to a killable helper process.
mod model;
pub use model::resample_bgra;
mod native;
mod process;
pub use model::{IconKey, MAX_EDGE, Pixels, ShellLocation};
pub(crate) use native::registered_menu_icon;
pub use process::{MAX_RESOURCE_BATCH, extract_isolated, extract_isolated_cancellable, extract_resource_batch, run_helper_if_requested};

#[cfg(test)]
mod tests;
