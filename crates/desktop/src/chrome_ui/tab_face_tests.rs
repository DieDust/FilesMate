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
fn inactive_split_tabs_share_the_ordinary_transparent_face() {
    for skin in [fm_contracts::Skin::Light, fm_contracts::Skin::Dark, fm_contracts::Skin::Forest] {
        let mut theme = ThemeSnapshot::new(skin, 1);
        for explorer in [false, true] {
            theme.explorer = explorer;
            for count in 2..=4 {
                let group = (0..count).map(|i| PaneTabCaption {
                    text: format!("Pane {i}"), selected: i == 1, width: 100.,
                }).collect::<Vec<_>>();
                let face = |panes: &[PaneTabCaption]| tab_face(
                    "Tab", None, div().into_any_element(), false, 100. * count as f32,
                    &theme, Some(TabStripDivider::default()), true, panes, None, None,
                );
                let mut ordinary = face(&[]);
                let mut split = face(&group);
                let mut clear = div().bg(transparent_black());
                assert_eq!(split.style().background, ordinary.style().background);
                assert_eq!(split.style().background, clear.style().background);
            }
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
fn split_titles_use_equal_tracks_across_scripts_and_fractional_widths() {
    for count in 2..=4 {
        let mut parts = ["文件夹", "W", "Quarterly review", "調査"].iter().take(count).enumerate()
            .map(|(i, name)| PaneTabCaption {
                text: name.to_string(), selected: i == 1, width: [60., 46., 114., 51.][i],
            }).collect::<Vec<_>>();
        for pinned in [false, true] {
            let width = pane_group_width(&parts, pinned);
            assert!(width >= parts.iter().map(|c| c.width).fold(0., f32::max) * count as f32);
        }
        for room in [0., 144., 267.75, 503.5] {
            fit_pane_captions(&mut parts, room, None);
            for (i, part) in parts.iter().enumerate() {
                assert_eq!(part.width, room / count as f32);
                let stop = parts[..=i].iter().map(|c| c.width).sum::<f32>();
                assert!((stop - room * (i + 1) as f32 / count as f32).abs() < 0.001);
            }
        }
    }
}

#[test]
fn split_titles_keep_gutters_for_text_and_the_hover_close() {
    for text in [8., 24., 41.25, 260.] {
        let track = pane_caption_width(text);
        let inset = pane_caption_inset(track);
        assert_eq!(inset, 20.);
        assert!(track - inset * 2. >= text);
        assert!(inset > 16. + 3.);
    }
    assert_eq!(pane_caption_inset(42.), 8.);
    assert_eq!(pane_caption_inset(10.), 4.);
}

#[test]
fn inline_editor_returns_its_space_to_the_other_panes() {
    let mut group = (0..3).map(|_| PaneTabCaption {
        text: String::new(), selected: false, width: 40.,
    }).collect::<Vec<_>>();
    assert_eq!(PANE_EDIT_RESERVE, 12. + 22. + 2. + 22.);
    fit_pane_captions(&mut group, 300., Some((1, 168.)));
    assert_eq!(group.iter().map(|c| c.width).collect::<Vec<_>>(), [66., 168., 66.]);
    fit_pane_captions(&mut group, 300., None);
    assert!(group.iter().all(|c| c.width == 100.));
}
