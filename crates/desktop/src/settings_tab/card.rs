use crate::{Browser, ui_style};
use gpui::{prelude::*, *};
impl Browser {
    pub(crate) fn settings_heading(&self, title: &str, description: &str, cx: &App) -> Div {
        let t = self.theme.read(cx);
        let m = ui_style::Metrics::new(t);
        let design = self.settings_design(cx);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(m.gap / 2.))
            .child(
                div()
                    .text_size(px(design.heading))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(t.text))
                    .line_height(relative(1.3))
                    .child(title.to_owned()),
            )
            .when(!description.is_empty(), |d| d.child(
                div().text_size(px(design.description)).line_height(relative(1.45))
                    .text_color(rgb(t.muted)).child(description.to_owned()),
            ))
    }
    pub(crate) fn settings_section(&self, title: &str, cx: &App) -> Div {
        let t = self.theme.read(cx);
        let design = self.settings_design(cx);
        div()
            .w_full()
            .pt(px(design.card_gap))
            .pb(px(design.card_gap / 2.))
            .text_size(px(design.card_title))
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.35))
            .text_color(rgb(t.text))
            .child(title.to_owned())
    }
    pub(crate) fn settings_row(
        &self,
        title: &str,
        description: &str,
        action: AnyElement,
        width: f32,
        cx: &App,
    ) -> Div {
        self.settings_row_sized(title, description, action, width, 184., cx)
    }
    pub(crate) fn settings_row_sized(&self, title: &str, description: &str, action: AnyElement,
        width: f32, action_width: f32, cx: &App) -> Div {
        let d = self.settings_design(cx);
        let inner = (width - d.card_padding * 2. - 2.).max(0.);
        div().w_full().min_w_0().flex_none().px(px(d.card_padding))
            .child(self.settings_content_row(title,description,inner,action_width,action,cx))
    }

    pub(crate) fn settings_group(
        &self,
        id: &'static str,
        rows: Vec<Div>,
        cx: &App,
    ) -> Stateful<Div> {
        let t = self.theme.read(cx);
        let m = ui_style::Metrics::new(t);
        let divider = ui_style::blend(t.border, t.panel, 0.56);
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(crate::ui_style::surface(&t, t.panel))
            .border_1()
            .border_color(rgb(ui_style::blend(t.border, t.panel, 0.56)))
            .rounded(px(m.card_radius))
            .shadow(vec![ui_style::elevation::control(&t)])
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                div()
                    .w_full()
                    .when(i > 0, |d| {
                        d.child(
                            div()
                                .mx(px(m.settings_row_padding_x))
                                .h(px(1.))
                                .bg(rgb(divider)),
                        )
                    })
                    .child(row)
            }))
    }
}
