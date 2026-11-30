//! Hidden-file presentation only. No permission, link, visibility or hit policy.
//! The caller applies icon alpha before composing the checkbox and text alpha
//! to skin-derived foreground ink; never apply either to an entire item row.
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const HIDDEN_ICON_OPACITY: f32 = 0.48;
const HIDDEN_TEXT_OPACITY: f32 = 0.82;
const EMPHASIZED_HIDDEN_TEXT_OPACITY: f32 = 0.94;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HiddenPresentation {
    pub icon_opacity: f32,
    pub text_opacity: f32,
}

pub(super) fn for_attributes(attributes: Option<u32>, emphasized: bool) -> HiddenPresentation {
    if attributes.is_some_and(|value| value & FILE_ATTRIBUTE_HIDDEN != 0) {
        HiddenPresentation {
            icon_opacity: HIDDEN_ICON_OPACITY,
            text_opacity: if emphasized { EMPHASIZED_HIDDEN_TEXT_OPACITY } else { HIDDEN_TEXT_OPACITY },
        }
    } else {
        HiddenPresentation { icon_opacity: 1., text_opacity: 1. }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_and_non_hidden_attributes_keep_existing_ink() {
        for attributes in [None, Some(0), Some(0x1), Some(0x4), Some(0x10), Some(0x400), Some(0x415)] {
            for emphasized in [false, true] {
                assert_eq!(for_attributes(attributes, emphasized), HiddenPresentation { icon_opacity: 1., text_opacity: 1. });
            }
        }
    }

    #[test]
    fn hidden_is_the_mask_value_two_including_other_attributes() {
        for attributes in [0x2, 0x3, 0x6, 0x12, 0x402, u32::MAX] {
            let paint = for_attributes(Some(attributes), false);
            assert_eq!(paint.icon_opacity, 0.48);
            assert!(paint.text_opacity >= 0.8 && paint.text_opacity < 1.);
        }
    }

    #[test]
    fn emphasis_keeps_text_more_readable_without_changing_icon_identity() {
        let idle = for_attributes(Some(0x2), false);
        let emphasized = for_attributes(Some(0x2), true);
        assert_eq!(idle.icon_opacity, emphasized.icon_opacity);
        assert!(emphasized.text_opacity > idle.text_opacity);
        assert!(emphasized.text_opacity >= 0.9 && emphasized.text_opacity < 1.);
    }
}
