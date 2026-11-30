//! Describe the accepting surface without opening a path during a gesture.
use crate::*;
use fm_platform_windows::native_drag::{DropModifiers, transfer_kind};
use fm_settings::localization::tr;
use std::{cell::RefCell, rc::Rc};

#[derive(Default)]
struct State {
    sources: Vec<LocatedFile>,
    offer: Option<Offer>,
}

#[derive(Clone, Default)]
pub(crate) struct Hint(Rc<RefCell<State>>);

struct Offer {
    window: gpui::WindowId,
    position: Point<Pixels>,
    priority: u8,
    folder: LocatedFile,
}

impl Hint {
    pub(crate) fn capture(&self, sources: Vec<LocatedFile>) {
        let mut state = self.0.borrow_mut();
        state.sources = sources;
        state.offer = None;
    }

    pub(crate) fn label(&self, count: usize, window: &Window) -> Option<String> {
        let state = self.0.borrow();
        let offer = state.offer.as_ref()?;
        if offer.window != window.window_handle().window_id()
            || offer.position != window.mouse_position()
        {
            return None;
        }
        let modifiers = window.modifiers();
        let folder = &offer.folder;
        let message = operation(&state.sources, count, folder, modifiers);
        let name = crate::known_folder_labels::caption(&folder.path);
        Some(tr(message).replace("{folder}", &name))
    }
}

fn operation(
    files: &[LocatedFile],
    count: usize,
    folder: &LocatedFile,
    modifiers: Modifiers,
) -> &'static str {
    if count == 0
        || count > fm_contracts::DIRECTORY_OPERATION_LIMIT
        || modifiers.alt
        || modifiers.control && modifiers.shift
    {
        return "drag.destination.invalid";
    }
    let complete = files.len() == count;
    if complete {
        let target = fm_contracts::path_key(&folder.path);
        if files.iter().any(|file| {
            file.id == folder.id
                || file
                    .path
                    .parent()
                    .is_some_and(|parent| fm_contracts::path_key(parent) == target)
                || folder.path.ancestors().skip(1).any(|parent| {
                    fm_contracts::path_key(parent) == fm_contracts::path_key(&file.path)
                })
        }) {
            return "drag.destination.invalid";
        }
        return match transfer_kind(
            DropModifiers {
                control: modifiers.control,
                shift: modifiers.shift,
                alt: modifiers.alt,
            },
            files,
            folder,
        ) {
            Ok(OperationKind::Move) => "drag.destination.move",
            Ok(OperationKind::Copy) => "drag.destination.copy",
            _ => "drag.destination.invalid",
        };
    }
    if modifiers.control {
        "drag.destination.copy"
    } else if modifiers.shift {
        "drag.destination.move"
    } else {
        "drag.destination.drop"
    }
}

pub(crate) fn offer(
    event: &DragMoveEvent<FileDrag>,
    window: &Window,
    cx: &App,
    folder: &LocatedFile,
    priority: u8,
    bounds: Bounds<Pixels>,
) {
    let position = event.event.position;
    if !bounds.contains(&position) {
        return;
    }
    let drag = event.drag(cx);
    if !drag.claim.valid() {
        return;
    }
    let window = window.window_handle().window_id();
    let mut state = drag.destination.0.borrow_mut();
    if state.offer.as_ref().is_some_and(|old| {
        old.position == position && old.window == window && old.priority > priority
    }) {
        return;
    }
    state.offer = Some(Offer {
        window,
        position,
        priority,
        folder: folder.clone(),
    });
}

impl Browser {
    pub(crate) fn capture_drag_hint(&self, drag: &FileDrag, one: Option<RowId>) {
        let sources = self.tabs[self.active]
            .cache
            .values()
            .filter(|row| row.available && one.map_or(row.selected, |id| row.id == id))
            .take(fm_contracts::DIRECTORY_OPERATION_LIMIT)
            .map(|row| row.entry.file.clone())
            .collect();
        drag.destination.capture(sources);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(volume: u64, object: u64, path: &str) -> LocatedFile {
        LocatedFile {
            id: FileId { volume, object },
            path: path.into(),
        }
    }

    #[test]
    fn preview_matches_normal_volume_and_modifier_transfer_rules() {
        let files = [file(2, 7, r"D:\source\sample.txt")];
        let source = file(2, 2, r"D:\source");
        let local = file(2, 3, r"D:\reports");
        let remote = file(3, 2, r"E:\reports");
        assert_eq!(
            operation(&files, 1, &source, Modifiers::default()),
            "drag.destination.invalid"
        );
        assert_eq!(
            operation(&files, 1, &local, Modifiers::default()),
            "drag.destination.move"
        );
        assert_eq!(
            operation(&files, 1, &remote, Modifiers::default()),
            "drag.destination.copy"
        );
        assert_eq!(
            operation(
                &files,
                1,
                &remote,
                Modifiers {
                    shift: true,
                    ..Default::default()
                }
            ),
            "drag.destination.move"
        );
        assert_eq!(
            operation(
                &files,
                1,
                &local,
                Modifiers {
                    control: true,
                    ..Default::default()
                }
            ),
            "drag.destination.copy"
        );
        assert_eq!(
            operation(&files, 2, &local, Modifiers::default()),
            "drag.destination.drop"
        );
    }
}
