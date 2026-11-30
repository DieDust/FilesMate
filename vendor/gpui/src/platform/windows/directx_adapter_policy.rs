//! Pure DXGI adapter ordering. Windows preference within a class is never reordered.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Class {
    HardwareCandidate,
    Software,
    Unclassified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Facts {
    pub(super) vendor: u32,
    pub(super) device: u32,
    pub(super) flags: u32,
    pub(super) luid: (u32, i32),
}

pub(super) fn classify(facts: Option<Facts>) -> Class {
    match facts {
        // Microsoft documents an unflagged Basic Display/WARP counterpart.
        // Other vendor/device IDs remain eligible, including integrated/virtual
        // GPUs: the generic policy does not pick by vendor, memory, or power class.
        Some(d) if d.flags & 2 != 0 || (d.vendor, d.device) == (0x1414, 0x008c) => Class::Software,
        Some(_) => Class::HardwareCandidate,
        None => Class::Unclassified,
    }
}

/// A hardware preference requires actual device readback. Absent or mismatched
/// metadata is not proof; it must not break an otherwise working fallback.
pub(super) fn preferred(requested: Option<Facts>, actual: Option<Facts>) -> bool {
    let Some(actual) = actual else { return false; };
    classify(Some(actual)) == Class::HardwareCandidate
        && classify(requested) != Class::Software
        && requested.is_none_or(|want| want.luid == actual.luid
            && (want.vendor, want.device) == (actual.vendor, actual.device))
}

/// Scan Windows order for a real hardware success, deferring known software.
/// If none works, preserve the original first viable software/unclassified slot.
/// At most one successfully created unclassified/fallback device stays retained.
pub(super) fn choose<T, R>(
    candidates: impl IntoIterator<Item = (Class, T)>,
    mut create: impl FnMut(T) -> Option<(bool, R)>,
) -> Option<R> {
    let mut deferred = Vec::new();
    let mut first_valid_fallback = None;
    for (index, (class, candidate)) in candidates.into_iter().enumerate() {
        if class == Class::Software {
            deferred.push((index, candidate));
            continue;
        }
        if let Some((is_preferred, selected)) = create(candidate) {
            if is_preferred {
                return Some(selected);
            }
            if first_valid_fallback.is_none() {
                first_valid_fallback = Some((index, selected));
            }
        }
    }
    for (index, candidate) in deferred {
        if first_valid_fallback.as_ref().is_some_and(|(earlier, _)| *earlier < index) {
            break;
        }
        if let Some((_, selected)) = create(candidate) {
            return Some(selected);
        }
    }
    first_valid_fallback.map(|(_, selected)| selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn facts(vendor: u32, device: u32, flags: u32, luid: u32) -> Facts {
        Facts { vendor, device, flags, luid: (luid, 0) }
    }
    fn run(items: &[(Option<Facts>, Option<(Option<Facts>, u8)>)]) -> (Option<u8>, Vec<usize>) {
        let mut tried = Vec::new();
        let selected = choose(items.iter().enumerate().map(|(i, (want, _))| (classify(*want), i)),
            |i| {
                tried.push(i);
                items[i].1.map(|(got, token)| (preferred(items[i].0, got), token))
            });
        (selected, tried)
    }

    #[test]
    fn keeps_windows_hardware_order_not_discrete_priority() {
        let soft = facts(0x1414, 0x008c, 2, 10);
        let intel = facts(0x8086, 0x46a8, 0, 11);
        let nvidia = facts(0x10de, 0x2d98, 0, 12);
        assert_eq!(run(&[(Some(soft), Some((Some(soft), 1))),
                         (Some(intel), Some((Some(intel), 2))),
                         (Some(nvidia), Some((Some(nvidia), 3)))]), (Some(2), vec![1]));
    }

    #[test]
    fn mini_five_basic_adapters_still_pick_same_luid() {
        let luids = [64586, 64528, 121607, 114540, 108749];
        let v = luids.into_iter().enumerate().map(|(i, luid)| {
            let d = facts(0x1414, 0x008c, if i == 0 { 2 } else { 0 }, luid);
            assert_eq!(classify(Some(d)), Class::Software);
            (Some(d), Some((Some(d), i as u8)))
        }).collect::<Vec<_>>();
        assert_eq!(run(&v), (Some(0), vec![0]));
    }

    #[test]
    fn unclassified_can_render_and_does_not_override_earlier_valid_software() {
        let soft = facts(0x1414, 0x008c, 0, 1);
        let video = facts(0x8086, 0x46a8, 0, 2);
        assert_eq!(run(&[(Some(soft), Some((Some(soft), 4))), (None, Some((None, 5)))]),
                   (Some(4), vec![1, 0]));
        assert_eq!(run(&[(None, Some((None, 5))), (Some(soft), Some((Some(soft), 4)))]),
                   (Some(5), vec![0]));
        assert_eq!(run(&[(Some(soft), None), (None, Some((Some(video), 5)))]),
                   (Some(5), vec![1]));
    }

    #[test]
    fn failed_or_wrong_hardware_does_not_take_software_fallback_down() {
        let soft0 = facts(0x1414, 0x008c, 0, 10);
        let soft1 = facts(0x1414, 0x008c, 2, 11);
        let bad = facts(0x8086, 0x46a8, 0, 12);
        let wrong = facts(0x8086, 0x46a8, 0, 13);
        assert_eq!(run(&[(Some(soft0), None), (Some(soft1), Some((Some(soft1), 2))),
                         (Some(bad), None), (Some(bad), Some((Some(wrong), 3)))]),
                    (Some(2), vec![2, 3, 0, 1]));
        assert_eq!(run(&[(None, None), (Some(soft0), None)]), (None, vec![0, 1]));
    }

    #[test]
    fn software_bit_applies_to_other_vendor_ids_without_dropping_unknown_devices() {
        let d = facts(0x1af4, 0x1050, 0, 2);
        assert!(preferred(Some(d), Some(d)));
        assert_eq!(classify(Some(Facts { flags: 2, ..d })), Class::Software);
        assert!(!preferred(Some(d), None));
        assert!(!preferred(Some(Facts { flags: 2, ..d }), Some(d)));
    }
}
