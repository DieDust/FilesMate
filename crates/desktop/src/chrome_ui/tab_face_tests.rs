//! Real Rust component regressions for the unified build. NOT_RUN on source-only line.
use ::core::prelude::v1::test;
use super::*;

#[test]
fn hidden_tab_icons_free_both_the_slot_and_its_gap() {
    assert_eq!(tab_icon_advance(false), 0.);
    for text_width in [0., 40., 168.] {
        assert_eq!(tab_caption_width(text_width, true) - tab_caption_width(text_width, false),
            crate::chrome_ui::ChromeRoles::TAB_ICON_SLOT + TAB_FACE_GAP);
    }
}

#[test]
fn active_and_inactive_preview_widths_match_the_existing_strip_policy() {
    for width in [76., 121., 134.5, 170.] {
        assert_eq!(tab_face_width(width, true), width);
        assert_eq!(tab_face_width(width, false), (width - 6.75).max(76.));
    }
}

#[test]
fn preview_root_keeps_face_dimensions_without_padding_or_element_identity() {
    for skin in [fm_contracts::Skin::Light, fm_contracts::Skin::Dark, fm_contracts::Skin::Forest] {
        let theme = ThemeSnapshot::new(skin, 1);
        for active in [false, true] {
            let mut preview = tab_drag_preview("Managed", Some(div().into_any_element()), active, 170., &theme, true);
            assert!(Element::id(&preview).is_none());
            assert_eq!(preview.style().size.width, Some(px(tab_face_width(170., active)).into()));
            assert_eq!(preview.style().size.height, Some(px(super::super::metrics(&theme).tab_height).into()));
            let mut live = tab_on_surface_in_strip("live-only", "Managed", div().into_any_element(),
                tab_close_face(&theme).into_any_element(), active, 170., &theme, theme.panel,
                TabStripDivider::default(), true, &[]);
            assert_eq!(live.style().size.width, preview.style().size.width);
            assert_eq!(live.style().size.height, preview.style().size.height);
        }
    }
}

#[test]
fn passive_close_keeps_twenty_four_dip_slot_without_a_second_command_identity() {
    let theme = ThemeSnapshot::new(fm_contracts::Skin::Light, 1);
    let mut close = tab_close_face(&theme);
    assert!(Element::id(&close).is_none());
    assert_eq!(close.style().size.width, Some(px(24.).into()));
    assert_eq!(close.style().size.height, Some(px(24.).into()));
}

#[test]
fn comfortable_tabs_leave_vertical_breathing_room() {
 let t=ThemeSnapshot::new(fm_contracts::Skin::Light,1);
 let m=super::super::metrics(&t);
 assert_eq!(m.title_height,44.);assert_eq!(m.tab_height,38.);
 assert!(m.title_height-m.tab_height>=6.);
 assert!(m.tab_height>=super::super::ChromeRoles::TAB_CLOSE_SLOT+12.);
}

#[test]
fn split_groups_reserve_only_insets_and_real_controls() {
    assert_eq!(pane_tab_reserve(false, false), 12.);
    assert_eq!(pane_tab_reserve(false, true), 12. + crate::chrome_ui::ChromeRoles::TAB_CLOSE_SLOT);
    assert_eq!(pane_tab_reserve(true, true), 12. + 22. + 2. + 22.);
}

#[test]
fn two_to_four_pane_titles_share_space_without_squashing_short_names() {
    let fit = |widths: &[f32], room: f32| {
        let mut parts = widths.iter().map(|&width| PaneTabCaption {
            text: String::new(), selected: false, width,
        }).collect::<Vec<_>>();
        fit_pane_captions(&mut parts, room);
        parts.into_iter().map(|c| c.width).collect::<Vec<_>>()
    };
    assert_eq!(fit(&[50., 56.], 180.), vec![50., 56.]);
    assert_eq!(fit(&[50., 600.], 160.), vec![50., 110.]);
    assert_eq!(fit(&[240., 52., 430.], 232.), vec![90., 52., 90.]);
    assert_eq!(fit(&[80., 120., 46., 200.], 144.), vec![36.; 4]);
    // An inline editor has its own width. The other three share the remainder.
    assert_eq!(fit(&[50., 0., 75., 400.], 205.), vec![50., 0., 75., 80.]);
    assert_eq!(fit(&[55., 0., 300.], 0.), vec![0.; 3]);
}
