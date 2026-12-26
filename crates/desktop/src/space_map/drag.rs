//! A drag retains only a weak reference to the inventory. Never substitute
//! the active directory's selection for the item under the pointer.
use super::*;
use crate::{FileDrag, FileDragSource, drag_visuals};
use fm_contracts::LocatedFile;

#[derive(Clone)]
pub(crate) struct Source {
    tree: std::sync::Weak<Tree>,
    id: u32,
    cancel: Cancel,
}
impl Source {
    pub(crate) fn current(&self) -> bool {
        !self.cancel.is_cancelled() && self.tree.upgrade().is_some()
    }

    /// Called by the common drop preflight worker. Never perform I/O on paint.
    pub(crate) fn capture(&self) -> Result<Vec<LocatedFile>, String> {
        let stale = || tr("文件已更改或不可用，请重新扫描").to_owned();
        if self.cancel.is_cancelled() {
            return Err(stale());
        }
        let tree = self.tree.upgrade().ok_or_else(stale)?;
        let file = tree.checked_location(self.id).ok_or_else(stale)?;
        if self.cancel.is_cancelled() {
            return Err(stale());
        }
        Ok(vec![file])
    }
}
impl Analyzer {
    pub(super) fn draggable(&self, piece: Stateful<Div>, node: Option<u32>) -> Stateful<Div> {
        let (Some(tree), Some(id)) = (&self.tree, node) else {
            return piece;
        };
        if id == 0 || self.drag.is_some() {
            return piece;
        }
        let drag = FileDrag {
            preview: Default::default(),
            native_press: Default::default(),
            destination: Default::default(),
            claim: Default::default(),
            count: 1,
            theme: self.theme.clone(),
            icons: vec![drag_visuals::FileIcon {
                name: tree.label(id),
                directory: tree.get(id).folder(),
            }],
            source: FileDragSource::Space(Source {
                tree: Arc::downgrade(tree),
                id,
                cancel: self.cancel.clone(),
            }),
        };
        piece.on_drag(drag, drag_visuals::file_drag_view)
    }
}

#[cfg(test)]
mod tests {
    use super::Source;
    use crate::space_map::{Cancel, Progress, scan};
    use std::{fs, sync::Arc};

    #[test]
    fn drag_requires_a_live_page_and_the_original_item() {
        let root = std::env::temp_dir().join(format!("fm-space-drag-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("item.txt");
        fs::write(&path, b"test").unwrap();
        let cancel = Cancel::default();
        let tree = Arc::new(scan::run(&root, &cancel, &Progress::default()).unwrap());
        let source = Source {
            tree: Arc::downgrade(&tree),
            id: 1,
            cancel: cancel.clone(),
        };
        assert_eq!(source.capture().unwrap()[0].path, path);
        cancel.cancel();
        assert!(source.capture().is_err());
        let next = Source {
            cancel: Cancel::default(),
            ..source
        };
        fs::remove_file(&path).unwrap();
        assert!(next.capture().is_err());
        drop(tree);
        assert!(next.capture().is_err());
        fs::remove_dir(&root).unwrap();
    }
}
