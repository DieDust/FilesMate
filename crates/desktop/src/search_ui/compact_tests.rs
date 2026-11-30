use super::*;
#[test]
fn larger_shell_fits_seven_native_rows_and_constrained_work_areas() {
    let s=Style{query:51.,control:32.,row:52.,glyph_slot:32.,details:13.,gap:8.};
    let normal=Extent::new(s,7,500.,0.,0.,false);
    assert_eq!(normal.page_rows,7);
    assert_eq!(normal.scroll_limit,0.);
    let constrained=Extent::new(s,7,290.,0.,0.,false);
    assert!(constrained.window_height<=290. && constrained.page_rows<7 && constrained.scroll_limit>0.);
    assert_eq!(initial_fitted_width(1472,1920),1472);
    assert_eq!(initial_fitted_width(1472,1366),1366);
    assert_eq!(initial_anchor((-1366,0,1366,768),(1366,96)).0,-1366);
}
fn style() -> Style { Style { query:36., control:32., row:40., glyph_slot:32., details:12., gap:8. } }

#[test]
fn constraints_reserve_only_requested_result_height() {
    for (count, height, window) in [(0, 44., 100.), (1, 40., 96.)] {
        let x = Extent::new(style(), count, 500., 0., 0., false);
        assert_eq!(x.result_height, height);
        assert_eq!(x.window_height, window);
        assert!(x.window_height >= WINDOW_MINIMUM);
        assert_eq!(x.scroll_limit, 0.);
        assert_eq!(x.page_rows, 1);
    }
}
#[test]
fn shared_footer_owns_empty_and_progress_states_without_a_result_panel() {
    let s = style();
    assert_eq!(s.footer_control_height(), 24.);
    assert_eq!(s.footer_height(), 29.);
    let empty = Extent::for_content(s, 500., s.footer_height(), 0., 0.);
    let matched = Extent::for_content(s, 500., s.footer_height(), s.row, 0.);
    assert_eq!(empty.result_height, 0.);
    assert_eq!(empty.window_height, (s.chrome_height() + s.footer_height()).ceil());
    assert_eq!(matched.window_height - empty.window_height, s.row);
    assert_eq!(matched.scroll_limit, 0.);
}
#[test]
fn measured_empty_filter_message_removes_only_unused_status_space() {
    let s = style();
    let default = Extent::new(s, 0, 500., 196., 0., false);
    let compact = Extent::with_empty_status_height(s, 0, 500., 196., 0., false, 26.);
    assert_eq!(default.window_height - compact.window_height, 18.);
    assert_eq!(compact.content_height, 26.);
    assert_eq!(compact.result_height, 26.);
    assert_eq!(compact.scroll_limit, 0.);
    for rows in [1, 8, 50] {
        let ordinary = Extent::new(s, rows, 500., 196., 0., true);
        let measured = Extent::with_empty_status_height(s, rows, 500., 196., 0., true, 26.);
        assert_eq!(ordinary.content_height, measured.content_height);
        assert_eq!(ordinary.result_height, measured.result_height);
        assert_eq!(ordinary.scroll_limit, measured.scroll_limit);
    }
}
#[test]
fn contiguous_rows_grow_to_seven_then_scroll_without_reflowing_chrome() {
    let two = Extent::new(style(), 2, 500., 0., 0., false);
    assert_eq!(two.window_height, 136.);
    let many = Extent::new(style(), 50, 500., 0., 0., false);
    assert_eq!(many.window_height, 336.);
    assert_eq!(many.result_height, 280.);
    assert_eq!(many.content_height, 2000.);
    assert_eq!(many.scroll_limit, 1720.);
    assert_eq!(many.page_rows, 7);
    assert_eq!(Extent::new(style(), usize::MAX, 500., 0., 0., false).content_height, 2000.);
}

#[test]
fn continuation_footer_reserves_height_outside_the_scrolling_rows() {
    let s = style();
    let footer = s.footer_height();
    let mut layout = Extent::for_content(s, 500., footer, 50. * s.row, 0.);
    assert_eq!(layout.window_height, 336. + footer);
    assert_eq!(layout.result_height, 280.);
    assert_eq!(layout.scroll_limit, 1720.);
    layout.fit_manual(s, 176. + footer, footer);
    assert_eq!(layout.result_height, 120.);
    assert_eq!(layout.page_rows, 3);
    assert_eq!(layout.scroll_limit, 1880.);
}

#[test]
fn section_headings_leave_room_for_complete_result_rows() {
    let s = style();
    let heading = 22.;
    let layout = Extent::for_content(s, 500., s.footer_height(), 10. * s.row + heading, heading);
    assert_eq!(layout.result_height, VISIBLE_ROWS as f32 * s.row + heading);
    assert_eq!(layout.page_rows, VISIBLE_ROWS);
}
#[test]
fn query_and_result_text_share_the_same_column() {
    let s = style();
    let query_text = s.inset() + s.query_padding() + s.glyph_slot + s.gap;
    let result_text = s.inset() + s.row_padding() + s.glyph_slot + s.gap;
    assert_eq!(query_text, result_text);
    assert_eq!(query_text, 58.);
    assert_eq!(s.glyph_slot,32.);
}
#[test]
fn page_navigation_counts_all_visible_rows_without_a_trailing_gap() {
    let x = Extent::new(style(), 3, 500., 0., 0., false);
    assert_eq!(x.result_height, 120.);
    assert_eq!(x.page_rows, 3);
}
#[test]
fn fifty_to_one_or_empty_clears_old_scroll_even_with_same_query() {
    let mut scroll = ScrollState::default();
    assert_eq!(scroll.offset(Some((7,1)), -1000., 1720.), 0.);
    assert_eq!(scroll.offset(Some((7,1)), -1000., 1720.), -1000.);
    for count in [1,0] {
        let small = Extent::new(style(), count, 500., 0., 0., false);
        assert_eq!(scroll.offset(Some((7,1)), -1000., small.scroll_limit), 0.);
    }
}
#[test]
fn new_query_or_session_resets_offset_and_same_query_refresh_preserves_it() {
    let mut scroll = ScrollState::default();
    scroll.offset(Some((7,1)), 0., 1720.);
    assert_eq!(scroll.offset(Some((7,1)), -96., 1720.), -96.);
    assert_eq!(scroll.offset(Some((7,2)), -96., 1720.), 0.);
    assert_eq!(scroll.offset(Some((8,2)), -96., 1720.), 0.);
    assert_eq!(scroll.offset(None, -96., 1720.), 0.);
}
#[test]
fn loading_empty_view_does_not_reuse_previous_results_height() {
    let many = Extent::new(style(), 50, 500., 0., 0., false);
    let loading = Extent::new(style(), 0, 500., 0., 0., false);
    assert!(loading.result_height < many.result_height);
    assert_eq!(loading.window_height, 100.);
}
#[test]
fn inline_filter_consumes_content_space_without_stretching_results() {
    let s = style();
    let panel = s.popup_height(7,32.).min(280.);
    let popup = Extent::new(s, 1, 500., panel, 0., false);
    assert_eq!(popup.result_height, 40.);
    assert_eq!(popup.window_height, 96. + panel);
    assert_eq!(popup.window_height, popup.card_height);
    assert_eq!(Extent::new(s, 1, 500., 0., 0., false).window_height, 96.);
    let many = Extent::new(s, 50, 500., panel, 0., false);
    assert!(many.window_height <= 500.);
    assert!(many.result_height >= 40.);
    assert!(many.scroll_limit > 0.);
}
#[test]
fn fonts_and_small_work_areas_preserve_content_or_real_scroll() {
    for (query,control,row,details) in [(36.,32.,40.,10.), (36.,32.,40.,12.), (49.,45.,68.,20.)] {
        for limit in [280.,360.,500.] {
            let s = Style {query,control,row,glyph_slot:32.,details,gap:8.};
            for count in [0,1,2,8,50] {
                let x=Extent::new(s,count,limit,0.,0.,false);
                assert!(x.window_height <= limit);
                assert!(x.result_height > 0.);
                assert_eq!(x.scroll_limit,(x.content_height-x.result_height).max(0.));
                if x.content_height + s.chrome_height() <= limit && count <= VISIBLE_ROWS {
                    assert_eq!(x.scroll_limit,0.);
                }
            }
        }
    }
}
#[test]
fn growth_limit_uses_work_area_not_previous_small_window() {
    assert_eq!(height_limit(900.,100.,8.),500.);
    assert_eq!(height_limit(600.,300.,8.),284.);
    assert_eq!(height_limit(600.,590.,8.),WINDOW_MINIMUM);
}
#[test]
fn error_and_notice_are_included_in_scroll_range() {
    let x=Extent::new(style(),1,500.,0.,40.,true);
    assert_eq!(x.content_height,84.);
    assert_eq!(x.card_height,180.);
    assert_eq!(x.scroll_limit,0.);
}

#[test]
fn idle_query_has_no_empty_result_panel_height() {
    let s = style();
    let idle = Extent::with_empty_status_height(s, 0, 500., 0., 0., false, 0.);
    assert_eq!(idle.result_height, 0., "No query must not reserve an empty result panel");
    assert_eq!(idle.content_height, 0.);
    assert_eq!(idle.window_height, s.chrome_height().ceil());
    assert_eq!(idle.scroll_limit, 0.);
}

#[test]
fn quick_default_position_uses_foreground_work_area_not_virtual_origin() {
    assert_eq!(initial_anchor((-1920,40,1920,1040),(720,60)),(-1320,331));
    assert_eq!(initial_anchor((120,80,600,300),(720,500)),(120,80));
    assert_eq!(initial_anchor((0,0,1280,720),(600,100)),(340,201));
}
#[test]
fn resizing_launcher_preserves_height_and_changes_available_rows() {
    let s=style();
    let mut v=Extent::new(s,40,500.,0.,0.,false);
    v.fit_manual(s,618.,0.);
    assert_eq!(v.window_height,618.);
    assert!(v.page_rows>7);
    assert_eq!(v.scroll_limit,v.content_height-v.result_height);
    v.fit_manual(s,220.,240.);
    assert_eq!(v.window_height,220.);
    assert_eq!(v.result_height,0.);
    assert!(v.card_height>v.window_height);
    let mut idle=Extent::new(s,0,500.,0.,0.,false);idle.fit_manual(s,618.,0.);
    assert_eq!(idle.scroll_limit,0.);
}

#[test]
fn expansion_keeps_input_origin_and_allocates_only_results() {
    let s=style();
    let empty=Extent::with_empty_status_height(s,0,500.,0.,0.,false,0.);
    let hit=Extent::with_empty_status_height(s,2,500.,0.,0.,false,0.);
    assert_eq!(hit.window_height-empty.window_height,s.row*2.);
    assert_eq!(hit.card_height-hit.result_height,empty.card_height);
    assert_eq!(empty.result_height,0.);
    assert!(empty.window_height<80.);
}
