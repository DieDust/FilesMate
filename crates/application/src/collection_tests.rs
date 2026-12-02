use super::*;
use fm_contracts::FileId;
fn file(id: u64) -> LocatedFile {
    LocatedFile {
        id: FileId {
            volume: 1,
            object: id,
        },
        path: format!("C:/collection-fixture/{id}.txt").into(),
    }
}
fn populated() -> Controller {
    let mut controller = Controller::new(Collection::default()).unwrap();
    controller
        .command(0, Command::Add((1..=6).map(file).collect()))
        .unwrap();
    controller
}
fn ids(controller: &Controller) -> Vec<u64> {
    controller
        .persisted()
        .items
        .iter()
        .map(|item| item.id)
        .collect()
}
fn selected(controller: &Controller) -> Vec<u64> {
    controller.selection().selected.iter().copied().collect()
}
#[test]
fn collection_ctrl_shift_range_selection_uses_display_order() {
    let mut controller = populated();
    let mut order = ids(&controller);
    order.reverse();
    controller
        .click(1, &order, order[1], Modifiers::default())
        .unwrap();
    controller
        .click(
            1,
            &order,
            order[3],
            Modifiers {
                shift: true,
                control: false,
            },
        )
        .unwrap();
    assert_eq!(selected(&controller), vec![order[3], order[2], order[1]]);
    controller
        .click(
            1,
            &order,
            order[5],
            Modifiers {
                control: true,
                shift: false,
            },
        )
        .unwrap();
    assert_eq!(
        selected(&controller),
        vec![order[5], order[3], order[2], order[1]]
    );
    controller
        .click(
            1,
            &order,
            order[4],
            Modifiers {
                control: true,
                shift: true,
            },
        )
        .unwrap();
    assert_eq!(
        selected(&controller),
        vec![order[5], order[4], order[3], order[2], order[1]]
    );
    let captured = controller.capture(1).unwrap();
    assert_eq!(captured.files, (1..=5).map(file).collect::<Vec<_>>());
}
#[test]
fn collection_keyboard_focus_toggle_ranges_all_invert_escape() {
    let mut controller = populated();
    let order = ids(&controller);
    controller
        .key(1, &order, Key::Down, Modifiers::default())
        .unwrap();
    assert_eq!(selected(&controller), vec![order[0]]);
    controller
        .key(
            1,
            &order,
            Key::Down,
            Modifiers {
                control: true,
                shift: false,
            },
        )
        .unwrap();
    assert_eq!(selected(&controller), vec![order[0]]);
    assert_eq!(controller.selection().primary, Some(order[1]));
    controller
        .key(
            1,
            &order,
            Key::Space,
            Modifiers {
                control: true,
                shift: false,
            },
        )
        .unwrap();
    assert_eq!(selected(&controller), vec![order[0], order[1]]);
    controller
        .key(
            1,
            &order,
            Key::End,
            Modifiers {
                control: false,
                shift: true,
            },
        )
        .unwrap();
    assert_eq!(selected(&controller), order[1..].to_vec());
    controller
        .key(1, &order, Key::Invert, Modifiers::default())
        .unwrap();
    assert_eq!(selected(&controller), vec![order[0]]);
    controller
        .key(1, &order, Key::SelectAll, Modifiers::default())
        .unwrap();
    assert_eq!(selected(&controller), order);
    controller
        .key(1, &order, Key::Escape, Modifiers::default())
        .unwrap();
    assert!(selected(&controller).is_empty());
    assert!(controller.capture(1).is_err());
}
#[test]
fn collection_marquee_rebases_repeated_updates_and_rejects_old_gesture() {
    let mut controller = populated();
    let order = ids(&controller);
    controller
        .click(1, &order, order[0], Modifiers::default())
        .unwrap();
    let gesture = controller
        .begin_marquee(
            1,
            &order,
            Modifiers {
                control: true,
                shift: false,
            },
        )
        .unwrap();
    controller
        .update_marquee(&gesture, &[order[0], order[1]])
        .unwrap();
    assert_eq!(selected(&controller), vec![order[1]]);
    controller
        .update_marquee(&gesture, &[order[0], order[1]])
        .unwrap();
    assert_eq!(selected(&controller), vec![order[1]]);
    controller
        .update_marquee(&gesture, &[order[1], order[2]])
        .unwrap();
    assert_eq!(selected(&controller), vec![order[0], order[1], order[2]]);
    controller.end_marquee(&gesture);
    assert!(controller.update_marquee(&gesture, &[order[4]]).is_err());
    let second = controller
        .begin_marquee(1, &order, Modifiers::default())
        .unwrap();
    controller
        .key(1, &order, Key::Home, Modifiers::default())
        .unwrap();
    assert!(controller.update_marquee(&second, &[order[4]]).is_err());
}
#[test]
fn collection_reference_removal_and_shared_revision_do_not_retarget_stale_events() {
    let mut controller = populated();
    let order = ids(&controller);
    controller
        .click(1, &order, order[0], Modifiers::default())
        .unwrap();
    let captured = controller.capture(1).unwrap();
    controller
        .command(1, Command::Remove(vec![order[0]]))
        .unwrap();
    assert!(controller.selection().selected.is_empty());
    assert!(controller.capture(1).is_err());
    assert!(controller.verify_capture(&captured).is_err());
    assert!(
        controller
            .click(2, &order, order[0], Modifiers::default())
            .is_err()
    );
    let mut another_window = controller.persisted().clone();
    another_window
        .command(2, Command::Add(vec![file(99)]))
        .unwrap();
    controller.synchronize(&another_window).unwrap();
    assert!(controller.command(2, Command::Clear).is_err());
    assert_eq!(controller.persisted(), &another_window);
    let mut collision = another_window.clone();
    collision.items[0].unavailable = Some("unavailable".into());
    assert!(controller.synchronize(&collision).is_err());
}
#[test]
fn collection_can_drag_the_remaining_selection_after_a_file_is_deleted() {
    let mut controller = populated();
    let order = ids(&controller);
    let deleted = order[1];
    controller
        .key(1, &order, Key::SelectAll, Modifiers::default())
        .unwrap();
    let before = controller.capture(1).unwrap();
    let mut latest = controller.persisted().clone();
    latest
        .command(1, Command::Availability {
            id: deleted,
            reason: Some("Recycled".into()),
        })
        .unwrap();
    controller.synchronize(&latest).unwrap();

    let expected: Vec<_> = order.iter().copied().filter(|&id| id != deleted).collect();
    assert!(controller.has_available_selection());
    let capture = controller.capture_row(latest.revision, order[0]).unwrap();
    assert_eq!(capture.ids, expected);
    assert_eq!(capture.files, expected.iter().copied().map(file).collect::<Vec<_>>());
    assert!(controller.capture_row(latest.revision, deleted).is_err());
    assert!(controller.verify_capture(&before).is_err());

    // A marked reference can still be selected for removal from the shelf.
    controller.click(latest.revision, &order, deleted, Modifiers::default()).unwrap();
    assert_eq!(selected(&controller), vec![deleted]);
    assert!(!controller.has_available_selection());
    assert!(controller.capture(latest.revision).is_err());
}
#[test]
fn collection_filtered_list_never_captures_invisible_selection() {
    let mut controller = populated();
    let order = ids(&controller);
    controller
        .key(1, &order, Key::SelectAll, Modifiers::default())
        .unwrap();
    controller
        .click(
            1,
            &order[3..],
            order[3],
            Modifiers {
                control: true,
                shift: false,
            },
        )
        .unwrap();
    assert_eq!(selected(&controller), order[4..].to_vec());
    let previous = controller.selection().clone();
    assert!(
        controller
            .click(1, &[order[4], order[4]], order[4], Modifiers::default())
            .is_err()
    );
    assert_eq!(controller.selection(), &previous);
}
#[cfg(windows)]
#[test]
fn collection_isolated_original_files_remain_intact_and_replacement_is_rejected() {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    let base = std::env::temp_dir().canonicalize().unwrap();
    let root = base.join(format!(
        "fm-collection-files-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let a = root.join("a.txt");
    let b = root.join("b.txt");
    fs::write(&a, b"a-original").unwrap();
    fs::write(&b, b"b-original").unwrap();
    let originals = [
        fm_platform_windows::locate(&a).unwrap(),
        fm_platform_windows::locate(&b).unwrap(),
    ];
    let mut controller = Controller::new(Collection::default()).unwrap();
    controller
        .command(0, Command::Add(originals.to_vec()))
        .unwrap();
    let order = ids(&controller);
    controller
        .key(1, &order, Key::SelectAll, Modifiers::default())
        .unwrap();
    let captured = controller.capture(1).unwrap();
    controller.verify_capture(&captured).unwrap();
    let mut forged = captured.clone();
    forged.files.reverse();
    assert!(controller.verify_capture(&forged).is_err());
    forged = captured.clone();
    forged.ids[1] = forged.ids[0];
    forged.files[1] = forged.files[0].clone();
    assert!(controller.verify_capture(&forged).is_err());
    let stored: Collection =
        serde_json::from_slice(&serde_json::to_vec(controller.persisted()).unwrap()).unwrap();
    assert_eq!(stored, *controller.persisted());
    controller
        .command(1, Command::Remove(vec![order[0]]))
        .unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"a-original");
    assert_eq!(fs::read(&b).unwrap(), b"b-original");
    assert_eq!(fm_platform_windows::locate(&a).unwrap(), originals[0]);
    let order = ids(&controller);
    controller
        .key(2, &order, Key::SelectAll, Modifiers::default())
        .unwrap();
    let old = controller.capture(2).unwrap();
    fs::rename(&b, root.join("b-retained.txt")).unwrap();
    fs::write(&b, b"replacement").unwrap();
    assert!(controller.verify_capture(&old).is_err());
    controller
        .command(
            2,
            Command::Availability {
                id: order[0],
                reason: Some("replaced".into()),
            },
        )
        .unwrap();
    assert!(controller.capture(3).is_err());
    controller.command(3, Command::Clear).unwrap();
    assert_eq!(
        fs::read(root.join("b-retained.txt")).unwrap(),
        b"b-original"
    );
    assert_eq!(fs::read(&b).unwrap(), b"replacement");
    assert_eq!(root.parent(), Some(base.as_path()));
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("fm-collection-files-")
    );
    fs::remove_dir_all(root).unwrap();
}
