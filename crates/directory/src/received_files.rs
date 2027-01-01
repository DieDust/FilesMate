//! A receive can publish many files between two actor ticks. Keep only their
//! parent directories, outside the bounded UI command and native watch queues.
use super::{Catalog, Panel};
use fm_contracts::{RowId, path_key};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
pub(super) struct Pending {
    ready: AtomicBool,
    dirs: Mutex<HashSet<PathBuf>>,
}

const LIMIT: usize = 128;

impl Pending {
    pub(super) fn push(&self, root: &Path, file: &Path) -> bool {
        let Some(parent) = file.parent().filter(|p| p.starts_with(root)) else {
            return false;
        };
        let mut dirs = self.dirs.lock().unwrap_or_else(|e| e.into_inner());
        // An upload may have created intermediate directories along the way.
        for dir in parent.ancestors() {
            if dirs.len() > LIMIT {
                break;
            }
            if !dirs.contains(dir) {
                dirs.insert(dir.to_owned());
            }
            if dir == root {
                break;
            }
        }
        !self.ready.swap(true, Ordering::Release)
    }

    /// Merge with native events before debouncing. On overflow request one
    /// catch-up pass over open panels instead of dropping the last arrival.
    pub(super) fn merge(
        &self,
        catalog: &Catalog,
        panels: &mut HashMap<u64, Panel>,
        changed: &mut HashSet<RowId>,
    ) -> bool {
        if !self.ready.load(Ordering::Acquire) {
            return false;
        }
        let dirs = {
            let mut pending = self.dirs.lock().unwrap_or_else(|e| e.into_inner());
            self.ready.store(false, Ordering::Release);
            std::mem::take(&mut *pending)
        };
        if panels.is_empty() {
            return false;
        }
        let overflow = dirs.len() > LIMIT;
        let keys: HashSet<_> = dirs.iter().map(|dir| path_key(dir)).collect();
        let clock = catalog.folder_size_clock();
        for panel in panels.values_mut() {
            // The picker, the transfer service and a tab can spell the same
            // Windows path differently (drive case, separators or long paths).
            let root = path_key(&panel.path);
            let direct = keys.contains(&root);
            if direct {
                changed.insert(panel.root);
            }
            if overflow || direct || keys.iter().any(|key| super::key_below(&root, key)) {
                clock.changed(panel.root.0);
                panel.dirty = true;
            }
        }
        if !overflow && panels.values().any(super::recursive_watch) {
            for dir in dirs {
                if let Ok(ids) = catalog.directories_at(&dir) {
                    changed.extend(ids);
                }
            }
        }
        overflow
    }
}

#[test]
fn pending_deduplicates_directories_and_bounds_bursts() {
    let pending = Pending::default();
    let root = Path::new("inbox");
    assert!(!pending.push(root, Path::new("inbox-other/file.txt")));
    assert!(pending.push(root, Path::new("inbox/new/deep/a.txt")));
    for _ in 0..512 {
        assert!(!pending.push(root, Path::new("inbox/new/deep/b.txt")));
    }
    assert_eq!(pending.dirs.lock().unwrap().len(), 3);
    for i in 0..2 * LIMIT {
        assert!(!pending.push(root, &root.join(format!("{i}/file.txt"))));
    }
    assert_eq!(pending.dirs.lock().unwrap().len(), LIMIT + 1);
}
