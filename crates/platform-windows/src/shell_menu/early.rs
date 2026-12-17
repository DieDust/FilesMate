//! Stream package descriptions only for a live request. The classic STA
//! still owns every real menu and is the only path to a selection receipt.
use super::protocol::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
struct Gate {
    sealed: bool,
    preview: Preview,
    failure: Option<String>,
}

pub(super) struct Header {
    pub class: u128,
    pub row: Item,
    pub children: Vec<Item>,
}

#[derive(Default)]
pub(super) struct Preview {
    pub headers: Vec<Header>,
    pub branches: Vec<PackageBranch>,
}

impl Preview {
    // Append a sorted batch, never reorder a row already under the pointer.
    fn append(&mut self, mut batch: Vec<Header>) {
        batch.sort_by(|a, b| {
            a.row
                .label
                .cmp(&b.row.label)
                .then_with(|| a.class.cmp(&b.class))
        });
        let used = self.branches.iter().map(|b| b.items.len()).sum::<usize>();
        let mut remaining = PREVIEW_CHILD_LIMIT - used;
        let mut next = (super::projection::MAX_ROWS + used) as u32;
        for header in batch {
            let Header {
                class,
                row,
                children,
            } = header;
            if !children.is_empty() && children.len() <= remaining && row.enabled {
                remaining -= children.len();
                let items = children
                    .into_iter()
                    .map(|item| {
                        let key = next;
                        next += 1;
                        (key, item)
                    })
                    .collect();
                self.branches.push(PackageBranch {
                    root: self.headers.len() as u32,
                    items,
                });
            }
            self.headers.push(Header {
                class,
                row,
                children: Vec::new(),
            });
        }
    }

    fn event(&self, token: u64) -> Event {
        let snapshot = Snapshot {
            token,
            total_top_level: self.headers.len(),
            items: self.headers.iter().map(|entry| entry.row.clone()).collect(),
            application_names: Default::default(),
            registered_verbs: Default::default(),
            truncated: false,
            allocated_commands: 0,
            context_menu2: false,
            context_menu3: false,
            native_required: true,
        };
        Event::PackagedReady(snapshot, self.branches.clone())
    }
}

#[derive(Default, Clone)]
pub(super) struct PreviewSender(Arc<Mutex<Gate>>);

impl PreviewSender {
    pub(super) fn publish(&self, token: u64, batch: Vec<Header>, closed: &AtomicBool) {
        use std::io::Write;
        if batch.is_empty() {
            return;
        }
        // Serialize the bounded frame and its write against sealing. No worker
        // can publish a stale preview after the STA or the next request starts.
        let Ok(mut gate) = self.0.lock() else {
            return;
        };
        if gate.sealed || gate.failure.is_some() || closed.load(Ordering::Acquire) {
            return;
        }
        let old_roots = gate.preview.headers.len();
        let old_branches = gate.preview.branches.len();
        gate.preview.append(batch);
        let event = gate.preview.event(token);
        let mut bytes = Vec::new();
        if event.validate(token).is_err()
            || write_frame(&event, &mut bytes, RESPONSE_LIMIT).is_err()
        {
            // Unannounced providers still appear through the normal inventory.
            gate.preview.headers.truncate(old_roots);
            gate.preview.branches.truncate(old_branches);
            return;
        }
        let mut out = std::io::stdout().lock();
        if let Err(error) = out.write_all(&bytes).and_then(|_| out.flush()) {
            gate.failure = Some(error.to_string());
        }
    }

    pub(super) fn finish(self) -> Result<Preview, String> {
        let mut gate = self.0.lock().map_err(|_| "Interrupted extension preview")?;
        gate.sealed = true;
        if let Some(error) = gate.failure.take() {
            return Err(error);
        }
        Ok(std::mem::take(&mut gate.preview))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(label: &str) -> Item {
        Item {
            id: 0,
            label: label.into(),
            enabled: true,
            checked: false,
            separator: false,
            owner_drawn: false,
            owner_drawn_text: false,
            canonical_verb: None,
            package_class: None,
            icon: None,
            submenu: false,
        }
    }
    fn header(class: u128, label: &str, count: usize) -> Header {
        let mut row = item(label);
        row.submenu = count > 0;
        row.canonical_verb = Some(format!("packaged:{class:032x}"));
        row.package_class = Some(class.to_be_bytes());
        Header {
            class,
            row,
            children: (0..count).map(|i| item(&format!("child {i}"))).collect(),
        }
    }
    #[test]
    fn slow_providers_cannot_reorder_the_visible_roots_or_rebind_a_child() {
        let mut display = Preview::default();
        display.append(vec![header(2, "zip", 4), header(1, "b", 0)]);
        display.event(9).validate(9).unwrap();
        let Event::PackagedReady(first, groups) = display.event(9) else {
            unreachable!()
        };
        assert_eq!(first.items[0].label, "b");
        assert_eq!(groups[0].root, 1);
        assert_eq!(groups[0].items[0].0, 128);
        display.append(vec![header(3, "a", 1)]);
        display.event(9).validate(9).unwrap();
        let Event::PackagedReady(mut full, all) = display.event(9) else {
            unreachable!()
        };
        assert!(full.items.starts_with(&first.items));
        assert!(all.starts_with(&groups));
        assert_eq!(all[1].root, 2);
        assert_eq!(all[1].items[0].0, 132);
        full.items[0].id = 49;
        full.allocated_commands = 49;
        assert!(full.binds_package_preview(&first));
        for change in 0..5 {
            let mut drift = full.clone();
            let row = &mut drift.items[1];
            match change {
                0 => row.label.push('x'),
                1 => row.canonical_verb = None,
                2 => row.enabled = false,
                3 => row.checked = true,
                _ => row.submenu = false,
            }
            assert!(!drift.binds_package_preview(&first));
        }
    }
    #[test]
    fn reject_native_commands_and_non_contiguous_or_misdirected_child_keys() {
        let mut p = Preview::default();
        p.append(vec![
            header(1, "a", 2),
            header(2, "b", 1),
            header(3, "c", 0),
        ]);
        let Event::PackagedReady(roots, branches) = p.event(2) else {
            unreachable!()
        };
        p.event(2).validate(2).unwrap();
        assert!(p.event(2).validate(3).is_err());
        for change in 0..10 {
            let mut a = roots.clone();
            let mut b = branches.clone();
            match change {
                0 => b[0].items[0].0 = 127,
                1 => b[1].items[0].0 = 129,
                2 => b[1].root = 0,
                3 => b[1].root = 2,
                4 => b[0].items[0].1.id = 1,
                5 => b[0].items[0].1.canonical_verb = Some("open".into()),
                6 => a.items[1].enabled = false,
                7 => a.items[0].id = 1,
                8 => a.items[0].canonical_verb = Some("open".into()),
                _ => a.items[0].label.push('\n'),
            }
            assert!(Event::PackagedReady(a, b).validate(2).is_err());
        }
    }

    #[test]
    fn oversize_submenus_remain_lazy_and_are_never_cut_in_half() {
        let mut display = Preview::default();
        display.append((0..6).map(|i| header(i + 1, "test", 24)).collect());
        display.event(1).validate(1).unwrap();
        assert_eq!(display.headers.len(), 6);
        assert_eq!(display.branches.len(), 5);
        assert!(display.branches.iter().all(|group| group.items.len() == 24));
        assert!(display.headers[5].row.submenu);
        display.append(vec![header(7, "last", 8)]);
        display.event(1).validate(1).unwrap();
        assert_eq!(display.branches[5].root, 6);
        assert_eq!(display.branches[5].items[7].0, 255);
    }
    #[test]
    fn full_width_class_survives_wire_and_json_value_roundtrips() {
        let mut p = Preview::default();
        p.append(vec![header(u128::MAX - 1, "Alias", 1)]);
        let early = p.event(22);
        let mut frame = Vec::new();
        write_frame(&early, &mut frame, RESPONSE_LIMIT).unwrap();
        let actual: Event = read_frame(&mut frame.as_slice(), RESPONSE_LIMIT).unwrap();
        let value = serde_json::to_value(&actual).unwrap();
        let restored: Event = serde_json::from_value(value).unwrap();
        restored.validate(22).unwrap();
        let Event::PackagedReady(snapshot, _) = restored else { unreachable!() };
        assert_eq!(snapshot.items[0].package_class, Some((u128::MAX - 1).to_be_bytes()));
    }

    #[test]
    fn dismissal_and_sealing_drop_late_batches() {
        let first = PreviewSender::default();
        let late = first.clone();
        first.publish(1, vec![header(1, "canceled", 0)], &AtomicBool::new(true));
        assert!(first.finish().unwrap().headers.is_empty());
        late.publish(1, vec![header(2, "late", 0)], &AtomicBool::new(false));
        assert!(late.finish().unwrap().headers.is_empty());
    }
}
