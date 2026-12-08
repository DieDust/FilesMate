//! Document-scoped directory actions and measured scroll synchronization.
use super::outline::Outline;
use std::collections::BTreeMap;

/// Keep the reading viewport available even in a short preview window.
pub(crate) fn directory_budget(viewport: f32, font: f32, gap: f32) -> f32 {
    if !viewport.is_finite() || !font.is_finite() || !gap.is_finite()
        || viewport <= 0. || font <= 0. || gap < 0. { return 0. }
    (viewport * 0.35 - font * 1.5 - gap * 2.5).max(0.).min(font * 8.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp { epoch: u64, frame: u64 }

pub(crate) struct State {
    pub(crate) model: Outline,
    epoch: u64,
    frame: u64,
    rendered: bool,
    directory_open: bool,
    compact: Option<bool>,
    wide_open: bool,
    pending: Option<Stamp>,
    ready: Option<Stamp>,
    positions: BTreeMap<usize, f32>,
    content_height: f32,
    active: Option<usize>,
}

impl Default for State {
    fn default() -> Self {
        Self { model: Outline::default(), epoch: 1, frame: 0, rendered: false, directory_open: true, compact: None, wide_open: true,
            pending: None, ready: None, positions: BTreeMap::new(), content_height: 0., active: None }
    }
}

impl State {
    pub(crate) fn replace(&mut self, model: Outline) {
        self.model = model;
        self.epoch = self.epoch.wrapping_add(1);
        self.rendered = false;
        self.directory_open = true;
        self.compact = None;
        self.wide_open = true;
        self.invalidate();
        self.active = None;
    }
    pub(crate) fn epoch(&self) -> u64 { self.epoch }
    pub(crate) fn live(&self, epoch: u64) -> bool { self.epoch == epoch && self.rendered }
    pub(crate) fn set_rendered(&mut self, rendered: bool) {
        if self.rendered != rendered { self.invalidate(); }
        self.rendered = rendered;
    }
    fn invalidate(&mut self) {
        self.pending = None;
        self.ready = None;
        self.positions.clear();
    }
    fn visible(&self, block: usize) -> bool { self.control_visible(block) }
    pub(crate) fn control_visible(&self, block: usize) -> bool {
        self.directory_open && self.model.visible().any(|entry| entry.block == block)
    }
    pub(crate) fn directory_open(&self) -> bool { self.directory_open }
    pub(crate) fn sync_directory_open(&mut self, open: bool) {
        if self.directory_open != open {
            self.directory_open = open;
            self.invalidate();
        }
    }
    /// A narrow host starts as a rail. Explicit user opening then shows a left drawer.
    /// Resizing back restores the wide preference without replacing document IDs or scroll.
    pub(crate) fn responsive(&mut self, compact: bool) {
        if self.compact == Some(compact) { return }
        if compact { self.wide_open = self.directory_open; self.directory_open = false; }
        else if self.compact == Some(true) { self.directory_open = self.wide_open; }
        self.compact = Some(compact);
        self.invalidate();
    }
    pub(crate) fn set_directory_open(&mut self, epoch: u64, open: bool) -> Option<bool> {
        if !self.live(epoch) || self.model.entries().is_empty() { return None }
        let changed = self.directory_open != open;
        self.sync_directory_open(open);
        Some(changed)
    }
    pub(crate) fn set_collapsed(&mut self, epoch: u64, block: usize, collapsed: bool) -> Option<bool> {
        if !self.live(epoch) || !self.control_visible(block) || !self.model.has_children(block) { return None }
        Some(self.model.set_collapsed(block, collapsed))
    }
    pub(crate) fn toggle(&mut self, epoch: u64, block: usize) -> bool {
        self.live(epoch) && self.visible(block) && self.model.toggle(block)
    }
    pub(crate) fn begin(&mut self, epoch: u64, width: f32, height: f32) -> Option<Stamp> {
        if !self.live(epoch) { return None }
        self.invalidate();
        if !width.is_finite() || !height.is_finite() || width <= 0. || height < 0. { return None }
        self.frame = self.frame.wrapping_add(1);
        let stamp = Stamp { epoch, frame: self.frame };
        self.pending = Some(stamp);
        self.content_height = height;
        Some(stamp)
    }
    pub(crate) fn heading(&mut self, stamp: Stamp, block: usize, top: f32) -> bool {
        if !self.live(stamp.epoch) || self.pending != Some(stamp) || self.model.entry(block).is_none()
            || !top.is_finite() || top < 0. || top > self.content_height + 0.5 { return false }
        self.positions.insert(block, top);
        true
    }
    /// Called after the entire prepaint pass, when every heading has actual bounds.
    pub(crate) fn finish(&mut self, stamp: Stamp, top: f32, maximum: f32, viewport: f32) -> bool {
        if !self.live(stamp.epoch) || self.pending != Some(stamp) { return false }
        let mut previous = -1.;
        let ordered = self.model.entries().iter().all(|entry| {
            self.positions.get(&entry.block).is_some_and(|position| {
                let valid = *position >= previous;
                previous = *position;
                valid
            })
        });
        if !ordered || !top.is_finite() || !maximum.is_finite() || maximum < 0.
            || !viewport.is_finite() || viewport <= 0. {
            self.ready = None;
            return self.active.take().is_some()
        }
        self.ready = Some(stamp);
        let top = top.clamp(0., maximum);
        let next = if maximum > 0. && top >= maximum - 0.5 {
            self.model.entries().last().map(|entry| entry.block)
        } else {
            self.model.entries().iter().filter(|entry| self.positions[&entry.block] <= top + 0.5)
                .last().map(|entry| entry.block)
                .or_else(|| self.model.entries().first().filter(|entry| entry.block == 0).map(|entry| entry.block))
        };
        let changed = self.active != next;
        self.active = next;
        changed
    }
    /// A deferred paint must not synchronize a newer document/frame using old bounds.
    pub(crate) fn ready_for(&self, stamp: Stamp) -> bool {
        self.live(stamp.epoch) && self.ready == Some(stamp) && self.pending == Some(stamp)
    }
    pub(crate) fn jump(&self, epoch: u64, block: usize, maximum: f32) -> Option<f32> {
        if !self.live(epoch) || self.ready != self.pending || self.ready.is_none()
            || !self.visible(block) || !maximum.is_finite() || maximum < 0. { return None }
        self.positions.get(&block).map(|top| top.clamp(0., maximum))
    }
    pub(crate) fn active_visible(&self) -> Option<usize> {
        let mut current = self.active;
        while let Some(block) = current {
            if self.visible(block) { return Some(block) }
            current = self.model.entry(block).and_then(|entry| entry.parent);
        }
        None
    }
    pub(crate) fn follow_block(&mut self, block: usize) -> bool {
        let entries = self.model.entries();
        let active = entries.partition_point(|entry| entry.block <= block)
            .checked_sub(1).map(|index| entries[index].block);
        if self.active == active { return false; }
        self.active = active;
        true
    }
    pub(crate) fn active_row(&self) -> Option<usize> {
        let active = self.active_visible()?;
        self.model.visible().position(|entry| entry.block == active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_application::preview_model::markdown::parse;
    fn state() -> State {
        let document = parse("# A\n## B\n### C\n# D\n", false, || false).unwrap();
        let mut state = State::default();
        state.replace(Outline::from_document(&document));
        state.set_rendered(true);
        state
    }
    fn measure(state: &mut State, tops: [f32; 4], scroll: f32, maximum: f32) -> Stamp {
        let stamp = state.begin(state.epoch(), 600., 1500.).unwrap();
        for (block, top) in tops.into_iter().enumerate() { assert!(state.heading(stamp, block, top)); }
        state.finish(stamp, scroll, maximum, 300.);
        stamp
    }
    #[test]
    fn only_the_current_complete_live_frame_can_synchronize_directory() {
        let mut state = state();
        let first = measure(&mut state, [12., 128., 745., 1200.], 0., 1200.);
        assert!(state.ready_for(first));
        let next = state.begin(state.epoch(), 300., 1500.).unwrap();
        assert!(!state.ready_for(first)); assert!(!state.ready_for(next));
        for (block, top) in [12., 128., 745., 1200.].into_iter().enumerate() { state.heading(next, block, top); }
        state.finish(next, 0., 1200., 300.);
        assert!(state.ready_for(next)); assert!(!state.ready_for(first));
        state.set_rendered(false); assert!(!state.ready_for(next));
        state.replace(Outline::default()); state.set_rendered(true); assert!(!state.ready_for(next));
    }
    #[test]
    fn variable_heights_select_actual_heading_positions() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 744., 1200.);
        assert_eq!(state.active_visible(), Some(1));
        measure(&mut state, [12., 128., 745., 1200.], 745., 1200.);
        assert_eq!(state.active_visible(), Some(2));
    }
    #[test]
    fn shared_outline_choice_preserves_document_epoch_and_heading_folds() {
        let mut state = state();
        let epoch = state.epoch();
        assert!(state.toggle(epoch, 0));
        state.responsive(true);
        assert!(!state.directory_open());
        state.sync_directory_open(true);
        assert!(state.directory_open());
        assert!(state.model.is_collapsed(0));
        state.responsive(false);
        state.sync_directory_open(false);
        assert!(!state.directory_open());
        assert!(state.model.is_collapsed(0));
        assert_eq!(state.epoch(), epoch);
    }
    #[test]
    fn intro_before_first_heading_has_no_invented_active_row() {
        let document = parse("intro\n\n# A\n## B\n", false, || false).unwrap();
        let mut state = State::default();
        state.replace(Outline::from_document(&document));
        state.set_rendered(true);
        let stamp = state.begin(state.epoch(), 500., 1500.).unwrap();
        state.heading(stamp, 1, 120.); state.heading(stamp, 2, 300.);
        state.finish(stamp, 0., 1200., 300.);
        assert_eq!(state.active_visible(), None);
    }
    #[test]
    fn first_heading_at_document_start_includes_its_real_top_padding() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 0., 1200.);
        assert_eq!(state.active_visible(), Some(0));
    }
    #[test]
    fn bottom_clamp_selects_last_short_section() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1350.], 1200., 1200.);
        assert_eq!(state.active_visible(), Some(3));
        assert_eq!(state.jump(state.epoch(), 3, 1200.), Some(1200.));
    }
    #[test]
    fn folded_active_descendant_highlights_nearest_visible_ancestor() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        assert!(state.toggle(state.epoch(), 1));
        assert_eq!(state.active_visible(), Some(1));
        assert_eq!(state.active_row(), Some(1));
        assert!(state.toggle(state.epoch(), 0));
        assert_eq!(state.active_visible(), Some(0));
        assert_eq!(state.active_row(), Some(0));
    }
    #[test]
    fn previous_document_callbacks_cannot_fold_jump_or_measure_new_document() {
        let mut state = state();
        let old_epoch = state.epoch();
        let old_stamp = measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        let document = parse("# New\n## Child\n", false, || false).unwrap();
        state.replace(Outline::from_document(&document));
        state.set_rendered(true);
        assert!(!state.toggle(old_epoch, 0));
        assert_eq!(state.jump(old_epoch, 0, 100.), None);
        assert!(!state.heading(old_stamp, 0, 30.));
        assert!(!state.finish(old_stamp, 0., 100., 300.));
        assert!(state.begin(old_epoch, 500., 100.).is_none());
    }
    #[test]
    fn source_mode_rejects_retired_rendered_controls() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        state.set_rendered(false);
        assert!(!state.toggle(state.epoch(), 0));
        assert_eq!(state.jump(state.epoch(), 1, 1200.), None);
        state.set_rendered(true);
        assert_eq!(state.jump(state.epoch(), 1, 1200.), None);
    }
    #[test]
    fn resize_or_font_reflow_replaces_all_old_geometry() {
        let mut state = state();
        let old = measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        let new = state.begin(state.epoch(), 250., 2400.).unwrap();
        assert_eq!(state.jump(state.epoch(), 1, 2100.), None);
        assert!(!state.heading(old, 1, 128.));
        for (block, top) in [12., 250., 1450., 2200.].into_iter().enumerate() { assert!(state.heading(new, block, top)); }
        state.finish(new, 800., 2100., 300.);
        assert_eq!(state.active_visible(), Some(1));
        assert_eq!(state.jump(state.epoch(), 2, 2100.), Some(1450.));
    }
    #[test]
    fn missing_or_out_of_order_measurements_never_guess_positions() {
        let mut state = state();
        let stamp = state.begin(state.epoch(), 600., 1500.).unwrap();
        state.heading(stamp, 0, 12.);
        state.finish(stamp, 100., 1200., 300.);
        assert_eq!(state.jump(state.epoch(), 0, 1200.), None);
        measure(&mut state, [12., 745., 128., 1200.], 800., 1200.);
        assert_eq!(state.active_visible(), None);
        assert_eq!(state.jump(state.epoch(), 1, 1200.), None);
    }
    #[test]
    fn invalid_numbers_and_unknown_blocks_are_rejected() {
        let mut state = state();
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0., -1.] {
            assert!(state.begin(state.epoch(), invalid, 1500.).is_none());
        }
        let stamp = state.begin(state.epoch(), 600., 1500.).unwrap();
        assert!(!state.heading(stamp, 99, 30.));
        for invalid in [f32::NAN, f32::INFINITY, -1., 1600.] { assert!(!state.heading(stamp, 0, invalid)); }
        measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        for invalid in [f32::NAN, f32::INFINITY, -1.] { assert_eq!(state.jump(state.epoch(), 0, invalid), None); }
    }
    #[test]
    fn hidden_and_leaf_controls_cannot_mutate_fold_state() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        assert!(!state.toggle(state.epoch(), 2));
        assert!(state.toggle(state.epoch(), 0));
        assert!(!state.toggle(state.epoch(), 1));
        assert_eq!(state.jump(state.epoch(), 1, 1200.), None);
        assert!(state.toggle(state.epoch(), 0));
        assert_eq!(state.jump(state.epoch(), 1, 1200.), Some(128.));
    }
    #[test]
    fn empty_documents_stay_empty_without_fake_targets() {
        let document = parse("text only", false, || false).unwrap();
        let mut state = State::default();
        state.replace(Outline::from_document(&document));
        state.set_rendered(true);
        let stamp = state.begin(state.epoch(), 500., 20.).unwrap();
        assert!(!state.finish(stamp, 0., 0., 300.));
        assert_eq!(state.active_row(), None);
        assert_eq!(state.jump(state.epoch(), 0, 0.), None);
    }
    #[test]
    fn repeating_same_scroll_does_not_request_an_animation_loop() {
        let mut state = state();
        measure(&mut state, [12., 128., 745., 1200.], 800., 1200.);
        let stamp = state.begin(state.epoch(), 600., 1500.).unwrap();
        for (block, top) in [12., 128., 745., 1200.].into_iter().enumerate() { state.heading(stamp, block, top); }
        assert!(!state.finish(stamp, 800., 1200., 300.));
    }
    #[test]
    fn directory_height_does_not_consume_short_reading_viewports() {
        assert_eq!(directory_budget(80., 13., 8.), 0.);
        assert!(directory_budget(600., 13., 8.) <= 104.);
        assert!(directory_budget(250., 13., 8.) < 250. * 0.35);
    }
    #[test]
    fn unmeasured_and_invalid_directory_dimensions_are_zero() {
        for invalid in [f32::NAN, f32::INFINITY, -1., 0.] {
            assert_eq!(directory_budget(invalid, 13., 8.), 0.);
        }
        assert_eq!(directory_budget(500., f32::NAN, 8.), 0.);
        assert_eq!(directory_budget(500., 13., -1.), 0.);
    }
    #[test]
    fn duplicate_titles_dispatch_to_different_measured_blocks() {
        let document = parse("# Same\n# Same\n", false, || false).unwrap();
        let mut state = State::default(); state.replace(Outline::from_document(&document)); state.set_rendered(true);
        let stamp = state.begin(state.epoch(), 500., 900.).unwrap();
        state.heading(stamp, 0, 12.); state.heading(stamp, 1, 700.);
        state.finish(stamp, 0., 800., 100.);
        assert_eq!(state.jump(state.epoch(), 0, 800.), Some(12.));
        assert_eq!(state.jump(state.epoch(), 1, 800.), Some(700.));
    }
    #[test]
    fn long_heading_jump_uses_no_fragment_url_budget() {
        let source = format!("# {}\n", "\u{4e2d}".repeat(2000));
        let document = parse(&source, false, || false).unwrap();
        assert!(document.blocks[0].anchor.as_ref().unwrap().len() > 2048);
        let mut state = State::default(); state.replace(Outline::from_document(&document)); state.set_rendered(true);
        let stamp = state.begin(state.epoch(), 250., 900.).unwrap(); state.heading(stamp, 0, 12.);
        state.finish(stamp, 0., 800., 100.);
        assert_eq!(state.jump(state.epoch(), 0, 800.), Some(12.));
    }
}
