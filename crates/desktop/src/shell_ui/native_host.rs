//! Concrete native-menu adapter. The integrating popup owns a Controller entity;
//! this module does not add shared Browser state or modify main.rs.
use crate::Browser;
use fm_application::{
    context_menu::{Context as MenuContext, Disabled, MenuModel, ShellShape},
    native_shell_menu::Controller,
};
use fm_contracts::{LocatedFile, context_menu::MenuCommand};
use fm_platform_windows::shell_menu::{Mode, Request, Target};
use gpui::Context;
use std::path::Path;
impl Browser {
    /// Call after the existing directory/search actor captured this exact selection.
    /// roots are the coordinator's authorized captured roots, not arbitrary UI text.
    pub(crate) fn prepare_native_file_menu(
        &self,
        controller: &mut Controller,
        current: MenuContext,
        selected: Vec<LocatedFile>,
        roots: Vec<LocatedFile>,
        helper: &Path,
        cx: &Context<Self>,
    ) -> Result<(), String> {
        if !self.context_menu_binding_matches(current, cx)
            || current.selection_pending
            || current.selected == 0
            || current.selected_unavailable
            || selected.len() != current.selected
        {
            return Err("Native file menu requires a current, captured selection".into());
        }
        controller.open(
            helper,
            current.binding,
            Request {
                version: fm_platform_windows::shell_menu::VERSION,
                token: 1,
                parent_pid: std::process::id(),
                owner: self.native_handle as i64,
                mode: Mode::Interactive,
                target: Target::Items,
                files: selected,
                roots,
                extended: false,
            },
        )
    }
    pub(crate) fn native_file_menu_model(
        &self,
        controller: &Controller,
        current: MenuContext,
        cx: &Context<Self>,
    ) -> Result<MenuModel, Disabled> {
        if !self.context_menu_binding_matches(current, cx)
            || controller.binding() != Some(current.binding)
        {
            return Err(Disabled::StaleContext);
        }
        Ok(MenuModel::new(
            current,
            self.preferences.read(cx).prefs.context_menu.third_party,
            controller.capability(),
            ShellShape::NeedsNative,
        ))
    }
    /// Screen coordinates must come from the invoking UI event's physical position.
    pub(crate) fn show_native_more_options(
        &self,
        controller: &mut Controller,
        model: &MenuModel,
        current: MenuContext,
        screen_x: i32,
        screen_y: i32,
        cx: &Context<Self>,
    ) -> Result<(), String> {
        if !self.context_menu_binding_matches(current, cx) {
            controller.close();
            return Err("Stale native menu context".into());
        }
        let hub = self.operations.read(cx);
        let admitted = !hub.busy
            && !hub.operation_ids_exhausted
            && !hub.history.as_ref().is_some_and(|h| h.outcome_unknown);
        model
            .admit(
                MenuCommand::MoreOptions,
                current,
                controller.capability(),
                admitted,
            )
            .map_err(|e| format!("Native menu not admitted: {e:?}"))?;
        controller.show(current.binding, screen_x, screen_y)
    }
    /// Call only after recording an external operation pending in the shared hub.
    /// false allows construction/display but never execution; this is an admission
    /// receipt from integration, not a preference or a user-controlled checkbox.
    pub(crate) fn authorize_native_choice(
        &self,
        controller: &mut Controller,
        current: MenuContext,
        external_operation_admitted: bool,
        cx: &Context<Self>,
    ) -> Result<(), String> {
        if !self.context_menu_binding_matches(current, cx)
            || current.selection_pending
            || current.mutation_blocked
        {
            controller.close();
            return Err("Native selection changed before final authorization".into());
        }
        controller.authorize(current.binding, external_operation_admitted)
    }
}
