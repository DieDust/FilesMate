#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum QuickIndexProgress {
    #[default]
    Ready,
    Building,
    Updating,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feedback {
    Building,
    Updating,
    Unavailable,
    Searching,
    Displaying,
    Limited,
    Empty,
}

pub(super) fn file_feedback(
    index: QuickIndexProgress,
    needs_status: bool,
    accepted: bool,
    partial: bool,
    total: usize,
) -> Option<Feedback> {
    use QuickIndexProgress::*;
    Some(match index {
        Building => Feedback::Building,
        Updating => Feedback::Updating,
        Unavailable => Feedback::Unavailable,
        Ready if !needs_status => return None,
        Ready if !accepted => Feedback::Searching,
        Ready if total > 0 => Feedback::Displaying,
        Ready if partial => Feedback::Limited,
        Ready => Feedback::Empty,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_completed_current_view_can_report_no_matches() {
        for (accepted, partial, expected) in [
            (false, false, Feedback::Searching),
            (false, true, Feedback::Searching),
            (true, true, Feedback::Limited),
            (true, false, Feedback::Empty),
        ] {
            assert_eq!(file_feedback(QuickIndexProgress::Ready, true, accepted, partial, 0), Some(expected));
        }
        assert_eq!(file_feedback(QuickIndexProgress::Ready, true, true, false, 5), Some(Feedback::Displaying));
        assert_eq!(file_feedback(QuickIndexProgress::Ready, false, true, false, 5), None);
    }

    #[test]
    fn index_feedback_replaces_the_empty_result_on_every_transitional_state() {
        for (progress, expected) in [
            (QuickIndexProgress::Building, Feedback::Building),
            (QuickIndexProgress::Updating, Feedback::Updating),
            (QuickIndexProgress::Unavailable, Feedback::Unavailable),
        ] {
            for empty in [true, false] {
                assert_eq!(file_feedback(progress, empty, true, false, 0), Some(expected));
            }
        }
    }
}
