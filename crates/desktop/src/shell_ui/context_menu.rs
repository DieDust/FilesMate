//! Host adapter for the approved catalog; popup ownership/keyboard layout is supplied
//! by the integrating UI. No Shell inventory is performed during render or dispatch.
#[path="context_menu_editor.rs"] pub(crate) mod editor;
use crate::{Browser, CapturedAction};
use fm_application::context_menu::{
    Context as MenuContext, Disabled, Dispatch, MenuModel, ShellBridge, ShellShape,
};
use fm_contracts::{
    CommandOrigin, FileCommand, OperationKind, SystemCommand,
    context_menu::MenuCommand,
};
use gpui::{prelude::*, *};

impl Browser {
    pub(crate) fn context_menu_binding_matches(&self, current: MenuContext, cx: &Context<Self>) -> bool {
        current.binding.owner == cx.entity_id().as_u64()
            && self.tabs[self.active].view.as_ref().is_some_and(|view| {
                view.ticket == current.binding.ticket
                    && view.revision == current.binding.revision
                    && view.query_generation == current.binding.query_generation
                    && view.selection_revision == current.binding.selection_epoch
                    && view.selected == current.selected
            })
    }
    pub(crate) fn file_context_menu_model(
        &self,
        current: MenuContext,
        cx: &Context<Self>,
    ) -> Result<MenuModel, Disabled> {
        if !self.context_menu_binding_matches(current, cx) {
            return Err(Disabled::StaleContext);
        }
        Ok(MenuModel::new(
            current,
            self.preferences.read(cx).prefs.context_menu.third_party,
            ShellBridge::default(),
            ShellShape::NotQueried,
        ).with_tag_editor().with_organization(self.tabs[self.active].kind==crate::TabKind::Directory).with_lock_owners())
    }
    /// Caller rebuilds current from this panel and its pending-selection/menu epochs;
    /// never pass the model's captured context back as the live context. Existing
    /// capture_action rechecks the directory revision and resolves selected identities.
    pub(crate) fn dispatch_file_context_command(
        &mut self,
        model: &MenuModel,
        command: MenuCommand,
        current: MenuContext,
        cx: &mut Context<Self>,
    ) -> Result<(), Disabled> {
        if !self.context_menu_binding_matches(current, cx) {
            return Err(Disabled::StaleContext);
        }
        let route = model.admit(
            command,
            current,
            ShellBridge::default(),
            self.chrome_action_enabled(command.spec().key, cx),
        )?;
        let Dispatch::ExistingKey(_) = route else {
            return Err(Disabled::NotImplemented);
        };
        self.menu = false;
        match command {
            MenuCommand::Cut => self.capture_action(CapturedAction::Clipboard(true), cx),
            MenuCommand::Copy => self.capture_action(CapturedAction::Clipboard(false), cx),
            MenuCommand::Paste => self.paste_files(cx),
            MenuCommand::MoveTo => self.selected_operation(OperationKind::Move, CommandOrigin::Menu, cx),
            MenuCommand::Recycle => {
                self.selected_command(FileCommand::Recycle, CommandOrigin::Menu, cx)
            }
            MenuCommand::Rename => self.request_item_rename(CommandOrigin::Menu, cx),
            MenuCommand::Open => {
                self.system_command(SystemCommand::Open, CommandOrigin::Menu, None, cx)
            }
            MenuCommand::OpenWith => {
                self.system_command(SystemCommand::OpenWith, CommandOrigin::Menu, None, cx)
            }
            MenuCommand::CopyPath => {
                self.system_command(SystemCommand::CopyPath, CommandOrigin::Menu, None, cx)
            }
            MenuCommand::Properties => {
                self.system_command(SystemCommand::Properties, CommandOrigin::Menu, None, cx)
            }
            MenuCommand::Tags => {
                let files = self.captured_tag_files();
                if let Err(error) = self.open_tag_selection(model, current, files, cx) {
                    self.operation_error(error, cx);
                    return Err(Disabled::StaleContext);
                }
            }
            MenuCommand::Bookmark => {
                let files = self.captured_tag_files();
                if files.len()!=1 || current.selected!=1 {
                    return Err(Disabled::StaleContext);
                }
                let directory=files.into_iter().next().unwrap();
                let label=directory.path.file_name().unwrap_or(directory.path.as_os_str())
                    .to_string_lossy().chars().filter(|c|!c.is_control()).take(64).collect();
                if !self.apply_bookmark(fm_settings::bookmarks::Command::Add {directory,label},cx) {
                    return Err(Disabled::HostRejected);
                }
            }
            MenuCommand::Collect => self.collect_selected(cx),
            MenuCommand::LockOwners => {
                let files=self.captured_tag_files();
                if files.len()!=current.selected || files.len()>64 { return Err(Disabled::StaleContext); }
                self.open_lock_owners(files,cx);
            }
            MenuCommand::Terminal => {
                self.system_command(SystemCommand::Terminal, CommandOrigin::Menu, None, cx)
            }
            _ => return Err(Disabled::NotImplemented),
        }
        cx.notify();
        Ok(()) // Existing coordinator reports completion/failure asynchronously.
    }
    pub(crate) fn render_shell_menu_preference(&self, width: f32, ui:Entity<crate::settings_tab::appearance::SettingsUi>, frame: &crate::semantic::Frame, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_context_menu_editor(width,ui,frame,window,cx)
    }
}
