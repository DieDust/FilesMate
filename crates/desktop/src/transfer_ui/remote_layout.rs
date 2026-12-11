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
}
