use super::{Controller, model, selected};
use fm_contracts::{Cancel, Entry, Lane, Ticket};

fn fixture() -> (Controller, Vec<Entry>, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("fm-r5-preview-controller-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&root).unwrap();
    let entries = (0..3).map(|index| {
        let path = root.join(format!("fixture-{index}.txt"));
        std::fs::write(&path, format!("owned-preview-fixture-{index}\n")).unwrap();
        fm_platform_windows::inspect(&path).unwrap()
    }).collect();
    println!("R5_PREVIEW_FIXTURE={}", root.display());
    (Controller::default(), entries, root)
}
fn capture(controller: &mut Controller, entry: &Entry, pane: u64) {
    let captured = selected(entry, model::Owner { window: 950, tab: 1, pane }, Default::default());
    controller.model.select(Some(captured)).unwrap();
    controller.sweep();
}
fn ticket(generation: u64) -> Ticket { Ticket { session: 950, lane: Lane::Preview, generation } }

#[test]
fn r5_native_close_revokes_model_request_and_worker_without_publishing() {
    let (mut controller, entries, _) = fixture();
    capture(&mut controller, &entries[0], 1);
    let cancel = Cancel::default();
    assert!(controller.begin(ticket(1), cancel.clone(), model::DataLane::CardPreview));
    let old = controller.requests[0].request.clone();
    controller.suspend(ticket(1));
    assert!(cancel.is_cancelled());
    assert!(old.cancel.cancelled());
    assert!(controller.requests.is_empty());
    assert!(matches!(controller.current().unwrap().preview, model::Field::Unknown));
    assert!(!controller.finish(ticket(1), model::Preview::Text("late-old".into())));
    controller.suspend(ticket(1)); // Repeated close is harmless.
}

#[test]
fn r5_native_pin_detach_keeps_worker_but_revokes_shared_result() {
    let (mut controller, entries, _) = fixture();
    capture(&mut controller, &entries[0], 1);
    let worker = Cancel::default();
    assert!(controller.begin(ticket(1), worker.clone(), model::DataLane::CardPreview));
    let old = controller.requests[0].request.clone();
    controller.detach(ticket(1));
    assert!(!worker.is_cancelled());
    assert!(old.cancel.cancelled());
    assert!(controller.requests.is_empty());
    assert!(matches!(controller.current().unwrap().preview, model::Field::Unknown));
    capture(&mut controller, &entries[1], 2);
    assert!(!worker.is_cancelled(), "pinned worker remains independent of active pane");
    assert!(!controller.finish(ticket(1), model::Preview::Text("late-pinned".into())));
    worker.cancel(); // The actual card Session owns this cancellation on close.
    assert!(worker.is_cancelled());
}

#[test]
fn r5_native_rapid_pane_and_file_switch_isolates_two_hundred_old_results() {
    let (mut controller, entries, _) = fixture();
    let mut stale = Vec::new();
    for generation in 1..=200 {
        capture(&mut controller, &entries[(generation as usize - 1) % 3], generation % 2 + 1);
        let cancel = Cancel::default();
        assert!(controller.begin(ticket(generation), cancel.clone(), model::DataLane::CardPreview));
        assert_eq!(controller.requests.len(), 1);
        stale.push((ticket(generation), cancel, controller.requests[0].request.clone()));
        for (ticket, cancel, request) in &stale[..stale.len() - 1] {
            assert!(cancel.is_cancelled());
            assert!(request.cancel.cancelled());
            assert!(!controller.finish(*ticket, model::Preview::Text("late-old".into())));
        }
    }
    assert!(controller.finish(ticket(200), model::Preview::Text("current-fixture".into())));
    assert!(controller.requests.is_empty());
    assert!(matches!(&controller.current().unwrap().preview, model::Field::Ready(model::Preview::Text(value)) if &**value == "current-fixture"));
    assert!(!controller.finish(ticket(200), model::Preview::Text("duplicate".into())));
}

#[test]
fn r5_native_current_model_and_native_payload_share_one_atomic_budget() {
    let (mut controller, entries, _) = fixture();
    capture(&mut controller, &entries[0], 1);
    let baseline = controller.model.retained_bytes();
    controller.model.retain_native(123, true, model::MAX_HOST_BYTES - baseline - 512).unwrap();
    let cancel = Cancel::default();
    assert!(controller.begin(ticket(1), cancel.clone(), model::DataLane::CardPreview));
    assert!(!controller.finish(ticket(1), model::Preview::Text("x".repeat(1024).into())));
    assert!(matches!(controller.current().unwrap().preview, model::Field::Loading));
    assert!(controller.model.retained_bytes() <= model::MAX_HOST_BYTES);
    controller.suspend(ticket(1));
    assert!(cancel.is_cancelled());
    controller.model.release_native(123);
    assert_eq!(controller.model.retained_bytes(), baseline);
}

#[test]
fn r5_native_same_selection_metadata_cannot_bypass_content_budget() {
    let (mut controller, entries, _) = fixture();
    capture(&mut controller, &entries[0], 1);
    let initial = controller.current().unwrap();
    let base = initial.retained_bytes();
    controller.model.retain_native(123, true, model::MAX_HOST_BYTES - base - 2048).unwrap();
    assert!(controller.begin(ticket(1), Cancel::default(), model::DataLane::CardPreview));
    assert!(controller.finish(ticket(1), model::Preview::Text("x".repeat(1024).into())));
    let before = controller.model.retained_bytes();
    let mut replacement = (*initial).clone();
    replacement.metadata.name = String::with_capacity(initial.metadata.name.capacity() + 1536);
    replacement.metadata.name.push_str(&initial.metadata.name);
    assert_eq!(controller.model.select(Some(replacement)), Err(model::Error::Budget));
    assert_eq!(controller.model.retained_bytes(), before);
    assert!(controller.model.retained_bytes() <= model::MAX_HOST_BYTES);
    controller.model.release_native(123);
}

#[test]
fn r5_native_async_metadata_and_tags_charge_owned_capacity_before_publication() {
    for tags in [false, true] {
        let (mut controller, entries, _) = fixture();
        capture(&mut controller, &entries[0], 1);
        let baseline = controller.model.retained_bytes();
        controller.model.retain_native(123, true, model::MAX_HOST_BYTES - baseline - 512).unwrap();
        let cancel = Cancel::default();
        let lane = if tags { model::DataLane::Tags } else { model::DataLane::Metadata };
        assert!(controller.begin(ticket(1), cancel.clone(), lane));
        let accepted = if tags {
            let mut values = Vec::with_capacity(64);
            values.push(model::Tag { id: 1, label: "fixture".into(), color_rgb: None });
            controller.finish_tags(ticket(1), model::Field::Ready(values))
        } else {
            let mut metadata = controller.current().unwrap().metadata.clone();
            metadata.name = String::with_capacity(2048);
            metadata.name.push_str("fixture");
            controller.finish_metadata(ticket(1), metadata)
        };
        assert!(!accepted, "incoming owned capacity must not be trimmed by projection cloning");
        assert!(controller.model.retained_bytes() <= model::MAX_HOST_BYTES);
        controller.suspend(ticket(1));
        assert!(cancel.is_cancelled());
        controller.model.release_native(123);
    }
}
