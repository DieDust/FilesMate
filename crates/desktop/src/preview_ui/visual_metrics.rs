//! Proportions measured from approved boards 06/07/08, in logical pixels.
//! Keep the configured reading font; reduce chrome relative to it, never DPI twice.
#[derive(Clone,Copy,Debug)]
pub(crate) struct Metrics {
    pub title_font:f32, pub title_height:f32, pub mode_font:f32, pub mode_height:f32,
    pub toolbar_height:f32, pub action_edge:f32, pub title_icon:f32,
    pub row_height:f32, pub row_icon:f32,
    pub code_radius:f32, pub footer_height:f32,
    pub recovery_height:f32, pub primary_width:f32, pub secondary_width:f32,
}
impl Metrics {
    pub fn new(font:f32,details:f32)->Self {
        let title_font=font*14./13.;
        let title_height=(title_font*62./21.).ceil();
        Self {title_font,title_height,mode_font:title_font*18./21.,
            mode_height:(title_height*34./62.).round(),toolbar_height:(title_height*44./62.).ceil(),
            action_edge:(title_height*0.57).round(),title_icon:details,
            row_height:(details*2.).ceil(),row_icon:details,
            code_radius:details*0.3,footer_height:(details*2.).ceil(),
            recovery_height:(details*2.4).ceil(),primary_width:details*14.,secondary_width:details*7.}
    }
}
#[cfg(test)]mod tests {
    use super::*;
    #[test]fn approved_ratios_keep_body_text_and_scale_only_once(){
        for font in [13.,15.,18.] {let m=Metrics::new(font,font);
            assert!((m.mode_height/m.title_height-34./62.).abs()<0.025);
            assert!((m.toolbar_height/m.title_height-44./62.).abs()<0.025);
            assert_eq!(m.row_height,font*2.);assert_eq!(m.row_icon,font);
        }
    }
}
