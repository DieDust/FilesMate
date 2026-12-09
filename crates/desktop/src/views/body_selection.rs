//! Local selection for search hits that are not owned by the filename actor.
use fm_contracts::FileId;
use fm_settings::search_preferences::GlobalSearchMode;
use gpui::{Bounds, Modifiers, Pixels, Point, point, px};
use std::{collections::HashSet, hash::Hash};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Projection {
    pub ticket: u64,
    pub mode: GlobalSearchMode,
    pub epoch: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Viewport {
    pub bounds: Bounds<Pixels>,
    pub content_origin: Point<Pixels>,
}

impl Viewport {
    fn content_point(self, position: Point<Pixels>) -> Point<Pixels> {
        point(position.x.clamp(self.bounds.left(), self.bounds.right()),
            position.y.clamp(self.bounds.top(), self.bounds.bottom())) - self.content_origin
    }
}

pub(crate) fn can_start<K>(
    viewport: Viewport, position: Point<Pixels>, details_inset: Pixels,
    rows: &[(K, Bounds<Pixels>)], controls: &[Bounds<Pixels>],
) -> bool {
    let contains = |b: &Bounds<Pixels>, p: Point<Pixels>| p.x >= b.left() && p.x < b.right()
        && p.y >= b.top() && p.y < b.bottom();
    if !contains(&viewport.bounds, position) || controls.iter().any(|b| contains(b, position)) {
        return false;
    }
    let content = viewport.content_point(position);
    position.x >= viewport.bounds.right() - details_inset
        || !rows.iter().any(|(_, region)| contains(region, content))
}

#[derive(Clone)]
struct Marked<K> {
    ids: HashSet<K>,
    primary: Option<K>,
    anchor: Option<K>,
}

impl<K> Default for Marked<K> {
    fn default() -> Self {
        Self { ids: HashSet::new(), primary: None, anchor: None }
    }
}

#[derive(Clone, Copy)]
enum Mode { Replace, Add, Toggle }

struct Marquee<K, P> {
    projection: P,
    origin: Point<Pixels>,
    current: Point<Pixels>,
    original: Marked<K>,
    mode: Mode,
    moved: bool,
}

impl<K, P> Marquee<K, P> {
    fn rectangle(&self) -> Option<Bounds<Pixels>> {
        let end = self.current;
        if (end.x - self.origin.x).abs() < px(4.) && (end.y - self.origin.y).abs() < px(4.) {
            return None;
        }
        let top = point(end.x.min(self.origin.x), end.y.min(self.origin.y));
        let bottom = point(end.x.max(self.origin.x) + px(1.), end.y.max(self.origin.y) + px(1.));
        Some(Bounds::from_corners(top, bottom))
    }
}

pub(crate) struct Selection<K = FileId, P = Projection> {
    marked: Marked<K>,
    marquee: Option<Marquee<K, P>>,
}

impl<K, P> Default for Selection<K, P> {
    fn default() -> Self {
        Self { marked: Marked::default(), marquee: None }
    }
}

impl<K: Clone + Eq + Hash, P: Copy + Eq> Selection<K, P> {
    pub(crate) fn clear(&mut self) { *self = Self::default(); }
    pub(crate) fn contains(&self, id: &K) -> bool { self.marked.ids.contains(id) }
    pub(crate) fn primary(&self) -> Option<K> { self.marked.primary.clone() }
    pub(crate) fn len(&self) -> usize { self.marked.ids.len() }

    pub(crate) fn retain(&mut self, ids: impl Iterator<Item = K>) {
        self.cancel();
        let live: HashSet<_> = ids.collect();
        self.marked.ids.retain(|id| live.contains(id));
        self.marked.primary = self.marked.primary.take().filter(|id| live.contains(id));
        self.marked.anchor = self.marked.anchor.take().filter(|id| live.contains(id));
    }

    pub(crate) fn pick(&mut self, id: K, ordered: &[K], modifiers: Modifiers) {
        self.marquee = None;
        let anchor = self.marked.anchor.as_ref().and_then(|anchor| ordered.iter().position(|value| value == anchor));
        let end = ordered.iter().position(|value| value == &id);
        if modifiers.shift
            && let (Some(anchor), Some(end)) = (anchor, end)
        {
            if !modifiers.control { self.marked.ids.clear(); }
            self.marked.ids.extend(ordered[anchor.min(end)..=anchor.max(end)].iter().cloned());
            self.marked.primary = Some(id);
        } else if modifiers.control {
            if !self.marked.ids.remove(&id) {
                self.marked.ids.insert(id.clone());
                self.marked.primary = Some(id.clone());
            } else if self.marked.primary.as_ref() == Some(&id) {
                self.marked.primary = ordered.iter().cloned().find(|id| self.marked.ids.contains(id));
            }
            self.marked.anchor = Some(id);
        } else {
            self.marked = Marked { ids: HashSet::from([id.clone()]), primary: Some(id.clone()), anchor: Some(id) };
        }
    }

    pub(crate) fn all(&mut self, ordered: &[K]) {
        self.marquee = None;
        self.marked.ids = ordered.iter().cloned().collect();
        self.marked.primary = self.marked.primary.take().filter(|id| self.marked.ids.contains(id))
            .or_else(|| ordered.first().cloned());
        self.marked.anchor = self.marked.primary.clone();
    }

    pub(crate) fn begin(&mut self, projection: P, origin: Point<Pixels>, viewport: Viewport, modifiers: Modifiers) {
        let mode = if modifiers.control { Mode::Toggle }
            else if modifiers.shift { Mode::Add }
            else { Mode::Replace };
        let origin = viewport.content_point(origin);
        self.marquee = Some(Marquee {
            projection, origin, current: origin, original: self.marked.clone(), mode, moved: false,
        });
    }

    pub(crate) fn active(&self, projection: P) -> bool {
        self.marquee.as_ref().is_some_and(|marquee| marquee.projection == projection)
    }

    pub(crate) fn stale(&self, projection: Option<P>) -> bool {
        self.marquee.as_ref().is_some_and(|marquee| Some(marquee.projection) != projection)
    }

    pub(crate) fn update(&mut self, projection: P, position: Point<Pixels>, viewport: Viewport,
        rows: &[(K, Bounds<Pixels>)]) -> bool {
        let Some(marquee) = self.marquee.as_mut().filter(|marquee| marquee.projection == projection) else {
            return false;
        };
        marquee.current = viewport.content_point(position);
        if let Some(rectangle) = marquee.rectangle() {
            marquee.moved = true;
            let hits = rows.iter().filter(|(_, bounds)| bounds.intersects(&rectangle)).map(|(id, _)| id.clone());
            self.marked = combine(&marquee.original, marquee.mode, hits);
        } else if marquee.moved {
            self.marked = marquee.original.clone();
        }
        marquee.moved
    }

    pub(crate) fn rectangle(&self, projection: P, viewport: Viewport) -> Option<Bounds<Pixels>> {
        let marquee = self.marquee.as_ref().filter(|marquee| marquee.projection == projection)?;
        let rect = marquee.rectangle()?;
        let visible = Bounds::new(rect.origin + viewport.content_origin, rect.size).intersect(&viewport.bounds);
        (visible.size.width > px(0.) && visible.size.height > px(0.)).then_some(visible)
    }

    pub(crate) fn finish(&mut self, projection: P) -> bool {
        if !self.active(projection) { return false; }
        self.marquee.take().is_some_and(|marquee| marquee.moved)
    }

    pub(crate) fn cancel(&mut self) -> bool {
        let Some(marquee) = self.marquee.take() else { return false; };
        self.marked = marquee.original;
        true
    }
}

fn combine<K: Clone + Eq + Hash>(original: &Marked<K>, mode: Mode, hits: impl Iterator<Item = K>) -> Marked<K> {
    let mut marked = match mode { Mode::Replace => Marked::default(), _ => original.clone() };
    let mut seen = HashSet::new();
    for id in hits.filter(|id| seen.insert(id.clone())) {
        if matches!(mode, Mode::Toggle) && marked.ids.remove(&id) { continue; }
        marked.ids.insert(id.clone());
        marked.primary = Some(id);
    }
    marked.primary = marked.primary.filter(|id| marked.ids.contains(id));
    marked.anchor = marked.primary.clone();
    marked
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn file(object: u64) -> FileId { FileId { volume: 1, object } }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn view(left: f32, top: f32) -> Viewport {
        Viewport { bounds: rect(100., 130., 500., 180.), content_origin: point(px(100. - left), px(130. - top)) }
    }

    fn key(mode: GlobalSearchMode) -> Projection {
        Projection { ticket: 12, mode, epoch: 21 }
    }

    #[test]
    fn body_marquee_replaces_adds_and_toggles_stable_identities() {
        let original = Marked {
            ids: HashSet::from([file(1), file(2)]), primary: Some(file(2)), anchor: Some(file(1)),
        };
        let hits = [file(2), file(3), file(2)];
        let replace = combine(&original, Mode::Replace, hits.into_iter());
        let add = combine(&original, Mode::Add, hits.into_iter());
        let toggle = combine(&original, Mode::Toggle, hits.into_iter());
        assert_eq!(replace.ids, HashSet::from([file(2), file(3)]));
        assert_eq!(add.ids, HashSet::from([file(1), file(2), file(3)]));
        assert_eq!(toggle.ids, HashSet::from([file(1), file(3)]));
        assert_eq!(toggle.primary, Some(file(3)));
    }

    #[test]
    fn a_tiny_click_preserves_selection_and_a_drag_can_be_cancelled() {
        let mut selection = Selection::default();
        let key = key(GlobalSearchMode::Text);
        let origin = point(px(120.), px(150.));
        let viewport = view(0., 0.);
        let rows = [(file(1), rect(0., 0., 100., 100.))];
        selection.pick(file(2), &[], Modifiers::default());
        selection.begin(key, origin, viewport, Modifiers::default());
        assert!(!selection.update(key, point(px(121.), px(151.)), viewport, &rows));
        assert!(!selection.finish(key));
        assert!(selection.contains(&file(2)));

        selection.begin(key, origin, viewport, Modifiers::default());
        assert!(selection.update(key, point(px(161.), px(191.)), viewport, &rows));
        assert!(selection.contains(&file(1)) && !selection.contains(&file(2)));
        assert!(selection.cancel());
        assert!(!selection.contains(&file(1)) && selection.contains(&file(2)));
    }

    #[test]
    fn gutters_and_gaps_between_mixed_height_rows_admit_drags_in_both_modes() {
        let viewport = view(0., 0.);
        let controls = [rect(550., 132., 20., 24.), rect(574., 132., 20., 24.)];
        let rows = [(file(1), rect(22., 1., 474., 68.)), (file(2), rect(22., 71., 474., 28.))];
        let start = |x, y| can_start(viewport, point(px(x), px(y)), px(4.), &rows, &controls);
        for mode in [GlobalSearchMode::Text, GlobalSearchMode::Both] {
            assert!(start(110., 156.));
            assert!(start(245., 200.));
            assert!(start(410., 250.));
            let mut selection = Selection::default();
            let key = key(mode);
            selection.begin(key, point(px(110.), px(156.)), viewport, Modifiers::default());
            assert!(selection.update(key, point(px(220.), px(220.)), viewport, &rows));
            assert!(selection.finish(key));
            assert!(selection.contains(&file(1)) && selection.contains(&file(2)));
            selection.begin(key, point(px(245.), px(200.)), viewport, Modifiers::default());
            assert!(selection.update(key, point(px(270.), px(224.)), viewport, &rows));
            assert!(selection.finish(key));
            assert!(!selection.contains(&file(1)) && selection.contains(&file(2)));
        }
        assert!(!start(245., 174.)); // Excerpt remains part of the file.
        assert!(!start(489., 140.)); // File metadata keeps its normal click surface.
        assert!(!start(562., 140.) && !start(580., 140.));
        assert!(!start(245., 125.) && !start(600., 140.));
    }

    #[test]
    fn virtual_rows_and_content_anchor_survive_vertical_and_horizontal_scroll() {
        let key = key(GlobalSearchMode::Both);
        let mut selection = Selection::default();
        let rows = [(file(1), rect(0., 0., 200., 50.)), (file(2), rect(200., 180., 200., 70.)),
            (file(3), rect(0., 270., 500., 90.))];
        let start = point(px(130.), px(175.));
        let end = point(px(300.), px(270.));
        selection.begin(key, start, view(0., 0.), Modifiers::default());
        assert!(selection.update(key, end, view(0., 0.), &rows));
        assert!(selection.contains(&file(1)) && !selection.contains(&file(2)));
        assert!(selection.update(key, end, view(200., 170.), &rows));
        assert!(selection.contains(&file(1)) && selection.contains(&file(2)) && selection.contains(&file(3)));
        assert_eq!(selection.rectangle(key, view(200., 170.)).unwrap().top(), px(130.));
        assert!(selection.update(key, end, view(0., 0.), &rows));
        assert!(selection.finish(key));
        assert!(selection.contains(&file(1)) && !selection.contains(&file(2)) && !selection.contains(&file(3)));
    }

    #[test]
    fn a_gesture_cannot_follow_another_mode_ticket_or_worker_epoch() {
        let key = key(GlobalSearchMode::Both);
        let mut selection = Selection::default();
        let viewport = view(0., 0.);
        let rows = [(file(2), rect(0., 0., 100., 160.))];
        selection.pick(file(1), &[], Modifiers::default());
        selection.begin(key, point(px(110.), px(150.)), viewport, Modifiers::default());
        let end = point(px(150.), px(220.));
        assert!(selection.update(key, end, viewport, &rows));
        for changed in [Projection { ticket: 13, ..key }, Projection { epoch: 22, ..key },
            Projection { mode: GlobalSearchMode::Text, ..key }] {
            assert!(selection.stale(Some(changed)));
            assert!(!selection.update(changed, end, viewport, &[]));
            assert!(!selection.finish(changed));
            assert!(selection.rectangle(changed, viewport).is_none());
            assert!(selection.contains(&file(2)));
        }
        assert!(selection.stale(None));
        assert!(selection.cancel());
        assert!(selection.contains(&file(1)) && !selection.contains(&file(2)));
    }
}
