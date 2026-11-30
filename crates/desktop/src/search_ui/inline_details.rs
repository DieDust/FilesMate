//! Standalone Quick details policy. Paint input only: no I/O or action authority.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Query<Ticket> {
    pub ticket: Ticket,
    pub generation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct View<Ticket> {
    pub query: Query<Ticket>,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Split {
    pub list: f32,
    pub gap: f32,
    pub details: f32,
}

/// Inputs are the existing result body (after inset), never native bounds.
/// Details never enlarge it; short and narrow windows keep the full list.
pub(crate) fn split(width: f32, height: f32, text_scale: f32) -> Option<Split> {
    if !width.is_finite() || !height.is_finite() || !text_scale.is_finite() || text_scale <= 0.0 {
        return None;
    }
    // Do not take space away from the ordinary 620-DIP launcher.
    if width < 740.0 { return None; }
    let scale = text_scale.max(1.0);
    let gap = 14.0;
    let usable = width - gap;
    let list = usable * 0.52;
    let details = usable - list;
    if list < 300.0 * scale || details < 264.0 * scale || height < 160.0 * scale {
        return None;
    }
    Some(Split { list, gap, details })
}

/// Keep a square disclosure in the header only at widths where a details pane could fit.
pub(crate) fn header_slot(body_width: f32, free: f32, control: f32, chip: Option<f32>, gap: f32, scale: f32) -> Option<f32> {
    split(body_width, f32::MAX, scale)?;
    if [free, control, gap, chip.unwrap_or(0.)].iter().any(|v| !v.is_finite() || *v < 0.) || control < 1. { return None; }
    let editor = (5. * control).max(180.);
    let others = control + chip.unwrap_or(0.) + gap * if chip.is_some() { 3. } else { 2. };
    (free >= editor + others + control).then_some(control)
}

pub(crate) struct Intent<Ticket> {
    open_for: Option<Query<Ticket>>,
}
impl<Ticket: Copy + Eq> Default for Intent<Ticket> {
    fn default() -> Self {
        Self { open_for: None }
    }
}
impl<Ticket: Copy + Eq> Intent<Ticket> {
    pub fn is_open_for(&self, query: Query<Ticket>) -> bool {
        self.open_for == Some(query)
    }

    /// Explicit backdrop/window dismissal passes None; a changed full query
    /// ticket or generation retires the old intent permanently.
    pub fn retain_query(&mut self, current: Option<Query<Ticket>>) {
        if self.open_for != current {
            self.open_for = None;
        }
    }

    /// Call only from the dedicated accessible toggle, with its captured
    /// displayed view and a fresh read of the host's accepted view.
    pub fn toggle(&mut self, displayed: View<Ticket>, current: Option<View<Ticket>>, fit: Option<Split>) -> bool {
        if current != Some(displayed) || fit.is_none() {
            return false;
        }
        if self.open_for == Some(displayed.query) {
            self.open_for = None;
        } else {
            self.open_for = Some(displayed.query);
        }
        true
    }

    pub fn details<'a, RowId: Eq, File: Eq>(
        &self,
        current: Option<View<Ticket>>,
        fit: Option<Split>,
        primary: Option<(&RowId, &File)>,
        row: Option<Candidate<'a, Ticket, RowId, File>>,
    ) -> Option<Text<'a>> {
        let current = current?;
        fit?;
        if self.open_for != Some(current.query) {
            return None;
        }
        let (primary_row, primary_file) = primary?;
        let row = row?;
        if row.view != current || !row.selected || !row.available
            || row.row_id != primary_row || row.file != primary_file || row.text.name.is_empty()
        {
            return None;
        }
        Some(row.text)
    }
}

/// From a host-accepted projection only, never raw search hits. The identities
/// are used solely for equality; they do not become actions or output text.
pub(crate) struct Candidate<'a, Ticket, RowId, File> {
    pub view: View<Ticket>,
    pub row_id: &'a RowId,
    pub file: &'a File,
    pub selected: bool,
    pub available: bool,
    pub text: Text<'a>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Text<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub parent: &'a str,
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEW: View<u64> = View { query: Query { ticket: 101, generation: 3 }, revision: 5 };
    const ROW: u64 = 2;
    const FILE: (u64, u64, &str) = (1, 5, r"C:\项目\事实.txt");
    #[test]
    fn property_icon_fits_without_displacing_existing_controls() {
        assert_eq!(header_slot(790., 750., 35., None, 6., 1.), Some(35.));
        assert_eq!(header_slot(790., 750., 35., Some(168.), 6., 1.), Some(35.));
        assert_eq!(header_slot(580., 550., 35., None, 6., 1.), None);
        assert_eq!(header_slot(790., 380., 70., Some(168.), 8., 1.), None);
        assert_eq!(header_slot(790., f32::NAN, 35., None, 4., 1.), None);
    }
    fn fit() -> Option<Split> { split(780.0, 230.0, 1.0) }
    fn row() -> Candidate<'static, u64, u64, (u64, u64, &'static str)> {
        Candidate {
            view: VIEW, row_id: &ROW, file: &FILE, selected: true, available: true,
            text: Text { name: "事实.txt", kind: "TXT", parent: r"C:\项目" },
        }
    }
    fn present(row: Candidate<'static, u64, u64, (u64, u64, &'static str)>,
        current: Option<View<u64>>, fit: Option<Split>, intent: &Intent<u64>,
    ) -> Option<Text<'static>> {
        intent.details(current, fit, Some((&ROW, &FILE)), Some(row))
    }
    #[test]
    fn default_off_explicit_toggle_closes() {
        let mut i = Intent::default();
        assert_eq!(present(row(), Some(VIEW), fit(), &i), None);
        assert!(i.toggle(VIEW, Some(VIEW), fit()));
        assert_eq!(present(row(), Some(VIEW), fit(), &i), Some(row().text));
        assert!(i.toggle(VIEW, Some(VIEW), fit()));
        assert_eq!(present(row(), Some(VIEW), fit(), &i), None);
    }
    #[test]
    fn rejected_click_does_not_enable_when_widening_later() {
        let mut i = Intent::default();
        assert!(!i.toggle(VIEW, Some(VIEW), None));
        assert!(!i.toggle(VIEW, None, fit()));
        assert!(!i.toggle(VIEW, Some(View { revision: 8, ..VIEW }), fit()));
        assert_eq!(present(row(), Some(VIEW), fit(), &i), None);
    }
    #[test]
    fn accepted_revision_or_primary_change_never_reuses_old_payload() {
        let mut i = Intent::default();
        i.toggle(VIEW, Some(VIEW), fit());
        let now = View { revision: 6, ..VIEW };
        assert_eq!(present(row(), Some(now), fit(), &i), None);
        let mut fresh = row();
        fresh.view = now;
        assert_eq!(present(fresh, Some(now), fit(), &i), Some(row().text));
        let mut lookalike = row();
        lookalike.file = &(1, 6, r"D:\项目\事实.txt");
        assert_eq!(present(lookalike, Some(VIEW), fit(), &i), None);
        let mut other_row = row();
        other_row.row_id = &9;
        assert_eq!(present(other_row, Some(VIEW), fit(), &i), None);
    }
    #[test]
    fn loading_unavailable_no_selection_or_narrow_show_no_payload() {
        let mut i = Intent::default();
        i.toggle(VIEW, Some(VIEW), fit());
        assert_eq!(present(row(), None, fit(), &i), None);
        assert_eq!(present(row(), Some(VIEW), None, &i), None);
        assert_eq!(i.details(Some(VIEW), fit(), None, Some(row())), None);
        assert_eq!(i.details(Some(VIEW), fit(), Some((&ROW, &FILE)), None), None);
        let mut r = row();
        r.available = false;
        assert_eq!(present(r, Some(VIEW), fit(), &i), None);
        let mut r = row();
        r.selected = false;
        assert_eq!(present(r, Some(VIEW), fit(), &i), None);
    }
    #[test]
    fn query_change_or_close_retires_intent() {
        for next in [None, Some(Query { generation: 4, ..VIEW.query }), Some(Query { ticket: 102, ..VIEW.query })] {
            let mut i = Intent::default();
            i.toggle(VIEW, Some(VIEW), fit());
            i.retain_query(next);
            assert_eq!(present(row(), Some(VIEW), fit(), &i), None);
        }
    }
    #[test]
    fn width_height_and_text_scale_preserve_existing_bounds() {
        let s = fit().unwrap();
        assert!((s.list+s.gap+s.details-780.0).abs() < 0.001);
        assert_eq!(s.gap, 14.0);
        assert_eq!(split(590.0, 230.0, 1.0), None);
        assert_eq!(split(780.0, 159.0, 1.0), None);
        assert_eq!(split(780.0, 230.0, 1.4), None);
        assert_eq!(split(f32::NAN, 230.0, 1.0), None);
    }
}
