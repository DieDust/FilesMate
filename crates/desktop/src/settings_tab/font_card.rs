//! Definite widths for the typography card, including its stacked field columns.
use gpui::{prelude::*, *};

pub(crate) struct FontCard {
    pub width: f32,
    pub fields_width: f32,
    pub column_width: f32,
    pub columns: bool,
    padding: f32,
    gap: f32,
}

impl FontCard {
    pub fn new(width: f32, padding: f32, gap: f32, font: f32, columns: bool) -> Self {
        let width = width.max(0.);
        let inner = (width - padding * 2. - 2.).max(0.);
        let fields_width = inner.min(gap * 90. * (font / 13.).max(1.));
        let column_width = if columns {
            (fields_width - gap * 3.).max(0.) / 2.
        } else {
            fields_width
        };
        Self {
            width,
            fields_width,
            column_width,
            columns,
            padding,
            gap,
        }
    }

    pub fn card(&self) -> Div {
        div()
            .w(px(self.width))
            .max_w_full()
            .min_w_0()
            .flex_none()
            .p(px(self.padding))
            .border_1()
            .flex()
            .flex_col()
            .gap(px(self.gap * 1.5))
    }

    pub fn fields(&self) -> Div {
        // Reflow no longer needs to resolve a chain of percentage widths through
        // auto-height columns. These widths come from the available viewport.
        div()
            .w(px(self.fields_width))
            .max_w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .when(!self.columns, |d| d.flex_col())
            .gap(px(self.gap * if self.columns { 3. } else { 1.5 }))
    }

    pub fn column(&self) -> Div {
        // flex_1 would allocate height after the fields switch to a column.
        // A field column keeps its content height and fills its calculated width.
        div()
            .w(px(self.column_width))
            .max_w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
    }
}
