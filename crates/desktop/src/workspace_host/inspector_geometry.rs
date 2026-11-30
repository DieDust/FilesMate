//! One width budget for the complete workspace, never one deduction per pane.
pub const MIN_WIDTH: f32 = 240.;
pub const MAX_WIDTH: f32 = 640.;
pub const HIT_WIDTH: f32 = 8.;
pub fn width(preferred: f32, available: f32) -> f32 {
    let available = available.max(0.);
    // Ordinary windows reserve 112 DIP for the file area (Pulse's list minimum).
    // Very narrow hosted surfaces retain their chosen panes and bounded scrolling.
    let budget = (available - 112. - HIT_WIDTH).max(160.).min(available);
    preferred.clamp(MIN_WIDTH, MAX_WIDTH).min(budget)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_inspector_keeps_its_default_and_existing_main_file_budget() {
        assert_eq!(width(280., 1200.), 280.);
        assert_eq!(width(1., 1200.), MIN_WIDTH);
        assert_eq!(width(900., 1200.), MAX_WIDTH);
        assert_eq!(width(280., 400.), 280.);
        for available in [280., 400., 640., 900., 1600.] {
            assert!(width(640., available) <= available - 112. - HIT_WIDTH);
        }
    }
    #[test]
    fn narrow_surfaces_never_force_the_inspector_outside_the_host() {
        for available in [0., 80., 160., 200., 240.] {
            let result = width(280., available);
            assert!(result >= 0. && result <= available);
        }
    }
}
