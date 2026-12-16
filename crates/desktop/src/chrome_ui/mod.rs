//! Approved native window chrome. Presentation only: no filesystem, settings store,
//! clipboard, process launch, or query implementation lives here.
//!
//! Stateful Divs deliberately remain unwrapped so the host can retain its semantic
//! IDs, focus handles, capture/dispatch path and drag/drop handlers.
pub mod controls;
pub(crate) mod key_policy;
pub mod drive_identity;
pub mod layout;
pub mod menu;
mod menu_aim;
mod metrics;
pub(crate) use metrics::address_bookmark_fits;
pub mod model;
pub mod parts;
pub mod popovers;
pub(crate) mod tab_turn;
pub mod view_cards;

pub use controls::*;
pub use layout::*;
pub use metrics::{metrics, sidebar_width, ChromeRoles, MenuRoles, action_min_width, navigation_height, bookmarks_height, popup_padding, popup_row_padding, popup_row_height};
pub use parts::*;

pub mod toolbar_plan;
pub mod preview;

pub mod menu_layout;
