//! Collection selection/capture commands. No file mutation, GUI, registry or process actions.
use fm_contracts::LocatedFile;
pub use fm_settings::collection::{Change, Collection, Command, Item};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default)]
pub struct Modifiers {
    pub control: bool,
    pub shift: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub selected: BTreeSet<u64>,
    pub primary: Option<u64>,
    pub anchor: Option<u64>,
}
#[derive(Clone, Copy, Debug)]
pub enum Key {
    Up,
    Down,
    Home,
    End,
    Space,
    SelectAll,
    Invert,
    Escape,
}
#[derive(Clone, Debug)]
pub struct Captured {
    pub revision: u64,
    pub ids: Vec<u64>,
    pub files: Vec<LocatedFile>,
}
pub struct Marquee {
    token: u64,
    revision: u64,
    order: Vec<u64>,
    base: Selection,
    modifiers: Modifiers,
}
pub struct Controller {
    collection: Collection,
    selection: Selection,
    next_gesture: u64,
    marquee: Option<u64>,
}
impl Controller {
    pub fn new(collection: Collection) -> Result<Self, String> {
        collection.validate()?;
        Ok(Self {
            collection,
            selection: Selection::default(),
            next_gesture: 0,
            marquee: None,
        })
    }
    pub fn persisted(&self) -> &Collection {
        &self.collection
    }
    pub fn selection(&self) -> &Selection {
        &self.selection
    }
    pub fn synchronize(&mut self, latest: &Collection) -> Result<(), String> {
        latest.validate()?;
        if latest.revision < self.collection.revision
            || (latest.revision == self.collection.revision && latest != &self.collection)
        {
            return Err("Collection revision moved backwards or collided".into());
        }
        if latest != &self.collection {
            self.collection = latest.clone();
            self.marquee = None;
            self.retain_live();
        }
        Ok(())
    }
    fn retain_live(&mut self) {
        let live = self
            .collection
            .items
            .iter()
            .map(|item| item.id)
            .collect::<BTreeSet<_>>();
        self.selection.selected.retain(|id| live.contains(id));
        self.selection.primary = self.selection.primary.filter(|id| live.contains(id));
        self.selection.anchor = self.selection.anchor.filter(|id| live.contains(id));
    }
    fn check(&self, revision: u64, order: &[u64]) -> Result<(), String> {
        if self.collection.revision != revision {
            return Err("Collection view changed; refresh before acting".into());
        }
        for (index, id) in order.iter().enumerate() {
            if order[..index].contains(id)
                || self.collection.items.iter().all(|item| item.id != *id)
            {
                return Err(
                    "Collection displayed order contains a closed/duplicate identity".into(),
                );
            }
        }
        Ok(())
    }
    /// Reference changes only. The shared preferences writer owns persistence.
    pub fn command(&mut self, revision: u64, command: Command) -> Result<Change, String> {
        let change = self.collection.command(revision, command)?;
        self.marquee = None;
        self.retain_live();
        Ok(change)
    }
    pub fn click(
        &mut self,
        revision: u64,
        order: &[u64],
        id: u64,
        modifiers: Modifiers,
    ) -> Result<(), String> {
        self.check(revision, order)?;
        if !order.contains(&id) {
            return Err("Collection target is outside displayed results".into());
        }
        self.marquee = None;
        let mut next = self.selection.clone();
        next.selected.retain(|selected| order.contains(selected));
        next.primary = next.primary.filter(|primary| order.contains(primary));
        next.anchor = next.anchor.filter(|anchor| order.contains(anchor));
        select(&mut next, order, id, modifiers);
        self.selection = next;
        Ok(())
    }
    pub fn key(
        &mut self,
        revision: u64,
        order: &[u64],
        key: Key,
        modifiers: Modifiers,
    ) -> Result<(), String> {
        self.check(revision, order)?;
        self.marquee = None;
        if order.is_empty() {
            self.selection = Selection::default();
            return Ok(());
        }
        let mut next = self.selection.clone();
        next.selected.retain(|selected| order.contains(selected));
        next.primary = next.primary.filter(|primary| order.contains(primary));
        next.anchor = next.anchor.filter(|anchor| order.contains(anchor));
        let current = next
            .primary
            .and_then(|id| order.iter().position(|value| *value == id));
        let target = match key {
            Key::Home => Some(order[0]),
            Key::End => order.last().copied(),
            Key::Up => Some(order[current.map_or(0, |index| index.saturating_sub(1))]),
            Key::Down => Some(order[current.map_or(0, |index| (index + 1).min(order.len() - 1))]),
            Key::Space => Some(next.primary.unwrap_or(order[0])),
            Key::SelectAll => {
                next.selected = order.iter().copied().collect();
                next.primary = Some(next.primary.unwrap_or(order[0]));
                next.anchor = Some(order[0]);
                None
            }
            Key::Invert => {
                next.selected = order
                    .iter()
                    .filter(|id| !next.selected.contains(id))
                    .copied()
                    .collect();
                next.primary = order.iter().find(|id| next.selected.contains(id)).copied();
                next.anchor = next.primary;
                None
            }
            Key::Escape => {
                next.selected.clear();
                next.anchor = None;
                None
            }
        };
        if let Some(id) = target {
            if modifiers.control && !modifiers.shift && !matches!(key, Key::Space) {
                next.primary = Some(id);
            } else {
                select(&mut next, order, id, modifiers);
            }
        }
        self.selection = next;
        Ok(())
    }
    /// Order is the complete filtered list, not only the rows currently inside the viewport.
    pub fn begin_marquee(
        &mut self,
        revision: u64,
        order: &[u64],
        modifiers: Modifiers,
    ) -> Result<Marquee, String> {
        self.check(revision, order)?;
        let token = self
            .next_gesture
            .checked_add(1)
            .ok_or("Collection gesture identities exhausted")?;
        self.next_gesture = token;
        self.marquee = Some(token);
        let mut base = self.selection.clone();
        base.selected.retain(|id| order.contains(id));
        base.primary = base.primary.filter(|id| order.contains(id));
        base.anchor = base.anchor.filter(|id| order.contains(id));
        Ok(Marquee {
            token,
            revision,
            order: order.to_vec(),
            base,
            modifiers,
        })
    }
    pub fn update_marquee(&mut self, gesture: &Marquee, hits: &[u64]) -> Result<(), String> {
        self.check(gesture.revision, &gesture.order)?;
        if self.marquee != Some(gesture.token) || hits.iter().any(|id| !gesture.order.contains(id))
        {
            return Err("Collection marquee changed or contains an unavailable target".into());
        }
        // Rebase each mouse update on the original selection, so Ctrl hits never toggle twice.
        let mut next = gesture.base.clone();
        let hits = hits.iter().copied().collect::<BTreeSet<_>>();
        if !gesture.modifiers.control && !gesture.modifiers.shift {
            next.selected = hits.clone();
        } else if gesture.modifiers.control && !gesture.modifiers.shift {
            for id in &hits {
                if !next.selected.remove(id) {
                    next.selected.insert(*id);
                }
            }
        } else {
            next.selected.extend(&hits);
        }
        next.primary = gesture
            .order
            .iter()
            .rev()
            .find(|id| hits.contains(id))
            .copied()
            .or(next.primary);
        next.anchor = gesture
            .order
            .iter()
            .find(|id| hits.contains(id))
            .copied()
            .or(next.anchor);
        self.selection = next;
        Ok(())
    }
    pub fn end_marquee(&mut self, gesture: &Marquee) {
        if self.marquee == Some(gesture.token) {
            self.marquee = None;
        }
    }
    fn available_selection(&self) -> impl Iterator<Item = &Item> {
        self.collection.items.iter().filter(|item| {
            item.unavailable.is_none() && self.selection.selected.contains(&item.id)
        })
    }
    pub fn has_available_selection(&self) -> bool {
        self.available_selection().next().is_some()
    }
    pub fn capture(&self, revision: u64) -> Result<Captured, String> {
        if self.collection.revision != revision {
            return Err("Collection selection changed revision".into());
        }
        if self.selection.selected.is_empty() {
            return Err("Collection selection is empty".into());
        }
        // Keep unavailable references selectable for removal, but leave them
        // out of file operations on the remaining selection.
        let (ids, files): (Vec<_>, Vec<_>) = self.available_selection()
            .map(|item| (item.id, item.file.clone())).unzip();
        if ids.is_empty() {
            return Err("Collection selection contains unavailable references".into());
        }
        Ok(Captured { revision, ids, files })
    }
    /// Dragging a selected row captures the available selection; an unselected
    /// row captures only itself. Press/drag preserves the selection and range anchor.
    pub fn capture_row(&self, revision:u64, id:u64)->Result<Captured,String> {
        if self.collection.revision!=revision {return Err("Collection changed before drag".into());}
        let item=self.collection.items.iter().find(|item|item.id==id)
            .ok_or("Collection drag row is missing")?;
        if item.unavailable.is_some(){return Err("Collection drag row is unavailable".into());}
        if self.selection.selected.contains(&id){return self.capture(revision);}
        Ok(Captured{revision,ids:vec![id],files:vec![item.file.clone()]})
    }
    /// Initial read-only eligibility check; the destination command must still acquire its own leases.
    pub fn verify_capture(&self, captured: &Captured) -> Result<(), String> {
        if self.collection.revision != captured.revision
            || captured.ids.len() != captured.files.len()
            || captured.ids.is_empty()
        {
            return Err("Collection capture changed revision or shape".into());
        }
        for (index, (id, file)) in captured.ids.iter().zip(&captured.files).enumerate() {
            if captured.ids[..index].contains(id)
                || self
                    .collection
                    .items
                    .iter()
                    .all(|item| item.id != *id || item.file != *file || item.unavailable.is_some())
            {
                return Err("Collection captured reference changed".into());
            }
            fm_platform_windows::verify(file).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}
fn select(selection: &mut Selection, order: &[u64], id: u64, modifiers: Modifiers) {
    if modifiers.shift {
        let anchor = selection
            .anchor
            .or(selection.primary)
            .filter(|anchor| order.contains(anchor))
            .unwrap_or(id);
        let a = order.iter().position(|value| *value == anchor).unwrap();
        let b = order.iter().position(|value| *value == id).unwrap();
        if !modifiers.control {
            selection.selected.clear();
        }
        selection.selected.extend(&order[a.min(b)..=a.max(b)]);
        selection.anchor = Some(anchor);
    } else {
        if modifiers.control {
            if !selection.selected.remove(&id) {
                selection.selected.insert(id);
            }
        } else {
            selection.selected = [id].into_iter().collect();
        }
        selection.anchor = Some(id);
    }
    selection.primary = Some(id);
}

#[cfg(test)]
#[path = "collection_tests.rs"]
mod tests;
