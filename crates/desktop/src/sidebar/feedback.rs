//! Splitter visual state never gates pointer admission or owner drag capture.
#[derive(Clone, Copy, Default)]
pub(crate) struct Feedback {
    pub hovered: bool,
    pub armed: bool,
    pub pressed: bool,
    pub generation: u64,
}
impl Feedback {
    pub fn hover(&mut self, over: bool) -> Option<u64> {
        // Leaving only clears visual press feedback. The owner still captures
        // an active resize and supplies its independent dragging flag.
        if !over { self.pressed = false; }
        if self.hovered == over {
            return None;
        }
        self.hovered = over;
        self.armed = false;
        self.generation = self.generation.wrapping_add(1);
        over.then_some(self.generation)
    }
    pub fn arm(&mut self, generation: u64) -> bool {
        if self.hovered && self.generation == generation {
            self.armed = true;
            true
        } else {
            false
        }
    }
}

/// Splitter feedback is compact ink only; the hit rectangle never has a fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Appearance { Idle, Hover, Focus, Pressed, Dragging }
impl Appearance {
    pub fn visible(self) -> bool { self != Self::Idle }
    pub fn accent(self) -> bool { matches!(self, Self::Focus | Self::Pressed | Self::Dragging) }
    pub fn alpha(self) -> f32 {
        match self { Self::Idle => 0., Self::Hover => 0.65, Self::Focus => 0.82,
            Self::Pressed | Self::Dragging => 1. }
    }
}
/// Pointer clicks may retain logical focus after leave. Only keyboard focus
/// needs persistent ink; missing modality metadata keeps accessibility fallback.
pub(crate) fn focus_visible(focused: bool, keyboard: Option<bool>) -> bool {
    focused && keyboard.unwrap_or(true)
}
impl Feedback {
    pub fn appearance(self, focused: bool, dragging: bool, active: bool, inside: bool) -> Appearance {
        if !active { Appearance::Idle }
        else if dragging { Appearance::Dragging }
        else if self.pressed && inside { Appearance::Pressed }
        else if focused { Appearance::Focus }
        else if self.hovered && inside { Appearance::Hover }
        else { Appearance::Idle }
    }
}
