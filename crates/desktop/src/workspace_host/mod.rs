//! Regular windows embed the existing full Browser; Quick search remains a separate host.
mod host;
mod accessibility;
mod action_epoch;
pub(crate) mod comparison;
pub(super) use accessibility::poll as poll_accessibility;
pub mod model;
pub mod policy;
mod settings_state;
mod transfer;
pub(crate) mod pane_geometry;
mod pane_drop_geometry;
mod pane_state;
mod pane_accessibility;
mod tab_panes;
pub(crate) use tab_panes::{diagnostic_source_visible,reveal_from_space,open_folder_beside};
pub(crate) use tab_panes::folder_strip_has_focus;
pub(crate) use tab_panes::shift_focused_folder_tab;
pub(crate) use tab_panes::{
    FolderTabDrag, FolderTabTarget, clicked_folder_tab_target, drop_folder_tab_in_native_target,
    drop_folder_tab_onto_tabs, folder_tab_navigation_pin, open_dropped_folder_tabs,
    open_verified_folder_tab,
};
#[cfg(windows)]
pub(crate) use tab_panes::{
    drop_folder_tab_to_native_folder_strip, drop_folder_tab_to_native_split, native_drop_top_tab,
    native_folder_hover, native_folder_strip,
};
pub(crate) use tab_panes::{SidebarDestination, SidebarDrag};
#[cfg(windows)]
pub(crate) use tab_panes::{NativeSplit, can_split_drag, drop_native_tab, native_preview, native_split};
pub(crate) use tab_panes::{PaneDrop, PaneTitleDrag, TabNameTarget, drop_in_native_target, drop_onto_tabs, group_labels, segment_handle};
pub(crate) mod selected_file;
mod shared_inspector;
pub(crate) use shared_inspector::cancel_resize as cancel_inspector_resize;
pub(crate) use shared_inspector::Resize as InspectorResize;
pub(crate)use shared_inspector::set_accessible_width as set_accessible_inspector_width;
mod inspector_session;
mod inspector_geometry;
pub(crate) mod inspector_pdf;
pub(crate) use inspector_pdf::resume_reading as resume_pdf_reading;
mod inspector_image;
mod inspector_animation;
mod inspector_folder;
pub(crate)use inspector_folder::control as folder_size_control;
pub(crate) use inspector_pdf::text_result as inspector_text_result;
pub(crate) use inspector_pdf::{State as InspectorPdf, result as inspector_result, submit as submit_inspector_pdf};
pub(crate) use shared_inspector::{sync as sync_inspector, toggle as toggle_inspector,
    show as inspector_visible,
    mode as set_inspector_mode, resize as resize_inspector, accepts as accept_inspector,
    render as render_inspector, footprint as inspector_footprint,
    render_launcher as render_launcher_inspector, set_launcher_open as set_launcher_inspector,
    sync_launcher as sync_launcher_inspector};
pub(crate) mod column_layout;
mod column_reorder_motion;
mod pane_controls;
mod pane_content_geometry;
pub(crate) use tab_panes::{State as PaneState,request_layout,sidebar_motion,layout as pane_layout,
    prepare as prepare_panes,viewport_width as pane_viewport_width,page_body_width,mount as mount_panes,
    shell as pane_shell,page_shell,panel_mode,chrome_width as pane_chrome_width,activate_focused as activate_focused_pane,restore_focus as restore_active_pane_focus,
    fit_content_geometry,pane_breadcrumb_width,cycle_pane_key,remote_pane_header_insets,remote_drawer_owner,take_remote_focus,release_pane_popups,
    native_bridge as pane_native_bridge,idle as panes_idle,can_close_tab as can_close_panes,
    cancel as cancel_panes,route_operation_details,close_owner_operation_details,route_outer_page,session_memory_enabled,persist_owner as persist_pane_owner,
    snapshot_panes,can_move_layout_to_page,move_layout_to_page,memory_ready as pane_memory_ready,close_idle as panes_close_idle};
pub(crate) use pane_controls::{cancel_resize as cancel_width_resize,sidebar_resizing};
pub(crate) use tab_panes::cancel_resize as cancel_pane_resize;
pub(crate) use pane_controls::{COLUMN_RESIZE_HIT_WIDTH,column_header,view as column_view,sidebar as resizable_sidebar,sidebar_width};
pub(crate) use pane_controls::{column_pose, reorder_header, tick_column_reorder};
pub(crate) use pane_accessibility::route as route_pane_accessibility;
pub(super) use settings_state::SettingsState;

pub(super) use host::{Binding, open_from_browser, open_verified, request_split, request_single};
pub(super) use transfer::{Pending, drop_tab, tick, transfer_to_file_window, move_tab_to_new_window, can_move_tab_to_new_window};
pub(super) use transfer::{join_dragged_tab, tear_off_dragged_tab};

pub(crate) use host::Host;

pub(crate) use inspector_pdf::{reader_matches as inspector_reader_matches, reader_result as inspector_reader_result};

pub(crate) use shared_inspector::suspend as release_inspector;
