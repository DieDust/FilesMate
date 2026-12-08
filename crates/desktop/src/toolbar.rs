use crate::{Browser, CommandOrigin, OperationKind, Skin};
use fm_settings::ToolbarAction;
use gpui::{prelude::*, *};

impl Browser {
    pub(super) fn toolbar_command(&mut self, action: ToolbarAction, overflow: bool, cx: &mut Context<Self>) {
        let origin = if overflow {
            CommandOrigin::Menu
        } else {
            CommandOrigin::Toolbar
        };
        match action {
            ToolbarAction::Refresh => {
                if self.remote_drawer_is_active(cx) {
                    self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_refresh(cx));
                } else {
                    self.refresh_active(cx);
                }
            }
            ToolbarAction::Parent => {
                if self.remote_drawer_is_active(cx) {
                    self.with_remote_drawer_owner(cx, |root, cx| root.remote_drawer_up(cx));
                } else {
                    self.navigate_parent(cx);
                }
            }
            ToolbarAction::CopyTarget => self.selected_operation(OperationKind::Copy, origin, cx),
            ToolbarAction::MoveTarget => self.selected_operation(OperationKind::Move, origin, cx),
            ToolbarAction::SearchWindow => self.open_search(cx),
            ToolbarAction::Settings => self.open_settings(cx),
            ToolbarAction::Theme => {
                use crate::shared_preferences::skin_editor::theme_policy::ThemePolicy;
                let mode = if self.theme.read(cx).skin == Skin::Dark { Skin::Light } else { Skin::Dark };
                self.preferences.update(cx, |state, cx| state.set_theme_policy(ThemePolicy::Fixed(mode), cx));
            }

        }
        if overflow {
            self.menu = false;
        }
        cx.notify();
    }
    pub(super) fn render_toolbar(&self, compact: bool, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_configured_toolbar(compact, width, window, cx)
    }
    pub(super) fn render_toolbar_overflow(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_configured_overflow(cx)
    }
    pub(super) fn render_toolbar_settings(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_toolbar_customization(width, window, cx)
    }
}
