//! Pure identity routing over the workspace-owned page/session records.
use crate::search_ui::{PageStatus, ResultIdentity};

pub(crate) struct Target {
    pub session: u64,
    pub search: bool,
    pub editor_session: Option<u64>,
}
pub(crate) fn target_index(
    targets: impl IntoIterator<Item = Target>,
    session: u64,
) -> Option<usize> {
    targets.into_iter().position(|target| {
        target.search && target.session == session && target.editor_session == Some(session)
    })
}
pub(crate) fn accepts_page(status: PageStatus<'_>, source: ResultIdentity, offset: usize) -> bool {
    let owner = source.ticket.session;
    let Some(view) = status.bound_view(owner) else {
        return false;
    };
    if !source.matches(view, status.query_generation) {
        return false;
    }
    let (previous, next) = status.page_offsets(owner);
    previous == Some(offset) || next == Some(offset)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_event_targets_its_page_instead_of_the_active_directory() {
        let targets = [
            Target {
                session: 7,
                search: false,
                editor_session: None,
            },
            Target {
                session: 8,
                search: true,
                editor_session: Some(8),
            },
            Target {
                session: 9,
                search: true,
                editor_session: Some(9),
            },
        ];
        assert_eq!(target_index(targets, 9), Some(2));
    }
    #[test]
    fn closed_replaced_or_misbound_page_cannot_receive_editor_events() {
        assert_eq!(
            target_index(
                [Target {
                    session: 7,
                    search: false,
                    editor_session: Some(7)
                }],
                7
            ),
            None
        );
        assert_eq!(
            target_index(
                [Target {
                    session: 8,
                    search: true,
                    editor_session: Some(9)
                }],
                8
            ),
            None
        );
        assert_eq!(target_index([], 42), None);
    }
    #[test]
    fn page_request_requires_current_view_identity_and_an_advertised_window() {
        use fm_contracts::{Lane, LoadState, MAX_PAGE, RowId, Ticket, ViewSummary};
        let view = ViewSummary {
            cache_epoch: 0, selection_revision: 0, memory_revision: 0, cached_rows: Vec::new(),
            metadata: Default::default(),
            selection_size: Default::default(),
            ticket: Ticket {
                session: 8,
                lane: Lane::Directory,
                generation: 4,
            },
            revision: 3,
            query_generation: 2,
            root: RowId(0),
            root_file: None,
            rows: MAX_PAGE,
            total: MAX_PAGE * 3,
            selected: 0,
            state: LoadState::Complete,
            issues: 0,
            unknown: 0,
            anchor_index: 0,
            preview_changed: false,
            primary: None,
            primary_index: None,
        };
        let status = PageStatus {
            session: 8,
            query_generation: 2,
            ticket: Some(view.ticket),
            state: &LoadState::Complete,
            view: Some(&view),
            offset: MAX_PAGE,
        };
        let source = ResultIdentity::from_view(&view);
        assert!(accepts_page(status, source, MAX_PAGE * 2));
        assert!(accepts_page(status, source, 0));
        assert!(!accepts_page(status, source, MAX_PAGE / 2));
        assert!(!accepts_page(
            status,
            ResultIdentity {
                revision: 2,
                ..source
            },
            0
        ));
        for state in [LoadState::Loading, LoadState::Cancelled] {
            assert!(!accepts_page(
                PageStatus {
                    state: &state,
                    ..status
                },
                source,
                0
            ));
        }
    }
}
