//! The selection card owns keyboard input above its originating file list.
//! File actions are captured at the Browser root, including direct dispatches;
//! text editing uses Input's own key handlers and is not captured here.
use crate::{CopyFiles, CopyPathSelected, CopyTarget, CutFiles, MoveTarget, NewFolder,
    OpenSelected, OpenWithSelected, PasteFiles, PropertiesSelected, RecycleFiles,
    RedoFiles, Refresh, RenameFile, RevealSelected, UndoFiles};
use gpui::{prelude::*, Div, KeyBinding};

pub(crate) fn root_context(selection_card: bool) -> &'static str {
    if selection_card { "Browser TagSelectionCard" } else { "Browser" }
}

const FILE_KEYS: &str = "Browser && !TextInput && !TagSelectionCard";
const FILE_REFRESH: &str = "Browser && !TagSelectionCard";

/// The actual file keymap installed by the desktop, shared with route tests.
pub(crate) fn file_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("alt-enter", PropertiesSelected, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-alt-o", OpenWithSelected, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-alt-e", RevealSelected, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-alt-c", CopyPathSelected, Some(FILE_KEYS)),
        KeyBinding::new("f5", Refresh, Some(FILE_REFRESH)),
        KeyBinding::new("ctrl-shift-c", CopyTarget, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-shift-m", MoveTarget, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-c", CopyFiles, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-x", CutFiles, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-v", PasteFiles, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-insert", CopyFiles, Some(FILE_KEYS)),
        KeyBinding::new("shift-insert", PasteFiles, Some(FILE_KEYS)),
        KeyBinding::new("f2", RenameFile, Some(FILE_KEYS)),
        KeyBinding::new("delete", RecycleFiles, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-shift-n", NewFolder, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-z", UndoFiles, Some(FILE_KEYS)),
        KeyBinding::new("ctrl-y", RedoFiles, Some(FILE_KEYS)),
    ]
}

/// Capture precedes descendant handlers and the root's file handlers. Keep
/// navigation, card controls, CancelTask, and Input's editing events intact.
pub(crate) fn isolate_file_actions(root: Div) -> Div {
    root.capture_action(|_: &CopyTarget, _, cx| cx.stop_propagation())
        .capture_action(|_: &MoveTarget, _, cx| cx.stop_propagation())
        .capture_action(|_: &NewFolder, _, cx| cx.stop_propagation())
        .capture_action(|_: &UndoFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &RedoFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &CopyFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &CutFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &PasteFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &RecycleFiles, _, cx| cx.stop_propagation())
        .capture_action(|_: &RenameFile, _, cx| cx.stop_propagation())
        .capture_action(|_: &OpenSelected, _, cx| cx.stop_propagation())
        .capture_action(|_: &OpenWithSelected, _, cx| cx.stop_propagation())
        .capture_action(|_: &RevealSelected, _, cx| cx.stop_propagation())
        .capture_action(|_: &PropertiesSelected, _, cx| cx.stop_propagation())
        .capture_action(|_: &CopyPathSelected, _, cx| cx.stop_propagation())
        .capture_action(|_: &Refresh, _, cx| cx.stop_propagation())
}
