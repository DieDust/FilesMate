//! Shell menu rendering uses Browser's existing theme, stable controls and capture path.
//! No runtime, settings store, clipboard access or filesystem work belongs in this module.
pub(crate) mod context_menu;
pub(crate) mod native_host;
use crate::Browser;
use fm_contracts::{CommandOrigin, SystemCommand};
use gpui::{AnyElement, Context};

pub const EXISTING_COMMANDS: [(&str, SystemCommand); 5] = [
    ("system-open", SystemCommand::Open),
    ("system-open-with", SystemCommand::OpenWith),
    ("system-reveal", SystemCommand::Reveal),
    ("system-properties", SystemCommand::Properties),
    ("system-copy-path", SystemCommand::CopyPath),
];

/// Integrator extends the command list using the shared contract variants.
/// Reusing button() preserves theme, keyboard invocation, focus and accessibility dispatch.
impl Browser {
    pub(super) fn render_shell_commands(
        &self,
        commands: &[(&'static str, SystemCommand)],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        commands
            .iter()
            .map(|&(id, command)| {
                self.button(
                    id,
                    fm_settings::localization::tr(command.label()),
                    move |browser, cx| {
                        browser.system_command(command, CommandOrigin::Menu, None, cx);
                    },
                    cx,
                )
            })
            .collect()
    }
}

/// Existing IDs 90-94 stay untouched. Integrator adds these to Browser::button
/// and routes the same IDs through semantic/accessibility command capture.
pub fn semantic_id(id: &str) -> Option<u64> {
    match id {
        "system-explorer" => Some(95),
        "system-terminal" => Some(96),
        "system-share" => Some(97),
        _ => None,
    }
}
