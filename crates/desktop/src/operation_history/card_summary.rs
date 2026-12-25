//! Presentation shared by the compact popup, expanded cards and receipt details.
use super::{HistoryAction, HistoryDirection, HistoryEntry};
use fm_contracts::{FileCommand, ItemReceipt, ItemState, LocatedFile, OperationKind};
use fm_settings::localization::{format, tr};

pub(super) struct Summary {
    pub name: String,
    pub has_filename: bool,
    pub destination: String,
    pub tooltip: String,
    pub transition: String,
    pub locate: Option<(&'static str, HistoryAction)>,
}

#[derive(Clone, Copy)]
pub(super) enum Endpoint<'a> {
    Path { file: &'a LocatedFile, locatable: bool },
    RecycleBin,
    Missing,
}

impl<'a> Endpoint<'a> {
    pub(super) fn from_file(file: Option<&'a LocatedFile>, locatable: bool) -> Self {
        let Some(file) = file else {
            return Self::Missing;
        };
        let mut components = file.path.components();
        if matches!(components.next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
            && matches!(components.next(), Some(std::path::Component::RootDir))
            && components.next().is_some_and(|part| {
                part.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case("$Recycle.Bin")
            })
        {
            Self::RecycleBin
        } else {
            Self::Path { file, locatable }
        }
    }

    pub(super) fn text(self) -> String {
        match self {
            Self::Path { file, .. } => file.path.display().to_string(),
            Self::RecycleBin => tr("回收站").into(),
            Self::Missing => tr("history.card.path_unrecorded").into(),
        }
    }

    pub(super) fn locate(self) -> Option<(&'static str, HistoryAction)> {
        match self {
            Self::Path { file, locatable: true } => Some((
                tr("history.card.locate"),
                HistoryAction::Locate(file.clone()),
            )),
            Self::RecycleBin => Some((
                tr("history.card.open_recycle_bin"),
                HistoryAction::OpenRecycleBin,
            )),
            Self::Path { locatable: false, .. } | Self::Missing => None,
        }
    }

    fn folder(self) -> Option<String> {
        match self {
            Self::Path { file, .. } => file.path.parent().map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            }),
            Self::RecycleBin => Some(tr("回收站").into()),
            Self::Missing => None,
        }
    }
}

pub(super) struct ReceiptView<'a> {
    pub name: String,
    pub source: Endpoint<'a>,
    pub destination: Endpoint<'a>,
}

impl<'a> ReceiptView<'a> {
    pub(super) fn new(item: &'a ItemReceipt, fallback: &str) -> Self {
        let source_locatable =
            !item.source_removed && !matches!(item.state, ItemState::OutcomeUnknown(_));
        let source = Endpoint::from_file(item.source.as_ref(), source_locatable);
        let destination = Endpoint::from_file(item.destination.as_ref(), matches!(item.state, ItemState::Complete));
        let name = match (source, destination) {
            (_, Endpoint::Path { file, .. }) | (Endpoint::Path { file, .. }, _) => file
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            _ => None,
        }
        .unwrap_or_else(|| fallback.to_owned());
        Self {
            name,
            source,
            destination,
        }
    }

    pub(super) fn result(item: &ItemReceipt) -> String {
        if crate::operation_feedback_model::capacity_check(item) {
            return tr("未移到回收站").into();
        }
        if crate::operation_feedback_model::recycle_native_refusal(item) {
            return tr("operation.recycle.native_refusal").into();
        }
        match &item.state {
            ItemState::Complete => tr("已完成").into(),
            ItemState::Skipped => tr("已跳过").into(),
            ItemState::Cancelled => tr("已取消").into(),
            ItemState::Failed(reason) => {
                let message = crate::operation_feedback_model::retained_message(item).unwrap_or(reason);
                format!("{} · {message}", tr("失败"))
            }
            ItemState::OutcomeUnknown(_) => tr("结果待核对").into(),
        }
    }

    pub(super) fn location(&self) -> Endpoint<'a> {
        match self.destination {
            Endpoint::Path { locatable: false, .. } | Endpoint::Missing => self.source,
            destination => destination,
        }
    }
}

pub(super) fn receipt_page(items: usize, requested: usize) -> std::ops::Range<usize> {
    let page = requested.min(items.div_ceil(8).max(1) - 1);
    let start = page * 8;
    start..start.saturating_add(8).min(items)
}

pub(super) fn for_entry(entry: &HistoryEntry) -> Summary {
    filtered(entry, |_| true)
}

pub(super) fn filtered(entry: &HistoryEntry, visible: impl Fn(usize) -> bool) -> Summary {
    let items = || {
        entry
            .report
            .items
            .iter()
            .enumerate()
            .filter(|(index, _)| visible(*index))
            .map(|(_, item)| item)
    };
    let item = items()
        .rev()
        .find(|item| item.destination.is_some() || item.source.is_some());
    let count = items().count();
    let title = super::title(entry);
    let view = item.map(|item| ReceiptView::new(item, title));
    let mut name = view
        .as_ref()
        .map_or_else(|| title.to_owned(), |view| view.name.clone());
    if count > 1 {
        name = format(
            "history.card.more",
            &[("name", name), ("count", count.to_string())],
        );
    }
    let to_bin = view
        .as_ref()
        .is_some_and(|view| matches!(view.destination, Endpoint::RecycleBin));
    let destination = if to_bin {
        let key = match entry.direction {
            Some(HistoryDirection::Undo) => "history.card.undo_recycled",
            Some(HistoryDirection::Redo) => "history.card.redo_recycled",
            None => "移到回收站",
        };
        tr(key).into()
    } else if let Some(folder) = view.as_ref().and_then(|view| view.destination.folder()) {
        let key = match entry.direction {
            Some(HistoryDirection::Undo) => Some("history.card.undo_to"),
            Some(HistoryDirection::Redo) => Some("history.card.redo_to"),
            None => match entry.report.command {
                FileCommand::Transfer(OperationKind::Move) => Some("history.card.move_to"),
                FileCommand::Transfer(OperationKind::Copy) => Some("history.card.copy_to"),
                _ => None,
            },
        };
        key.map_or_else(
            || format!("{title} · {folder}"),
            |key| format(key, &[("folder", folder.clone())]),
        )
    } else {
        title.into()
    };
    let mut paths = Vec::new();
    for item in items().take(16) {
        let item = ReceiptView::new(item, title);
        for (key, endpoint) in [
            ("history.card.source", item.source),
            ("history.card.destination", item.destination),
        ] {
            if !matches!(endpoint, Endpoint::Missing) {
                paths.push(format(key, &[("path", endpoint.text())]));
            }
        }
    }
    let transition = match (item, view.as_ref()) {
        (Some(item), Some(view)) if matches!(item.state, ItemState::Complete) => {
            if to_bin {
                destination.clone()
            } else if let (Some(source), Some(target)) =
                (view.source.folder(), view.destination.folder())
            {
                if matches!(
                    entry.report.command,
                    FileCommand::Rename { .. } | FileCommand::BatchRename { .. }
                ) {
                    let before = item
                        .source
                        .as_ref()
                        .and_then(|file| file.path.file_name())
                        .unwrap_or_default()
                        .to_string_lossy();
                    format!("{before} → {}", view.name)
                } else {
                    format!("{source} → {target}")
                }
            } else {
                view.destination.folder().or_else(|| view.source.folder()).unwrap_or_else(|| destination.clone())
            }
        }
        (_, Some(view)) => view.destination.folder().map_or_else(
            || view.source.folder().unwrap_or_else(|| destination.clone()),
            |folder| format("history.card.target_unconfirmed", &[("folder", folder)]),
        ),
        _ => destination.clone(),
    };
    let locate = view.and_then(|view| view.location().locate());
    Summary {
        name,
        has_filename: item.is_some(),
        destination,
        tooltip: paths.join("\n"),
        transition,
        locate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{FileId, FileReport, ItemReceipt, ItemState, LocatedFile};
    fn entry() -> HistoryEntry {
        HistoryEntry {
            direction: None,
            relocations: vec![],
            recorded_at_ms: None,
            report: FileReport {
                operation: 7,
                command: FileCommand::Transfer(OperationKind::Move),
                items: vec![ItemReceipt {
                    item: 0,
                    source: Some(LocatedFile {
                        id: FileId {
                            volume: 1,
                            object: 1,
                        },
                        path: r"C:\source\Quarterly notes.txt".into(),
                    }),
                    destination: Some(LocatedFile {
                        id: FileId {
                            volume: 1,
                            object: 1,
                        },
                        path: r"C:\Reviewed documents\Quarterly notes.txt".into(),
                    }),
                    state: ItemState::Complete,
                    source_removed: true,
                    undoable: true,
                }],
                undo_depth: 1,
                changed: vec![],
            },
        }
    }
    #[test]
    fn unconfirmed_receipt_shows_recorded_paths_without_offering_file_location() {
        let mut entry = entry();
        let item = &mut entry.report.items[0];
        item.state = ItemState::OutcomeUnknown("restore needs verification".into());
        item.source_removed = false;

        let view = ReceiptView::new(item, "Move");
        assert!(matches!(
            view.source,
            Endpoint::Path { locatable: false, .. }
        ));
        assert!(matches!(
            view.destination,
            Endpoint::Path { locatable: false, .. }
        ));
        assert!(view.location().locate().is_none());
    }

    #[test]
    fn receipt_details_cover_every_file_once_and_clamp_a_previous_operations_page() {
        assert_eq!(receipt_page(0, usize::MAX), 0..0);
        assert_eq!(receipt_page(3, 80), 0..3);
        assert_eq!(
            (0..3)
                .flat_map(|page| receipt_page(17, page))
                .collect::<Vec<_>>(),
            (0..17).collect::<Vec<_>>()
        );
        assert_eq!(receipt_page(17, usize::MAX), 16..17);
    }
    #[test]
    fn filename_and_destination_replace_absolute_path_rows_but_hover_keeps_both_paths() {
        let s = for_entry(&entry());
        assert_eq!(s.name, "Quarterly notes.txt");
        assert!(s.destination.contains("Reviewed documents"));
        assert!(!s.destination.contains("C:"));
        assert!(s.tooltip.contains(r"C:\source\Quarterly notes.txt"));
        assert!(
            s.tooltip
                .contains(r"C:\Reviewed documents\Quarterly notes.txt")
        );
    }
    #[test]
    fn failed_source_only_receipt_does_not_claim_a_completed_destination() {
        let mut e = entry();
        e.report.items[0].destination = None;
        e.report.items[0].state = ItemState::Failed("denied".into());
        let s = for_entry(&e);
        assert_eq!(s.name, "Quarterly notes.txt");
        assert_eq!(s.destination, super::super::title(&e));
    }
    #[test]
    fn failure_without_a_recorded_path_has_no_filename_to_repeat() {
        let mut e = entry();
        e.report.items[0].source = None;
        e.report.items[0].destination = None;
        e.report.items[0].state = ItemState::Failed("original location occupied".into());
        assert!(!for_entry(&e).has_filename);
    }
    #[test]
    fn undo_of_a_created_item_keeps_its_name_instead_of_internal_recycle_storage() {
        let mut e = entry();
        e.direction = Some(HistoryDirection::Undo);
        e.report.items[0].source.as_mut().unwrap().path = r"C:\source\Quarterly notes.txt".into();
        e.report.items[0].destination.as_mut().unwrap().path =
            r"C:\$Recycle.Bin\S-1-5-21-owned\$ROWNED".into();
        let s = for_entry(&e);
        assert_eq!(s.name, "Quarterly notes.txt");
        assert!(!s.destination.contains("S-1-5"));
        assert!(!s.name.contains("$R"));
        assert!(!s.tooltip.contains("$ROWNED"));
        assert!(matches!(s.locate, Some((_, HistoryAction::OpenRecycleBin))));
    }
    #[test]
    fn recycle_and_redo_show_original_name_not_storage_token() {
        for direction in [None, Some(HistoryDirection::Redo)] {
            let mut e = entry();
            e.direction = direction;
            e.report.command = FileCommand::Recycle;
            e.report.items[0].destination.as_mut().unwrap().path =
                r"C:\$Recycle.Bin\S-1-5-21-owned\$RA0IRHN".into();
            let summary = for_entry(&e);
            assert_eq!(summary.name, "Quarterly notes.txt");
            assert!(!summary.destination.contains("S-1-5"));
            assert!(!summary.transition.contains("$R"));
            assert!(summary.tooltip.contains(tr("回收站")));
            assert!(!summary.tooltip.contains("$RA0IRHN"));
            assert!(matches!(
                summary.locate,
                Some((_, HistoryAction::OpenRecycleBin))
            ));
        }
    }
    #[test]
    fn restored_item_uses_the_original_filename_and_the_same_locate_route() {
        let mut e = entry();
        e.direction = Some(HistoryDirection::Undo);
        e.report.command = FileCommand::Undo;
        e.report.items[0].source.as_mut().unwrap().path =
            r"C:\$Recycle.Bin\S-1-5-21-owned\$RABCDEF.txt".into();
        let summary = for_entry(&e);
        assert_eq!(summary.name, "Quarterly notes.txt");
        assert!(summary.tooltip.contains(tr("回收站")));
        assert!(!summary.tooltip.contains("$RABCDEF"));
        assert!(
            matches!(summary.locate,Some((_,HistoryAction::Locate(file))) if &file==e.report.items[0].destination.as_ref().unwrap())
        );
    }
    #[test]
    fn a_moved_source_keeps_its_path_for_copy_without_a_stale_locate_action() {
        let e = entry();
        let item = &e.report.items[0];
        let view = ReceiptView::new(item, "Operation");
        assert_eq!(view.source.text(), item.source.as_ref().unwrap().path.display().to_string());
        assert!(view.source.locate().is_none());
        assert!(matches!(view.destination.locate(), Some((_, HistoryAction::Locate(_)))));
    }
    #[test]
    fn failed_recycle_keeps_original_name_and_authoritative_failure() {
        let mut e = entry();
        e.report.command = FileCommand::Recycle;
        e.report.items[0].state = ItemState::Failed("access denied".into());
        e.report.items[0].destination = None;
        assert_eq!(for_entry(&e).name, "Quarterly notes.txt");
        assert!(
            matches!(&e.report.items[0].state,ItemState::Failed(reason) if reason=="access denied")
        );
    }
    #[test]
    fn an_unconfirmed_destination_is_not_rendered_as_a_completed_move() {
        let mut e = entry();
        e.report.items[0].state = ItemState::OutcomeUnknown("pending".into());
        assert!(!for_entry(&e).transition.contains(" → "));
        e.report.items[0].state = ItemState::Failed("denied".into());
        assert!(!for_entry(&e).transition.contains(" → "));
        e.report.items[0].state = ItemState::Complete;
        assert!(for_entry(&e).transition.contains(" → "));
    }
    #[test]
    fn multiple_items_and_undo_keep_explicit_summary_and_paths() {
        let mut e = entry();
        e.direction = Some(HistoryDirection::Undo);
        e.report.items.push(e.report.items[0].clone());
        let s = for_entry(&e);
        assert!(s.name.contains("Quarterly notes.txt") && s.name.contains('2'));
        assert!(s.destination.contains("Reviewed documents"));
        assert_eq!(s.tooltip.lines().count(), 4);
    }
}
