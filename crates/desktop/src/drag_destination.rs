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
    target: StoredTarget,
}

enum Target<'a> { Breadcrumb(&'a std::path::Path), Folder(&'a LocatedFile), CopyTo(&'a LocatedFile), Recycle, Transfer(String) }
enum StoredTarget { Breadcrumb(PathBuf), Folder(LocatedFile), CopyTo(LocatedFile), Recycle, Transfer(String) }

const INVALID: &str = "drag.destination.invalid";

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
        Self::target_label(&state, &offer.target, count, window.modifiers())
    }

    fn target_label(state: &State, target: &StoredTarget, count: usize, modifiers: Modifiers) -> Option<String> {
        let folder_label = |message, folder: &LocatedFile| {
            tr(message).replace("{folder}", &crate::known_folder_labels::caption(&folder.path))
        };
        match target {
            StoredTarget::Breadcrumb(path) => {
                let message = breadcrumb_operation(&state.sources, count, path, modifiers);
                Some(tr(message).replace("{folder}", &crate::known_folder_labels::caption(path)))
            }
            StoredTarget::Folder(folder) => {
                let message = operation(&state.sources, count, folder, modifiers);
                Some(folder_label(message, folder))
            }
            StoredTarget::CopyTo(folder) => (count > 0).then(|| folder_label("drag.destination.copy", folder)),
            StoredTarget::Recycle => Some(tr(if recycle_allowed(modifiers) && count > 0 {
                "移到回收站"
            } else { INVALID }).to_owned()),
            StoredTarget::Transfer(label) => (count > 0).then(|| label.clone()),
        }
    }
}

// An ancestor can be above a mounted volume. Its path is known now but its
// identity is checked only on drop, so do not guess a volume or open it on hover.
fn breadcrumb_operation(files: &[LocatedFile], count: usize, folder: &std::path::Path, m: Modifiers) -> &'static str {
    if !(1..=fm_contracts::DIRECTORY_OPERATION_LIMIT).contains(&count) || m.alt || (m.control && m.shift)
        || files.iter().any(|f| folder.starts_with(&f.path) || (!m.control && f.path.parent() == Some(folder)))
    {
        INVALID
    } else if m.control {
        "drag.destination.copy"
    } else if m.shift {
        "drag.destination.move"
    } else {
        "drag.destination.drop"
    }
}

pub(crate) fn bind_breadcrumb(
    face: Stateful<Div>, path: PathBuf, theme: &ThemeSnapshot, cx: &Context<Browser>,
) -> Stateful<Div> {
    let highlight = ui_style::role_surface(theme, ui_style::SurfaceRole::FileSelected);
    let hint = path.clone();
    let hover = path.clone();
    let local = path.clone();
    face.drag_over::<FileDrag>(move |style, drag, window, _| {
            if drag.claim.valid() && breadcrumb_operation(&drag.destination.0.borrow().sources,
                drag.count, &hover, window.modifiers()) != INVALID {
                style.bg(highlight)
            } else { style }
        })
        .drag_over::<ExternalPaths>(move |style, files, _, _| {
            if (1..=fm_contracts::DIRECTORY_OPERATION_LIMIT).contains(&files.paths().len()) {
                style.bg(highlight)
            } else { style }
        })
        .on_drag_move(move |event: &DragMoveEvent<FileDrag>, window, cx| {
            offer_target(event, window, cx, Target::Breadcrumb(&hint), 2, event.bounds);
        })
        .on_drop(cx.listener(move |host, files: &FileDrag, window, cx| {
            cx.stop_propagation();
            host.drop_files_checked(files, local.clone(), None, window.modifiers(), CommandOrigin::Toolbar, cx);
        }))
        .on_drop(cx.listener(move |host, files: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            host.external_checked(files, path.clone(), None, CommandOrigin::Toolbar, cx);
        }))
}

pub(crate) fn folder_highlight_allowed(drag: &FileDrag, folder: &LocatedFile, modifiers: Modifiers) -> bool {
    drag.claim.valid() && operation(&drag.destination.0.borrow().sources, drag.count, folder, modifiers) != INVALID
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
        return INVALID;
    }
    if !files.is_empty() {
        let target = fm_contracts::path_key(&folder.path);
        let ancestors: Vec<_> = folder.path.ancestors().skip(1).map(fm_contracts::path_key).collect();
        if files.iter().any(|file| {
            file.id == folder.id
                || (!modifiers.control && file
                    .path
                    .parent()
                    .is_some_and(|parent| fm_contracts::path_key(parent) == target))
                || ancestors.contains(&fm_contracts::path_key(&file.path))
        }) {
            return INVALID;
        }
    }
    if files.len() == count {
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
            _ => INVALID,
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
    offer_target(event, window, cx, Target::Folder(folder), priority, bounds);
}
pub(crate) fn recycle_allowed(modifiers: Modifiers) -> bool {
    !modifiers.control && !modifiers.alt && !modifiers.platform
}
pub(crate) fn offer_recycle(event: &DragMoveEvent<FileDrag>, window: &Window, cx: &App,
    priority: u8, bounds: Bounds<Pixels>) {
    offer_target(event, window, cx, Target::Recycle, priority, bounds);
}
pub(crate) fn offer_transfer(
    event: &DragMoveEvent<FileDrag>,
    window: &Window,
    cx: &App,
    label: String,
    priority: u8,
    bounds: Bounds<Pixels>,
) {
    offer_target(event, window, cx, Target::Transfer(label), priority, bounds);
}
pub(crate) fn offer_remote(
    event: &DragMoveEvent<crate::transfer_ui::RemoteFileDrag>,
    window: &Window,
    cx: &App,
    folder: &LocatedFile,
    priority: u8,
    bounds: Bounds<Pixels>,
) {
    set_offer(&event.drag(cx).destination, window, event.event.position, Target::CopyTo(folder), priority, bounds);
}

fn offer_target(event: &DragMoveEvent<FileDrag>, window: &Window, cx: &App, target: Target<'_>,
    priority: u8, bounds: Bounds<Pixels>) {
    let drag = event.drag(cx);
    if drag.claim.valid() {
        set_offer(&drag.destination, window, event.event.position, target, priority, bounds);
    }
}

fn set_offer(hint: &Hint, window: &Window, position: Point<Pixels>, target: Target<'_>,
    priority: u8, bounds: Bounds<Pixels>) {
    if !bounds.contains(&position) {
        return;
    }
    let window = window.window_handle().window_id();
    let mut state = hint.0.borrow_mut();
    if state.offer.as_ref().is_some_and(|old| {
        old.position == position && old.window == window && old.priority > priority
    }) {
        return;
    }
    state.offer = Some(Offer {
        window,
        position,
        priority,
        target: match target {
            Target::Breadcrumb(path) => StoredTarget::Breadcrumb(path.to_path_buf()),
            Target::Folder(folder) => StoredTarget::Folder(folder.clone()),
            Target::CopyTo(folder) => StoredTarget::CopyTo(folder.clone()),
            Target::Recycle => StoredTarget::Recycle,
            Target::Transfer(label) => StoredTarget::Transfer(label),
        },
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
    fn breadcrumb_accepts_parents_without_guessing_volume_or_allowing_circular_drops() {
        let files = [file(2, 7, r"D:\one\two\a.md"), file(2, 8, r"D:\one\two\folder")];
        let preview = |path: &str, m| breadcrumb_operation(&files, files.len(), std::path::Path::new(path), m);
        assert_eq!(preview(r"D:\one", Modifiers::default()), "drag.destination.drop");
        assert_eq!(preview(r"D:\", Modifiers {control:true, ..Default::default()}), "drag.destination.copy");
        assert_eq!(preview(r"D:\one", Modifiers {shift:true, ..Default::default()}), "drag.destination.move");
        assert_eq!(preview(r"D:\one", Modifiers {alt:true, ..Default::default()}), INVALID);
        assert_eq!(preview(r"D:\one\two", Modifiers::default()), INVALID);
        let copy = Modifiers { control: true, ..Default::default() };
        assert_eq!(preview(r"D:\one\two", copy), "drag.destination.copy");
        assert_eq!(preview(r"D:\one\two\folder\child", copy), INVALID);
        assert_eq!(preview(r"D:\one\two\folder\child", Modifiers::default()), INVALID);
    }

    #[test]
    fn preview_matches_normal_volume_and_modifier_transfer_rules() {
        let files = [file(2, 7, r"D:\source\sample.txt")];
        let source = file(2, 2, r"D:\source");
        assert_eq!(operation(&files, 1, &source, Modifiers { control: true, ..Default::default() }), "drag.destination.copy");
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

    #[test]
    fn remote_preview_shows_copy_even_with_move_modifier() {
        let folder = file(2, 3, r"D:\reports");
        let label = Hint::target_label(
            &State::default(), &StoredTarget::CopyTo(folder.clone()), 2,
            Modifiers { shift: true, ..Default::default() },
        );
        assert_eq!(label, Some(tr("drag.destination.copy").replace(
            "{folder}", &crate::known_folder_labels::caption(&folder.path),
        )));
    }

    #[test]
    fn previews_reject_known_invalid_folder_drops_even_with_offscreen_sources() {
        let parent = file(2, 2, r"D:\source");
        let descendant = file(2, 3, r"D:\source\project");
        let elsewhere = file(3, 4, r"E:\projects");
        assert_eq!(operation(std::slice::from_ref(&parent), 3, &parent, Modifiers::default()), INVALID);
        assert_eq!(operation(std::slice::from_ref(&parent), 3, &descendant, Modifiers::default()), INVALID);
        assert_eq!(operation(&[], 0, &elsewhere, Modifiers::default()), INVALID);
        assert_eq!(operation(&[], 2, &elsewhere, Modifiers { alt: true, ..Default::default() }), INVALID);
        assert_eq!(operation(&[], 2, &elsewhere, Modifiers::default()), "drag.destination.drop");
    }
}
