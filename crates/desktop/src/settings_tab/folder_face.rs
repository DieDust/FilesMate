//! Project the original front piece down around its existing bottom edge.
//! The SVG path, horizontal outline and gradients remain the original artwork.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrontFace {
    pub(crate) top: f32,
    pub(crate) height: f32,
}
impl FrontFace {
    pub(crate) fn new(edge: f32, progress: f32) -> Self {
        let edge = if edge.is_finite() { edge.max(0.) } else { 0. };
        let progress = if progress.is_finite() { progress.clamp(0., 1.) } else { 0. };
        let scale = 1. - 0.44 * progress;
        Self { top: edge * (114. / 128.) * (1. - scale), height: edge * scale }
    }
    #[cfg(test)]
    fn project_y(self, edge: f32, original_y: f32) -> f32 {
        self.top + self.height * original_y / edge
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_front_starts_unchanged_and_opens_down_around_the_original_bottom() {
        for edge in [32., 48., 96., 128., 256.] {
            let pivot = edge * 114. / 128.;
            let closed = FrontFace::new(edge, 0.);
            assert_eq!(closed.top, 0.);
            assert_eq!(closed.height, edge);
            let mut previous_top = edge * 50. / 128.;
            for step in 0..=20 {
                let face = FrontFace::new(edge, step as f32 / 20.);
                assert!((face.project_y(edge, pivot)-pivot).abs()<0.001);
                let top = face.project_y(edge, edge * 50. / 128.);
                assert!(top+0.001>=previous_top);
                previous_top=top;
                assert!(face.height>=edge*0.559 && face.height<=edge);
            }
            assert!(previous_top>edge*0.60 && previous_top<edge*0.62);
        }
    }
    #[test]
    fn projection_clamps_invalid_progress_and_never_allocates_outside_finite_geometry() {
        assert_eq!(FrontFace::new(128., -1.).height,128.);
        assert_eq!(FrontFace::new(128., 2.).height,FrontFace::new(128.,1.).height);
        for (edge,progress) in [(f32::NAN,1.),(-5.,1.),(96.,f32::NAN)] {
            let face=FrontFace::new(edge,progress);
            assert!(face.top.is_finite() && face.height.is_finite());
            assert!(face.top>=0. && face.height>=0.);
        }
    }
}
