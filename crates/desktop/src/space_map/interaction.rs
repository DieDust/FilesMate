//! Per-tab navigation. A history entry never keeps an old disk inventory alive.
use super::*;
use fm_contracts::item_interaction::{ItemClick, ItemKey, SelectionModifiers};

pub(super) fn move_selection(key: &str, selected: Option<usize>, n: usize, page: usize) -> Option<usize> {
    let last = n.checked_sub(1)?;
    let row = selected.unwrap_or(0).min(last);
    Some(match key {
        "home" => 0,
        "end" => last,
        "up" => row.saturating_sub(1),
        "down" => selected.map_or(0, |_| (row + 1).min(last)),
        "pageup" => row.saturating_sub(page.max(1)),
        "pagedown" => row.saturating_add(page.max(1)).min(last),
        _ => return None,
    })
}

struct Visit {
    path: PathBuf,
    scope: Scope,
    directory: Option<fm_contracts::FileId>,
    tree: std::sync::Weak<Tree>,
}

#[derive(Default)]
pub(super) struct History {
    back: Vec<Visit>,
    forward: Vec<Visit>,
}

impl History {
    fn remember(&mut self, visit: Visit) {
        if self.back.len() == 128 {
            self.back.remove(0);
        }
        self.back.push(visit);
        self.forward.clear();
    }
    fn travel(&mut self, forward: bool, current: Visit) -> Option<Visit> {
        let (from, to) = if forward {
            (&mut self.forward, &mut self.back)
        } else {
            (&mut self.back, &mut self.forward)
        };
        let next = from.pop()?;
        to.push(current);
        Some(next)
    }
}

impl Analyzer {
    pub(crate) fn navigation_enabled(&self, key: &str) -> bool {
        match key {
            "back" => !self.history.back.is_empty(),
            "forward" => !self.history.forward.is_empty(),
            "up" | "parent" => !self.choosing,
            "refresh" => true,
            _ => false,
        }
    }

    fn visit(&self) -> Visit {
        Visit {
            path: self.path.clone(),
            scope: Scope {
                filter: String::new(),
                ..self.scope.clone()
            },
            directory: self.tree.as_ref().map(|t| t.location(self.scope.dir).id),
            tree: self.tree.as_ref().map(Arc::downgrade).unwrap_or_default(),
        }
    }
    pub(super) fn record_visit(&mut self) {
        self.history.remember(self.visit());
    }
    pub(crate) fn travel(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(mut next) = self.history.travel(forward, self.visit()) else {
            return;
        };
        // Row ids only have meaning inside one snapshot. Never apply an old
        // numeric id to a freshly scanned drive, even if its path matches.
        if let Some(tree) = &self.tree
            && next.tree.ptr_eq(&Arc::downgrade(tree))
        {
            next.scope.filter.clone_from(&self.scope.filter);
            next.scope.disk = self.scope.disk;
            self.apply_scope(next.scope, cx);
        } else {
            let resume = next.directory.map(|id| (id, next.scope));
            self.load_target(next.path, resume, cx);
        }
    }
    pub(crate) fn breadcrumb(&mut self, target: &std::path::Path, cx: &mut Context<Self>) -> bool {
        let Some(tree) = &self.tree else { return false };
        let mut id = self.scope.dir;
        let mut path = tree.path(id);
        loop {
            if path == target {
                self.query(
                    Scope {
                        dir: id,
                        mode: Mode::Folders,
                        extension: None,
                        ..self.scope.clone()
                    },
                    cx,
                );
                return true;
            }
            if id == 0 || !path.pop() {
                return false;
            }
            id = tree.parent(id);
        }
    }
    pub(crate) fn filter_focused(&self, w: &Window, cx: &App) -> bool {
        self.filter_input
            .as_ref()
            .is_some_and(|i| i.read(cx).focus.is_focused(w))
    }
    pub(crate) fn up(&mut self, cx: &mut Context<Self>) {
        if let Some(scope) = self.tree.as_ref().and_then(|t| self.scope.up(t)) {
            self.query(scope, cx);
        } else if !self.choosing {
            self.open_picker_hub(cx);
        }
    }
    pub(super) fn query(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.tree.is_some()
            && (self.scope.dir != scope.dir
                || self.scope.extension != scope.extension
                || self.scope.mode != scope.mode)
        {
            self.record_visit();
        }
        self.apply_scope(scope, cx)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn click_item(
        &mut self,
        index: usize,
        nested: Option<u32>,
        hit: Option<&crate::item_interaction::NameHit>,
        origin: Option<[f32; 4]>,
        event: &ClickEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ClickEvent::Mouse(mouse) = event else {
            return;
        };
        let (Some(tree), Some(rows), Some(host)) = (&self.tree, &self.rows, self.owner.upgrade())
        else {
            return;
        };
        if self.drag.is_some() || index >= rows.len() {
            return;
        }
        let node = nested.or_else(|| rows.id(index));
        let folder = node.is_none_or(|n| tree.get(n).folder());
        let mode = host
            .read(cx)
            .preferences
            .read(cx)
            .prefs
            .opening
            .mode(folder);
        let pos = mouse.up.position;
        let m = mouse.up.modifiers;
        let click = ItemClick {
            key: ItemKey {
                ticket: fm_contracts::Ticket {
                    session: 0,
                    lane: fm_contracts::Lane::Query,
                    generation: self.epoch,
                },
                query_generation: self.epoch,
                row: fm_contracts::RowId(index as _),
                file: fm_contracts::FileId {
                    volume: tree.root.id.volume,
                    object: node.map_or(u64::MAX, u64::from),
                },
            },
            mode,
            name_hit: hit.is_some_and(|h| crate::item_interaction::name_contains(h, Some(pos))),
            available: true,
            selected_alone: self.selected == Some(index) && self.nested == nested,
            modifiers: SelectionModifiers {
                control: m.control,
                shift: m.shift,
                alt: m.alt,
                command: m.platform,
            },
            click_count: event.click_count(),
            time_ms: self.click_clock.elapsed().as_millis() as u64,
            position: [pos.x.into(), pos.y.into()],
        };
        let open = self
            .clicks
            .click(
                click,
                crate::item_interaction::click_timing(w.scale_factor()),
            )
            .open;
        w.focus(&self.focus);
        self.notice = None;
        self.selected = Some(index);
        self.nested = nested;
        if open {
            if folder && let Some(rect) = origin {
                self.motion.borrow_mut().set_pending_origin(rect);
            }
            self.activate(index, cx);
        } else {
            // Moving a row after the first click would put another item under the second.
            if origin.is_some() {
                self.scroll.scroll_to_item(index, ScrollStrategy::Center);
            }
            cx.notify();
        }
    }
    pub(super) fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(tree), Some(rows)) = (&self.tree, &self.rows) else {
            return;
        };
        if index >= rows.len() {
            return;
        }
        if let Some(kind) = rows.kind(index) {
            self.query(
                Scope {
                    extension: Some(kind.into()),
                    ..self.scope.clone()
                },
                cx,
            );
        } else if let Some(id) = self.nested.or_else(|| rows.id(index)) {
            if tree.get(id).folder() {
                self.query(
                    Scope {
                        dir: id,
                        ..self.scope.clone()
                    },
                    cx,
                );
            } else {
                self.invoke_file_action(id, FileAction::Open, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Scope, Visit};
    #[test]
    fn list_keyboard_navigation_handles_empty_pages_and_bounds() {
        use super::move_selection as next;
        assert_eq!(next("end", None, 0, 11), None);
        assert_eq!(next("down", None, 400, 11), Some(0));
        assert_eq!(next("end", None, 400, 11), Some(399));
        assert_eq!(next("home", Some(19), 400, 11), Some(0));
        assert_eq!(next("pagedown", Some(396), 400, 11), Some(399));
        assert_eq!(next("pageup", Some(396), 400, 11), Some(385));
        assert_eq!(next("pageup", Some(4), 400, 11), Some(0));
        assert_eq!(next("pagedown", Some(10), 400, 0), Some(11));
        assert_eq!(next("down", Some(900), 1, 0), Some(0));
    }
    fn visit(path: &str, dir: u32) -> Visit {
        Visit {
            path: path.into(),
            scope: Scope {
                dir,
                ..Scope::root(false)
            },
            directory: None,
            tree: Default::default(),
        }
    }
    #[test]
    fn history_distinguishes_parent_from_last_visit_and_clears_a_branch() {
        let mut h = History::default();
        h.remember(visit("", 0));
        h.remember(visit("C:/", 0));
        h.remember(visit("C:/", 17));
        let back = h.travel(false, visit("C:/", 3)).unwrap();
        assert_eq!(back.scope.dir, 17);
        let forward = h.travel(true, back).unwrap();
        assert_eq!(forward.scope.dir, 3);
        let previous = h.travel(false, forward).unwrap();
        h.remember(previous);
        assert!(h.travel(true, visit("D:/", 0)).is_none());
        assert_eq!(h.travel(false, visit("D:/", 0)).unwrap().scope.dir, 17);
        assert_eq!(h.travel(false, visit("C:/", 17)).unwrap().scope.dir, 0);
        assert!(
            h.travel(false, visit("C:/", 0))
                .unwrap()
                .path
                .as_os_str()
                .is_empty()
        );
        assert!(h.travel(false, visit("", 0)).is_none());
    }
}
