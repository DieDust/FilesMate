//! One width budget for the complete workspace, never one deduction per pane.
const DEFAULT_WIDTH: f32 = 280.;
const MIN_WIDTH: f32 = 240.;
const MIN_FILE_WIDTH: f32 = 112.;
const MAX_PREVIEW_RATIO: f32 = 0.70;
pub const HIT_WIDTH: f32 = 8.;

pub struct WidthBudget {
    whole: f32,
    pub min: f32,
    pub max: f32,
}

impl WidthBudget {
    pub fn new(whole: f32, available: f32) -> Self {
        let max = (whole * MAX_PREVIEW_RATIO).min(available - MIN_FILE_WIDTH - HIT_WIDTH).max(0.);
        Self { whole, min: MIN_WIDTH.min(max), max }
    }

    pub fn display(&self, ratio: Option<f32>) -> f32 {
        self.clamp(ratio.map_or(DEFAULT_WIDTH, |ratio| self.whole * ratio))
    }

    pub fn clamp(&self, width: f32) -> f32 {
        width.clamp(self.min, self.max)
    }

    pub fn ratio(&self, width: f32) -> f32 {
        self.clamp(width) / self.whole.max(1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_width_and_seventy_percent_limit_follow_the_workspace() {
        let small = WidthBudget::new(1040., 860.);
        let large = WidthBudget::new(2160., 1920.);
        assert_eq!(small.display(None), 280.);
        assert_eq!(large.display(None), 280.);
        let maximum = small.ratio(900.);
        assert_eq!(maximum, MAX_PREVIEW_RATIO);
        assert_eq!(small.display(Some(maximum)), 728.);
        assert_eq!(large.display(Some(maximum)), 1512.);
        assert_eq!(large.clamp(20.), MIN_WIDTH);
    }
    #[test]
    fn constrained_windows_reserve_the_file_list_without_losing_the_ratio() {
        for available in [120., 180., 240., 280., 400., 640., 900.] {
            let displayed = WidthBudget::new(1000., available).display(Some(MAX_PREVIEW_RATIO));
            assert!(displayed >= 0. && displayed + MIN_FILE_WIDTH + HIT_WIDTH <= available);
        }
        let chosen = Some(MAX_PREVIEW_RATIO);
        assert_eq!(WidthBudget::new(700., 450.).display(chosen), 330.);
        assert_eq!(WidthBudget::new(1100., 910.).display(chosen), 770.);
        assert_eq!(WidthBudget::new(160., 80.).display(None), 0.);
    }
}
