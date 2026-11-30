#[path = "../../search_ui/filters.rs"]
mod filters;
#[path = "../../search_ui/layout.rs"]
mod layout;
#[path = "../../search_ui/page_state.rs"]
mod page_state;
mod search_ui {
    pub use crate::page_state::{PageStatus, ResultIdentity};
}
#[path = "../query.rs"]
mod host_query;
#[path = "../routing.rs"]
mod host_routing;
