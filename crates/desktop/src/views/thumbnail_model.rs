//! Bounded presentation leases. No discovery, decode, IO, actor projection or timers.
use fm_contracts::{Cancel, DIRECTORY_PAGE, DIRECTORY_UI_PAGES, Entry, RowId, Ticket};
use std::collections::{BTreeMap, BTreeSet};
use fm_application::view_thumbnails::{FolderFileTypes, FolderOccupancy};

pub const MAX_ROWS: usize = DIRECTORY_PAGE * DIRECTORY_UI_PAGES;
pub const MAX_IMAGES_PER_FOLDER: usize = 3;
// Soft target for speculative work. The user can see more than this on a
// dense or high-DPI screen. Leases for the actual viewport expire on scroll.
const CACHE_TARGET_BYTES: usize = 12 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 1_000_000;
// Original plus at most one presentation crop, including retired leases.
pub const MAX_RETAINED_IMAGE_BYTES: usize = 2 * MAX_IMAGE_BYTES;
pub const MAX_PHYSICAL_EDGE: u32 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    pub ticket: Ticket,
    pub revision: u64,
    pub query_generation: u64,
}
impl Scope {
    /// Reordering a projection does not change a file's decoded pixels. Reuse
    /// still requires the exact current row and version at its visible index.
    pub fn same_directory(self, other: Self) -> bool {
        self.ticket == other.ticket && self.query_generation == other.query_generation
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub owner: u64,
    pub source_epoch: u64,
    pub sequence: u64,
    pub scope: Scope,
    pub index: usize,
    pub row: RowId,
    pub physical_edge: u32,
}
#[derive(Clone)]
pub struct Request {
    pub token: Token,
    pub entry: Entry,
    pub cancel: Cancel,
}
impl Request {
    pub fn limit(&self) -> usize {
        if self.entry.is_dir {
            MAX_IMAGES_PER_FOLDER
        } else {
            1
        }
    }
}
#[derive(Default)]
pub struct Demand {
    pub start: Vec<Request>,
    pub cancel: Vec<Token>,
    pub prioritize: Vec<Token>,
}
impl Demand {
    pub fn is_empty(&self) -> bool {
        self.start.is_empty() && self.cancel.is_empty() && self.prioritize.is_empty()
    }
}
/// A cache gap may retain an already-bound lease only within the identical scope.
pub struct Visible {
    pub index: usize,
    pub row: Option<RowId>,
    pub entry: Option<Entry>,
    pub physical_edge: u32,
    /// A compact icon can retain a cover it has already requested.
    pub allow_start: bool,
}
#[derive(Clone)]
pub enum Slot<I> {
    Pending,
    Ready { image: I, bytes: usize },
    Failed,
}
#[derive(Clone)]
pub struct Snapshot<I> {
    pub occupancy: FolderOccupancy,
    pub file_types: FolderFileTypes,
    pub reserved: usize,
    pub failed_media: usize,
    pub folder_poster: Option<I>,
    pub slots: [Slot<I>; MAX_IMAGES_PER_FOLDER],
}
struct Cell<I> {
    request: Request,
    // A resize can keep displaying slot 0 while its new request is pending.
    resizing: bool,
    manifest: Option<Vec<Entry>>,
    occupancy: FolderOccupancy,
    file_types: FolderFileTypes,
    folder_poster: Option<(I, usize)>,
    slots: [Slot<I>; MAX_IMAGES_PER_FOLDER],
}
pub struct Model<I> {
    owner: u64,
    source_epoch: u64,
    sequence: u64,
    scope: Option<Scope>,
    visible_tokens: Vec<Token>,
    ready_during_scroll: Option<BTreeSet<u64>>,
    cells: BTreeMap<usize, Cell<I>>,
    bytes: usize,
    cache_target: usize,
    retired: Vec<(I, usize)>,
}
fn same_content(a: &Entry, b: &Entry) -> bool {
    a.file == b.file
        && a.size == b.size
        && a.modified_ms == b.modified_ms
        && a.is_dir == b.is_dir
        && a.is_link == b.is_link
}
impl<I> Model<I> {
    pub fn new(owner: u64) -> Self {
        Self::with_epoch(owner, 0)
    }
    pub fn with_epoch(owner: u64, source_epoch: u64) -> Self {
        Self {
            owner,
            source_epoch,
            sequence: 0,
            scope: None,
            visible_tokens: Vec::new(),
            ready_during_scroll: None,
            cells: BTreeMap::new(),
            bytes: 0,
            cache_target: CACHE_TARGET_BYTES,
            retired: vec![],
        }
    }
    pub fn bytes(&self) -> usize {
        self.bytes
    }
    pub fn rows(&self) -> usize {
        self.cells.len()
    }
    fn remove(&mut self, index: usize, demand: &mut Demand) {
        if let Some(cell) = self.cells.remove(&index) {
            cell.request.cancel.cancel();
            demand.cancel.push(cell.request.token);
            if let Some(poster) = cell.folder_poster { self.retired.push(poster); }
            for slot in cell.slots {
                if let Slot::Ready { image, bytes } = slot {
                    self.retired.push((image, bytes));
                }
            }
        }
    }
    pub fn start_scrolling(&mut self) {
        self.ready_during_scroll = Some(self.cells.values().filter_map(|cell| {
            let reserved = cell.manifest.as_ref().map_or(0, Vec::len);
            (!cell.slots.iter().take(reserved).any(|slot| matches!(slot, Slot::Pending)))
                .then_some(cell.request.token.sequence)
        }).collect());
    }

    pub fn stop_scrolling(&mut self) {
        self.ready_during_scroll = None;
    }

    pub fn suspend(&mut self) -> Demand {
        self.stop_scrolling();
        let mut demand = Demand::default();
        for index in self.cells.keys().copied().collect::<Vec<_>>() {
            self.remove(index, &mut demand);
        }
        self.scope = None;
        self.visible_tokens.clear();
        demand
    }
    /// Retired decoded bytes stay charged until the window can release their atlas entries.
    pub fn take_retired(&mut self) -> Vec<I> {
        std::mem::take(&mut self.retired)
            .into_iter()
            .map(|(image, bytes)| {
                self.bytes -= bytes;
                image
            })
            .collect()
    }
    #[cfg(test)]
    pub fn reconcile(&mut self, scope: Scope, visible: Vec<Visible>) -> Demand {
        self.reconcile_viewport(scope, visible, Vec::new())
    }

    fn reserve_bytes(&self, view: &Visible) -> usize {
        let edge = view.physical_edge.clamp(1, MAX_PHYSICAL_EDGE) as usize;
        let image = (edge * edge * 4).min(MAX_IMAGE_BYTES);
        let entry = view.entry.as_ref().or_else(|| self.cells.get(&view.index).map(|cell| &cell.request.entry));
        match entry {
            Some(entry) if entry.is_dir => image * (2 * MAX_IMAGES_PER_FOLDER + 1),
            Some(_) => image,
            None => 0,
        }
    }

    pub fn reconcile_viewport(
        &mut self,
        scope: Scope,
        mut visible: Vec<Visible>,
        nearby: Vec<Visible>,
    ) -> Demand {
        let revision_changed = self.scope.is_some_and(|old| old != scope);
        let mut demand = if self.scope.is_some_and(|old| !old.same_directory(scope)) {
            self.suspend()
        } else {
            Demand::default()
        };
        self.scope = Some(scope);
        visible.sort_by_key(|v| v.index);
        visible.dedup_by_key(|v| v.index);
        visible.truncate(MAX_ROWS);
        let visible_indices: Vec<_> = visible.iter().map(|view| view.index).collect();
        let visible_bytes: usize = visible.iter().map(|view| self.reserve_bytes(view)).sum();
        let mut warm_bytes = self.cache_target.saturating_sub(visible_bytes).min(self.cache_target / 4);
        let mut indices: BTreeSet<_> = visible_indices.iter().copied().collect();
        for view in nearby {
            let bytes = self.reserve_bytes(&view);
            if visible.len() == MAX_ROWS {
                break;
            }
            if bytes != 0 && bytes <= warm_bytes && indices.insert(view.index) {
                warm_bytes -= bytes;
                visible.push(view);
            }
        }
        for index in self
            .cells
            .keys()
            .filter(|i| !indices.contains(i))
            .copied()
            .collect::<Vec<_>>()
        {
            self.remove(index, &mut demand);
        }
        // Reuse during zoom only when both the old and incoming pixels fit.
        let keep_during_resize = self.bytes.saturating_add(visible_bytes) <= self.cache_target;
        for visible in visible {
            let edge = visible.physical_edge.clamp(1, MAX_PHYSICAL_EDGE);
            if let Some(old) = self.cells.get_mut(&visible.index) {
                if (visible.entry.is_none() || old.request.token.physical_edge == edge)
                    // A cache gap is not evidence that the row survived a
                    // reprojection. Within one revision the existing lease is
                    // safe; across revisions require a resolved current row.
                    && (!revision_changed || visible.entry.is_some())
                    && visible.entry.as_ref().is_none_or(|e| {
                        same_content(e, &old.request.entry)
                            && visible.row == Some(old.request.token.row)
                    })
                {
                    continue;
                }
                if keep_during_resize && !revision_changed && visible.allow_start && !old.request.entry.is_dir
                    && visible.row == Some(old.request.token.row)
                    && visible.entry.as_ref().is_some_and(|e| same_content(e, &old.request.entry))
                    && matches!(old.slots[0], Slot::Ready { .. })
                    && !old.request.cancel.is_cancelled()
                    && let Some(sequence) = self.sequence.checked_add(1)
                {
                    let request = &mut old.request;
                    request.cancel.cancel();
                    demand.cancel.push(request.token);
                    self.sequence = sequence;
                    request.token = Token { sequence, scope, physical_edge: edge, ..request.token };
                    request.cancel = Cancel::default();
                    old.resizing = true;
                    demand.start.push(request.clone());
                    continue;
                }
                self.remove(visible.index, &mut demand);
            }
            if !visible.allow_start {
                continue;
            }
            let Some((entry, row)) = visible.entry.zip(visible.row) else {
                continue;
            };
            let Some(sequence) = self.sequence.checked_add(1) else {
                continue;
            };
            self.sequence = sequence;
            let token = Token {
                owner: self.owner,
                source_epoch: self.source_epoch,
                sequence,
                scope,
                index: visible.index,
                row,
                physical_edge: edge,
            };
            let request = Request {
                token,
                entry: entry.clone(),
                cancel: Cancel::default(),
            };
            let manifest = if entry.is_dir {
                None
            } else {
                Some(vec![entry])
            };
            self.cells.insert(
                visible.index,
                Cell {
                    request: request.clone(),
                    resizing: false,
                    manifest,
                    folder_poster: None,
                    occupancy: FolderOccupancy::Unknown,
                    file_types: FolderFileTypes::default(),
                    slots: std::array::from_fn(|_| Slot::Pending),
                },
            );
            demand.start.push(request);
        }
        let visible_tokens: Vec<_> = visible_indices.into_iter()
            .filter_map(|index| self.cells.get(&index).map(|cell| cell.request.token))
            .collect();
        if visible_tokens != self.visible_tokens || !demand.start.is_empty() {
            demand.prioritize = visible_tokens.clone();
            self.visible_tokens = visible_tokens;
        }
        demand
    }
    fn cell_mut(&mut self, token: Token) -> Option<&mut Cell<I>> {
        self.cells
            .get_mut(&token.index)
            .filter(|c| c.request.token == token && !c.request.cancel.is_cancelled())
    }
    pub fn request_entry(&self, token: Token) -> Option<&Entry> {
        self.cells.get(&token.index).filter(|c| c.request.token==token && !c.request.cancel.is_cancelled())
            .map(|c| &c.request.entry)
    }

    pub fn restrict(&mut self, allowed: impl Fn(&Entry)->bool) -> Demand {
        let stale: Vec<_> = self.cells.iter().filter_map(|(i,c)| (!allowed(&c.request.entry)).then_some(*i)).collect();
        let mut demand = Demand::default();
        for i in stale { self.remove(i,&mut demand); }
        demand
    }

    pub fn clear_folder_poster(&mut self, token:Token) -> bool {
        let Some(cell)=self.cell_mut(token) else { return false };
        let Some(old)=cell.folder_poster.take() else { return false };
        self.retired.push(old); true
    }

    pub fn accept_folder_poster(&mut self, token: Token, image:I, bytes:usize) {
        // A poster occupies one of the three cover slots. Like a photo it
        // retains the source and at most one derivative of no greater area.
        if bytes == 0 || bytes > MAX_IMAGE_BYTES { return; }
        let bytes = bytes * 2;
        let Some(cell)=self.cell_mut(token) else { return };
        if cell.folder_poster.is_some() || !cell.request.entry.is_dir || cell.manifest.is_none() ||
            !cell.file_types.entries().any(|(dir,s)| !dir && fm_preview::thumbnails::bundled_file_kind(s)=="video") { return; }
        cell.folder_poster=Some((image,bytes)); self.bytes+=bytes;
    }

    pub fn token_current(&self, token: Token) -> bool {
        self.cells
            .get(&token.index)
            .is_some_and(|c| c.request.token == token && !c.request.cancel.is_cancelled())
    }
    pub fn token_current_in_scope(&self, token: Token, scope: Scope) -> bool {
        // Across a projection change, only reconcile's exact row/version check
        // can carry an existing lease across a temporary host cache gap.
        self.scope == Some(scope) && self.token_current(token)
    }
    pub fn request_matches(&self, token: Token, row: RowId, entry: &Entry) -> bool {
        self.cells.get(&token.index).is_some_and(|c| {
            c.request.token == token
                && token.row == row
                && !c.request.cancel.is_cancelled()
                && same_content(&c.request.entry, entry)
        })
    }
    pub fn layout_for(&self, token: Token, candidate: &Entry) -> Option<(bool, usize, usize)> {
        let cell = self
            .cells
            .get(&token.index)
            .filter(|c| c.request.token == token)?;
        let manifest = cell.manifest.as_ref()?;
        let slot = manifest.iter().position(|e| same_content(e, candidate))?;
        Some((cell.request.entry.is_dir, manifest.len(), slot))
    }
    pub fn observed_nonempty(&mut self, token: Token) -> bool {
        let Some(cell) = self.cell_mut(token) else { return false };
        if !cell.request.entry.is_dir || cell.manifest.is_some() || cell.occupancy != FolderOccupancy::Unknown {
            return false;
        }
        cell.occupancy = FolderOccupancy::Nonempty;
        true
    }
    pub fn manifest(&mut self, token: Token, candidates: Vec<Entry>) -> bool {
        self.observed_manifest(token, candidates, FolderOccupancy::Unknown)
    }
    pub fn observed_manifest(&mut self, token: Token, candidates: Vec<Entry>, occupancy: FolderOccupancy) -> bool {
        self.observed_manifest_with_types(token, candidates, occupancy, FolderFileTypes::default())
    }
    pub fn observed_manifest_with_types(&mut self, token: Token, mut candidates: Vec<Entry>, occupancy: FolderOccupancy, file_types: FolderFileTypes) -> bool {
        if file_types.iter().len() > 0 && occupancy != FolderOccupancy::Nonempty { return false; }
        if (occupancy == FolderOccupancy::Empty && !candidates.is_empty())
            || candidates.len() > MAX_IMAGES_PER_FOLDER || candidates.iter().any(|e| e.is_dir) {
            return false;
        }
        candidates.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.file.id.volume.cmp(&b.file.id.volume))
                .then_with(|| a.file.id.object.cmp(&b.file.id.object))
                .then_with(|| a.file.path.cmp(&b.file.path))
        });
        for (i, a) in candidates.iter().enumerate() {
            if candidates[i + 1..].iter().any(|b| a.file.id == b.file.id) {
                return false;
            }
        }
        let Some(cell) = self.cell_mut(token) else {
            return false;
        };
        if let Some(old) = &cell.manifest {
            return cell.file_types == file_types && old.len() == candidates.len()
                && old.iter().zip(&candidates).all(|(a, b)| same_content(a, b));
        }
        if cell.request.entry.is_dir {
            if occupancy == FolderOccupancy::Empty && cell.occupancy == FolderOccupancy::Nonempty {
                return false;
            }
            if !candidates.is_empty() {
                cell.occupancy = FolderOccupancy::Nonempty;
            } else if occupancy != FolderOccupancy::Unknown {
                cell.occupancy = occupancy;
            }
        }
        cell.file_types = file_types;
        cell.manifest = Some(candidates);
        true
    }
    pub fn discovery_failed(&mut self, token: Token) -> bool {
        let Some(entry) = self
            .cells
            .get(&token.index)
            .filter(|c| c.request.token == token)
            .map(|c| c.request.entry.clone())
        else {
            return false;
        };
        if entry.is_dir {
            let Some(cell) = self.cell_mut(token) else { return false };
            if cell.manifest.is_some() { return false; }
            cell.occupancy = FolderOccupancy::Unknown;
            cell.manifest = Some(vec![]);
            true
        } else {
            self.image_for(token, &entry, None)
        }
    }
    /// Candidate watchers invalidate the current lease without rebuilding a directory projection.
    pub fn invalidate(&mut self, token: Token) -> Demand {
        let mut demand = Demand::default();
        if self.token_current(token) {
            self.remove(token.index, &mut demand);
        }
        demand
    }
    pub fn image(
        &mut self,
        token: Token,
        slot: usize,
        candidate: &Entry,
        image: Option<(I, usize)>,
    ) -> bool {
        let Some(cell) = self.cell_mut(token) else {
            return false;
        };
        if cell
            .manifest
            .as_ref()
            .and_then(|m| m.get(slot))
            .is_none_or(|e| !same_content(e, candidate))
            || !(matches!(cell.slots.get(slot), Some(Slot::Pending)) || (slot == 0 && cell.resizing))
        {
            return false;
        }
        cell.resizing = false;
        let replacement = match image {
            // Admission already limited nearby work. Never convert a valid
            // result into a failed thumbnail because another one finished first.
            Some((image, bytes)) if bytes > 0 && bytes <= MAX_RETAINED_IMAGE_BYTES =>
            {
                Slot::Ready { image, bytes }
            }
            _ => Slot::Failed,
        };
        let cost = match &replacement {
            Slot::Ready { bytes, .. } => *bytes,
            _ => 0,
        };
        let old = std::mem::replace(&mut cell.slots[slot], replacement);
        if let Slot::Ready { image, bytes } = old {
            self.retired.push((image, bytes));
        }
        self.bytes += cost;
        true
    }
    pub fn image_for(
        &mut self,
        token: Token,
        candidate: &Entry,
        image: Option<(I, usize)>,
    ) -> bool {
        let Some(slot) = self
            .cells
            .get(&token.index)
            .filter(|c| c.request.token == token)
            .and_then(|c| c.manifest.as_ref())
            .and_then(|m| m.iter().position(|e| same_content(e, candidate)))
        else {
            return false;
        };
        self.image(token, slot, candidate, image)
    }
}
impl<I: Clone> Model<I> {
    pub fn snapshot(
        &self,
        scope: Scope,
        index: usize,
        row: RowId,
        entry: &Entry,
        physical_edge: u32,
    ) -> Option<Snapshot<I>> {
        let cell = self.cells.get(&index)?;
        if self.scope != Some(scope)
            || self.ready_during_scroll.as_ref().is_some_and(|ready| !ready.contains(&cell.request.token.sequence))
            || cell.request.cancel.is_cancelled()
            || cell.request.token.row != row
            || cell.request.token.physical_edge != physical_edge.clamp(1, MAX_PHYSICAL_EDGE)
            || !same_content(&cell.request.entry, entry)
        {
            return None;
        }
        Some(Snapshot {
            occupancy: cell.occupancy,
            file_types: cell.file_types,
            folder_poster: cell.folder_poster.as_ref().map(|(p,_)|p.clone()),
            reserved: cell.manifest.as_ref().map_or(0, Vec::len),
            failed_media: 0,
            slots: cell.slots.clone(),
        })
    }
}
impl<I> Drop for Model<I> {
    fn drop(&mut self) {
        for cell in self.cells.values() {
            cell.request.cancel.cancel();
        }
    }
}

/// Reveal one settled photo stack. Occupancy remains independent of whether
/// the first or last thumbnail is ready, unavailable or undecodable.
/// Keep the original leases while loading; this only changes presentation.
pub fn display<I: Clone>(snapshot: Snapshot<I>) -> Snapshot<I> {
    if snapshot
        .slots
        .iter()
        .take(snapshot.reserved)
        .any(|s| matches!(s, Slot::Pending))
    {
        return Snapshot {
            occupancy: snapshot.occupancy,
            file_types: FolderFileTypes::default(),
            reserved: 0,
            folder_poster: None,
            failed_media: 0,
            slots: std::array::from_fn(|_| Slot::Failed),
        };
    }
    let ready = snapshot
        .slots
        .into_iter()
        .take(snapshot.reserved)
        .filter(|s| matches!(s, Slot::Ready { .. }))
        .collect::<Vec<_>>();
    Snapshot {
        occupancy: snapshot.occupancy,
        file_types: snapshot.file_types,
        folder_poster: snapshot.folder_poster,
        failed_media: snapshot.reserved.saturating_sub(ready.len()),
        reserved: ready.len(),
        slots: std::array::from_fn(|i| ready.get(i).cloned().unwrap_or(Slot::Failed)),
    }
}


#[cfg(test)]
mod projection_reuse_tests {
    use super::*;
    use fm_contracts::{FileId, Lane, LocatedFile};
    fn scope(revision:u64)->Scope {
        Scope { ticket:Ticket{session:71,lane:Lane::Directory,generation:1},revision,query_generation:0 }
    }
    fn entry(object:u64)->Entry {
        Entry { file:LocatedFile { path:format!("C:/owned-thumbnail/{object}.png").into(),id:FileId{volume:1,object} },
            name:format!("{object}.png"),is_dir:false,is_link:false,size:12,modified_ms:34,details:Default::default() }
    }
    fn visible(index:usize, object:u64, edge:u32)->Visible {
        Visible { index,row:Some(RowId(object as i64)),entry:Some(entry(object)),physical_edge:edge, allow_start: true }
    }
    fn folder(m: &mut Model<u32>) -> (Token, Entry) {
        let mut e = entry(30);
        e.is_dir = true;
        let token = m.reconcile(scope(1), vec![Visible {
            index: 0, row: Some(RowId(30)), entry: Some(e.clone()), physical_edge: 128, allow_start: true,
        }]).start[0].token;
        (token, e)
    }
    fn shown(m: &Model<u32>, e: &Entry) -> usize {
        m.snapshot(scope(1), 0, RowId(30), e, 128).map(display).map_or(0, |s| s.reserved)
    }
    #[test]
    fn zoom_keeps_current_file_until_replacement_and_rejects_stale_replies() {
        let mut m = Model::<u32>::new(9);
        let resize = |m: &mut Model<u32>, edge| {
            m.reconcile(scope(1), vec![visible(0, 1, edge)]).start.remove(0)
        };
        let first = resize(&mut m, 96);
        assert!(m.image_for(first.token, &first.entry, Some((11, 256))));
        let middle = resize(&mut m, 144);
        let last = resize(&mut m, 384);
        assert!(first.cancel.is_cancelled() && middle.cancel.is_cancelled());
        let snapshot = m.snapshot(scope(1), 0, last.token.row, &last.entry, 384).unwrap();
        assert!(matches!(snapshot.slots[0], Slot::Ready { image: 11, .. }));
        assert!(!m.image_for(middle.token, &middle.entry, Some((22, 512))));
        assert!(m.image_for(last.token, &last.entry, Some((33, 1024))));
        assert!(!m.image_for(last.token, &last.entry, Some((44, 1024))));
        assert_eq!(m.bytes(), 1280);
        assert_eq!(m.take_retired(), [11]);
        assert_eq!(m.bytes(), 1024);
        let mut changed = visible(0, 1, 192);
        changed.entry.as_mut().unwrap().size += 1;
        m.reconcile(scope(1), vec![changed]);
        assert_eq!(m.take_retired(), [33]);
        assert_eq!(m.bytes(), 0);
    }

    #[test]
    fn adjacent_thumbnail_keeps_its_decoded_image_and_is_promoted_on_scroll() {
        let mut model = Model::<u32>::new(4);
        let current = scope(1);
        let start = model.reconcile_viewport(
            current,
            vec![visible(3, 3, 96)],
            vec![visible(4, 4, 96)],
        );
        let upcoming = &start.start[1];
        assert_eq!(upcoming.token.index, 4);
        assert_eq!(start.prioritize, [start.start[0].token]);
        assert!(model.image_for(upcoming.token, &upcoming.entry, Some((27, 128))));

        let scrolled = model.reconcile_viewport(
            current,
            vec![visible(4, 4, 96)],
            vec![visible(3, 3, 96), visible(5, 5, 96)],
        );
        assert!(scrolled.cancel.is_empty());
        assert_eq!(scrolled.prioritize, [upcoming.token]);
        assert_eq!(scrolled.start[0].token.index, 5);
        let snapshot = model.snapshot(current, 4, upcoming.token.row, &upcoming.entry, 96).unwrap();
        assert!(matches!(snapshot.slots[0], Slot::Ready { image: 27, .. }));

        let distant = model.reconcile_viewport(current, vec![visible(100, 100, 96)], Vec::new());
        assert!(distant.cancel.contains(&upcoming.token));
    }

    #[test]
    fn fast_scroll_keeps_ready_pixels_and_defers_new_replacements() {
        let mut model = Model::<u32>::new(4);
        let scope = scope(1);
        let demand = model.reconcile(scope, vec![visible(0, 3, 96), visible(1, 4, 96)]);
        let (ready, incoming) = (&demand.start[0], &demand.start[1]);
        assert!(model.image_for(ready.token, &ready.entry, Some((12, 128))));
        model.start_scrolling();
        assert!(model.image_for(incoming.token, &incoming.entry, Some((34, 128))));

        let first = model.snapshot(scope, 0, ready.token.row, &ready.entry, 96).unwrap();
        assert!(matches!(first.slots[0], Slot::Ready { image: 12, .. }));
        assert!(model.snapshot(scope, 1, incoming.token.row, &incoming.entry, 96).is_none());
        model.stop_scrolling();
        let second = model.snapshot(scope, 1, incoming.token.row, &incoming.entry, 96).unwrap();
        assert!(matches!(second.slots[0], Slot::Ready { image: 34, .. }));
    }

    #[test]
    fn visible_files_survive_a_full_cache_at_both_ends_of_a_large_folder() {
        let mut model = Model::<usize>::new(4);
        for base in [0, 500_000, 999_960] {
            let page = (base..base + 40).map(|i| visible(i, i as u64, 384)).collect();
            let work = model.reconcile_viewport(scope(1), page, vec![visible(base + 40, 1000001, 384)]);
            assert_eq!(work.start.len(), 40, "skip prefetch, keep every visible file");
            model.take_retired();
            for request in work.start {
                let token = request.token;
                let frame = (token.index, 384 * 216 * 4);
                assert!(model.image_for(token, &request.entry, Some(frame)));
                let current = model.snapshot(scope(1), token.index, token.row, &request.entry, 384).unwrap();
                assert!(matches!(current.slots[0], Slot::Ready { image, .. } if image == token.index));
            }
            assert_eq!(model.bytes(), 40 * 384 * 216 * 4);
        }
        model.suspend();
        assert_eq!(model.take_retired().len(), 40);
        assert_eq!(model.bytes(), 0);
    }

    #[test]
    fn nearby_thumbnails_do_not_take_the_visible_decode_budget() {
        let mut model = Model::<u32>::new(4);
        let cost = 96 * 96 * 4;
        model.cache_target = cost * 2;
        let demand = model.reconcile_viewport(
            scope(1),
            vec![visible(3, 3, 96)],
            vec![visible(4, 4, 96)],
        );
        assert_eq!(demand.start.len(), 1);
        assert_eq!(demand.start[0].token.index, 3);
    }

    #[test]
    fn slow_folder_reveals_only_a_settled_nonempty_stack() {
        let mut m = Model::<u32>::new(9);
        let (token, e) = folder(&mut m);
        assert_eq!(shown(&m, &e), 0); // discovery pending
        assert!(m.manifest(token, vec![entry(1), entry(2), entry(3)]));
        assert_eq!(shown(&m, &e), 0);
        assert!(m.image_for(token, &entry(2), Some((202, 16))));
        assert_eq!(shown(&m, &e), 0); // no placeholder opening
        assert!(m.image_for(token, &entry(1), None));
        assert_eq!(shown(&m, &e), 0);
        assert!(m.image_for(token, &entry(3), Some((303, 16))));
        assert_eq!(shown(&m, &e), 2);
        for _ in 0..10 { assert_eq!(shown(&m, &e), 2); }
    }
    #[test]
    fn missing_and_failed_thumbnails_never_show_a_photo() {
        for mode in 0..3 {
            let mut m = Model::<u32>::new(9);
            let (token, e) = folder(&mut m);
            match mode {
                0 => { assert!(m.discovery_failed(token)); },
                1 => { assert!(m.manifest(token, vec![])); },
                _ => {
                    assert!(m.manifest(token, vec![entry(1)]));
                    assert!(m.image_for(token, &entry(1), None));
                }
            }
            assert_eq!(shown(&m, &e), 0);
        }
    }
    #[test]
    fn open_without_photos_and_close_only_for_observed_empty() {
        let mut m = Model::<u32>::new(9);
        let (token, e) = folder(&mut m);
        let show = |m: &Model<u32>| display(m.snapshot(scope(1), 0, RowId(30), &e, 128).unwrap());
        assert_eq!(show(&m).occupancy, FolderOccupancy::Unknown);
        assert!(m.observed_nonempty(token));
        assert!(!m.observed_nonempty(token)); // no second event/repaint
        assert_eq!(show(&m).occupancy, FolderOccupancy::Nonempty);
        assert_eq!(show(&m).reserved, 0);
        assert!(m.observed_manifest(token, vec![], FolderOccupancy::Nonempty)); // unsupported-only
        assert_eq!(show(&m).occupancy, FolderOccupancy::Nonempty);

        for (value, photo) in [(FolderOccupancy::Empty, false), (FolderOccupancy::Unknown, false), (FolderOccupancy::Nonempty, true)] {
            let mut m = Model::<u32>::new(9);
            let (token, _) = folder(&mut m);
            let media = if photo { vec![entry(1)] } else { vec![] };
            assert!(m.observed_manifest(token, media, value));
            if photo { assert!(m.image_for(token, &entry(1), None)); }
            assert_eq!(show(&m).occupancy, value);
            assert_eq!(show(&m).reserved, 0);
        }
    }
    #[test]
    fn failed_discovery_and_directory_change_revoke_old_observation() {
        let mut m = Model::<u32>::new(9);
        let (old, e) = folder(&mut m);
        assert!(m.observed_nonempty(old));
        assert!(m.discovery_failed(old));
        assert_eq!(m.snapshot(scope(1), 0, RowId(30), &e, 128).unwrap().occupancy, FolderOccupancy::Unknown);
        assert!(!m.observed_nonempty(old));
        let mut next = scope(1);
        next.ticket.generation += 1;
        m.reconcile(next, vec![Visible{index:0,row:Some(RowId(30)),entry:Some(e.clone()),physical_edge:128, allow_start: true}]);
        assert!(!m.observed_nonempty(old));
        assert!(!m.observed_manifest(old, vec![], FolderOccupancy::Empty));
        assert_eq!(m.snapshot(next, 0, RowId(30), &e, 128).unwrap().occupancy, FolderOccupancy::Unknown);
    }
    #[test]
    fn cancelled_snapshot_cannot_animate_even_before_reconciliation() {
        let mut m = Model::<u32>::new(9);
        let (token, e) = folder(&mut m);
        assert!(m.manifest(token, vec![entry(1)]));
        assert!(m.image_for(token, &entry(1), Some((101, 16))));
        assert_eq!(shown(&m, &e), 1);
        m.cells[&0].request.cancel.cancel();
        assert_eq!(shown(&m, &e), 0);
        assert!(!m.image_for(token, &entry(1), Some((102, 16))));
    }
    #[test]
    fn continuous_navigation_and_recycled_rows_reject_late_folder_images() {
        let mut m = Model::<u32>::new(9);
        for _ in 0..64 {
            let (token, e) = folder(&mut m);
            assert!(m.manifest(token, vec![entry(1)]));
            let cancel = m.reconcile(scope(1), vec![]);
            assert_eq!(cancel.cancel, vec![token]);
            assert!(!m.image_for(token, &entry(1), Some((101, 16))));
            assert_eq!(shown(&m, &e), 0);
            assert_eq!(m.rows(), 0);
            assert_eq!(m.bytes(), 0);
        }
        let (old, e) = folder(&mut m);
        assert!(m.manifest(old, vec![entry(1)]));
        let mut next = scope(1);
        next.ticket.generation += 1;
        m.reconcile(next, vec![Visible { index: 0, row: Some(RowId(30)), entry: Some(e.clone()), physical_edge: 128, allow_start: true }]);
        assert!(!m.image_for(old, &entry(1), Some((101, 16))));
        assert_eq!(shown(&m, &e), 0);
    }
    #[test]
    fn ready_pixels_survive_reprojection_only_for_the_exact_current_visible_row() {
        let mut m=Model::<u32>::new(9);
        let token=m.reconcile(scope(1),vec![visible(0,3,128)]).start[0].token;
        assert!(m.image_for(token,&entry(3),Some((123,512))));
        let next=m.reconcile(scope(2),vec![visible(0,3,128)]);
        assert!(next.is_empty());assert_eq!(m.bytes(),512);
        let snapshot=m.snapshot(scope(2),0,RowId(3),&entry(3),128).unwrap();
        assert!(matches!(snapshot.slots[0],Slot::Ready{image:123,bytes:512}));
        // A watcher still carries its original content-bound lease token.
        assert_eq!(m.invalidate(token).cancel,vec![token]);
        assert!(m.snapshot(scope(2),0,RowId(3),&entry(3),128).is_none());
        assert_eq!(m.take_retired(),vec![123]);assert_eq!(m.bytes(),0);
    }
    #[test]
    fn pending_pixels_complete_after_unrelated_projection_progress_without_restarting_io() {
        let mut m=Model::<u32>::new(9);
        let token=m.reconcile(scope(1),vec![visible(0,3,128)]).start[0].token;
        assert!(!m.token_current_in_scope(token,scope(2)));
        assert!(m.reconcile(scope(2),vec![visible(0,3,128)]).is_empty());
        assert!(m.token_current_in_scope(token,scope(2)));
        assert!(m.image_for(token,&entry(3),Some((123,512))));
        assert!(m.snapshot(scope(2),0,RowId(3),&entry(3),128).is_some());
    }
    #[test]
    fn reprojection_cache_gap_is_not_permission_to_reuse_a_row() {
        let mut m=Model::<u32>::new(9);
        let token=m.reconcile(scope(1),vec![visible(0,3,128)]).start[0].token;
        let gap=Visible{index:0,row:None,entry:None,physical_edge:128, allow_start: true};
        let next=m.reconcile(scope(2),vec![gap]);
        assert_eq!(next.cancel,vec![token]);assert!(next.start.is_empty());
        assert!(!m.image_for(token,&entry(3),Some((123,512))));
        assert_eq!(m.rows(),0);
    }
    #[test]
    fn repeated_metadata_progress_keeps_the_existing_bounded_pixel_reservation() {
        let mut m=Model::<u32>::new(9);
        let token=m.reconcile(scope(1),vec![visible(0,3,128)]).start[0].token;
        assert!(m.image_for(token,&entry(3),Some((123,512))));
        for revision in 2..128 {
            assert!(m.reconcile(scope(revision),vec![visible(0,3,128)]).is_empty());
            assert_eq!(m.rows(),1);assert_eq!(m.bytes(),512);assert!(m.retired.is_empty());
        }
    }
    #[test]
    fn reordered_replaced_resized_and_new_query_rows_revoke_the_old_pixels() {
        for case in 0..5 {
            let mut m=Model::<u32>::new(9);
            let token=m.reconcile(scope(1),vec![visible(0,3,128)]).start[0].token;
            assert!(m.image_for(token,&entry(3),Some((123,512))));
            let mut next_scope=scope(2);let mut v=visible(0,3,128);
            match case {
                0=>{v=visible(0,4,128);},
                1=>{v.entry.as_mut().unwrap().modified_ms+=1;},
                2=>{v.physical_edge=192;},
                3=>{next_scope.query_generation=1;},
                _=>{next_scope.ticket.generation=2;},
            }
            let next=m.reconcile(next_scope,vec![v]);
            assert_eq!(next.cancel,vec![token]);assert_eq!(next.start.len(),1);
            assert!(!m.image_for(token,&entry(3),Some((456,512))));
            assert_eq!(m.take_retired(),vec![123]);assert_eq!(m.bytes(),0);
        }
    }
}
