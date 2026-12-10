use super::control_policy::{PressTarget, RowPointer};
use crate::{Browser, FileDrag, drag_destination, transfer_ui::RemoteFileDrag};
use fm_contracts::{CommandOrigin, DIRECTORY_OPERATION_LIMIT, LocatedFile, RowId, item_interaction::ItemKey};
use gpui::{prelude::*, *};
use std::any::Any;

#[derive(Clone)]
pub(super) struct FolderDrop {
    pub owner: WeakEntity<Browser>,
    pub index: usize,
    pub key: ItemKey,
    pub folder: LocatedFile,
    pub row: RowId,
    pub pointer: RowPointer,
}

impl FolderDrop {
    fn viewport_at(&self, position: Point<Pixels>, cx: &App) -> Option<Bounds<Pixels>> {
        if self.pointer.target(position) != PressTarget::Item {
            return None;
        }
        let owner = self.owner.upgrade()?;
        let browser = owner.read(cx);
        let viewport = browser.directory_marquee.viewport.get()?;
        (browser.interaction_key(self.index) == Some(self.key) && viewport.contains(&position))
            .then_some(viewport)
    }

    fn allows_remote(&self, files: &RemoteFileDrag, cx: &App) -> bool {
        self.owner.upgrade().is_some_and(|owner| {
            owner.read(cx).can_hint_remote_drop(files, &self.folder, cx)
        })
    }

    pub fn highlighted(&self, value: &dyn Any, window: &Window, cx: &App) -> bool {
        if self.viewport_at(window.mouse_position(), cx).is_none() {
            return false;
        }
        if let Some(files) = value.downcast_ref::<FileDrag>() {
            drag_destination::folder_highlight_allowed(files, &self.folder, window.modifiers())
        } else if let Some(files) = value.downcast_ref::<RemoteFileDrag>() {
            self.allows_remote(files, cx)
        } else if let Some(paths) = value.downcast_ref::<ExternalPaths>() {
            (1..=DIRECTORY_OPERATION_LIMIT).contains(&paths.paths().len())
        } else {
            value.is::<ExternalAttachments>()
        }
    }

    pub fn bind(self, row: Stateful<Div>) -> Stateful<Div> {
        let hit = self.clone();
        let local_hint = self.clone();
        let remote_hint = self.clone();
        let local = self.clone();
        let external = self.clone();
        let remote = self.clone();
        row.can_drop(move |_, window, cx| hit.viewport_at(window.mouse_position(), cx).is_some())
            .on_drag_move(move |event: &DragMoveEvent<FileDrag>, window, cx| {
                if let Some(clip) = local_hint.viewport_at(event.event.position, cx) {
                    drag_destination::offer(event, window, cx, &local_hint.folder, 2, event.bounds.intersect(&clip));
                }
            })
            .on_drag_move(move |event: &DragMoveEvent<RemoteFileDrag>, window, cx| {
                if let Some(clip) = remote_hint.viewport_at(event.event.position, cx)
                    && remote_hint.allows_remote(event.drag(cx), cx)
                {
                    drag_destination::offer_remote(event, window, cx, &remote_hint.folder, 2, event.bounds.intersect(&clip));
                }
            })
            .on_drop(move |files: &FileDrag, window, cx| {
                let _ = local.owner.update(cx, |browser, cx| {
                    browser.drop_directory_internal(files, local.folder.path.clone(), Some(local.folder.id),
                        window.modifiers(), CommandOrigin::List, Some(local.row), cx);
                });
            })
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let _ = external.owner.update(cx, |browser, cx| {
                    browser.drop_directory_external(paths, external.folder.path.clone(), Some(external.folder.id),
                        CommandOrigin::List, Some(external.row), cx);
                });
            })
            .on_drop(move |files: &RemoteFileDrag, _, cx| {
                let _ = remote.owner.update(cx, |browser, cx| {
                    browser.remote_drop_into_local(files, remote.folder.clone(), cx);
                });
            })
            .on_drop(move |files: &ExternalAttachments, _, cx| {
                let _ = self.owner.update(cx, |browser, cx| {
                    browser.drop_external_attachments(files, self.folder.clone(), cx);
                });
            })
    }
}
