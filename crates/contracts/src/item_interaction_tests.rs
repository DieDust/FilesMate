use super::*;
use crate::Lane;

fn click(mode: ItemOpeningMode, time_ms: u64, click_count: usize, name_hit: bool) -> ItemClick {
    ItemClick {
        key: ItemKey {
            ticket: Ticket {
                session: 1,
                lane: Lane::Directory,
                generation: 1,
            },
            query_generation: 1,
            row: RowId(23),
            file: FileId {
                volume: 5,
                object: 81,
            },
        },
        mode,
        name_hit,
        available: true,
        selected_alone: true,
        modifiers: Default::default(),
        time_ms,
        click_count,
        position: [20., 40.],
    }
}
fn run(tracker: &mut ItemClickTracker, click: ItemClick) -> ClickDecision {
    tracker.click(click, ClickTiming::default())
}
#[test]
fn modes_only_open_on_their_expected_hits_and_do_not_repeat() {
    for mode in ItemOpeningMode::ALL {
        for name_hit in [false, true] {
            let mut tracker = ItemClickTracker::default();
            let first = run(&mut tracker, click(mode, 10, 1, name_hit));
            let second = run(&mut tracker, click(mode, 200, 2, name_hit));
            match mode {
                ItemOpeningMode::DoubleClick => {
                    assert!(!first.open);
                    assert!(second.open);
                }
                ItemOpeningMode::SingleClick => {
                    assert!(first.open);
                    assert!(!second.open);
                }
                ItemOpeningMode::NameClick => {
                    assert_eq!(first.open, name_hit);
                    assert!(!second.open);
                }
            }
            assert!(first.rename.is_none());
            assert!(second.rename.is_none());
        }
    }
}
#[test]
fn modifiers_or_unavailable_items_never_open_or_arm_rename() {
    for mode in ItemOpeningMode::ALL {
        for modifier in 0..5 {
            let mut tracker = ItemClickTracker::default();
            for (time, count) in [(10, 1), (200, 2), (900, 1)] {
                let mut event = click(mode, time, count, true);
                match modifier {
                    0 => event.modifiers.control = true,
                    1 => event.modifiers.shift = true,
                    2 => event.modifiers.alt = true,
                    3 => event.modifiers.command = true,
                    _ => event.available = false,
                }
                assert_eq!(run(&mut tracker, event), ClickDecision::default());
            }
        }
    }
}
#[test]
fn second_half_after_navigation_cannot_open_new_folder_under_pointer() {
    for mode in [ItemOpeningMode::SingleClick, ItemOpeningMode::NameClick] {
        let mut tracker = ItemClickTracker::default();
        assert!(run(&mut tracker, click(mode, 10, 1, true)).open);
        tracker.cancel_context();
        let mut changed = click(mode, 200, 1, true);
        changed.key.ticket.generation += 1;
        changed.key.file.object += 1;
        assert!(!run(&mut tracker, changed).open);
        changed.time_ms = 900;
        assert!(run(&mut tracker, changed).open);
    }
}
#[test]
fn double_click_requires_same_identity_generation_and_system_radius() {
    for kind in 0..5 {
        let mut tracker = ItemClickTracker::default();
        run(
            &mut tracker,
            click(ItemOpeningMode::DoubleClick, 10, 1, true),
        );
        let mut second = click(ItemOpeningMode::DoubleClick, 200, 2, true);
        match kind {
            0 => second.key.row = RowId(24),
            1 => second.key.file.object += 1,
            2 => second.key.query_generation += 1,
            3 => second.key.ticket.session += 1,
            _ => second.position[0] += 6.,
        }
        assert!(!run(&mut tracker, second).open);
    }
}
#[test]
fn double_press_reuses_the_first_release_and_consumes_one_open() {
    let mut tracker = ItemClickTracker::default();
    let first = click(ItemOpeningMode::DoubleClick, 10, 1, true);
    assert!(!run(&mut tracker, first).open);
    let second = click(ItemOpeningMode::DoubleClick, 200, 2, true);
    let mut different = second;
    different.key.file.object += 1;
    assert!(!tracker.accept_double_press(different, ClickTiming::default()));
    assert!(tracker.accept_double_press(second, ClickTiming::default()));
    assert!(!run(&mut tracker, second).open);
    assert!(!run(&mut tracker, different).open);
}

#[test]
fn slow_second_name_click_renames_only_after_double_click_window() {
    let mut tracker = ItemClickTracker::default();
    run(
        &mut tracker,
        click(ItemOpeningMode::DoubleClick, 10, 1, false),
    );
    let pending = run(
        &mut tracker,
        click(ItemOpeningMode::DoubleClick, 900, 1, true),
    )
    .rename
    .unwrap();
    assert!(!tracker.finish_rename(
        pending,
        1400,
        Some(pending.key),
        ItemOpeningMode::DoubleClick,
        true
    ));
    assert!(tracker.finish_rename(
        pending,
        1401,
        Some(pending.key),
        ItemOpeningMode::DoubleClick,
        true
    ));
    assert!(!tracker.finish_rename(
        pending,
        1500,
        Some(pending.key),
        ItemOpeningMode::DoubleClick,
        true
    ));
}
#[test]
fn ordinary_double_click_on_already_selected_name_beats_pending_rename() {
    let mut tracker = ItemClickTracker::default();
    run(
        &mut tracker,
        click(ItemOpeningMode::DoubleClick, 10, 1, true),
    );
    let pending = run(
        &mut tracker,
        click(ItemOpeningMode::DoubleClick, 900, 1, true),
    )
    .rename
    .unwrap();
    tracker.cancel_pending(); // Second mouse-down arrives before mouse-up.
    assert!(
        run(
            &mut tracker,
            click(ItemOpeningMode::DoubleClick, 1050, 2, true)
        )
        .open
    );
    assert!(!tracker.finish_rename(
        pending,
        1500,
        Some(pending.key),
        ItemOpeningMode::DoubleClick,
        true
    ));
}
#[test]
fn stale_pending_rename_rechecks_selection_mode_and_context() {
    for kind in 0..6 {
        let mut tracker = ItemClickTracker::default();
        run(
            &mut tracker,
            click(ItemOpeningMode::DoubleClick, 10, 1, true),
        );
        let pending = run(
            &mut tracker,
            click(ItemOpeningMode::DoubleClick, 900, 1, true),
        )
        .rename
        .unwrap();
        let mut current = Some(pending.key);
        let mut mode = ItemOpeningMode::DoubleClick;
        let mut selected = true;
        match kind {
            0 => current = None,
            1 => current.as_mut().unwrap().file.object += 1,
            2 => mode = ItemOpeningMode::NameClick,
            3 => selected = false,
            4 => tracker.cancel_pending(),
            _ => tracker.cancel_context(),
        }
        assert!(!tracker.finish_rename(pending, 1500, current, mode, selected));
    }
}
#[test]
fn other_modes_body_hits_and_multiselection_never_arm_slow_rename() {
    for mode in ItemOpeningMode::ALL {
        for (name_hit, alone) in [(false, true), (true, false)] {
            let mut tracker = ItemClickTracker::default();
            let mut event = click(mode, 10, 1, name_hit);
            event.selected_alone = alone;
            run(&mut tracker, event);
            event.time_ms = 900;
            assert!(run(&mut tracker, event).rename.is_none());
        }
    }
}
#[test]
fn each_window_has_an_independent_click_tracker() {
    let mut first = ItemClickTracker::default();
    let mut second = ItemClickTracker::default();
    assert!(run(&mut first, click(ItemOpeningMode::SingleClick, 10, 1, true)).open);
    assert!(
        run(
            &mut second,
            click(ItemOpeningMode::SingleClick, 20, 1, true)
        )
        .open
    );
}
#[test]
fn fixed_space_and_details_button_can_open_both_surfaces_and_close_independently() {
    for initially in [
        PreviewVisibility::default(),
        PreviewVisibility {
            card: true,
            details: true,
        },
    ] {
        let mut state = initially;
        state.apply(preview_command(PreviewTrigger::DetailsButton).unwrap());
        assert_eq!(state.card, initially.card);
        state.apply(
            preview_command(PreviewTrigger::Space {
                held: false,
                modified: false,
                text_input: false,
            })
            .unwrap(),
        );
        assert_eq!(
            state,
            PreviewVisibility {
                card: !initially.card,
                details: !initially.details
            }
        );
    }
    for trigger in [
        PreviewTrigger::Space {
            held: true,
            modified: false,
            text_input: false,
        },
        PreviewTrigger::Space {
            held: false,
            modified: true,
            text_input: false,
        },
        PreviewTrigger::Space {
            held: false,
            modified: false,
            text_input: true,
        },
    ] {
        assert!(preview_command(trigger).is_none());
    }
}
#[test]
fn elided_name_hit_excludes_status_suffix_in_utf8_and_truncated_names() {
    assert_eq!(
        elided_name_prefix_end("报告.txt · loading", "报告.txt".len(), 3, 9),
        "报告.\u{2026}".len()
    );
    assert_eq!(elided_name_prefix_end("abc.txt status", 7, 8, 2), 7);
    assert_eq!(
        elided_name_prefix_end("abcdef.txt status", 10, 3, 9),
        "abc\u{2026}xt".len()
    );
    assert_eq!(
        elided_name_prefix_end("abcdef", 6, 2, 2),
        "ab\u{2026}ef".len()
    );
}
