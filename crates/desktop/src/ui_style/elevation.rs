use fm_contracts::ThemeSnapshot;
use gpui::{BoxShadow, hsla, point, px};

#[derive(Clone, Copy)]
pub(crate) enum Elevation { Popover, Floating, Modal }

pub(crate) fn control(theme: &ThemeSnapshot) -> BoxShadow {
    layer(super::color_math::light_surface(theme.panel), 1., 4., 0., 0.06, 0.16)
}

fn layer(light: bool, y: f32, blur: f32, spread: f32, light_alpha: f32, dark_alpha: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(0., 0., 0., if light { light_alpha } else { dark_alpha }),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
    }
}

pub(crate) fn shadows(theme: &ThemeSnapshot, level: Elevation) -> Vec<BoxShadow> {
    use Elevation::*;
    let light = super::color_math::light_surface(theme.panel);
    let layer = |y, blur, spread, light_alpha, dark_alpha| layer(light, y, blur, spread, light_alpha, dark_alpha);
    match level {
        Popover => vec![layer(1., 2., 0., 0.05, 0.18), layer(6., 16., -2., 0.10, 0.28)],
        Floating => vec![layer(2., 6., 0., 0.06, 0.22), layer(10., 24., -3., 0.12, 0.35)],
        Modal => vec![layer(4., 10., 0., 0.08, 0.26), layer(16., 36., -4., 0.16, 0.43)],
    }
}
