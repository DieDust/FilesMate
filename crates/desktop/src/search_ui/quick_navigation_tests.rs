use super::QuickNavigation;
type Query = (u64, u64, u64); // session, ticket generation, query generation
const A: Query = (7, 11, 3);
#[derive(Default)]
struct Effects {
    reveals: Vec<usize>,
    focuses: Vec<usize>,
    offset: i32,
}
fn paint(
    s: &mut QuickNavigation<Query>,
    query: Query,
    primary: Option<usize>,
    complete: bool,
    available: bool,
    focus: Option<&str>,
    out: &mut Effects,
) {
    s.observe(query, primary);
    if let Some(reveal) = s.consume(query, primary, complete, available) {
        out.reveals.push(reveal.index);
        if reveal
            .source_focus
            .as_deref()
            .is_some_and(|source| Some(source) == focus)
        {
            out.focuses.push(reveal.index);
        }
    }
}
fn initial() -> (QuickNavigation<Query>, Effects) {
    let mut s = QuickNavigation::default();
    s.sync(Some(A), true);
    (s, Effects::default())
}
#[test]
fn old_page_and_preview_do_not_replace_navigation_even_without_row_focus() {
    for source in [Some("quick-result-0"), None] {
        let (mut s, mut out) = initial();
        paint(&mut s, A, Some(0), true, true, source, &mut out);
        out = Effects::default();
        assert!(s.request(A, 49, source.map(str::to_owned)));
        // Old Page and Preview updates still describe the accepted primary at revision 10.
        paint(&mut s, A, Some(0), true, true, source, &mut out);
        paint(&mut s, A, Some(0), true, true, source, &mut out);
        assert!(out.reveals.is_empty());
        assert!(out.focuses.is_empty());
        // Revision 11 accepts primary 49 but has not returned current Page rows yet.
        paint(&mut s, A, Some(49), false, false, source, &mut out);
        assert!(out.reveals.is_empty());
        paint(&mut s, A, Some(49), true, true, source, &mut out);
        paint(&mut s, A, Some(49), true, true, source, &mut out);
        assert_eq!(out.reveals, [49]);
        assert_eq!(
            out.focuses,
            if source.is_some() { vec![49] } else { vec![] }
        );
    }
}
#[test]
fn selected_secondary_row_cannot_consume_before_it_is_the_actor_primary() {
    let (mut s, mut out) = initial();
    s.request(A, 49, Some("quick-result-0".into()));
    // Multi-selection makes row 49 selected/available while primary is still row 0.
    paint(
        &mut s,
        A,
        Some(0),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    assert!(out.reveals.is_empty());
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    assert_eq!(out.reveals, [49]);
    assert_eq!(out.focuses, [49]);
}
#[test]
fn partial_or_unavailable_current_rows_preserve_intent_until_one_complete_reveal() {
    let (mut s, mut out) = initial();
    s.request(A, 49, Some("quick-result-0".into()));
    for (complete, available) in [(false, false), (false, true), (true, false)] {
        paint(
            &mut s,
            A,
            Some(49),
            complete,
            available,
            Some("quick-result-0"),
            &mut out,
        );
        assert!(out.reveals.is_empty());
    }
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    assert_eq!(out.reveals, [49]);
    assert_eq!(out.focuses, [49]);
}
#[test]
fn later_query_or_more_focus_is_not_stolen_by_accepted_navigation() {
    for current in ["field-query", "search-more", "quick-copy-path-2"] {
        let (mut s, mut out) = initial();
        s.request(A, 49, Some("quick-result-0".into()));
        paint(&mut s, A, Some(49), true, true, Some(current), &mut out);
        paint(&mut s, A, Some(49), true, true, Some(current), &mut out);
        assert_eq!(out.reveals, [49]);
        assert!(out.focuses.is_empty());
    }
}
#[test]
fn session_ticket_or_query_generation_change_rejects_old_projections() {
    for next in [(8, 11, 3), (7, 12, 3), (7, 11, 4)] {
        let (mut s, mut out) = initial();
        s.request(A, 49, Some("quick-result-0".into()));
        s.sync(Some(next), true);
        s.request(next, 2, Some("quick-result-0".into()));
        paint(
            &mut s,
            A,
            Some(49),
            true,
            true,
            Some("quick-result-0"),
            &mut out,
        );
        assert!(out.reveals.is_empty());
        paint(
            &mut s,
            next,
            Some(2),
            true,
            true,
            Some("quick-result-0"),
            &mut out,
        );
        assert_eq!(out.reveals, [2]);
        assert_eq!(out.focuses, [2]);
    }
}
fn run_deferred(s: &QuickNavigation<Query>, captured: u64, out: &mut Effects) {
    if s.accepts_focus_epoch(captured) {
        out.offset = -700;
    }
}
#[test]
fn loading_or_error_invalidates_old_focus_callback_without_any_pending_reveal() {
    for _state in ["loading", "error"] {
        let (mut s, mut out) = initial();
        let captured = s.focus_epoch();
        s.sync(Some(A), false);
        run_deferred(&s, captured, &mut out);
        assert_eq!(out.offset, 0);
        // The same query can recover before the old callback finally runs.
        s.sync(Some(A), true);
        run_deferred(&s, captured, &mut out);
        assert_eq!(out.offset, 0);
        let current = s.focus_epoch();
        run_deferred(&s, current, &mut out);
        assert_eq!(out.offset, -700);
    }
}
#[test]
fn each_identity_change_invalidates_a_callback_even_without_pending_navigation() {
    for next in [(8, 11, 3), (7, 12, 3), (7, 11, 4)] {
        let (mut s, mut out) = initial();
        let captured = s.focus_epoch();
        s.sync(Some(next), true);
        run_deferred(&s, captured, &mut out);
        assert_eq!(out.offset, 0);
    }
}
#[test]
fn deactivate_then_reenter_discards_pending_and_old_deferred_focus() {
    let (mut s, mut out) = initial();
    s.request(A, 49, Some("quick-result-0".into()));
    let captured = s.focus_epoch();
    s.deactivate();
    s.sync(Some(A), true);
    run_deferred(&s, captured, &mut out);
    assert_eq!(out.offset, 0);
    assert!(s.consume(A, Some(49), true, true).is_none());
}
#[test]
fn repeated_end_can_reveal_again_after_manual_scroll_without_idle_repeats() {
    let (mut s, mut out) = initial();
    s.request(A, 49, Some("quick-result-0".into()));
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-49"),
        &mut out,
    );
    assert_eq!(out.reveals, [49]);
    // A second explicit End remains meaningful even though the actor primary is unchanged.
    s.request(A, 49, Some("quick-result-49".into()));
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-49"),
        &mut out,
    );
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-49"),
        &mut out,
    );
    assert_eq!(out.reveals, [49, 49]);
    assert_eq!(out.focuses, [49, 49]);
}
#[test]
fn newly_requested_navigation_cancels_a_deferred_measure_from_the_old_row() {
    let (mut s, mut out) = initial();
    let captured = s.focus_epoch();
    s.request(A, 49, Some("quick-result-0".into()));
    run_deferred(&s, captured, &mut out);
    assert_eq!(out.offset, 0);
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    assert_eq!(out.reveals, [49]);
}

#[test]
fn accepted_primary_reveals_an_available_row_even_when_ctrl_toggled_it_out_of_selection() {
    let (mut s, mut out) = initial();
    s.request(A, 49, Some("quick-result-0".into()));
    // Ctrl navigation may leave primary 49 with selected=false; row availability is independent.
    paint(
        &mut s,
        A,
        Some(49),
        true,
        true,
        Some("quick-result-0"),
        &mut out,
    );
    assert_eq!(out.reveals, [49]);
    assert_eq!(out.focuses, [49]);
}

#[path = "quick_keyboard_gpui_tests.rs"]
mod quick_keyboard_gpui_tests;
