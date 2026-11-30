//! Shared calendar dates use the query parser's existing local-day rules.
use gpui::{prelude::*, *};
use fm_contracts::ThemeSnapshot;

pub fn today() -> String {
    let (y, m, d) = fm_platform_windows::local_today();
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn bounds(value: &str) -> (String, String) {
    if value.trim().is_empty() { return (String::new(), String::new()); }
    match fm_query::syntax::local_window(value, &today()) {
        Ok((a, b)) => (format_day(a), format_day(b - 1)),
        Err(_) => (String::new(), String::new()),
    }
}
fn format_day(day: i64) -> String {
    let (y, m, d) = fm_query::syntax::civil_date(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Empty endpoints keep the existing backend grammar, without inventing new query syntax.
pub fn range(start: &str, end: &str) -> Result<String, String> {
    let (start, end) = (start.trim(), end.trim());
    if start.is_empty() && end.is_empty() { return Ok(String::new()); }
    let a = if start.is_empty() { "1970-01-01" } else { start };
    let b = if end.is_empty() { "9999-12-30" } else { end };
    let value = format!("{a}..{b}");
    fm_query::syntax::local_window(&value, &today())?;
    Ok(value)
}

#[derive(Clone, Copy, Debug)]
pub struct Month { pub year: i32, pub month: u16 }
impl Month {
    pub fn for_text(text: &str) -> Self {
        let date = if fm_query::syntax::local_window(text, &today()).is_ok() {
            text.to_owned()
        } else { today() };
        let (a, _) = fm_query::syntax::local_window(&date, &today()).unwrap();
        let (year, month, _) = fm_query::syntax::civil_date(a);
        Self { year, month }
    }
    pub fn shift(self, delta: i32) -> Option<Self> {
        let total = self.year * 12 + self.month as i32 - 1 + delta;
        let year = total.div_euclid(12);
        (1970..=9999).contains(&year).then_some(Self {
            year, month: (total.rem_euclid(12) + 1) as u16,
        })
    }
    pub fn cells(self) -> Vec<Option<String>> {
        let first = format!("{:04}-{:02}-01", self.year, self.month);
        let (day, _) = fm_query::syntax::local_window(&first, &today()).unwrap();
        // Monday first, matching the shared date inputs and local-day parser.
        let offset = (day + 3).rem_euclid(7);
        (0..42).map(|i| {
            let (y, m, d) = fm_query::syntax::civil_date(day - offset + i);
            (y == self.year && m == self.month && !(y == 9999 && m == 12 && d == 31))
                .then(|| format!("{y:04}-{m:02}-{d:02}"))
        }).collect()
    }
}

/// Callers supply semantic buttons; every calendar keeps the common font and spacing.
pub fn grid(cells: Vec<AnyElement>, t: &ThemeSnapshot) -> Div {
    let mut body = div().flex().flex_col().gap(px(t.gap / 4.));
    body = body.child(div().flex().children(
        [fm_settings::localization::tr("一"), fm_settings::localization::tr("二"), fm_settings::localization::tr("三"), fm_settings::localization::tr("四"), fm_settings::localization::tr("五"), fm_settings::localization::tr("六"), fm_settings::localization::tr("日")].into_iter().map(|label|
            div().flex_1().text_center().text_color(rgb(t.muted)).child(label))
    ));
    let mut cells = cells.into_iter();
    for _ in 0..6 {
        body = body.child(div().flex().gap(px(t.gap / 4.)).children(cells.by_ref().take(7)));
    }
    body
}
