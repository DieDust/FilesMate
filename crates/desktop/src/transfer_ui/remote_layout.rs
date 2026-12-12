/// Geometry uses the final table width in logical pixels. Manual widths are kept in
/// drawer state so making the pane wider restores the user's column proportions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Rows {
    Table([f32; 4]),
    Details { separate_date: bool },
}

pub(super) fn rows(available: f32, minimum: [f32; 4], saved: Option<[f32; 4]>) -> Rows {
    let floor: f32 = minimum.iter().sum();
    if available < floor {
        return Rows::Details { separate_date: available < minimum[1..].iter().sum::<f32>() + 12. };
    }
    let mut widths = saved.unwrap_or(minimum);
    for (width, minimum) in widths.iter_mut().zip(minimum) {
        *width = width.max(minimum);
    }
    let total: f32 = widths.iter().sum();
    if total <= available {
        widths[0] += available - total;
    } else {
        let share = (available - floor) / (total - floor);
        for (width, minimum) in widths.iter_mut().zip(minimum) {
            *width = minimum + (*width - minimum) * share;
        }
    }
    Rows::Table(widths)
}

// The icon slots match the address row. Each child folder adds a separator,
// one inner gap and padding on both sides of its label.
pub(super) const GAP: f32 = 2.;
pub(super) const SEPARATOR: f32 = 10.;
pub(super) const BUTTON: f32 = 22.;
const SEGMENT: f32 = SEPARATOR + GAP + 8.;
const DEVICE_ICON: f32 = 13. + 8.;

#[derive(Debug)]
pub(super) struct Address {
    pub device: f32,
    pub root: f32,
    pub first_visible: usize,
    pub last: f32,
    pub root_offset: f32,
    pub edit: f32,
}

/// Width inside the header, excluding the close button. A missing device
/// caption means the sole share already names the device (WebDAV/SFTP).
pub(super) fn address(
    space: f32, device: f32, root: f32, multiple: bool, segments: &[f32], ellipsis: f32,
) -> Address {
    let nested = !segments.is_empty();
    let picker = if !multiple { 0. } else if nested { BUTTON + GAP } else { 9. + 3. };
    let base = DEVICE_ICON + GAP + 10. + picker;
    let peer = 5. + SEPARATOR + GAP;
    let path = segments.iter().map(|w| w + SEGMENT + GAP).sum::<f32>();
    let overflow = 8. + ellipsis;
    // Keep some blank space for editing, but give spare pixels to visible text first.
    let available = (space - GAP).max(0.);
    let desired = base + device + root + path + if device > 0. { peer } else { 0. };
    let edit = (available - desired).clamp(14., (space * 0.1).clamp(14., 40.));
    let available = (available - edit).max(0.);
    let last = segments.last().copied().unwrap_or(0.);
    let leaf = if nested { SEGMENT + GAP } else { 0. };
    let budget = |extra: f32| {
        let hidden = segments.len() > 1 && base + extra + root + path > available;
        let room = (available - base - extra - leaf - if hidden { overflow + GAP } else { 0. }).max(0.);
        room - last.min(room * 0.52)
    };
    // Retain the device icon and its tooltip when showing both captions
    // would leave only a few glyphs of the current directory.
    let show_peer = device > 0. && budget(peer) >= device.min(ellipsis * 3.) + root.min(ellipsis * 4.);
    let extra = if show_peer { peer } else { 0. };
    let room = budget(extra);
    let device = if show_peer { device.min((room - root).max(room * 0.38)) } else { 0. };
    let root = root.min((room - device).max(0.));
    let leading = base + extra + device + root;
    let mut first_visible = 0;
    let mut last_width = last;
    if nested && leading + path > available {
        let widths: Vec<_> = std::iter::once(leading)
            .chain(segments.iter().map(|width| width + SEGMENT)).collect();
        first_visible = crate::host_chrome::breadcrumb_suffix(&widths, GAP, overflow, available)
            .saturating_sub(1);
        let parents = segments[first_visible..].iter().rev().skip(1)
            .map(|width| width + SEGMENT + GAP).sum::<f32>();
        let skipped = if first_visible > 0 { overflow + GAP } else { 0. };
        last_width = last.min((available - leading - parents - skipped - leaf).max(0.));
    }
    Address { device, root, first_visible, last: last_width,
        root_offset: DEVICE_ICON + GAP + extra + device, edit }
}

pub(super) fn root_menu(space: f32, anchor: f32, widest: f32) -> (f32, f32) {
    // Popup border + padding, row padding, icon, two gaps, check mark.
    let width = (widest + 10. + 16. + 13. + 14. + 12.).max(210.).min(space.max(0.));
    (anchor.min((space - width).max(0.)), width)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_fit_at_each_breakpoint_and_after_a_manual_resize() {
        for scale in [1., 1.25, 1.5, 2.] {
            let minimum = [142., 70., 60., 106.].map(|width| width * scale);
            for width in [145., 200., 270., 320., 377., 378., 430., 600., 1000.] {
                for saved in [None, Some([520., 180., 68., 240.])] {
                    match rows(width, minimum, saved) {
                        Rows::Table(columns) => {
                            assert!((columns.iter().sum::<f32>() - width).abs() < 0.01);
                            assert!(columns.into_iter().zip(minimum).all(|(w, min)| w >= min));
                        }
                        Rows::Details { separate_date } => {
                            assert!(width < minimum.iter().sum());
                            assert_eq!(separate_date, width < minimum[1..].iter().sum::<f32>() + 12.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn root_uses_the_free_space_and_returns_it_after_resizing() {
        let wide = address(510., 172., 236., true, &[], 14.);
        assert_eq!((wide.device, wide.root), (172., 236.));
        assert_eq!(wide.edit, 38.);
        let slim = address(201., 172., 236., true, &[], 14.);
        assert!(slim.root < 236. && slim.root > 0.);
        assert!(slim.edit >= 14.);
        assert_eq!(address(800., 172., 236., true, &[], 14.).root, 236.);
        let same_server = address(350., 0., 260., false, &[], 16.);
        assert_eq!((same_server.device, same_server.root), (0., 260.));
    }

    #[test]
    fn address_preserves_the_leaf_and_edit_area_across_widths() {
        for scale in [1., 1.25, 1.5, 2.] {
            let (name, root, dots) = (102. * scale, 195. * scale, 14. * scale);
            for count in 0..=4 {
                let labels = [95. * scale, 130. * scale, 99. * scale, 400. * scale];
                let path = &labels[..count];
                for multiple in [true, false] {
                    for available in (156..=1400).step_by(3) {
                        let space = available as f32;
                        let bar = address(space, name, root, multiple, path, dots);
                        let picker = if !multiple { 0. } else if count == 0 { 12. } else { BUTTON + GAP };
                        let mut used = bar.root_offset + 10. + bar.root + picker + GAP + bar.edit;
                        if count > 0 {
                            assert!(bar.first_visible < count && bar.last > 0.);
                            if bar.first_visible > 0 { used += GAP + 8. + dots; }
                            used += path[bar.first_visible..count - 1].iter().sum::<f32>()
                                + (count - bar.first_visible) as f32 * (SEGMENT + GAP) + bar.last;
                        }
                        assert!(used <= space + 0.01, "{bar:?}, {used} > {space}");
                        assert!(bar.edit >= 14. && bar.root > 0.);
                        let (x, width) = root_menu(space, bar.root_offset, root * 2.);
                        assert!(x >= 0. && x + width <= space + 0.01);
                    }
                }
            }
        }
    }
}
