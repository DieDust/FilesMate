//! Shared button color and feedback. Owners retain size, actions and focus.
use fm_contracts::ThemeSnapshot;
use gpui::{prelude::*, *};

#[derive(Clone, Copy)]
pub(crate) enum Tone { Quiet, Neutral, Primary, Selected, Danger, DangerSolid }

pub(crate) struct Face {
    pub(crate) fill: u32,
    pub(crate) ink: u32,
    pub(crate) border: u32,
    enabled: bool,
    pub(crate) hover: u32,
    pressed: u32,
}

impl Face {
    pub(crate) fn new(t: &ThemeSnapshot, tone: Tone, enabled: bool) -> Self {
        use super::{SurfaceRole, blend, color_math, ink};
        use Tone::*;
        let (fill, foreground, border) = match tone {
            Quiet => (t.panel, t.text, t.panel),
            Neutral => (t.panel, t.text, t.border),
            Primary => (t.accent, t.on_accent, t.accent),
            Selected => (ink(t, SurfaceRole::FileSelected), t.text, t.border),
            Danger => (blend(t.danger, t.panel, 0.09), t.danger, blend(t.danger, t.border, 0.45)),
            DangerSolid => (t.danger, t.on_accent, t.danger),
        };
        if !enabled {
            return Self { fill: t.canvas, ink: t.disabled, border: t.border, enabled, hover: fill, pressed: fill };
        }
        let foreground = color_math::readable(foreground, fill, 4.5);
        let (hover, pressed) = match tone {
            Primary | DangerSolid => (
                color_math::emphasized_fill(fill, foreground, false),
                color_math::emphasized_fill(fill, foreground, true),
            ),
            Selected => (ink(t, SurfaceRole::FileSelectedHover), blend(t.text, fill, 0.12)),
            Danger => (blend(t.danger, t.panel, 0.17), blend(t.danger, t.panel, 0.24)),
            Quiet | Neutral => (ink(t, SurfaceRole::ControlHover), blend(t.text, fill, 0.11)),
        };
        Self { fill, ink: foreground, border, enabled, hover, pressed }
    }

    pub(crate) fn feedback(&self, button: Stateful<Div>) -> Stateful<Div> {
        button.when(self.enabled, |button| button.cursor_pointer()
            .hover(|style| style.bg(rgb(self.hover)))
            .active(|style| style.bg(rgb(self.pressed))))
    }
}
