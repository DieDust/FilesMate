use std::ops::Range;

pub(super) fn select_all(text: &str) -> Range<usize> {
    0..text.len()
}

pub(super) fn selected_text(text: &str, range: &Range<usize>) -> Option<String> {
    if range.is_empty() {
        return None;
    }
    text.get(range.clone()).map(str::to_owned)
}

pub(super) fn paste_text(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

pub(super) fn selection_from_anchor(
    text: &str,
    anchor: usize,
    caret: usize,
) -> (Range<usize>, usize) {
    let anchor = clamp_boundary(text, anchor);
    let caret = clamp_boundary(text, caret);
    (anchor.min(caret)..anchor.max(caret), anchor)
}

pub(super) fn move_cursor(
    text: &str,
    selection: &Range<usize>,
    anchor: usize,
    key: &str,
    extend: bool,
) -> Option<(Range<usize>, usize)> {
    let start = clamp_boundary(text, selection.start);
    let end = clamp_boundary(text, selection.end);
    let anchor = clamp_boundary(text, anchor);
    if !matches!(key, "left" | "right" | "home" | "end") {
        return None;
    }
    if !extend && start != end && matches!(key, "left" | "right") {
        let caret = if key == "left" { start } else { end };
        return Some((caret..caret, caret));
    }
    let current = if start == end {
        start
    } else if anchor == end {
        start
    } else {
        end
    };
    let next = match key {
        "home" => 0,
        "end" => text.len(),
        "left" => text[..current]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0),
        "right" => text[current..]
            .chars()
            .next()
            .map(|character| current + character.len_utf8())
            .unwrap_or(current),
        _ => return None,
    };
    if extend {
        Some(selection_from_anchor(text, anchor, next))
    } else {
        Some((next..next, next))
    }
}

fn clamp_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_collapse_a_selection_to_the_requested_edge() {
        let text = "alpha beta";
        for anchor in [2, 8] {
            assert_eq!(
                move_cursor(text, &(2..8), anchor, "left", false),
                Some((2..2, 2))
            );
            assert_eq!(
                move_cursor(text, &(2..8), anchor, "right", false),
                Some((8..8, 8))
            );
        }
    }

    #[test]
    fn shift_arrows_extend_and_shrink_at_unicode_character_boundaries() {
        let text = "a\u{4e2d}b";
        let selection = 5..5;
        let (selection, anchor) = move_cursor(text, &selection, 5, "left", true).unwrap();
        assert_eq!(selection, 4..5);
        assert_eq!(anchor, 5);
        let (selection, anchor) = move_cursor(text, &selection, anchor, "left", true).unwrap();
        assert_eq!(selection, 1..5);
        assert_eq!(anchor, 5);
        let (selection, anchor) = move_cursor(text, &selection, anchor, "right", true).unwrap();
        assert_eq!(selection, 4..5);
        assert_eq!(anchor, 5);
    }

    #[test]
    fn drag_selection_keeps_its_anchor_and_snaps_inside_utf8_characters() {
        let text = "a\u{4e2d}b";
        let (selection, anchor) = selection_from_anchor(text, 5, 2);
        assert_eq!(selection, 1..5);
        assert_eq!(anchor, 5);
        let (selection, anchor) = selection_from_anchor(text, anchor, 0);
        assert_eq!(selection, 0..5);
        assert_eq!(anchor, 5);
    }

    #[test]
    fn copy_clear_and_paste_keep_unicode_and_flatten_newlines() {
        let text = "report\u{4e2d}.txt";
        let all = select_all(text);
        assert_eq!(selected_text(text, &all).as_deref(), Some(text));
        assert_eq!(selected_text(text, &(3..3)), None);
        let mut cut = text.to_owned();
        cut.replace_range(6..9, "");
        assert_eq!(cut, "report.txt");
        let mut cleared = text.to_owned();
        cleared.replace_range(all, "");
        assert!(cleared.is_empty());
        assert_eq!(paste_text("a\r\nb"), "a b");
        assert_eq!(selected_text(text, &(6..9)).as_deref(), Some("\u{4e2d}"));
    }
}

// Preserve the current viewport until the active caret actually leaves it.
pub(super) fn caret_scroll(scroll:f32, caret:f32, width:f32, content:f32)->f32 {
    let max=(content-width+5.).max(0.);
    let scroll=scroll.clamp(0.,max);
    if caret<scroll {caret.max(0.)} else if caret>scroll+(width-5.).max(0.) {
        (caret-width+5.).clamp(0.,max)
    } else {scroll}
}
pub(super) fn drag_scroll(scroll:f32, pointer:f32, width:f32, content:f32)->f32 {
    // Fitting centered PDF page fields use a signed translation, not overflow.
    if content <= width && scroll < 0. { return scroll; }
    let edge=12_f32.min(width/3.);
    let delta=if pointer<edge {-((edge-pointer)*0.35).clamp(2.,32.)}
        else if pointer>width-edge {((pointer-(width-edge))*0.35).clamp(2.,32.)} else {0.};
    (scroll+delta).clamp(0.,(content-width+5.).max(0.))
}
#[cfg(test)] mod scrolling_tests {
    use super::*;
    #[test] fn held_edge_reaches_both_ends_without_more_mouse_moves() {
        let mut scroll=0.;for _ in 0..1000 {scroll=drag_scroll(scroll,205.,200.,2000.);}
        assert_eq!(scroll,1805.);
        for _ in 0..1000 {scroll=drag_scroll(scroll,-5.,200.,2000.);}
        assert_eq!(scroll,0.);
    }
    #[test] fn centered_short_page_field_keeps_signed_translation() {
        for x in [-50.,0.,50.,100.,150.] {assert_eq!(drag_scroll(-35.,x,100.,30.),-35.);}
    }
    #[test] fn caret_does_not_reset_viewport_on_reverse_drag() {
        assert_eq!(caret_scroll(800.,850.,200.,2000.),800.);
        assert_eq!(caret_scroll(800.,799.,200.,2000.),799.);
        assert_eq!(caret_scroll(800.,1100.,200.,2000.),905.);
        assert_eq!(drag_scroll(0.,100.,200.,100.),0.);
    }
}
