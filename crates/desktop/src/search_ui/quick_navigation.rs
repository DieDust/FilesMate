//! Quick navigation ordering, independent of UI timing or actor implementation.
#[derive(Debug)]
enum Origin {
    Projection,
    Navigation(Option<String>),
}
#[derive(Debug)]
struct Pending<Q> {
    query: Q,
    index: usize,
    origin: Origin,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Reveal {
    pub index: usize,
    pub source_focus: Option<String>,
}
#[derive(Debug)]
pub struct QuickNavigation<Q> {
    query: Option<Q>,
    ready: bool,
    epoch: u64,
    pending: Option<Pending<Q>>,
    last: Option<(Q, usize)>,
}
impl<Q> Default for QuickNavigation<Q> {
    fn default() -> Self {
        Self {
            query: None,
            ready: false,
            epoch: 0,
            pending: None,
            last: None,
        }
    }
}
impl<Q: Copy + Eq> QuickNavigation<Q> {
    pub fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending = None;
        self.last = None;
    }
    /// Call for every query/status transition, even without a pending reveal.
    pub fn sync(&mut self, query: Option<Q>, ready: bool) -> bool {
        let ready = ready && query.is_some();
        if self.query == query && self.ready == ready {
            return false;
        }
        self.invalidate();
        self.query = query;
        self.ready = ready;
        true
    }
    pub fn deactivate(&mut self) {
        self.invalidate();
        self.query = None;
        self.ready = false;
    }
    pub fn focus_epoch(&self) -> u64 {
        self.epoch
    }
    pub fn accepts_focus_epoch(&self, epoch: u64) -> bool {
        self.ready && self.epoch == epoch
    }
    pub fn request(&mut self, query: Q, index: usize, source_focus: Option<String>) -> bool {
        if !self.ready || self.query != Some(query) || index >= 50 {
            return false;
        }
        self.invalidate();
        self.pending = Some(Pending {
            query,
            index,
            origin: Origin::Navigation(source_focus),
        });
        true
    }
    pub fn observe(&mut self, query: Q, primary: Option<usize>) -> bool {
        if !self.ready || self.query != Some(query) {
            return false;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| matches!(p.origin, Origin::Navigation(_)))
        {
            return false;
        }
        let Some(index) = primary.filter(|&index| index < 50) else {
            return false;
        };
        if self.last == Some((query, index))
            || self
                .pending
                .as_ref()
                .is_some_and(|p| p.query == query && p.index == index)
        {
            return false;
        }
        self.invalidate();
        self.pending = Some(Pending {
            query,
            index,
            origin: Origin::Projection,
        });
        true
    }
    pub fn target(&self) -> Option<usize> {
        self.pending.as_ref().map(|p| p.index)
    }
    /// Only an accepted primary and a complete, current, available row can consume an intent.
    pub fn consume(
        &mut self,
        query: Q,
        primary: Option<usize>,
        complete: bool,
        available: bool,
    ) -> Option<Reveal> {
        let p = self.pending.as_ref()?;
        if !self.ready
            || self.query != Some(query)
            || p.query != query
            || primary != Some(p.index)
            || !complete
            || !available
        {
            return None;
        }
        let p = self.pending.take()?;
        self.last = Some((query, p.index));
        let source_focus = match p.origin {
            Origin::Projection => None,
            Origin::Navigation(focus) => focus,
        };
        Some(Reveal {
            index: p.index,
            source_focus,
        })
    }
}

#[cfg(test)]
#[path = "quick_navigation_tests.rs"]
mod tests;
